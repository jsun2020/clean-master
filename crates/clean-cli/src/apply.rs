use crate::fmt::human_bytes;
use clean_core::safety::{self, ActionManifest, ApplyOutcome};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;

/// Typed confirmation gate. `--yes` skips it (documented for scripting);
/// dry-run remains the default at the command level regardless.
pub fn confirm(summary: &str, skip: bool) -> bool {
    if skip {
        return true;
    }
    print!("{summary}\nType 'yes' to continue (anything else aborts): ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    line.trim().eq_ignore_ascii_case("yes")
}

/// How targets leave the disk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Move to the Recycle Bin; `clean undo` can bring everything back.
    Recycle,
    /// Remove directory trees outright (opt-in fast path for huge build
    /// artifacts). Recorded in the manifest but NOT restorable.
    PermanentDirs,
}

/// Result of one apply run, shared by the text and JSON renderers.
pub struct ApplyReport {
    pub requested: usize,
    pub outcome: ApplyOutcome,
    pub manifest: Option<PathBuf>,
}

impl ApplyReport {
    pub fn to_json(&self) -> Value {
        json!({
            "requested": self.requested,
            "deleted": self.outcome.deleted,
            "bytes": self.outcome.bytes,
            "failed": self.outcome.failed.iter()
                .map(|(p, r)| json!({ "path": p, "reason": r }))
                .collect::<Vec<_>>(),
            "manifest": self.manifest.as_ref().map(|p| p.display().to_string()),
        })
    }
}

/// Delete `targets` after the confirmation gate, write the undo manifest, and
/// return what happened. `Ok(None)` means the user declined at the prompt.
pub fn run(
    targets: Vec<(String, u64)>,
    yes: bool,
    mode: Mode,
) -> Result<Option<ApplyReport>, String> {
    if targets.is_empty() {
        return Ok(Some(ApplyReport {
            requested: 0,
            outcome: ApplyOutcome {
                deleted: 0,
                bytes: 0,
                failed: Vec::new(),
            },
            manifest: None,
        }));
    }
    let total_bytes: u64 = targets.iter().map(|(_, s)| s).sum();
    let summary = match mode {
        Mode::Recycle => format!(
            "About to move {} items ({}) to the Recycle Bin.",
            targets.len(),
            human_bytes(total_bytes)
        ),
        Mode::PermanentDirs => format!(
            "About to PERMANENTLY delete {} folders ({}). This skips the Recycle Bin and cannot be undone.",
            targets.len(),
            human_bytes(total_bytes)
        ),
    };
    if !confirm(&summary, yes) {
        return Ok(None);
    }

    let bar = ProgressBar::new(targets.len() as u64);
    bar.set_style(
        ProgressStyle::with_template("{bar:30} {pos}/{len} deleting...").expect("valid template"),
    );
    let mut manifest = ActionManifest::new();
    let tick = |done: usize| bar.set_position(done as u64);
    let outcome = match mode {
        Mode::Recycle => safety::recycle_files(&targets, &mut manifest, tick),
        Mode::PermanentDirs => safety::delete_dirs_permanently(&targets, &mut manifest, tick),
    };
    bar.finish_and_clear();

    // Manifests live in the working directory (`clean undo` looks there), but
    // the reported path is absolute so a script or agent can hand it back
    // later from anywhere.
    let manifest_path = if manifest.actions.is_empty() {
        None
    } else {
        let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Some(manifest.save(&dir).map_err(|e| {
            format!("files were deleted but the undo manifest could not be written: {e}")
        })?)
    };
    Ok(Some(ApplyReport {
        requested: targets.len(),
        outcome,
        manifest: manifest_path,
    }))
}

/// Human-readable outcome of `run`.
pub fn print_report(report: &ApplyReport, mode: Mode) {
    if report.requested == 0 {
        println!("Nothing to delete.");
        return;
    }
    let o = &report.outcome;
    match mode {
        Mode::Recycle => println!(
            "Moved {} items ({}) to the Recycle Bin.",
            o.deleted,
            human_bytes(o.bytes)
        ),
        Mode::PermanentDirs => println!(
            "Permanently deleted {} folders ({}).",
            o.deleted,
            human_bytes(o.bytes)
        ),
    }
    if !o.failed.is_empty() {
        println!(
            "Skipped {} items that could not be deleted (in use or already gone):",
            o.failed.len()
        );
        for (path, reason) in o.failed.iter().take(10) {
            println!("  {path}: {reason}");
        }
        if o.failed.len() > 10 {
            println!("  ... and {} more", o.failed.len() - 10);
        }
    }
    if let Some(p) = &report.manifest {
        println!("Undo manifest: {}", p.display());
        match mode {
            Mode::Recycle => println!("Run `clean undo` to restore everything from this session."),
            Mode::PermanentDirs => {
                println!("(Record only: permanent deletions cannot be restored.)")
            }
        }
    }
}
