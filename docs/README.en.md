# Scene Vault

[简体中文](../README.md) | English

Scene Vault is a **local-first Windows desktop app** for screenshot management and
creative workflow support across games, built with Tauri 2, Rust, Vue 3 and
SQLite. An optional local Python vision engine provides face detection,
character-name annotation, avatar cropping and Face Bank character suggestions.

## Design principles

- **Local first**: screenshots and materials stay on your own disks; the database
  only stores indexes and relationships and never moves or uploads your files.
  Discovery, classification, indexing and archiving remain fully usable without
  a network or the AI engine.
- **Generic capture**: watches one or more game screenshot directories, detects
  stable new images, supports manual classification and character labeling, and
  archives reliably to local folders or NAS shares. Not tied to any specific
  game, engine or screenshot tool.
- **Optional and replaceable AI**: the recognition engine runs as a separate
  process (system Python in development, an embedded sidecar in the released
  builds); models and runtimes are replaceable. ArcFace weights are
  user-provided and never bundled.

> OCR, image captioning, generic auto-tagging, Embedding, semantic search and
> RAG are future roadmap capabilities and are not implemented yet.

## Installation

**System requirements**: Windows 10/11 x64 (WebView2 runtime required —
preinstalled on Windows 11, provided with Edge on Windows 10; the installer
bootstraps it when missing). No Node, Rust or Python needed.

Download from [Releases](https://github.com/awillheartwu/scene_vault/releases):

| Installer | Contents | Size |
|---|---|---|
| `scene-vault-<version>-ai-setup.exe` | App + bundled AI engine (YuNet/SFace/Chinese annotation font) | ~110 MB |
| `scene-vault-<version>-setup.exe` | App only (AI engine can be enabled later) | ~6 MB |

See the [release notes](RELEASE_NOTES.md) for current changes and validation.
Download sizes depend on the actual release artifacts.

**Quick start**: install and launch → create a project → add **screenshot source
directories** (where the game stores captures) and an **archive directory**
(local folder or a NAS `\\...` share) → start the session → screenshots are
discovered automatically; “Import screenshots” batches existing images in the
directory. After labeling a capture as “person”, the AI engine suggests
characters (low-confidence results still require manual confirmation);
unclassified/scene/private classifications stay manual.

## Screenshots

> Images live in `docs/screenshots/` (sample project screenshots, no sensitive
> content).

| Page | Screenshot |
|---|---|
| Home (project overview) | ![Home](screenshots/home.png) |
| Capture | ![Capture](screenshots/capture.png) |
| Workbench | ![Workbench](screenshots/workbench.png) |
| Settings: data safety | ![Data safety](screenshots/settings-data-safety.png) |
| Settings: vision engine | ![Vision engine](screenshots/settings-vision.png) |
| History | ![History](screenshots/history.png) |

## Key features

- **Capture**: multi-directory watching, content-hash deduplication (identical
  screenshots are registered once), stable-write detection, mid-session source
  directory attachment, resume and retry recovery
- **Classification & characters**: person/scene/private/unclassified labels,
  character labeling with rename/merge/representative avatar, name/alias
  search, global-hotkey quick-classify popup
- **Optional AI**: face detection, Face Bank character suggestions, annotated
  image and avatar generation, SFace/ArcFace switching
- **Reliable archiving**: local or NAS, atomic writes, automatic retry with
  backoff, no data loss on NAS disconnects
- **File lifecycle**: project-wide source relocation, archive target lookup after
  an archive folder is renamed or moved (recursive match by capture ID), and
  missing/replaced file checks; sources are never deleted, while archive targets
  can be recycled locally or permanently removed from UNC/NAS after explicit
  confirmation
- **Version & play records (1.0.23)**: independent game release profiles,
  project overview and per-version dual-layer notes, playtime tracking with
  automatic idle deduction and global trends, plus optional generic external
  connectors (`protocolVersion: 1`) that stay offline unless configured
- **Scoring manifest**: automatically maintains `project.json` (character ↔
  image mapping) in archived character folders for scoring plugins; a global
  toggle controls automatic maintenance, and manual generation remains
  available when disabled
- **Data safety**: integrity preflight, consistent backups (SHA-256 manifest),
  two-phase restore with rollback, minimal recovery UI when the database cannot
  open, automatic pre-migration backups
- **Scale**: 1.0 gate is 10k captures / 10k-file source directories / 100
  characters per project; server-side pagination for item lists
- **Logging & diagnostics**: structured local logs, resource and engine status
  panels in settings, data inspection and index maintenance
- **Ren'Py integration**: multiple game installations, speaker suggestions and
  automatic UI hiding with per-game screenshot settings
- **Images & performance**: configurable archive size, PNG/JPEG/lossless WebP
  and JPEG quality; a shared background processing limit for image and face
  tasks, with optional performance logs for loading, saving and resource samples

## Building from source

### Frontend and tests

```powershell
pnpm install
pnpm test               # test type check + frontend tests (release wrap-up)
pnpm build              # type check + production build
start-tauri-dev.bat     # dev mode (vite + cargo run)
```

### Rust backend

```powershell
cargo test --manifest-path src-tauri/Cargo.toml
```

### Python engine (optional)

```powershell
$env:PYTHONPATH = "python/src"
python -m unittest discover -s python/tests
python -m scene_vault_ai health
```

### Windows release packages

`scripts/release-windows.ps1` builds both NSIS installers in one pass: frontend
build → PyInstaller sidecar → models/fonts packaging → NSIS. Common flags:
`-SkipAI` (small package only), `-AffinityMask` (optional CPU affinity mask, unrestricted by default),
`-SignCertificatePath` (optional signing). GitHub
Actions (`.github/workflows/release-windows.yml`) builds automatically on `v*`
tags and attaches the installers to the Release.

Environment setup and one-click Windows scripts are described in the
[development guide](DEVELOPMENT.md).

## Repository layout

```text
src/                 Vue frontend
tests/               frontend tests
src-tauri/           Tauri/Rust backend, SQLite migrations, packaging config
python/              optional local AI engine (versioned JSON protocol)
scripts/             development and release scripts
docs/                product, architecture, acceptance and dev docs
AGENTS.md            AI agent working constraints
```

## Documentation

- [Project profile](project-profile.md)
- [Documentation index](README.md)
- [Project context](PROJECT_CONTEXT.md)
- [Architecture](ARCHITECTURE.md)
- [Data model](DATA_MODEL.md)
- [Capture Session workflow (incl. Windows acceptance checklist)](CAPTURE_WORKFLOW.md)
- [Face recognition benchmarks](BENCHMARK.md)
- [Resource and storage notes](RESOURCE_USAGE.md)
- [Development guide](DEVELOPMENT.md)
- [Roadmap](ROADMAP.md)
- [Python AI protocol](../python/README.md)

## Data and licensing

- The database and user data live in the Tauri app data directory (under
  `%APPDATA%` / `%LOCALAPPDATA%`), never inside the repo or media folders;
  uninstalling keeps your data by default, but checking the option to remove
  app data during uninstall deletes both the main database and the default
  backup directory.
- The bundled annotation font (得意黑 / Smiley Sans) is SIL OFL-1.1; YuNet/SFace
  models come from opencv_zoo.
- ArcFace weights (`w600k_r50.onnx`) are non-commercial and user-provided; when
  absent the app falls back to the bundled SFace.

## FAQ

- **No AI suggestions appear?** Confirm the settings “vision engine” page shows
  “bundled engine ready”, and that a face is detectable in the screenshot
  (no-face / too-small faces are reported explicitly and never enrolled).
  Anime/game art similarity scores are generally low, so at the default
  threshold 0.5 suggestions may be absent — lower the confidence threshold in
  recognition settings, or switch to ArcFace (better for this art style, but
  requires your own weights).
- **No suggestions after switching recognizers?** Rebuild the face bank for the
  project after switching; awaiting-label captures are automatically
  re-extracted with the active model.
- **First AI call feels slow?** The bundled engine is a single self-extracting
  executable; the first call takes a few seconds to unpack, then the persistent
  worker reuses the models.
- **“Unknown publisher” warning at install?** Installers are not code-signed
  yet; Windows SmartScreen shows a warning — “More info → Run anyway” is safe.
- **How do I share the installers?** Just distribute the two setup files; target
  machines need no Node/Rust/Python. Release links of a private repository are
  member-only; use Forgejo Releases or file hosting instead.
- **Where are the backups?** Settings → Resource & storage → Data safety:
  preflight, backup (SHA-256 manifest), restore (two-phase with rollback) and
  index maintenance; a damaged database opens the minimal recovery UI. See
  “Backup and new-machine recovery” below for scope and recovery steps.

## Backup and new-machine recovery

- A backup contains only the SQLite index and metadata (projects, characters,
  classifications, notes, Face Bank data and settings). It does not include source
  screenshots, NAS archives, external connector PATs stored in the OS credential
  store, or user-provided ArcFace weights.
- On the first launch of a new version that requires a schema migration, the
  app automatically backs up the old database separately to `backups/automatic/`
  (keeping the latest 3 automatic backups) and never removes manual backups
  created from Data safety.
- Create manual backups regularly from Settings → Resource & storage → Data safety,
  and copy both the `.sqlite` file and its adjacent `.manifest.json` file to a NAS
  or another disk.
- If the database is damaged or will not open, or when moving to a new machine,
  install or open Scene Vault first. Open Settings → Resource & storage → Data safety when
  the app can start; otherwise the app enters the minimal recovery screen automatically.
- Select a previously created backup file in the restore entry. The app validates
  and stages it, runs a two-phase restore on restart, and rolls back to the previous
  database if the restore fails.
- Source screenshots and NAS archives remain at their original paths after restore.
  If paths changed on the new machine, relocate source folders or recover archive
  targets in the project.
- Reconfigure external connectors by re-entering their PATs into the OS credential
  store. Model path settings are restored with the database, while user-provided
  weight files (such as ArcFace) are not included in the backup — verify the
  paths on a new machine and reselect model files if needed.
- Uninstalling Scene Vault keeps the database and default backups by default,
  but checking the option to remove app data during uninstall (or a system drive
  failure) deletes both. Copy `.sqlite` and `.manifest.json` outside the app
  data directory (such as to a NAS or external drive) before uninstalling or
  reinstalling.
