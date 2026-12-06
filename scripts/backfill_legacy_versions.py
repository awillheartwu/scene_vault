#!/usr/bin/env python3
"""Preview legacy Scene Vault mappings; writes require --apply.

Close Scene Vault before applying. Export a plan, edit version_label (for new
versions), selected, or project_version_id, then pass --plan to review/apply it.
Existing versions are never renamed. Plans are revalidated against the database;
regenerate them after changing source directories or importing more captures.
Only the database and an explicitly requested plan/automatic backup are written.
Use --repair-v5-uuids to preview/repair non-v4 version identities; versions with
external revision history are always skipped. --apply creates a backup by default.
"""

import argparse
import copy
import datetime
import json
import ntpath
import os
from pathlib import Path
import re
import sqlite3
import struct
import sys
import uuid


NOW_SQL = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')"
SECTIONS = (
    ("season", "s"), ("chapters", "ch"), ("chapter", "ch"), ("ch.", "ch"),
    ("episodes", "ep"), ("episode", "ep"), ("ep.", "ep"),
    ("updates", "up"), ("update", "up"), ("up.", "up"),
    ("parts", "p"), ("part", "p"), ("pt.", "p"), ("p.", "p"),
    ("ch", "ch"), ("ep", "ep"), ("up", "up"), ("s", "s"), ("p", "p"),
)


def normalized_path(value):
    """Lexical port of project_version_service::normalized_path, including UNC."""
    value = value.strip().replace("\\", "/")
    if value.startswith("//?/"):
        value = value[4:]
    if value[:4].lower() == "unc/":
        value = "//" + value[4:]
    root = "//" if value.startswith("//") else "/" if value.startswith("/") else ""
    segments = []
    for segment in value.split("/"):
        if segment in ("", "."):
            continue
        if segment == "..":
            if segments and not segments[-1].endswith(":"):
                segments.pop()
        else:
            segments.append(segment)
    return (root + "/".join(segments)).lower()


def inside(path, root):
    return bool(root) and (path == root or (
        path.startswith(root) and (root.endswith("/") or path[len(root):].startswith("/"))))


def normalize_char(char):
    if "\uff01" <= char <= "\uff5e":
        return chr(ord(char) - 0xfee0)
    return {"\u3000": " ", "—": "-", "–": "-", "。": ".", "﹒": ".",
            "﹕": ":", "﹐": ",", "﹙": "(", "﹚": ")"}.get(char, char)


def edge(char):
    return char.isspace() or char in ":,/|·-"


def trim_edges(value, predicate=edge):
    start, end = 0, len(value)
    while start < end and predicate(value[start]):
        start += 1
    while end > start and predicate(value[end - 1]):
        end -= 1
    return value[start:end]


def strip_version_status(value):
    value = "".join(map(normalize_char, value))
    for status in ("未完结", "已完结", "连载中", "开发中", "已停更", "停止更新", "弃坑", "已放弃"):
        value = value.replace(status, "")
    return " ".join(trim_edges(value).split())


def extract_version_label(value):
    value = strip_version_status(value)
    for prefix in ("评价时最新版本", "最新版本"):
        if value.startswith(prefix):
            return trim_edges(re.sub(r"^[:\s]+", "", value[len(prefix):]).split(",")[0])
    return value


def separator(char):
    return char.isspace() or char in ":–—_()-"


def ascii_digit(char):
    return bool(char) and "0" <= char <= "9"


def section(value):
    for word, short in SECTIONS:
        if value.startswith(word):
            rest = value[len(word):].lstrip()
            if rest and ascii_digit(rest[0]):
                return short, len(value) - len(rest)
    return None


def normalize_version_identity(value):
    """Port version_label.rs without substituting a different semver policy."""
    value = extract_version_label(value).lower()
    abbreviated, offset = "", 0
    while offset < len(value):
        rest = value[offset:]
        previous = value[offset - 1] if offset else None
        if previous is None or not (previous.isalnum() or previous == "_"):
            part = section(rest)
            if part:
                abbreviated += part[0]
                offset += part[1]
                continue
        char = rest[0]
        if (char == "v" and (previous is None or separator(previous))
                and ascii_digit(rest[1:2])):
            offset += 1
            continue
        abbreviated += char
        offset += 1
    result, offset = "", 0
    while offset < len(abbreviated):
        char = abbreviated[offset]
        offset += 1
        if separator(char):
            while offset < len(abbreviated) and separator(abbreviated[offset]):
                offset += 1
            rest = abbreviated[offset:]
            if ascii_digit(result[-1:]) and (ascii_digit(rest[:1]) or section(rest)):
                result += "|"
        elif char == "v" and ascii_digit(result[-1:]) and ascii_digit(abbreviated[offset:offset + 1]):
            result += "|"
        else:
            result += char
    return result


def trim_packaging(value):
    while True:
        value = re.sub(r"[\s_-]+$", "", value)
        if value.endswith("]") and "[" in value:
            value = value[:value.rfind("[")]
            continue
        for tag in ("pc", "win", "win64", "win32", "windows", "linux", "mac", "market",
                    "compressed", "repack", "steam", "itch"):
            if value.lower().endswith(tag):
                prefix = value[:-len(tag)]
                if prefix and (prefix[-1].isspace() or prefix[-1] in "-_"):
                    value = prefix
                    break
        else:
            return value


def extract_from_directory(value):
    # Called directory_candidate in the current Rust version_label.rs.
    if "/" in value or "\\" in value:
        return None
    value = trim_packaging(strip_version_status(value))
    for offset, char in enumerate(value):
        if offset and value[offset - 1].isalnum():
            continue
        rest = value[offset:]
        if section(rest.lower()) or (char.lower() == "v" and ascii_digit(rest[1:2])):
            return trim_edges(rest, lambda c: edge(c) or c == "_")
    for offset, char in enumerate(value):
        if not ascii_digit(char):
            continue
        if offset and (value[offset - 1].isalnum() or value[offset - 1] == "."):
            continue
        rest = value[offset:]
        dot = rest.find(".")
        dotted = (dot >= 0 and all(ascii_digit(c) for c in rest[:dot])
                  and ascii_digit(rest[dot + 1:dot + 2]))
        if dotted or all(ascii_digit(c) for c in rest):
            return trim_edges(rest)
    return None


def rows(conn, sql, args=()):
    return [dict(row) for row in conn.execute(sql, args)]


def stable_id(kind, project_id, key):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, json.dumps(["scene-vault-backfill", kind, project_id, key])))


def directory_sources(conn, project_id):
    sources = {}
    integrations = rows(conn, "SELECT id, engine_root, installed_at FROM project_engine_integrations "
                        "WHERE project_id = ? ORDER BY installed_at DESC, id", (project_id,))
    directories = rows(conn, "SELECT directory, created_at FROM project_source_directories "
                       "WHERE project_id = ? ORDER BY created_at DESC, id", (project_id,))
    for row in integrations:
        sources.setdefault(normalized_path(row["engine_root"]), {
            "install_directory": row["engine_root"], "engine_integration_id": row["id"],
            "latest_installation": row["installed_at"],
        })
    for row in directories:
        sources.setdefault(normalized_path(row["directory"]), {
            "install_directory": row["directory"], "engine_integration_id": None,
            "latest_installation": row["created_at"],
        })
    return sources


def build_plan(conn):
    plan = {"schema_version": 1, "projects": []}
    for project in rows(conn, "SELECT id, name FROM projects ORDER BY name, id"):
        pid = project["id"]
        existing = rows(conn, "SELECT * FROM project_versions WHERE project_id = ? ORDER BY created_at, id", (pid,))
        versions = [{"id": v["id"], "version_label": v["version_label"], "existing": True,
                     "label_source": v["label_source"], "normalized_key": v["normalized_key"],
                     "confidence": "existing", "selected": True}
                    for v in existing]
        by_key = {}
        for version in existing:
            by_key.setdefault(version["normalized_key"], version["id"])
        installs = rows(conn, "SELECT * FROM project_version_installations WHERE project_id = ? "
                        "ORDER BY CASE status WHEN 'present' THEN 0 ELSE 1 END, created_at DESC, id", (pid,))
        existing_paths = {}
        for install in installs:
            existing_paths.setdefault(normalized_path(install["install_directory"]), install)
        sources = directory_sources(conn, pid)
        # Include installations already present even if the original source was removed.
        for key, install in existing_paths.items():
            sources.setdefault(key, {"install_directory": install["install_directory"],
                                     "engine_integration_id": install["engine_integration_id"],
                                     "latest_installation": install["created_at"]})
        mappings = []
        for key, source in sources.items():
            path = source["install_directory"]
            basename = ntpath.basename(path.rstrip("/\\"))
            if not key or not basename or basename in (".", "..") or ":" in basename:
                continue
            old = existing_paths.get(key)
            version_id = old["project_version_id"] if old else None
            if not version_id:
                label = extract_from_directory(basename)
                confidence = "high" if label else "low"
                label = label or trim_packaging(strip_version_status(basename)) or basename
                identity = normalize_version_identity(label)
                if not identity:
                    label, identity = basename, normalize_version_identity(basename)
                version_id = by_key.get(identity)
                if not version_id:
                    version_id = stable_id("version", pid, identity)
                    versions.append({"id": version_id, "version_label": label, "existing": False,
                                     "label_source": "directory", "confidence": confidence,
                                     "source_directory_name": basename, "selected": True})
                    by_key[identity] = version_id
            mappings.append({"id": old["id"] if old else stable_id("installation", pid, key),
                             **source, "project_version_id": version_id,
                             "directory_name": basename, "status": old["status"] if old else "present",
                             "existing": bool(old), "selected": True})
        captures = [{"id": c["id"], "source_path": c["source_path"], "selected": True,
                     "project_version_id": None, "match_mode": "unmatched"}
                    for c in rows(conn, "SELECT id, source_path FROM capture_items "
                                  "WHERE project_id = ? AND project_version_id IS NULL ORDER BY id", (pid,))]
        plan["projects"].append({"project_id": pid, "name": project["name"],
                                 "versions": versions, "installations": mappings, "captures": captures})
    return plan


def load_review(plan, path):
    """Accept editable labels/selections/targets; never trust exported SQL or paths."""
    reviewed = json.loads(path.read_text(encoding="utf-8"))
    if reviewed.get("schema_version") != 1:
        raise ValueError("Unsupported plan schema_version")
    current = {p["project_id"]: p for p in plan["projects"]}
    seen_projects = set()
    for project in reviewed["projects"]:
        pid = project["project_id"]
        if pid not in current or pid in seen_projects:
            raise ValueError("Plan contains an unknown or duplicate project; regenerate the plan")
        seen_projects.add(pid)
        fresh = current[pid]
        for kind in ("versions", "installations", "captures"):
            by_id = {row["id"]: row for row in fresh[kind]}
            seen = set()
            for row in project[kind]:
                key = row["id"]
                if key not in by_id or key in seen:
                    raise ValueError(f"Stale or duplicate {kind} entry {key}; regenerate the plan")
                seen.add(key)
                target = by_id[key]
                if type(row.get("selected")) is not bool:
                    raise ValueError(f"selected must be true or false for {key}")
                target["selected"] = row["selected"]
                if kind == "versions":
                    label = row["version_label"]
                    if not isinstance(label, str) or not label.strip() or not normalize_version_identity(label):
                        raise ValueError(f"Empty/invalid version label for {key}")
                    if target["existing"] and label != target["version_label"]:
                        raise ValueError("Rename existing versions in Scene Vault, then regenerate the plan")
                    target["version_label"] = label.strip()
                else:
                    field = "install_directory" if kind == "installations" else "source_path"
                    if row.get(field) != target[field]:
                        raise ValueError(f"Changed {field} for {key}; regenerate the plan")
                    target["project_version_id"] = row.get("project_version_id")
                    if kind == "captures":
                        target["reviewed"] = True
            # Missing rows are omitted deliberately, never silently auto-selected.
            for key in by_id.keys() - seen:
                by_id[key]["selected"] = False
    for pid in current.keys() - seen_projects:
        for kind in ("versions", "installations", "captures"):
            for row in current[pid][kind]:
                row["selected"] = False


def resolve_plan(plan):
    for project in plan["projects"]:
        versions = project["versions"]
        by_key, aliases = {}, {}
        valid = {v["id"] for v in versions if v["existing"] or v["selected"]}
        # Existing identities win when a reviewed label merges a planned version.
        for version in sorted(versions, key=lambda v: not v["existing"]):
            if version["id"] not in valid:
                continue
            key = version["normalized_key"] if version["existing"] else normalize_version_identity(version["version_label"])
            if key in by_key and not version["existing"]:
                aliases[version["id"]] = by_key[key]
                version["selected"] = False
            else:
                by_key.setdefault(key, version["id"])
        available = valid - aliases.keys()
        mappings = [m for m in project["installations"] if m["selected"]]
        for row in project["installations"] + project["captures"]:
            target = row["project_version_id"]
            target = aliases.get(target, target)
            if row["selected"] and target is not None and target not in available:
                raise ValueError(f"Unknown/unselected version {target} in project {project['project_id']}")
            row["project_version_id"] = target
        for capture in project["captures"]:
            source = normalized_path(capture["source_path"])
            matches = [m for m in mappings if m["project_version_id"] and
                       inside(source, normalized_path(m["install_directory"]))]
            matches.sort(key=lambda m: len(normalized_path(m["install_directory"])), reverse=True)
            inferred = matches[0]["project_version_id"] if matches else (
                next(iter(available)) if len(available) == 1 else None)
            mode = "path" if matches else "single_version_fallback" if inferred else "unmatched"
            if capture.get("reviewed"):
                capture["match_mode"] = mode if capture["project_version_id"] == inferred else "reviewed"
            else:
                capture["project_version_id"] = inferred
                capture["match_mode"] = mode


def read_image_facts(path):
    """Read bounded headers only, never decode or change archived image data."""
    try:
        size = os.stat(path).st_size
        with open(path, "rb") as image:
            head = image.read(32)
            width = height = fmt = None
            if head.startswith(b"\x89PNG\r\n\x1a\n") and head[12:16] == b"IHDR":
                width, height = struct.unpack(">II", head[16:24])
                fmt = "png"
            elif head[:6] in (b"GIF87a", b"GIF89a"):
                width, height = struct.unpack("<HH", head[6:10])
                fmt = "gif"
            elif head[:2] == b"BM":
                dib = struct.unpack("<I", head[14:18])[0]
                if dib == 12:
                    width, height = struct.unpack("<HH", head[18:22])
                elif dib >= 40:
                    width, height = struct.unpack("<ii", head[18:26])
                    height = abs(height)
                fmt = "bmp"
            elif head[:2] == b"\xff\xd8":
                fmt = "jpeg"
                image.seek(2)
                # SOF may follow a large EXIF/ICC segment. Skip segments without loading them.
                for _ in range(4096):
                    if image.read(1) != b"\xff":
                        break
                    marker = image.read(1)
                    while marker == b"\xff":
                        marker = image.read(1)
                    if not marker or marker[0] in (0xd9, 0xda):
                        break
                    if marker[0] in (0x01, 0xd8) or 0xd0 <= marker[0] <= 0xd7:
                        continue
                    length = struct.unpack(">H", image.read(2))[0]
                    if length < 2:
                        break
                    if marker[0] in (0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7,
                                     0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf):
                        _, height, width = struct.unpack(">BHH", image.read(5))
                        break
                    image.seek(length - 2, 1)
            elif head[:4] == b"RIFF" and head[8:12] == b"WEBP":
                fmt = "webp"
                image.seek(12)
                for _ in range(4096):
                    chunk = image.read(8)
                    if len(chunk) < 8:
                        break
                    kind, length = struct.unpack("<4sI", chunk)
                    data = image.read(min(length, 10))
                    if kind == b"VP8X" and len(data) >= 10:
                        width = 1 + int.from_bytes(data[4:7], "little")
                        height = 1 + int.from_bytes(data[7:10], "little")
                        break
                    if kind == b"VP8L" and len(data) >= 5 and data[0] == 0x2f:
                        bits = int.from_bytes(data[1:5], "little")
                        width, height = 1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff)
                        break
                    if kind == b"VP8 " and len(data) >= 10 and data[3:6] == b"\x9d\x01\x2a":
                        width, height = struct.unpack("<HH", data[6:10])
                        width, height = width & 0x3fff, height & 0x3fff
                        break
                    image.seek(length - len(data) + (length & 1), 1)
            if not width or not height or width < 0 or height < 0:
                return None
            return {"width": width, "height": height, "format": fmt, "bytes": size,
                    "qualityKind": "unknown", "quality": None, "sizePolicy": None,
                    "sizePolicyApplied": None, "formatApplied": None}
    except (OSError, ValueError, struct.error, OverflowError):
        return None


EXCLUDED_KEYWORDS = set("python screen style transform init define default image label menu jump call "
                        "return scene show hide play stop queue voice with window pause if elif else "
                        "while for translate text textbutton add use on key".split())


def quoted(text):
    if not text or text[0] not in "\"'":
        return None
    quote, value, escaped = text[0], "", False
    for index, char in enumerate(text[1:], 1):
        if escaped:
            value += char
            escaped = False
        elif char == "\\":
            escaped = True
        elif char == quote:
            return value, text[index + 1:]
        else:
            value += char
    return None


def scan_rpy(root):
    """Same exclusions, bounds and dialogue heuristic as install_metrics_service."""
    result = {"script_version": None, "dialogue_count": None, "files": 0,
              "rpa_archive_present": False, "truncated": False}
    directories, visited, bytes_read, dialogue = [root], 0, 0, 0
    while directories:
        directory = directories.pop()
        with os.scandir(directory) as entries:
            for entry in entries:
                visited += 1
                if visited > 20_000:
                    result["truncated"] = True
                    break
                if entry.is_symlink():
                    continue
                name = entry.name.lower()
                if entry.is_dir(follow_symlinks=False):
                    if name not in ("renpy", "tl", "cache", "saves"):
                        directories.append(Path(entry.path))
                    continue
                if not entry.is_file(follow_symlinks=False):
                    continue
                if name.endswith(".rpa"):
                    result["rpa_archive_present"] = True
                if not name.endswith(".rpy") or name == "00_scenevault_bridge.rpy":
                    continue
                remaining = 64 * 1024 * 1024 - bytes_read
                if result["files"] >= 2000 or remaining <= 0 or entry.stat().st_size > remaining:
                    result["truncated"] = True
                    continue
                with open(entry.path, "rb") as script:
                    data = script.read(remaining)
                bytes_read += len(data)
                result["files"] += 1
                excluded_indent, triple = None, None
                for raw in data.decode("utf-8", errors="replace").splitlines():
                    line = raw.strip().lstrip("\ufeff")
                    if not line or line.startswith("#"):
                        continue
                    if triple:
                        if triple in line:
                            triple = None
                        continue
                    quote = next((q for q in ('"' * 3, "'" * 3) if q in line), None)
                    if quote:
                        if line.count(quote) % 2:
                            triple = quote
                        continue
                    if result["script_version"] is None:
                        assignment = line[7:].lstrip() if line.startswith("define ") else line
                        if assignment.startswith("config.version"):
                            assignment = assignment[14:].lstrip()
                            parsed = quoted(assignment[1:].lstrip()) if assignment.startswith("=") else None
                            if parsed and parsed[0].strip():
                                result["script_version"] = parsed[0].strip()
                    indent = len(raw.encode("utf-8")) - len(raw.lstrip().encode("utf-8"))
                    if excluded_indent is not None and indent > excluded_indent:
                        continue
                    excluded_indent = None
                    keyword = re.split(r"[\s:]", line, maxsplit=1)[0]
                    if keyword in ("python", "screen", "style", "transform", "init") and line.endswith(":"):
                        excluded_indent = indent
                    if line.startswith("$") or keyword in EXCLUDED_KEYWORDS:
                        continue
                    match = re.search("[\"']", line)
                    if not match:
                        continue
                    prefix = line[:match.start()].strip()
                    if not all(c.isalnum() or c.isspace() or c in "_.-@" for c in prefix):
                        continue
                    parsed = quoted(line[match.start():])
                    if parsed:
                        tail = parsed[1].lstrip()
                        if not tail or tail.startswith(("#", "with ", "nointeract", "id ")):
                            dialogue += 1
        if visited > 20_000:
            break
    result["dialogue_count"] = dialogue if dialogue > 0 else None
    return result


def gather_facts(conn, warnings):
    facts = []
    candidates = conn.execute(
        "SELECT c.id, c.destination_path FROM capture_items c LEFT JOIN capture_image_facts f "
        "ON f.capture_item_id = c.id WHERE c.status = 'completed' AND c.destination_path IS NOT NULL "
        "AND c.destination_file_state = 'available' AND f.destination_json IS NULL ORDER BY c.id")
    for capture in candidates:
        value = read_image_facts(capture["destination_path"])
        if value is None:
            warnings.append(f"Archive facts unavailable for capture {capture['id']} (missing/unreadable/unsupported image)")
        else:
            facts.append({"capture_item_id": capture["id"], "destination": value})
    return facts


def gather_metrics(conn, plan, warnings):
    metrics = []
    for project in plan["projects"]:
        for installation in project["installations"]:
            if not installation["selected"] or installation["status"] != "present":
                continue
            old = conn.execute("SELECT * FROM project_version_installations WHERE id = ?",
                               (installation["id"],)).fetchone()
            if old and old["detected_dialogue_source"] == "bridge":
                continue
            root = Path(installation["install_directory"]) / "game"
            try:
                if root.is_symlink() or not root.is_dir():
                    continue
                scanned = scan_rpy(root)
            except OSError as error:
                warnings.append(f"RPY scan unavailable for installation {installation['id']}: {error}")
                continue
            if scanned["truncated"]:
                warnings.append(f"RPY scan truncated at safety limits for installation {installation['id']}")
            if scanned["rpa_archive_present"]:
                warnings.append(f"Installation {installation['id']} contains .rpa archives; plaintext metrics may be incomplete")
            if scanned["files"]:
                metrics.append({"installation_id": installation["id"],
                                "project_id": project["project_id"],
                                "project_version_id": installation["project_version_id"], **scanned})
    return metrics


def choose_active(conn, project):
    """Latest capture wins; if no capture exists, use latest installation."""
    pid = project["project_id"]
    if conn.execute("SELECT 1 FROM project_versions WHERE project_id = ? AND is_active = 1", (pid,)).fetchone():
        return None
    candidates = {row["id"]: ["", ""] for row in conn.execute(
        "SELECT id FROM project_versions WHERE project_id = ?", (pid,))}
    for row in conn.execute("SELECT project_version_id, MAX(captured_at) AS latest FROM capture_items "
                            "WHERE project_id = ? AND project_version_id IS NOT NULL GROUP BY project_version_id", (pid,)):
        if row["project_version_id"] in candidates:
            candidates[row["project_version_id"]][0] = row["latest"] or ""
    installation_dates = {i["id"]: i["latest_installation"] for i in project["installations"] if i["selected"]}
    for row in conn.execute("SELECT id, project_version_id, created_at FROM project_version_installations "
                            "WHERE project_id = ? AND project_version_id IS NOT NULL", (pid,)):
        if row["project_version_id"] in candidates:
            latest = installation_dates.get(row["id"], row["created_at"])
            candidates[row["project_version_id"]][1] = max(candidates[row["project_version_id"]][1], latest)
    return max(candidates, key=lambda key: (*candidates[key], key)) if candidates else None


def recompute_version_metrics(conn, project_id, version_id, allow_override_manual=False, departed_scripts=()):
    """Keep the product service's three-state aggregation and manual lock rules."""
    version = conn.execute("SELECT * FROM project_versions WHERE project_id = ? AND id = ?",
                           (project_id, version_id)).fetchone()
    all_installations = rows(conn, "SELECT * FROM project_version_installations WHERE project_id = ? "
                             "AND project_version_id = ? ORDER BY created_at, id", (project_id, version_id))
    installations = [row for row in all_installations if row["status"] == "present"]
    if version is None or not installations:
        return
    locked = version["dialogue_count_source"] == "manual"
    participants = [row for row in installations if row["metrics_inclusion"] == "included"]
    if not participants:
        autos = [row for row in installations if row["metrics_inclusion"] == "auto" and (
            row["detected_dialogue_count"] is not None or (row["detected_script_version"] or "").strip())]
        if autos:
            participants = [max(autos, key=lambda row: (row["detected_dialogue_source"] == "bridge",
                                                       row["metrics_detected_at"] or "", row["updated_at"], row["id"]))]
    known_installation_scripts = {(row["detected_script_version"] or "").strip() for row in all_installations}
    known_installation_scripts.update((script or "").strip() for script in departed_scripts)
    known_installation_scripts.discard("")
    current_script = (version["script_version"] or "").strip()
    script_parts = [part.strip() for part in current_script.split(" + ") if part.strip()]
    clear_stale_script = bool(script_parts) and all(part in known_installation_scripts for part in script_parts)
    if not participants:
        clear_dialogue = not locked or allow_override_manual
        if clear_dialogue or clear_stale_script:
            conn.execute("UPDATE project_versions SET dialogue_count = CASE WHEN ? THEN NULL ELSE dialogue_count END, "
                         "dialogue_count_source = CASE WHEN ? THEN NULL ELSE dialogue_count_source END, "
                         "script_version = CASE WHEN ? THEN NULL ELSE script_version END, "
                         f"updated_at = {NOW_SQL} WHERE project_id = ? AND id = ?",
                         (clear_dialogue, clear_dialogue, clear_stale_script, project_id, version_id))
        return
    multiple = len(participants) >= 2
    if not multiple:
        script = (participants[0]["detected_script_version"] or "").strip() or None
        dialogue = participants[0]["detected_dialogue_count"]
        source = participants[0]["detected_dialogue_source"]
    else:
        counts = [row["detected_dialogue_count"] for row in participants]
        dialogue, source = None, None
        if all(count is not None for count in counts):
            dialogue = sum(counts)
            if not -(2 ** 63) <= dialogue < 2 ** 63:
                raise ValueError("汇总对话块数量超出范围")
            source = "bridge" if all(row["detected_dialogue_source"] == "bridge" for row in participants) else "static_estimate"
        scripts = list(dict.fromkeys(row["detected_script_version"].strip() for row in participants
                                    if (row["detected_script_version"] or "").strip()))
        script = None if not scripts else scripts[0] if len(scripts) == 1 else " + ".join(scripts)[:120]
    update_dialogue = allow_override_manual or not locked
    update_script = (script is not None and (allow_override_manual or not (version["script_version"] or "").strip()
                                            or source == "bridge" or multiple or not locked)) or (script is None and clear_stale_script)
    if update_dialogue or update_script:
        conn.execute("UPDATE project_versions SET script_version = CASE WHEN ? THEN ? ELSE script_version END, "
                     "dialogue_count = CASE WHEN ? THEN ? ELSE dialogue_count END, "
                     "dialogue_count_source = CASE WHEN ? THEN ? ELSE dialogue_count_source END, "
                     f"updated_at = {NOW_SQL} WHERE project_id = ? AND id = ?",
                     (update_script, script, update_dialogue, dialogue, update_dialogue, source, project_id, version_id))


def apply_plan(conn, plan, facts, metrics):
    # Stable plan IDs are matching keys only; persistent identities are UUID v4.
    plan, metrics = copy.deepcopy(plan), copy.deepcopy(metrics)
    version_ids, installation_ids = {}, {}
    for project in plan["projects"]:
        for version in project["versions"]:
            if version["selected"] and not version["existing"]:
                old_id = version["id"]
                version["id"] = version_ids[old_id] = str(uuid.uuid4())
        for installation in project["installations"]:
            if installation["selected"] and not installation["existing"]:
                old_id = installation["id"]
                installation["id"] = installation_ids[old_id] = str(uuid.uuid4())
        for row in project["installations"] + project["captures"]:
            row["project_version_id"] = version_ids.get(row["project_version_id"], row["project_version_id"])
    for metric in metrics:
        metric["installation_id"] = installation_ids.get(metric["installation_id"], metric["installation_id"])
        metric["project_version_id"] = version_ids.get(metric["project_version_id"], metric["project_version_id"])
    affected = set()
    departed_scripts = {}
    for project in plan["projects"]:
        pid = project["project_id"]
        selected = any(row["selected"] for kind in ("versions", "installations", "captures") for row in project[kind])
        if not selected:
            continue
        for version in project["versions"]:
            if not version["selected"] or version["existing"]:
                continue
            conn.execute("INSERT INTO project_versions "
                         "(id, project_id, version_label, normalized_key, label_source, source_directory_name) "
                         "VALUES (?, ?, ?, ?, 'directory', ?)",
                         (version["id"], pid, version["version_label"], normalize_version_identity(version["version_label"]),
                          version["source_directory_name"]))
        for installation in project["installations"]:
            if not installation["selected"]:
                continue
            if installation["project_version_id"]:
                affected.add((pid, installation["project_version_id"]))
            old = conn.execute("SELECT project_version_id, detected_script_version FROM project_version_installations WHERE id = ? AND project_id = ?",
                               (installation["id"], pid)).fetchone()
            if old and old["project_version_id"]:
                affected.add((pid, old["project_version_id"]))
                if old["project_version_id"] != installation["project_version_id"]:
                    departed_scripts.setdefault((pid, old["project_version_id"]), []).append(old["detected_script_version"])
            values = (installation["project_version_id"], installation["engine_integration_id"])
            if installation["existing"]:
                # Preserve removed status and stored path spelling; never resurrect an installation.
                conn.execute(f"UPDATE project_version_installations SET metrics_inclusion = CASE WHEN project_version_id IS NOT ? THEN 'auto' ELSE metrics_inclusion END, project_version_id = ?, "
                             f"engine_integration_id = COALESCE(?, engine_integration_id), updated_at = {NOW_SQL} "
                             "WHERE id = ? AND project_id = ?", (installation["project_version_id"], *values, installation["id"], pid))
            else:
                conn.execute("INSERT INTO project_version_installations "
                             "(id, project_id, install_directory, directory_name, project_version_id, engine_integration_id) "
                             "VALUES (?, ?, ?, ?, ?, ?)",
                             (installation["id"], pid, installation["install_directory"], installation["directory_name"], *values))
        for capture in project["captures"]:
            if capture["selected"] and capture["project_version_id"]:
                conn.execute(f"UPDATE capture_items SET project_version_id = ?, updated_at = {NOW_SQL} "
                             "WHERE id = ? AND project_id = ? AND project_version_id IS NULL",
                             (capture["project_version_id"], capture["id"], pid))
        active = choose_active(conn, project)
        if active:
            conn.execute(f"UPDATE project_versions SET is_active = 1, updated_at = {NOW_SQL} "
                         "WHERE id = ? AND project_id = ?", (active, pid))
    for fact in facts:
        conn.execute(f"INSERT INTO capture_image_facts (capture_item_id, destination_json, updated_at) "
                     f"VALUES (?, ?, {NOW_SQL}) ON CONFLICT(capture_item_id) DO UPDATE "
                     "SET destination_json = excluded.destination_json, updated_at = excluded.updated_at "
                     "WHERE capture_image_facts.destination_json IS NULL",
                     (fact["capture_item_id"], json.dumps(fact["destination"], ensure_ascii=False)))
    for metric in metrics:
        conn.execute(f"UPDATE project_version_installations SET "
                     "detected_script_version = COALESCE(?, detected_script_version), "
                     "detected_dialogue_count = COALESCE(?, detected_dialogue_count), "
                     "detected_dialogue_source = CASE WHEN ? IS NOT NULL THEN 'static_estimate' ELSE detected_dialogue_source END, "
                     f"metrics_detected_at = {NOW_SQL}, updated_at = {NOW_SQL} "
                     "WHERE id = ? AND project_id = ? AND status = 'present' "
                     "AND (detected_dialogue_source IS NULL OR detected_dialogue_source != 'bridge')",
                     (metric["script_version"], metric["dialogue_count"], metric["dialogue_count"],
                      metric["installation_id"], metric["project_id"]))
        if metric["project_version_id"]:
            affected.add((metric["project_id"], metric["project_version_id"]))
    for project_id, version_id in sorted(affected):
        recompute_version_metrics(conn, project_id, version_id, departed_scripts=departed_scripts.get((project_id, version_id), ()))


def summarize(plan, facts, metrics, warnings, apply):
    summary = {"mode": "apply" if apply else "dry-run", "projects_scanned": len(plan["projects"]),
               "versions_created": 0, "installations_linked": 0,
               "captures_assigned_by_path": 0, "captures_assigned_single_fallback": 0,
               "captures_assigned_reviewed": 0, "captures_left_unassigned": 0,
               "archive_facts_backfilled": len(facts), "rpy_metrics_backfilled": len(metrics), "warnings": warnings}
    print("APPLY (transaction pending)" if apply else "DRY RUN — planned changes only; database is read-only")
    print(f"{'Project':36}  {'Version label':32}  {'Confidence':10}  Selected")
    for project in plan["projects"]:
        for version in project["versions"]:
            print(f"{project['name'][:36]:36}  {version['version_label'][:32]:32}  "
                  f"{version['confidence']:10}  {version['selected']}")
            if version["selected"] and not version["existing"]:
                summary["versions_created"] += 1
                if version["confidence"] == "low":
                    warnings.append(f"LOW CONFIDENCE directory fallback: project {project['project_id']}, label {version['version_label']!r}")
        summary["installations_linked"] += sum(
            bool(i["selected"] and i["project_version_id"]) for i in project["installations"])
        for capture in project["captures"]:
            if not capture["selected"] or not capture["project_version_id"]:
                summary["captures_left_unassigned"] += 1
            else:
                key = {"path": "captures_assigned_by_path", "single_version_fallback": "captures_assigned_single_fallback",
                       "reviewed": "captures_assigned_reviewed"}[capture["match_mode"]]
                summary[key] += 1
    return summary


def backup_database(db_path):
    backup_dir = db_path.parent / "backups"
    backup_dir.mkdir(exist_ok=True)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    destination = backup_dir / f"scene-vault-pre-backfill-{stamp}.sqlite"
    # The writer connection holds BEGIN IMMEDIATE. Back up through a separate
    # read connection: backup() on the writer's own transaction would wait on itself.
    with sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True, timeout=1) as source:
        with sqlite3.connect(destination) as target:
            source.backup(target)
    return destination


def repair_version_uuids(conn, apply):
    candidates, skipped, warnings = [], [], []
    for row in rows(conn, "SELECT * FROM project_versions ORDER BY project_id, id"):
        old_id = row["id"]
        try:
            parsed = uuid.UUID(old_id)
            valid = parsed.version == 4 and parsed.variant == uuid.RFC_4122 and str(parsed) == old_id
        except (ValueError, AttributeError):
            valid = False
        if valid:
            continue
        synced = conn.execute("SELECT 1 FROM version_external_syncs WHERE project_version_id = ? "
                              "AND (sv_revision > 0 OR last_pushed_revision IS NOT NULL) LIMIT 1", (old_id,)).fetchone()
        if synced:
            skipped.append(old_id)
            warnings.append(f"Skipped version {old_id}: external revision already allocated or pushed; identity preserved")
        else:
            candidates.append({"old_id": old_id, "new_id": str(uuid.uuid4()), "project_id": row["project_id"]})
    print("APPLY — UUID repair" if apply else "DRY RUN — UUID repair; database is read-only")
    print(f"{'Old version ID':36}  {'New UUID v4':36}")
    for candidate in candidates:
        print(f"{candidate['old_id']:36}  {candidate['new_id']:36}")
    for old_id in skipped:
        print(f"{old_id:36}  SKIPPED (external sync identity)")
    if apply:
        version_references = ["project_version_installations", "capture_items", "capture_sessions", "project_notes",
                              "play_sessions", "version_external_syncs"]
        if conn.execute("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'project_dialogue_total_versions'").fetchone():
            version_references.append("project_dialogue_total_versions")
        for candidate in candidates:
            old_id, new_id = candidate["old_id"], candidate["new_id"]
            original = dict(conn.execute("SELECT * FROM project_versions WHERE id = ?", (old_id,)).fetchone())
            active = original["is_active"]
            original.update(id=new_id, is_active=0)
            columns = list(original)
            # Column names come only from the database schema, never from a plan.
            quoted_columns = ', '.join('"' + col.replace('"', '""') + '"' for col in columns)
            conn.execute(f"INSERT INTO project_versions ({quoted_columns}) VALUES ({', '.join('?' for _ in columns)})",
                         tuple(original[col] for col in columns))
            for table in version_references:
                conn.execute(f"UPDATE {table} SET project_version_id = ? WHERE project_version_id = ?", (new_id, old_id))
            conn.execute("DELETE FROM project_versions WHERE id = ?", (old_id,))
            if active:
                conn.execute("UPDATE project_versions SET is_active = 1 WHERE id = ?", (new_id,))
        if conn.execute("PRAGMA foreign_key_check").fetchone() is not None:
            raise ValueError("UUID repair aborted: foreign key violations detected")
    return {"candidates": candidates, "repaired": len(candidates) if apply else 0,
            "skipped_synced": skipped, "warnings": warnings}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--db", type=Path, help="Scene Vault database (Windows default: APPDATA app directory)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--apply", action="store_true", help="Apply changes in one transaction (close Scene Vault first)")
    mode.add_argument("--dry-run", action="store_true", help="Read-only preview (the default)")
    parser.add_argument("--export-plan", type=Path, help="Export an editable UTF-8 JSON mapping plan")
    parser.add_argument("--plan", type=Path, help="Use reviewed labels/selections/targets from an exported plan")
    parser.add_argument("--skip-archive-facts", action="store_true")
    parser.add_argument("--skip-rpy-scan", action="store_true")
    parser.add_argument("--no-backup", action="store_true", help="Explicitly disable the automatic --apply SQLite backup")
    parser.add_argument("--repair-v5-uuids", action="store_true",
                        help="Repair noncanonical/non-v4 version IDs that have never been pushed")
    args = parser.parse_args()
    if args.repair_v5_uuids and (args.plan or args.export_plan):
        parser.error("--repair-v5-uuids cannot be combined with --plan or --export-plan")
    if args.db is None:
        if os.name != "nt" or not os.environ.get("APPDATA"):
            parser.error("--db is required outside Windows or when APPDATA is unavailable")
        args.db = Path(os.environ["APPDATA"]) / "com.scenevault.desktop" / "scene-vault.db"
    db_path = args.db.resolve(strict=True)
    if args.export_plan and args.export_plan.resolve() in (
            db_path, Path(str(db_path) + "-wal"), Path(str(db_path) + "-shm"), Path(str(db_path) + "-journal")):
        parser.error("--export-plan must not overwrite the database or its SQLite sidecars")
    connection = sqlite3.connect(db_path.as_uri() + ("?mode=rw" if args.apply else "?mode=ro"),
                                 uri=True, timeout=1, isolation_level=None)
    connection.row_factory = sqlite3.Row
    backup_path = None
    try:
        connection.execute("PRAGMA foreign_keys = ON")
        connection.execute("PRAGMA busy_timeout = 1000")
        try:
            connection.execute("BEGIN IMMEDIATE" if args.apply else "BEGIN")
        except sqlite3.OperationalError as error:
            raise ValueError("Cannot acquire the database write lock. Close Scene Vault and other database writers first.") from error
        if args.repair_v5_uuids:
            if args.apply and not args.no_backup:
                backup_path = backup_database(db_path)
            summary = repair_version_uuids(connection, args.apply)
            if args.apply:
                if args.no_backup:
                    summary["warnings"].append("Automatic backup explicitly disabled by --no-backup")
                connection.commit()
            else:
                connection.rollback()
            summary["backup_path"] = str(backup_path) if backup_path else None
            print(json.dumps(summary, ensure_ascii=False, indent=2))
            return
        plan = build_plan(connection)
        if args.plan:
            load_review(plan, args.plan)
        resolve_plan(plan)
        warnings = []
        facts = [] if args.skip_archive_facts else gather_facts(connection, warnings)
        metrics = [] if args.skip_rpy_scan else gather_metrics(connection, plan, warnings)
        plan["archive_facts"] = facts
        plan["rpy_metrics"] = metrics
        summary = summarize(plan, facts, metrics, warnings, args.apply)
        if args.export_plan:
            args.export_plan.write_text(json.dumps(plan, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        if args.apply:
            if not args.no_backup:
                backup_path = backup_database(db_path)
            else:
                warnings.append("Automatic backup explicitly disabled by --no-backup")
            apply_plan(connection, plan, facts, metrics)
            if connection.execute("PRAGMA foreign_key_check").fetchone() is not None:
                raise ValueError("Backfill aborted: foreign key violations detected")
            connection.commit()
            print("Applied successfully.")
        else:
            connection.rollback()
        summary["backup_path"] = str(backup_path) if backup_path else None
        print(json.dumps(summary, ensure_ascii=False, indent=2))
    finally:
        if connection.in_transaction:
            connection.rollback()
        connection.close()


if __name__ == "__main__":
    try:
        main()
    except (OSError, sqlite3.Error, ValueError, KeyError, TypeError) as error:
        print(f"Backfill failed; no pending changes were committed: {error}", file=sys.stderr)
        sys.exit(1)
