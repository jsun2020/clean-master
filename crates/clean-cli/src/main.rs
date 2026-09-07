mod analyze;
mod apply;
mod dev_cmd;
mod dupes_cmd;
mod fmt;
mod junk;
mod mem_cmd;
mod startup_cmd;

use clap::{Parser, Subcommand};
use clean_core::scanner::{ScanBackend, ScanOptions, WalkBackend};
use clean_core::session::{Session, DEFAULT_SESSION_FILE};
use indicatif::{ProgressBar, ProgressStyle};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "clean",
    version,
    about = "CleanCLI - fast, safe, portable disk cleaning (MVP)",
    long_about = "Scan folders or drives, analyze space usage, find junk and duplicates.\n\
                  All destructive commands are dry-run by default and require --apply."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan a folder or drive and cache the result in a session file
    Scan {
        /// Root to scan, e.g. C:\ or D:\Projects (Windows), ~/Projects (macOS)
        path: PathBuf,
        /// Glob pattern(s) to exclude (repeatable), e.g. --exclude *.iso
        #[arg(long = "exclude")]
        excludes: Vec<String>,
        /// Session file to write (default: clean-session.json next to the exe's working dir)
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Print the summary as JSON on stdout (progress stays on stderr)
        #[arg(long)]
        json: bool,
    },
    /// Show where the space went, based on the last scan session
    Analyze {
        /// Session file produced by `clean scan`
        #[arg(long, short, default_value = clean_core::session::DEFAULT_SESSION_FILE)]
        session: PathBuf,
        /// Rows per table
        #[arg(long, default_value_t = 20)]
        top: usize,
        /// Show only one section
        #[arg(long, value_enum)]
        by: Option<analyze::Section>,
        /// Print the report as JSON on stdout
        #[arg(long)]
        json: bool,
    },
    /// Find junk files in known-safe locations (dry run by default)
    Junk {
        /// Actually move the junk to the Recycle Bin (asks for confirmation)
        #[arg(long)]
        apply: bool,
        /// Skip the confirmation prompt (for scripting)
        #[arg(long, requires = "apply")]
        yes: bool,
        /// Also include opt-in privacy-trace rules (recent files, browser
        /// history/cookies). These are skipped by default.
        #[arg(long)]
        all: bool,
        /// Print the report as JSON on stdout (with --apply, requires --yes)
        #[arg(long)]
        json: bool,
    },
    /// Find duplicate files under a path (dry run by default)
    Dupes {
        /// Root to search for duplicates
        path: PathBuf,
        /// Ignore files smaller than this many bytes
        #[arg(long = "min-size", default_value_t = clean_core::dupes::DEFAULT_MIN_SIZE)]
        min_size: u64,
        /// Directory to prefer when choosing which copy to keep (repeatable, highest priority first)
        #[arg(long = "keep-priority")]
        keep_priority: Vec<String>,
        /// Max groups to display
        #[arg(long, default_value_t = 20)]
        top: usize,
        /// Move the redundant copies to the Recycle Bin (asks for confirmation)
        #[arg(long)]
        apply: bool,
        /// Skip the confirmation prompt (for scripting)
        #[arg(long, requires = "apply")]
        yes: bool,
        /// Print the report as JSON on stdout (with --apply, requires --yes)
        #[arg(long)]
        json: bool,
    },
    /// Find regenerable developer build artifacts (node_modules, target, venvs, ...) under a path (dry run by default)
    Dev {
        /// Root to search, e.g. D:\Projects
        path: PathBuf,
        /// Max projects to display in the text report
        #[arg(long, default_value_t = 30)]
        top: usize,
        /// Artifact path to delete (repeatable). Must match a path from this scan exactly.
        #[arg(long = "delete")]
        deletes: Vec<String>,
        /// Delete every artifact recommended as stale (untouched for more than 30 days)
        #[arg(long)]
        recommended: bool,
        /// Actually delete the selected artifacts (moves them to the Recycle Bin)
        #[arg(long)]
        apply: bool,
        /// Remove folders outright instead of recycling (much faster for huge trees; NOT undoable)
        #[arg(long, requires = "apply")]
        permanent: bool,
        /// Skip the confirmation prompt (for scripting)
        #[arg(long, requires = "apply")]
        yes: bool,
        /// Print the report as JSON on stdout (with --apply, requires --yes)
        #[arg(long)]
        json: bool,
    },
    /// Restore the files recycled by the last apply session
    Undo {
        /// Undo manifest file (default: newest clean-undo-*.json in the current directory)
        #[arg(long)]
        manifest: Option<PathBuf>,
    },
    /// Inspect the built-in junk rules
    Rules {
        #[command(subcommand)]
        cmd: RulesCmd,
    },
    /// List and toggle programs that run at login (Windows)
    Startup {
        #[command(subcommand)]
        cmd: StartupCmd,
    },
    /// Show physical-memory usage, or free up RAM with --run (Windows)
    Mem {
        /// Trim process working sets (and purge the standby list when elevated)
        /// to free RAM, then report the honest before/after. Without this flag,
        /// `mem` only prints current usage.
        #[arg(long)]
        run: bool,
    },
}

#[derive(Subcommand)]
enum StartupCmd {
    /// List all autostart entries (Run keys + Startup folders)
    List,
    /// Disable an entry by name (reversible; the program is never deleted)
    Disable {
        /// Entry name from `clean startup list`
        name: String,
    },
    /// Re-enable a previously disabled entry by name
    Enable {
        /// Entry name from `clean startup list`
        name: String,
    },
    /// Delay an entry so it starts N seconds after login (HKCU entries only)
    Delay {
        /// Entry name from `clean startup list`
        name: String,
        /// Seconds to wait after login before starting the program
        #[arg(long, default_value_t = 60)]
        secs: u32,
    },
    /// Remove a delay, restoring immediate start at login
    Undelay {
        /// Entry name from `clean startup list`
        name: String,
    },
}

#[derive(Subcommand)]
enum RulesCmd {
    /// List all junk rules with location and safety rationale
    List,
}

fn main() -> ExitCode {
    // Delayed-start shim: when Explorer launches a delayed Run entry, it runs
    // `clean --delayed-start <id>`. Wait, start the original program, and exit
    // before clap ever sees these args. (The GUI exe is the preferred shim -
    // no console - but the CLI honours the same contract.)
    let raw: Vec<String> = std::env::args().collect();
    if let Some(pos) = raw
        .iter()
        .position(|a| a == clean_core::startup::DELAYED_START_FLAG)
    {
        if let Some(id) = raw.get(pos + 1) {
            let _ = clean_core::startup::run_delayed_start(id);
        }
        return ExitCode::SUCCESS;
    }
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::Scan {
            path,
            excludes,
            output,
            json,
        } => cmd_scan(path, excludes, output, json),
        Cmd::Analyze {
            session,
            top,
            by,
            json,
        } => cmd_analyze(session, top, by, json),
        Cmd::Junk {
            apply,
            yes,
            all,
            json,
        } => cmd_junk(apply, yes, all, json),
        Cmd::Dupes {
            path,
            min_size,
            keep_priority,
            top,
            apply,
            yes,
            json,
        } => cmd_dupes(
            dupes_cmd::DupesArgs {
                path,
                min_size,
                keep_priority,
                top,
            },
            apply,
            yes,
            json,
        ),
        Cmd::Dev {
            path,
            top,
            deletes,
            recommended,
            apply,
            permanent,
            yes,
            json,
        } => cmd_dev(DevOpts {
            path,
            top,
            deletes,
            recommended,
            apply,
            permanent,
            yes,
            json,
        }),
        Cmd::Undo { manifest } => cmd_undo(manifest),
        Cmd::Rules {
            cmd: RulesCmd::List,
        } => {
            junk::list_rules();
            Ok(())
        }
        Cmd::Startup { cmd } => match cmd {
            StartupCmd::List => startup_cmd::list(),
            StartupCmd::Disable { name } => startup_cmd::disable(&name),
            StartupCmd::Enable { name } => startup_cmd::enable(&name),
            StartupCmd::Delay { name, secs } => startup_cmd::delay(&name, secs),
            StartupCmd::Undelay { name } => startup_cmd::undelay(&name),
        },
        Cmd::Mem { run } => {
            if run {
                mem_cmd::optimize()
            } else {
                mem_cmd::status()
            }
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// `--json` is for machines: with `--apply` it must not stop at an interactive
/// prompt, so `--yes` is mandatory there.
fn json_needs_yes(json: bool, apply: bool, yes: bool) -> Result<(), String> {
    if json && apply && !yes {
        return Err(
            "--json with --apply requires --yes (machine-readable mode has no interactive prompt)"
                .into(),
        );
    }
    Ok(())
}

fn print_json(v: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(v).expect("json serialization")
    );
}

fn cmd_scan(
    path: PathBuf,
    excludes: Vec<String>,
    output: Option<PathBuf>,
    json: bool,
) -> Result<(), String> {
    let output = output.unwrap_or_else(|| PathBuf::from(DEFAULT_SESSION_FILE));
    let bar = ProgressBar::new_spinner();
    bar.set_style(
        ProgressStyle::with_template("{spinner} scanning... {msg}").expect("valid template"),
    );
    bar.enable_steady_tick(Duration::from_millis(120));

    let started = Instant::now();
    let opts = ScanOptions { excludes };
    let outcome = WalkBackend
        .scan(&path, &opts, &|seen| {
            bar.set_message(format!("{seen} entries"));
        })
        .map_err(|e| e.to_string())?;
    bar.finish_and_clear();

    let elapsed = started.elapsed();
    let session = Session::from_scan(&path, outcome);
    session.save(&output).map_err(|e| e.to_string())?;

    if json {
        print_json(&serde_json::json!({
            "root": session.root,
            "files": session.file_count(),
            "dirs": session.dir_count(),
            "total_bytes": session.total_file_bytes(),
            "skipped": session.skipped.len(),
            "elapsed_secs": elapsed.as_secs_f64(),
            "session": output.display().to_string(),
        }));
        return Ok(());
    }
    println!("Scan complete: {}", session.root);
    println!("  files:    {}", session.file_count());
    println!("  dirs:     {}", session.dir_count());
    println!(
        "  size:     {}",
        fmt::human_bytes(session.total_file_bytes())
    );
    println!(
        "  skipped:  {} (access denied / unreadable)",
        session.skipped.len()
    );
    println!("  elapsed:  {:.1}s", elapsed.as_secs_f64());
    println!("  session:  {}", output.display());
    println!();
    println!("Next: `clean analyze` to see where the space went.");
    Ok(())
}

/// Shared tail of every apply-capable command: run the deletion, then render
/// either the text outcome or the JSON report with the outcome embedded.
fn finish_apply(
    targets: Vec<(String, u64)>,
    yes: bool,
    mode: apply::Mode,
    json_report: Option<serde_json::Value>,
) -> Result<(), String> {
    let report = apply::run(targets, yes, mode)?;
    match json_report {
        Some(mut v) => {
            v["aborted"] = serde_json::Value::Bool(report.is_none());
            v["apply"] = report
                .as_ref()
                .map(|r| r.to_json())
                .unwrap_or(serde_json::Value::Null);
            print_json(&v);
        }
        None => match report {
            Some(r) => apply::print_report(&r, mode),
            None => println!("Aborted. Nothing was deleted."),
        },
    }
    Ok(())
}

fn cmd_junk(do_apply: bool, yes: bool, include_optional: bool, json: bool) -> Result<(), String> {
    json_needs_yes(json, do_apply, yes)?;
    if !json {
        if do_apply {
            println!("Scanning junk locations...");
        } else {
            println!("Scanning junk locations (dry run - nothing will be deleted)...");
        }
    }
    let reports = junk::collect_reports();
    if !json {
        junk::print_report(&reports, !do_apply, include_optional);
    }
    if !do_apply {
        if json {
            print_json(&junk::to_json(&reports, include_optional, true));
        }
        return Ok(());
    }
    // Junk findings are authorized only under their own rule bases.
    let (targets, bases) = junk::targets_and_bases(&reports, include_optional);
    let targets: Vec<(String, u64)> = targets
        .into_iter()
        .filter(|(p, _)| clean_core::safety::deletion_allowed(std::path::Path::new(p), &bases))
        .collect();
    let json_report = json.then(|| junk::to_json(&reports, include_optional, false));
    finish_apply(targets, yes, apply::Mode::Recycle, json_report)
}

fn cmd_dupes(
    args: dupes_cmd::DupesArgs,
    do_apply: bool,
    yes: bool,
    json: bool,
) -> Result<(), String> {
    json_needs_yes(json, do_apply, yes)?;
    let groups = dupes_cmd::find(&args)?;
    if !json {
        dupes_cmd::print_report(&args, &groups, !do_apply)?;
    }
    if !do_apply {
        if json {
            print_json(&dupes_cmd::to_json(&args, &groups, true));
        }
        return Ok(());
    }
    let targets = dupes_cmd::deletable_targets(&groups);
    let json_report = json.then(|| dupes_cmd::to_json(&args, &groups, false));
    finish_apply(targets, yes, apply::Mode::Recycle, json_report)
}

struct DevOpts {
    path: PathBuf,
    top: usize,
    deletes: Vec<String>,
    recommended: bool,
    apply: bool,
    permanent: bool,
    yes: bool,
    json: bool,
}

fn cmd_dev(o: DevOpts) -> Result<(), String> {
    json_needs_yes(o.json, o.apply, o.yes)?;
    let projects = dev_cmd::scan(&o.path)?;
    let now = junk::now_unix();
    if !o.json {
        dev_cmd::print_report(&o.path, &projects, now, !o.apply, o.top);
    }
    if !o.apply {
        if o.json {
            print_json(&dev_cmd::to_json(&o.path, &projects, now, true));
        }
        return Ok(());
    }
    if o.deletes.is_empty() && !o.recommended {
        return Err(
            "--apply needs --delete <path> (repeatable) and/or --recommended to say which artifacts to remove"
                .into(),
        );
    }
    let targets = dev_cmd::select_targets(&projects, &o.deletes, o.recommended, now)?;
    let mode = if o.permanent {
        apply::Mode::PermanentDirs
    } else {
        apply::Mode::Recycle
    };
    let json_report = o
        .json
        .then(|| dev_cmd::to_json(&o.path, &projects, now, false));
    finish_apply(targets, o.yes, mode, json_report)
}

fn cmd_undo(manifest: Option<PathBuf>) -> Result<(), String> {
    use clean_core::safety::ActionManifest;
    let path = match manifest {
        Some(p) => p,
        None => ActionManifest::latest_in(std::path::Path::new("."))
            .ok_or("no clean-undo-*.json manifest found in the current directory")?,
    };
    let manifest = ActionManifest::load(&path).map_err(|e| e.to_string())?;
    println!(
        "Restoring {} files from manifest {}...",
        manifest.actions.len(),
        path.display()
    );
    let outcome = clean_core::safety::undo(&manifest).map_err(|e| e.to_string())?;
    println!("Restored {} files from the Recycle Bin.", outcome.restored);
    if outcome.missing > 0 {
        println!(
            "{} files were no longer in the Recycle Bin (emptied or restored earlier).",
            outcome.missing
        );
    }
    Ok(())
}

fn cmd_analyze(
    session_path: PathBuf,
    top: usize,
    by: Option<analyze::Section>,
    json: bool,
) -> Result<(), String> {
    let session = Session::load(&session_path).map_err(|e| {
        format!("{e}\nHint: run `clean scan <path>` first to create a session file.")
    })?;
    if json {
        print_json(&analyze::to_json(&session, top, by, junk::now_unix()));
    } else {
        analyze::run(&session, top, by);
    }
    Ok(())
}
