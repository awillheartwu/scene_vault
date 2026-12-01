#!/usr/bin/env python3
r"""迁移项目总览笔记（默认仅预览，不修改文件）。

用法：
  python scripts/migrate_overview_notes.py "D:\ArchiveRoot"
  python scripts/migrate_overview_notes.py "D:\ArchiveRoot" --apply
  python scripts/migrate_overview_notes.py "D:\ArchiveRoot" --apply --keep-old
"""

import argparse
import errno
import hashlib
import json
import os
from pathlib import Path
import stat
import sys


LEGACY_NAME = "笔记.md"
NOTES_DIR = "笔记"
OVERVIEW_NAME = "总览.md"
TEMP_NAME = ".总览.md.migrating.tmp"


class LinkedPathError(OSError):
    pass


def is_link(metadata):
    """同时拒绝符号链接和 Windows junction/reparse point。"""
    return stat.S_ISLNK(metadata.st_mode) or bool(
        getattr(metadata, "st_file_attributes", 0)
        & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
    )


def checked_stat(path):
    try:
        metadata = path.lstat()
    except FileNotFoundError:
        return None
    if is_link(metadata):
        raise LinkedPathError("跳过链接或 junction")
    return metadata


def sha256(path):
    metadata = checked_stat(path)
    if metadata is None or not stat.S_ISREG(metadata.st_mode):
        raise OSError("笔记不是普通文件")
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def report(status, path, action):
    print(f"{status}\t{path}\t{action}")


def compare_existing(source, target, source_hash, apply, keep_old):
    if checked_stat(target) is None:
        return None
    if sha256(target) != source_hash:
        report("CONFLICT_SKIPPED", source, "目标内容不同，保留全部文件")
        return "conflict_skipped"
    action = "保留旧文件" if keep_old else "删除旧文件"
    if apply and not keep_old:
        if sha256(source) != source_hash:
            raise OSError("源文件已变化，保留旧文件")
        source.unlink()
    report("ALREADY_IDENTICAL", source, action if apply else f"预览：{action}")
    return "already_identical"


def migrate(directory, apply, keep_old):
    source = directory / LEGACY_NAME
    if checked_stat(source) is None:
        return None
    source_hash = sha256(source)
    notes = directory / NOTES_DIR
    metadata = checked_stat(notes)
    if metadata is not None and not stat.S_ISDIR(metadata.st_mode):
        raise OSError("笔记目录位置已被普通文件占用")
    target = notes / OVERVIEW_NAME
    existing = compare_existing(source, target, source_hash, apply, keep_old)
    if existing is not None:
        return existing
    if not apply:
        action = "保留旧文件" if keep_old else "删除旧文件"
        report("DRY_RUN", source, f"创建目录（如需要），原子复制并校验 → {target}；{action}")
        return "migrated"

    notes.mkdir(exist_ok=True)
    checked_stat(notes)
    temporary = notes / TEMP_NAME
    created = False
    try:
        # Exclusive creation protects other runs and never follows a temporary symlink.
        with temporary.open("xb") as output:
            created = True
            with source.open("rb") as input_file:
                for chunk in iter(lambda: input_file.read(1024 * 1024), b""):
                    output.write(chunk)
            output.flush()
            os.fsync(output.fileno())
        if sha256(temporary) != source_hash or sha256(source) != source_hash:
            raise OSError("复制校验失败或源文件已变化，保留旧文件")
        try:
            if os.name == "nt":
                # Windows rename refuses to replace an existing file, including on SMB.
                os.rename(temporary, target)
            else:
                try:
                    os.link(temporary, target, follow_symlinks=False)
                except FileExistsError:
                    raise
                except OSError as error:
                    if error.errno not in {
                        errno.EOPNOTSUPP, errno.ENOTSUP, errno.EPERM,
                        errno.EACCES, errno.EXDEV, errno.EINVAL, errno.ENOSYS,
                    }:
                        raise
                    if checked_stat(target) is not None:
                        return compare_existing(source, target, source_hash, apply, keep_old)
                    # Re-check before the requested fallback on filesystems without links.
                    # POSIX replace cannot exclude a concurrent creator after this check.
                    os.replace(temporary, target)
                else:
                    temporary_metadata = checked_stat(temporary)
                    target_metadata = checked_stat(target)
                    if (temporary_metadata is None or target_metadata is None
                            or not os.path.samestat(temporary_metadata, target_metadata)):
                        raise OSError("目标已被外部替换，保留全部笔记")
        except FileExistsError:
            return compare_existing(source, target, source_hash, apply, keep_old)
        if sha256(target) != source_hash:
            raise OSError("最终目标校验失败，保留旧文件")
        if not keep_old:
            if sha256(source) != source_hash:
                raise OSError("源文件已变化，保留旧文件")
            source.unlink()
        report("MIGRATED", source, f"已迁移 → {target}；{'保留' if keep_old else '已删除'}旧文件")
        return "migrated"
    finally:
        if created:
            temporary.unlink(missing_ok=True)


def nonnegative(value):
    number = int(value)
    if number < 0:
        raise argparse.ArgumentTypeError("深度不能为负数")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="归档根目录或单个项目目录")
    parser.add_argument("--max-depth", type=nonnegative, default=2)
    parser.add_argument("--apply", action="store_true", help="实际执行；默认仅预览")
    parser.add_argument("--keep-old", action="store_true", help="执行迁移时保留旧文件")
    args = parser.parse_args()
    counts = dict(migrated=0, already_identical=0, conflict_skipped=0, errors=0)
    root = Path(os.path.abspath(args.root))
    print("执行迁移" if args.apply else "仅预览（DRY-RUN），不会修改文件；migrated 表示计划迁移数")
    try:
        metadata = root.stat()
        if not stat.S_ISDIR(metadata.st_mode):
            raise OSError("根目录不存在或不可访问")
        pending = [(root, 0)]
        while pending:
            directory, depth = pending.pop()
            try:
                if directory.name.casefold() == NOTES_DIR.casefold():
                    report("SKIPPED_NOTES", directory, "跳过现有笔记目录")
                    continue
                metadata = directory.stat() if depth == 0 else checked_stat(directory)
                if metadata is None or not stat.S_ISDIR(metadata.st_mode):
                    continue
                try:
                    result = migrate(directory, args.apply, args.keep_old)
                    if result is not None:
                        counts[result] += 1
                except LinkedPathError as error:
                    report("SKIPPED_LINK", directory, str(error))
                if depth < args.max_depth:
                    with os.scandir(directory) as entries:
                        children = sorted(entries, key=lambda entry: entry.name.casefold())
                    for entry in reversed(children):
                        if entry.name.casefold() == NOTES_DIR.casefold():
                            continue
                        metadata = entry.stat(follow_symlinks=False)
                        if not is_link(metadata) and stat.S_ISDIR(metadata.st_mode):
                            pending.append((Path(entry.path), depth + 1))
            except LinkedPathError as error:
                report("SKIPPED_LINK", directory, str(error))
            except OSError as error:
                counts["errors"] += 1
                report("ERROR", directory, str(error))
    except LinkedPathError as error:
        report("SKIPPED_LINK", root, str(error))
    except OSError as error:
        counts["errors"] += 1
        report("ERROR", root, str(error))
    print("汇总（预览时为计划数量）：" if not args.apply else "汇总：")
    print(json.dumps(counts, ensure_ascii=False, sort_keys=True))
    return 1 if counts["errors"] else 0


if __name__ == "__main__":
    sys.exit(main())
