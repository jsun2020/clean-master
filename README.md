# CleanCLI (`clean`) + Clean Master (GUI)

Fast, safe, portable disk cleaning for Windows and macOS. No install, no
telemetry. Two front ends over the same engine:

- `clean` / `clean.exe` - the CLI (~3 MB)
- `clean-master` / `clean-master.exe` - **Clean Master**, the desktop GUI
  (Tauri 2, single portable binary; assets embedded, no WebView bundled -
  uses the system WebView2 runtime on Windows 10/11, WKWebView on macOS)

## Download

Portable builds are on the
[**latest release**](https://github.com/jsun2020/clean-master/releases/latest):

- `CleanMaster-v*-windows-x64-portable.zip` - `clean-master.exe` (GUI) +
  `clean.exe` (CLI); unzip and run. Needs the WebView2 runtime
  (preinstalled on Windows 10/11).
- `CleanMaster-v*-macos-arm64.zip` - unsigned `Clean Master.app`;
  right-click > Open once (or `xattr -cr "Clean Master.app"`) to pass
  Gatekeeper.

Each zip ships with a `.sha256` checksum file. Releases are published
automatically by `.github/workflows/release.yml`: bump the version in
`crates/clean-gui/Cargo.toml` + `tauri.conf.json`, then push a matching
tag (`git tag v0.7.0 && git push origin v0.7.0`) - the workflow refuses
mismatched tags.

## Clean Master (GUI)

```
cargo build --release -p clean-gui   # target/release/clean-master.exe
```

Five screens, same safety contract as the CLI:

- **Disk Files** - one screen with two tabs:
  - *Junk Clean* - scans the built-in rule pack on launch (dry run), shows
    every rule with its location, size and rationale; clean what you select.
  - *Duplicates* - pick a folder, full BLAKE3 verification, the KEEP copy is
    marked and can never be deleted; opt groups in or out.
- **Space Analyze** - largest files/folders, by type, by age. Read-only.
  Re-analyzing a folder is instant: the last scan renders immediately from a
  saved snapshot while a background refresh reads the NTFS change journal
  (no admin needed) and re-checks only the folders that actually changed;
  anything the journal cannot vouch for falls back to a full rescan.
- **Developer** - pick a folder; finds regenerable dependency/build folders
  (node_modules, Rust/Maven `target`, Gradle output, Python venvs, .NET
  bin/obj) grouped by project. Off by default (opt-in per project); an
  artifact is only listed when a project manifest proves it is regenerable,
  so source code and `.git` are never touched.
- **App Manager** - installed software with size, install date and a
  best-effort "last used" estimate; flags removal candidates (long unused,
  old installs, known bundleware). Removal always goes through the app's own
  uninstaller on Windows (exactly like Settings > Apps - Clean Master never
  deletes inside Program Files), or moves the .app bundle to the Trash on
  macOS (undo-able).
- **Toolbox** (Windows) - curated maintenance tools, winutil-inspired,
  grouped as Storage / Windows Update / Software / Repair: hibernation file,
  Windows.old, Delivery Optimization cache, component store (WinSxS)
  analyze + cleanup, winget upgrades and search/install, `sfc`, DISM
  health, DNS flush, network reset, plus shortcuts to Disk Cleanup and the
  Storage / Windows Update settings pages. Every card shows the exact
  command it runs (argument vectors, no shell); *checks* are read-only,
  *actions* ask first with that command in the dialog, and output streams
  into an in-app console with Cancel. Admin-only tools stay disabled until
  you click **Restart as administrator** (normal UAC prompt) - Clean Master
  itself never elevates silently.
- **Undo** - every clean writes a manifest to `%LOCALAPPDATA%\CleanMaster`;
  the sidebar restores the last clean from the Recycle Bin in one click.

The interface is available in **English and Simplified Chinese** - use the
EN | 中文 toggle at the bottom of the sidebar. The first launch follows the
system language; the choice is remembered afterwards.

The webview only ever selects rule ids / group indexes - deletion targets are
re-derived and re-validated (protected roots, keeper-survives) in Rust.

## Quick start

```
clean scan D:\                # index a folder or drive -> clean-session.json
clean analyze                 # where did the space go? (files/dirs/ext/age)
clean junk                    # find junk in known-safe locations (DRY RUN)
clean junk --apply            # move it to the Recycle Bin (asks confirmation)
clean dupes D:\Photos         # find duplicate files (DRY RUN, full BLAKE3 verify)
clean dupes D:\Photos --apply # recycle redundant copies (one always survives)
clean dev D:\Projects         # regenerable build artifacts: node_modules, target, venvs (DRY RUN)
clean dev D:\Projects --apply --recommended          # the ones untouched for 30+ days
clean dev D:\Projects --apply --delete "D:\Projects\app\node_modules"   # exact paths, no rescan
clean caches                  # npm/pnpm/pip/uv/cargo/NuGet/Gradle, IDE, app and GPU caches (DRY RUN)
clean caches --apply --only uv,npm   # uses each tool's own cleaner (`uv cache clean` ...) when installed
clean installers              # leftover .msi/.msix/.iso/setup .exe in Downloads and Desktop
clean sys                     # Windows: hibernation file, Windows.old, update caches, Recycle Bin
clean sys --empty-recycle-bin # recycled files keep using disk until the bin is emptied
clean undo                    # restore the newest recyclable cleanup (from any directory)
clean history                 # every cleanup: items, bytes, free space after, undo manifest
clean whitelist --add "D:\Projects\keep-this"   # never touched by any command
clean rules list              # every junk rule + why it is safe
```

Every report command accepts `--json` for scripts and agents (progress stays on
stderr, stdout is one JSON document; `--json --apply` requires `--yes`). Apply
results are embedded as `"apply": {requested, deleted, bytes, failed[], skipped[],
manifest, free_before, free_after}`. Every apply ends with a line such as
`Free space: 6.6 GiB -> 21.3 GiB (+14.7 GiB)`.

Several of these ideas come from [Mole](https://github.com/tw93/mole) (a macOS
cleaner; ideas only, no code - Mole is GPL-3.0, this project is MIT), reworked
for Windows: package managers clean their own caches, empty folders never go
through the Recycle Bin, big build folders are deleted in parallel (measured
3.9x faster than `remove_dir_all` under corporate endpoint security), and
system-level space is reported with Microsoft's own elevated commands.

### AI-assisted cleanup (`/clean-master`)

The repo ships a Claude Code skill (`.claude/skills/clean-master`) and a Haiku
subagent (`.claude/agents/clean-master-haiku.md`) that drive the CLI for you:
the subagent surveys junk, caches, installers, dev artifacts, the Windows
system report, duplicates and space usage in dry-run mode and returns one
ranked plan; you approve batches; the skill runs exactly those `--apply --yes`
commands one at a time and reports free space and the undo manifest. Install once:

```
cargo install --path crates/clean-cli          # puts `clean` on PATH
mklink /J %USERPROFILE%\.claude\skills\clean-master <repo>\.claude\skills\clean-master
copy <repo>\.claude\agents\clean-master-haiku.md %USERPROFILE%\.claude\agents\
```

The survey step can never delete anything (`--apply`, `--yes`, `--permanent`
are forbidden to it); deletions happen only in the main session after you
approve a specific batch, and only through `clean`.

## Safety model (non-negotiable)

- Dry run is the default everywhere; deletion requires `--apply` plus a typed
  confirmation (`--yes` skips the prompt for scripting).
- Deletion means Recycle Bin for anything that holds user data. Every apply
  writes a `clean-undo-<id>.json` manifest to `%LOCALAPPDATA%\CleanMaster`
  (shared with the GUI); `clean undo` restores from it, from any directory.
  Deliberate exceptions, each stated in the confirmation prompt:
  - empty folders and zero-byte files are removed directly (nothing to restore;
    recycling 23.5k empty temp folders once took over an hour);
  - `clean caches` removes cache contents permanently (owners rebuild them);
  - `clean dev --permanent` removes build folders outright. Without it, a dev
    selection over 50,000 files is refused rather than silently recycled for
    an hour: choose `--permanent` or `--recycle` explicitly;
  - `clean sys --empty-recycle-bin` empties the bin (and ends undo for it).
- Dev artifacts are only matched next to their project manifest, package
  manager caches are excluded from the dev scan, and folders holding
  Git-tracked files or a `.git` are skipped. Symlinks and junctions (pnpm) are
  removed as links, never followed.
- The whitelist (`clean whitelist`) is honored by every destructive command.
- Junk rules only ever match inside their documented base directory and skip
  recently-modified files. Duplicates: full-content BLAKE3 verification, and
  one copy of every group always survives.
- Protected roots are never touched except where a junk rule explicitly
  authorizes its own base (e.g. `C:\Windows\Temp`). Windows: `C:\Windows`,
  Program Files, ProgramData. macOS: `/System`, `/Library`, `/Applications`,
  `/usr`, `/bin`, `/sbin`, `/etc`, `/private/etc`, `/private/var/db`.

## Build

```
cargo build --release        # target/release/clean.exe + clean-master.exe
cargo test                   # unit tests
```

Workspace layout: `crates/clean-core` is the engine library (no terminal
I/O), `crates/clean-cli` is the thin CLI binary, `crates/clean-gui` is the
Clean Master desktop app (static HTML/CSS/JS frontend, no Node toolchain).

## Platform support

| | Windows | macOS |
|---|---|---|
| Junk rule pack | `rules/windows.json` (9 rules) | `rules/macos.json` (5 rules: TMPDIR, `~/Library/Caches`, Logs, Saved Application State, Xcode DerivedData) |
| Deletion | Recycle Bin (`trash` crate) | Trash (`trash` crate) |
| Undo | One-click restore from the Recycle Bin | Not available programmatically (the `trash` crate cannot enumerate the macOS Trash) - use Finder's **Put Back** |
| "File in use" explanation | Restart Manager names the holding apps | Not applicable (POSIX deletes don't block on open handles) |
| Undo manifests | `%LOCALAPPDATA%\CleanMaster` | `~/Library/Application Support/CleanMaster` |

CI (`.github/workflows/ci.yml`) builds and tests both OSes on every push.
The macOS build is developed on Windows and verified via `cargo check/clippy
--target aarch64-apple-darwin` plus the macOS CI runner; run the GUI smoke
test on real hardware before distributing Mac binaries.

### macOS .app bundle

CI's macOS job also produces **Clean Master.app** (Apple Silicon) and
uploads it as the `CleanMaster-macos-arm64` artifact on every push. To
build it locally on a Mac:

```
npm install -g @tauri-apps/cli
cd crates/clean-gui && tauri build     # -> target/release/bundle/macos/Clean Master.app
```

The bundle is unsigned (no Apple Developer certificate), so Gatekeeper
will quarantine a downloaded copy - either right-click > Open once, or
`xattr -cr "Clean Master.app"` after unzipping. Icon ships as
`icons/icon.icns` (same emerald mark as the Windows .ico, regenerated at
up to 1024 px).

## Measured performance (Win10, corporate EDR active)

- 1.51M entries (`%LOCALAPPDATA%`) scanned in ~17 s; ~120k entries/s.
- 687k-entry tree in 5.7 s. Small trees are effectively instant.

## Known limitations (MVP)

- Session files are JSON; at 1M+ records they get large (~470 MB) and
  `analyze` spends most of its time parsing. V2: compact binary session.
- `win.windows_temp` / `win.update_download_cache` need admin rights to see
  everything; without them those locations are silently skipped.
- Locked files (browser running, thumbnail cache in use) are skipped and
  reported during apply - close the app and re-run to get them.
- Duplicate detection treats hardlinked copies as duplicates (deleting one is
  harmless but frees no space).
- First scan of a cold, never-enumerated tree on an EDR-managed machine can be
  much slower than the numbers above; warm rescans are fast. V2's NTFS MFT
  backend bypasses this entirely.

## License

MIT - see [LICENSE](LICENSE).
