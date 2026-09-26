//! Developer-tool and application caches (`clean caches`), after Mole's
//! "Developer tools" / "App caches" sections, retargeted at Windows.
//!
//! Every entry is a cache by construction - its owner rebuilds it on demand -
//! so cleaning is permanent (no Recycle Bin: caches are huge trees of small
//! files, exactly what the Recycle Bin is slowest at, and there is nothing a
//! user would want back). Rules of engagement:
//!
//! * the tool's own command wins when the tool is on PATH (`uv cache clean`,
//!   `npm cache clean --force`, `go clean -cache` ...): it knows its locks
//!   and layout;
//! * an entry whose owner is running is skipped, never raced (a live
//!   `pnpm.exe` or `Code.exe` holds files open and may rebuild mid-delete);
//! * otherwise the cache directory's CONTENTS are removed, the directory
//!   itself stays (tools expect it to exist);
//! * expensive re-downloads (Maven repository, Go modules, NuGet packages,
//!   Playwright browsers, Hugging Face models) are opt-in.

use crate::rules::expand_env;
use crate::scanner::{ScanBackend, ScanOptions, WalkBackend};
use rayon::prelude::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheGroup {
    Dev,
    App,
    Gpu,
}

impl CacheGroup {
    pub fn label(&self) -> &'static str {
        match self {
            CacheGroup::Dev => "Developer tools",
            CacheGroup::App => "App caches",
            CacheGroup::Gpu => "GPU shader caches",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub program: String,
    pub args: Vec<String>,
}

impl Tool {
    pub fn command_line(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone)]
pub struct CacheSpec {
    pub id: String,
    pub label: String,
    pub group: CacheGroup,
    /// Locations with `%VAR%` placeholders; a component may contain `*`
    /// (e.g. `%LOCALAPPDATA%\JetBrains\*\caches`). Missing ones are ignored.
    pub paths: Vec<String>,
    /// The owner's own cleaner, used when the program is on PATH.
    pub tool: Option<Tool>,
    /// When set, never fall back to deleting files by hand (conda hardlinks
    /// package files into environments; only `conda clean` knows which).
    pub require_tool: bool,
    /// Process image names (case-insensitive) that mean "busy, skip now".
    pub busy: Vec<String>,
    /// Not selected unless asked for: large or slow to re-download.
    pub opt_in: bool,
    /// What the user notices afterwards.
    pub note: String,
}

#[allow(clippy::too_many_arguments)]
fn spec(
    id: &str,
    label: &str,
    group: CacheGroup,
    paths: &[&str],
    tool: Option<(&str, &[&str])>,
    busy: &[&str],
    opt_in: bool,
    note: &str,
) -> CacheSpec {
    CacheSpec {
        id: id.into(),
        label: label.into(),
        group,
        paths: paths.iter().map(|s| s.to_string()).collect(),
        tool: tool.map(|(p, a)| Tool {
            program: p.into(),
            args: a.iter().map(|s| s.to_string()).collect(),
        }),
        require_tool: false,
        busy: busy.iter().map(|s| s.to_string()).collect(),
        opt_in,
        note: note.into(),
    }
}

/// The Windows catalog. Paths are the tools' documented defaults.
#[cfg(windows)]
pub fn catalog() -> Vec<CacheSpec> {
    use CacheGroup::*;
    let mut conda = spec(
        "conda",
        "Conda package cache",
        Dev,
        &[
            r"%USERPROFILE%\anaconda3\pkgs",
            r"%USERPROFILE%\miniconda3\pkgs",
            r"%USERPROFILE%\.conda\pkgs",
        ],
        Some(("conda", &["clean", "--all", "-y"])),
        &["conda.exe"],
        false,
        "unused packages and tarballs removed by conda itself",
    );
    conda.require_tool = true;
    vec![
        spec(
            "npm",
            "npm cache",
            Dev,
            &[r"%LOCALAPPDATA%\npm-cache", r"%APPDATA%\npm-cache"],
            Some(("npm", &["cache", "clean", "--force"])),
            &[],
            false,
            "packages re-download on the next npm install",
        ),
        spec(
            "pnpm",
            "pnpm store (unreferenced packages)",
            Dev,
            &[r"%LOCALAPPDATA%\pnpm\store"],
            Some(("pnpm", &["store", "prune"])),
            &["pnpm.exe"],
            false,
            "only packages no project references are removed",
        ),
        spec(
            "yarn",
            "Yarn cache",
            Dev,
            &[r"%LOCALAPPDATA%\Yarn\Cache"],
            Some(("yarn", &["cache", "clean"])),
            &[],
            false,
            "packages re-download on the next yarn install",
        ),
        spec(
            "bun",
            "Bun install cache",
            Dev,
            &[r"%USERPROFILE%\.bun\install\cache"],
            Some(("bun", &["pm", "cache", "rm"])),
            &["bun.exe"],
            false,
            "packages re-download on the next bun install",
        ),
        spec(
            "pip",
            "pip cache",
            Dev,
            &[r"%LOCALAPPDATA%\pip\Cache"],
            Some(("pip", &["cache", "purge"])),
            &[],
            false,
            "wheels re-download on the next pip install",
        ),
        spec(
            "uv",
            "uv cache",
            Dev,
            &[r"%LOCALAPPDATA%\uv\cache"],
            Some(("uv", &["cache", "clean"])),
            &["uv.exe"],
            false,
            "wheels and environments re-download on the next uv sync",
        ),
        spec(
            "poetry",
            "Poetry cache",
            Dev,
            &[r"%LOCALAPPDATA%\pypoetry\Cache"],
            None,
            &["poetry.exe"],
            false,
            "packages re-download on the next poetry install",
        ),
        conda,
        spec(
            "nuget_http",
            "NuGet HTTP / plugin cache",
            Dev,
            &[
                r"%LOCALAPPDATA%\NuGet\v3-cache",
                r"%LOCALAPPDATA%\NuGet\plugins-cache",
            ],
            None,
            &[],
            false,
            "package metadata re-downloads on the next restore",
        ),
        spec(
            "cargo",
            "Cargo registry cache and sources",
            Dev,
            &[
                r"%USERPROFILE%\.cargo\registry\cache",
                r"%USERPROFILE%\.cargo\registry\src",
                r"%USERPROFILE%\.cargo\git\checkouts",
            ],
            None,
            &["cargo.exe"],
            false,
            "crates re-download and unpack on the next build",
        ),
        spec(
            "go_build",
            "Go build cache",
            Dev,
            &[r"%LOCALAPPDATA%\go-build"],
            Some(("go", &["clean", "-cache"])),
            &[],
            false,
            "the next go build recompiles",
        ),
        spec(
            "gradle",
            "Gradle caches",
            Dev,
            &[r"%USERPROFILE%\.gradle\caches"],
            None,
            &[],
            false,
            "dependencies re-download on the next Gradle build",
        ),
        spec(
            "node_gyp",
            "node-gyp headers cache",
            Dev,
            &[r"%LOCALAPPDATA%\node-gyp\Cache"],
            None,
            &[],
            false,
            "Node headers re-download on the next native module build",
        ),
        spec(
            "electron",
            "Electron download cache",
            Dev,
            &[
                r"%LOCALAPPDATA%\electron\Cache",
                r"%LOCALAPPDATA%\electron-builder\Cache",
            ],
            None,
            &[],
            false,
            "Electron binaries re-download on the next install/build",
        ),
        spec(
            "typescript",
            "TypeScript type cache",
            Dev,
            &[r"%LOCALAPPDATA%\Microsoft\TypeScript"],
            None,
            &[],
            false,
            "editor type acquisition re-downloads typings",
        ),
        spec(
            "jetbrains",
            "JetBrains IDE caches",
            Dev,
            &[r"%LOCALAPPDATA%\JetBrains\*\caches"],
            None,
            &[
                "idea64.exe",
                "pycharm64.exe",
                "webstorm64.exe",
                "rider64.exe",
                "clion64.exe",
                "goland64.exe",
                "datagrip64.exe",
                "rustrover64.exe",
                "phpstorm64.exe",
            ],
            false,
            "the IDE re-indexes projects on next open",
        ),
        spec(
            "vs_component_cache",
            "Visual Studio component cache",
            Dev,
            &[r"%LOCALAPPDATA%\Microsoft\VisualStudio\*\ComponentModelCache"],
            None,
            &["devenv.exe"],
            false,
            "Visual Studio rebuilds it on next start",
        ),
        // Opt-in: expensive to get back.
        spec(
            "nuget_packages",
            "NuGet global packages",
            Dev,
            &[r"%USERPROFILE%\.nuget\packages"],
            Some(("dotnet", &["nuget", "locals", "global-packages", "--clear"])),
            &[],
            true,
            "every .NET project re-restores its packages (offline builds fail until then)",
        ),
        spec(
            "go_mod",
            "Go module cache",
            Dev,
            &[r"%USERPROFILE%\go\pkg\mod"],
            Some(("go", &["clean", "-modcache"])),
            &[],
            true,
            "all Go modules re-download",
        ),
        spec(
            "gradle_wrapper",
            "Gradle wrapper distributions",
            Dev,
            &[r"%USERPROFILE%\.gradle\wrapper\dists"],
            None,
            &[],
            true,
            "each project's Gradle version re-downloads (~150 MB each)",
        ),
        spec(
            "maven",
            "Maven local repository",
            Dev,
            &[r"%USERPROFILE%\.m2\repository"],
            None,
            &[],
            true,
            "dependencies re-download; artifacts you `mvn install`ed locally are lost",
        ),
        spec(
            "playwright",
            "Playwright browsers",
            Dev,
            &[r"%LOCALAPPDATA%\ms-playwright"],
            None,
            &[],
            true,
            "run `npx playwright install` before the next test run",
        ),
        spec(
            "puppeteer",
            "Puppeteer browsers",
            Dev,
            &[r"%USERPROFILE%\.cache\puppeteer"],
            None,
            &[],
            true,
            "Chrome for Testing re-downloads on next use",
        ),
        spec(
            "huggingface",
            "Hugging Face model cache",
            Dev,
            &[r"%USERPROFILE%\.cache\huggingface"],
            None,
            &[],
            true,
            "models re-download (can be many GB; gated models need a login)",
        ),
        // Applications (Chromium/Electron caches only - never IndexedDB,
        // Local Storage or databases, which hold logins and settings).
        spec(
            "vscode",
            "VS Code caches",
            App,
            &[
                r"%APPDATA%\Code\Cache",
                r"%APPDATA%\Code\CachedData",
                r"%APPDATA%\Code\Code Cache",
                r"%APPDATA%\Code\GPUCache",
                r"%APPDATA%\Code\CachedExtensionVSIXs",
            ],
            None,
            &["Code.exe"],
            false,
            "VS Code rebuilds its caches on next start",
        ),
        spec(
            "teams_classic",
            "Microsoft Teams (classic) caches",
            App,
            &[
                r"%APPDATA%\Microsoft\Teams\Cache",
                r"%APPDATA%\Microsoft\Teams\Code Cache",
                r"%APPDATA%\Microsoft\Teams\GPUCache",
                r"%APPDATA%\Microsoft\Teams\tmp",
            ],
            None,
            &["Teams.exe"],
            false,
            "Teams rebuilds its caches on next start",
        ),
        spec(
            "slack",
            "Slack caches",
            App,
            &[
                r"%APPDATA%\Slack\Cache",
                r"%APPDATA%\Slack\Code Cache",
                r"%APPDATA%\Slack\GPUCache",
                r"%APPDATA%\Slack\Service Worker\CacheStorage",
            ],
            None,
            &["slack.exe"],
            false,
            "Slack rebuilds its caches on next start",
        ),
        spec(
            "discord",
            "Discord caches",
            App,
            &[
                r"%APPDATA%\discord\Cache",
                r"%APPDATA%\discord\Code Cache",
                r"%APPDATA%\discord\GPUCache",
            ],
            None,
            &["Discord.exe"],
            false,
            "Discord rebuilds its caches on next start",
        ),
        spec(
            "spotify",
            "Spotify stream cache",
            App,
            &[r"%LOCALAPPDATA%\Spotify\Data"],
            None,
            &["Spotify.exe"],
            false,
            "streamed songs re-buffer (downloads are kept)",
        ),
        // GPU shader caches: regenerate on first use (a brief stutter in games).
        spec(
            "d3d_shaders",
            "DirectX shader cache",
            Gpu,
            &[r"%LOCALAPPDATA%\D3DSCache"],
            None,
            &[],
            false,
            "shaders recompile on first use",
        ),
        spec(
            "nvidia_shaders",
            "NVIDIA shader caches",
            Gpu,
            &[
                r"%LOCALAPPDATA%\NVIDIA\DXCache",
                r"%LOCALAPPDATA%\NVIDIA\GLCache",
                r"%LOCALAPPDATA%\NVIDIA Corporation\NV_Cache",
            ],
            None,
            &[],
            false,
            "shaders recompile on first use",
        ),
        spec(
            "amd_shaders",
            "AMD shader caches",
            Gpu,
            &[
                r"%LOCALAPPDATA%\AMD\DXCache",
                r"%LOCALAPPDATA%\AMD\GLCache",
                r"%LOCALAPPDATA%\AMD\VkCache",
            ],
            None,
            &[],
            false,
            "shaders recompile on first use",
        ),
        spec(
            "intel_shaders",
            "Intel shader cache",
            Gpu,
            &[
                r"%LOCALAPPDATA%\Intel\ShaderCache",
                r"%APPDATA%\Intel\ShaderCache",
            ],
            None,
            &[],
            false,
            "shaders recompile on first use",
        ),
    ]
}

/// macOS subset (the GUI ships there too); Windows is the primary target.
#[cfg(not(windows))]
pub fn catalog() -> Vec<CacheSpec> {
    use CacheGroup::*;
    vec![
        spec(
            "npm",
            "npm cache",
            Dev,
            &["%HOME%/.npm/_cacache"],
            Some(("npm", &["cache", "clean", "--force"])),
            &[],
            false,
            "packages re-download on the next npm install",
        ),
        spec(
            "pip",
            "pip cache",
            Dev,
            &["%HOME%/Library/Caches/pip"],
            Some(("pip3", &["cache", "purge"])),
            &[],
            false,
            "wheels re-download on the next pip install",
        ),
        spec(
            "uv",
            "uv cache",
            Dev,
            &["%HOME%/.cache/uv"],
            Some(("uv", &["cache", "clean"])),
            &["uv"],
            false,
            "wheels and environments re-download on the next uv sync",
        ),
        spec(
            "yarn",
            "Yarn cache",
            Dev,
            &["%HOME%/Library/Caches/Yarn"],
            Some(("yarn", &["cache", "clean"])),
            &[],
            false,
            "packages re-download on the next yarn install",
        ),
        spec(
            "cargo",
            "Cargo registry cache and sources",
            Dev,
            &[
                "%HOME%/.cargo/registry/cache",
                "%HOME%/.cargo/registry/src",
                "%HOME%/.cargo/git/checkouts",
            ],
            None,
            &["cargo"],
            false,
            "crates re-download and unpack on the next build",
        ),
        spec(
            "go_build",
            "Go build cache",
            Dev,
            &["%HOME%/Library/Caches/go-build"],
            Some(("go", &["clean", "-cache"])),
            &[],
            false,
            "the next go build recompiles",
        ),
        spec(
            "gradle",
            "Gradle caches",
            Dev,
            &["%HOME%/.gradle/caches"],
            None,
            &[],
            false,
            "dependencies re-download on the next Gradle build",
        ),
    ]
}

/// Expand placeholders and `*` components into existing directories.
/// Links are never followed: a junctioned cache would point cleaning at a
/// directory the catalog never vetted.
pub fn resolve(pattern: &str) -> Vec<PathBuf> {
    let Some(expanded) = expand_env(pattern) else {
        return Vec::new();
    };
    let mut current: Vec<PathBuf> = vec![PathBuf::new()];
    for comp in Path::new(&expanded).components() {
        let part = comp.as_os_str().to_string_lossy().to_string();
        if part.contains('*') {
            let Ok(glob) = globset::GlobBuilder::new(&part)
                .case_insensitive(true)
                .build()
                .map(|g| g.compile_matcher())
            else {
                return Vec::new();
            };
            current = current
                .iter()
                .flat_map(|base| {
                    std::fs::read_dir(base)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                        .filter(|e| glob.is_match(e.file_name()))
                        .map(|e| e.path())
                        .collect::<Vec<_>>()
                })
                .collect();
        } else {
            for c in current.iter_mut() {
                c.push(comp.as_os_str());
            }
        }
    }
    current
        .into_iter()
        .filter(|p| {
            std::fs::symlink_metadata(p)
                .map(|m| m.is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false)
        })
        // Sanity: a cache lives several levels deep in a user profile; an
        // odd environment (LOCALAPPDATA=C:\) must never make a drive root
        // or protected root a cleaning target.
        .filter(|p| p.components().count() >= 4 && crate::safety::deletion_allowed(p, &[]))
        .collect()
}

/// Lower-cased image names of running processes (one snapshot per run).
pub fn running_processes() -> HashSet<String> {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("tasklist", &["/FO", "CSV", "/NH"])
    } else {
        ("ps", &["-axco", "comm="])
    };
    let Ok(out) = std::process::Command::new(program).args(args).output() else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let name = if cfg!(windows) {
                line.split(',').next()?.trim_matches('"')
            } else {
                line.trim()
            };
            (!name.is_empty()).then(|| name.to_lowercase())
        })
        .collect()
}

/// Locate `program` on PATH (Windows: honoring PATHEXT, so `npm` finds
/// `npm.cmd`).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| e.to_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Size, file count of one cache location (EDR-safe walker, no per-file stat).
fn measure(dir: &Path) -> (u64, u64) {
    match WalkBackend.scan(dir, &ScanOptions::default(), &|_| {}) {
        Ok(o) => o
            .records
            .iter()
            .filter(|r| !r.is_dir)
            .fold((0, 0), |(b, f), r| (b + r.size, f + 1)),
        Err(_) => (0, 0),
    }
}

#[derive(Debug, Clone)]
pub struct CacheLocation {
    pub path: String,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone)]
pub struct CacheReport {
    pub spec: CacheSpec,
    pub locations: Vec<CacheLocation>,
    pub bytes: u64,
    pub files: u64,
    /// Resolved path of the owner's cleaner, when it is on PATH.
    pub tool_path: Option<PathBuf>,
    /// Running processes that make this entry busy right now.
    pub busy_by: Vec<String>,
}

/// Measure every catalog entry that exists on this machine. Read-only.
pub fn scan(specs: &[CacheSpec], running: &HashSet<String>) -> Vec<CacheReport> {
    let mut reports: Vec<CacheReport> = specs
        .par_iter()
        .filter_map(|spec| {
            let mut seen = HashSet::new();
            let locations: Vec<CacheLocation> = spec
                .paths
                .iter()
                .flat_map(|p| resolve(p))
                .filter(|p| seen.insert(p.clone()))
                .map(|p| {
                    let (bytes, files) = measure(&p);
                    CacheLocation {
                        path: p.display().to_string(),
                        bytes,
                        files,
                    }
                })
                .collect();
            if locations.is_empty() {
                return None;
            }
            let busy_by = spec
                .busy
                .iter()
                .filter(|b| running.contains(&b.to_lowercase()))
                .cloned()
                .collect();
            Some(CacheReport {
                bytes: locations.iter().map(|l| l.bytes).sum(),
                files: locations.iter().map(|l| l.files).sum(),
                tool_path: spec.tool.as_ref().and_then(|t| find_on_path(&t.program)),
                busy_by,
                locations,
                spec: spec.clone(),
            })
        })
        .collect();
    reports.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.spec.id.cmp(&b.spec.id))
    });
    reports
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheStatus {
    /// Cleaned; `by` names the method (tool command or direct removal).
    Cleaned {
        by: String,
    },
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct CacheResult {
    pub id: String,
    pub status: CacheStatus,
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Entries direct removal could not delete (usually open files).
    pub locked: usize,
}

impl CacheResult {
    pub fn reclaimed(&self) -> u64 {
        self.bytes_before.saturating_sub(self.bytes_after)
    }
}

/// Run a cleaner with a hard timeout (a tool waiting on its own lock must
/// not hang the whole cleanup). `.cmd`/`.bat` shims go through `cmd /C`.
fn run_tool(path: &Path, args: &[String], timeout: Duration) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let is_script = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false);
    let mut cmd = if is_script {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(path);
        c
    } else {
        Command::new(path)
    };
    let mut child = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", path.display()))?;
    // Drain stderr on a thread so a chatty tool cannot block on a full pipe.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let err = reader.join().unwrap_or_default();
                return if status.success() {
                    Ok(())
                } else {
                    let last = err
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("");
                    Err(format!("exited with {status}: {}", last.trim()))
                };
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {} s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Remove the contents of `dir`, keeping `dir` itself. Returns the number
/// of entries that could not be removed.
fn clear_contents(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 1;
    };
    let children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children
        .par_iter()
        .filter(|c| crate::safety::remove_any(c).is_err())
        .count()
}

/// Clean one cache per the rules in the module docs.
pub fn clean(report: &CacheReport, timeout: Duration) -> CacheResult {
    let before = report.bytes;
    let remeasure = || {
        report
            .locations
            .iter()
            .map(|l| measure(Path::new(&l.path)).0)
            .sum::<u64>()
    };
    let result = |status, after, locked| CacheResult {
        id: report.spec.id.clone(),
        status,
        bytes_before: before,
        bytes_after: after,
        locked,
    };
    if !report.busy_by.is_empty() {
        return result(
            CacheStatus::Skipped(format!("in use ({} is running)", report.busy_by.join(", "))),
            before,
            0,
        );
    }
    if let (Some(tool), Some(path)) = (&report.spec.tool, &report.tool_path) {
        return match run_tool(path, &tool.args, timeout) {
            Ok(()) => result(
                CacheStatus::Cleaned {
                    by: tool.command_line(),
                },
                remeasure(),
                0,
            ),
            Err(e) => result(
                CacheStatus::Failed(format!("`{}` {e}", tool.command_line())),
                remeasure(),
                0,
            ),
        };
    }
    if report.spec.require_tool {
        let program = report
            .spec
            .tool
            .as_ref()
            .map(|t| t.program.as_str())
            .unwrap_or("?");
        return result(
            CacheStatus::Skipped(format!("needs `{program}` on PATH (never cleaned by hand)")),
            before,
            0,
        );
    }
    let locked: usize = report
        .locations
        .iter()
        .map(|l| clear_contents(Path::new(&l.path)))
        .sum();
    let after = remeasure();
    let status = if locked > 0 && after >= before {
        CacheStatus::Failed(format!("{locked} entries are in use"))
    } else {
        CacheStatus::Cleaned {
            by: "removed cache contents".into(),
        }
    };
    result(status, after, locked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![1u8; bytes]).unwrap();
    }

    fn test_spec(paths: Vec<String>) -> CacheSpec {
        CacheSpec {
            paths,
            ..spec(
                "t",
                "test cache",
                CacheGroup::Dev,
                &[],
                None,
                &[],
                false,
                "n",
            )
        }
    }

    #[test]
    fn catalog_ids_are_unique_and_documented() {
        let cat = catalog();
        let mut ids = HashSet::new();
        for s in &cat {
            assert!(ids.insert(s.id.clone()), "duplicate id {}", s.id);
            assert!(!s.paths.is_empty() && !s.note.is_empty(), "{}", s.id);
            if s.require_tool {
                assert!(
                    s.tool.is_some(),
                    "{} requires a tool it does not name",
                    s.id
                );
            }
        }
    }

    #[test]
    fn resolve_expands_env_and_star_components_and_skips_missing() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Local").join("JetBrains");
        std::fs::create_dir_all(base.join("IdeaIC2025.1").join("caches")).unwrap();
        std::fs::create_dir_all(base.join("PyCharm2025.2").join("caches")).unwrap();
        std::fs::create_dir_all(base.join("Other").join("logs")).unwrap();
        std::env::set_var("CLEAN_TEST_CACHE_ROOT", dir.path());
        let sep = std::path::MAIN_SEPARATOR;
        let hits = resolve(&format!(
            "%CLEAN_TEST_CACHE_ROOT%{sep}Local{sep}JetBrains{sep}*{sep}caches"
        ));
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert!(resolve(&format!("%CLEAN_TEST_CACHE_ROOT%{sep}nope")).is_empty());
        assert!(resolve("%CLEAN_TEST_UNSET_VAR_X%\\a\\b").is_empty());
    }

    #[test]
    fn scan_measures_and_clean_removes_contents_but_keeps_the_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("tool").join("cache");
        write(&cache.join("a").join("blob1"), 1000);
        write(&cache.join("b").join("c").join("blob2"), 500);
        write(&cache.join("index.json"), 24);

        let reports = scan(
            &[test_spec(vec![cache.display().to_string()])],
            &HashSet::new(),
        );
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].bytes, 1524);
        assert_eq!(reports[0].files, 3);

        let r = clean(&reports[0], Duration::from_secs(30));
        assert_eq!(
            r.status,
            CacheStatus::Cleaned {
                by: "removed cache contents".into()
            }
        );
        assert_eq!(r.reclaimed(), 1524);
        assert!(cache.is_dir(), "the cache directory itself stays");
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn busy_owner_means_skip_and_nothing_is_touched() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("app").join("Cache");
        write(&cache.join("x"), 10);
        let mut s = test_spec(vec![cache.display().to_string()]);
        s.busy = vec!["Code.exe".into()];
        let running: HashSet<String> = ["code.exe".to_string()].into_iter().collect();
        let reports = scan(&[s], &running);
        assert_eq!(reports[0].busy_by, vec!["Code.exe".to_string()]);
        let r = clean(&reports[0], Duration::from_secs(5));
        assert!(matches!(r.status, CacheStatus::Skipped(ref m) if m.contains("Code.exe")));
        assert!(cache.join("x").is_file());
    }

    #[test]
    fn require_tool_without_the_tool_is_skipped_not_hand_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let pkgs = dir.path().join("miniconda3").join("pkgs");
        write(&pkgs.join("numpy.tar.bz2"), 50);
        let mut s = test_spec(vec![pkgs.display().to_string()]);
        s.tool = Some(Tool {
            program: "definitely-not-a-real-tool-9x".into(),
            args: vec![],
        });
        s.require_tool = true;
        let reports = scan(&[s], &HashSet::new());
        assert!(reports[0].tool_path.is_none());
        let r = clean(&reports[0], Duration::from_secs(5));
        assert!(matches!(r.status, CacheStatus::Skipped(ref m) if m.contains("on PATH")));
        assert!(pkgs.join("numpy.tar.bz2").is_file());
    }

    #[cfg(windows)]
    #[test]
    fn tool_command_runs_with_timeout_and_reports_failures() {
        let cmd = find_on_path("cmd").expect("cmd.exe on PATH");
        assert!(run_tool(
            &cmd,
            &["/C".into(), "exit 0".into()],
            Duration::from_secs(20)
        )
        .is_ok());
        let err = run_tool(
            &cmd,
            &["/C".into(), "exit 3".into()],
            Duration::from_secs(20),
        )
        .unwrap_err();
        assert!(err.contains("exit"), "{err}");
        let slow = run_tool(
            &cmd,
            &["/C".into(), "ping -n 30 127.0.0.1 >NUL".into()],
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(slow.contains("timed out"), "{slow}");
    }

    #[test]
    fn running_processes_sees_this_test() {
        let procs = running_processes();
        assert!(!procs.is_empty());
    }
}
