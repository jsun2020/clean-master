use crate::fmt::human_bytes;
use clean_core::safety::{self, ActionManifest, ApplyOutcome};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// What one apply will do, split by how each item leaves the disk.
#[derive(Default)]
pub struct Plan {
    /// Moved to the Recycle Bin; `clean undo` can bring them back.
    pub recycle: Vec<(String, u64)>,
    /// Empty folders and zero-byte files: removed directly (no data, nothing
    /// to restore; recycling them costs a shell call each).
    pub empty: Vec<(String, u64)>,
    /// Regenerable directory trees removed outright (`--permanent`).
    pub permanent_dirs: Vec<(String, u64)>,
    /// Matched but deliberately left alone, with the reason.
    pub skipped: Vec<(String, String)>,
}

impl Plan {
    /// Move every whitelisted target to `skipped`. Applied once, in `run`,
    /// so every destructive command honors the whitelist the same way.
    fn without_whitelisted(mut self, wl: &clean_core::whitelist::Whitelist) -> Plan {
        let mut skipped = std::mem::take(&mut self.skipped);
        for bucket in [&mut self.recycle, &mut self.empty, &mut self.permanent_dirs] {
            bucket.retain(|(p, _)| {
                if wl.protects(p) {
                    skipped.push((p.clone(), "whitelisted".into()));
                    false
                } else {
                    true
                }
            });
        }
        self.skipped = skipped;
        self
    }

    fn count(&self) -> usize {
        self.recycle.len() + self.empty.len() + self.permanent_dirs.len()
    }

    fn bytes(&self) -> u64 {
        self.recycle
            .iter()
            .chain(&self.empty)
            .chain(&self.permanent_dirs)
            .map(|(_, s)| s)
            .sum()
    }

    /// The volume the targets live on (for the free-space summary).
    fn volume(&self) -> PathBuf {
        self.recycle
            .iter()
            .chain(&self.empty)
            .chain(&self.permanent_dirs)
            .next()
            .and_then(|(p, _)| Path::new(p).ancestors().last().map(Path::to_path_buf))
            .unwrap_or_else(safety::data_dir)
    }

    fn summary(&self) -> String {
        let mut lines = Vec::new();
        if !self.recycle.is_empty() {
            let b: u64 = self.recycle.iter().map(|(_, s)| s).sum();
            lines.push(format!(
                "  move {} items ({}) to the Recycle Bin",
                self.recycle.len(),
                human_bytes(b)
            ));
        }
        if !self.empty.is_empty() {
            lines.push(format!(
                "  remove {} empty folders / zero-byte files directly (no data in them)",
                self.empty.len()
            ));
        }
        if !self.permanent_dirs.is_empty() {
            let b: u64 = self.permanent_dirs.iter().map(|(_, s)| s).sum();
            lines.push(format!(
                "  PERMANENTLY delete {} folders ({}) - skips the Recycle Bin, cannot be undone",
                self.permanent_dirs.len(),
                human_bytes(b)
            ));
        }
        format!(
            "About to reclaim {} in {} items:\n{}",
            human_bytes(self.bytes()),
            self.count(),
            lines.join("\n")
        )
    }
}

/// Result of one apply run, shared by the text and JSON renderers.
pub struct ApplyReport {
    pub requested: usize,
    pub recycled: ApplyOutcome,
    pub removed_empty: ApplyOutcome,
    pub permanent: ApplyOutcome,
    pub skipped: Vec<(String, String)>,
    pub manifest: Option<PathBuf>,
    pub free_before: Option<u64>,
    pub free_after: Option<u64>,
}

impl ApplyReport {
    fn parts(&self) -> [&ApplyOutcome; 3] {
        [&self.recycled, &self.removed_empty, &self.permanent]
    }

    pub fn deleted(&self) -> usize {
        self.parts().iter().map(|o| o.deleted).sum()
    }

    pub fn bytes(&self) -> u64 {
        self.parts().iter().map(|o| o.bytes).sum()
    }

    pub fn failed(&self) -> Vec<&(String, String)> {
        self.parts().iter().flat_map(|o| o.failed.iter()).collect()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "requested": self.requested,
            "deleted": self.deleted(),
            "bytes": self.bytes(),
            "recycled_bytes": self.recycled.bytes,
            "removed_empty": self.removed_empty.deleted,
            "permanent_bytes": self.permanent.bytes,
            "failed": self.failed().iter()
                .map(|(p, r)| json!({ "path": p, "reason": r }))
                .collect::<Vec<_>>(),
            "skipped": self.skipped.iter()
                .map(|(p, r)| json!({ "path": p, "reason": r }))
                .collect::<Vec<_>>(),
            "manifest": self.manifest.as_ref().map(|p| p.display().to_string()),
            "free_before": self.free_before,
            "free_after": self.free_after,
        })
    }
}

fn empty_outcome() -> ApplyOutcome {
    ApplyOutcome {
        deleted: 0,
        bytes: 0,
        failed: Vec::new(),
    }
}

/// Append the finished apply to the operations history (`clean history`).
fn log_operation(command: &str, r: &ApplyReport) {
    clean_core::oplog::append(&clean_core::oplog::OpRecord {
        at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
        command: command.to_string(),
        deleted: r.deleted(),
        bytes: r.bytes(),
        failed: r.failed().len(),
        skipped: r.skipped.len(),
        manifest: r.manifest.as_ref().map(|p| p.display().to_string()),
        free_before: r.free_before,
        free_after: r.free_after,
    });
}

/// Execute `plan` after the whitelist and the confirmation gate, write the
/// undo manifest to the shared data dir, log the operation, and return what
/// happened. `Ok(None)` = declined at the prompt.
pub fn run(plan: Plan, yes: bool, command: &str) -> Result<Option<ApplyReport>, String> {
    let plan = plan.without_whitelisted(&clean_core::whitelist::Whitelist::load());
    let volume = plan.volume();
    let free_before = clean_core::disk::free_space(&volume);
    if plan.count() == 0 {
        return Ok(Some(ApplyReport {
            requested: 0,
            recycled: empty_outcome(),
            removed_empty: empty_outcome(),
            permanent: empty_outcome(),
            skipped: plan.skipped,
            manifest: None,
            free_before,
            free_after: free_before,
        }));
    }
    if !confirm(&plan.summary(), yes) {
        return Ok(None);
    }

    let total = plan.count();
    let bar = ProgressBar::new(total as u64);
    bar.set_style(
        ProgressStyle::with_template("{bar:30} {pos}/{len} deleting...").expect("valid template"),
    );
    let mut manifest = ActionManifest::new();
    let mut offset = 0usize;

    let recycled =
        safety::recycle_files(&plan.recycle, &mut manifest, |d| bar.set_position(d as u64));
    offset += plan.recycle.len();
    let removed_empty = safety::remove_empty_entries(&plan.empty, &mut manifest, |d| {
        bar.set_position((offset + d) as u64)
    });
    offset += plan.empty.len();
    let permanent = safety::delete_dirs_permanently(&plan.permanent_dirs, &mut manifest, |d| {
        bar.set_position((offset + d) as u64)
    });
    bar.finish_and_clear();

    let manifest_path = if manifest.actions.is_empty() {
        None
    } else {
        Some(manifest.save(&safety::data_dir()).map_err(|e| {
            format!("files were deleted but the undo manifest could not be written: {e}")
        })?)
    };
    let report = ApplyReport {
        requested: total,
        recycled,
        removed_empty,
        permanent,
        skipped: plan.skipped,
        manifest: manifest_path,
        free_before,
        free_after: clean_core::disk::free_space(&volume),
    };
    log_operation(command, &report);
    Ok(Some(report))
}

/// "Free space: 6.6 GiB -> 21.3 GiB (+14.7 GiB)"
pub fn free_space_line(before: Option<u64>, after: Option<u64>) -> Option<String> {
    let (b, a) = (before?, after?);
    let delta = if a >= b {
        format!("+{}", human_bytes(a - b))
    } else {
        format!("-{}", human_bytes(b - a))
    };
    Some(format!(
        "Free space: {} -> {} ({delta})",
        human_bytes(b),
        human_bytes(a)
    ))
}

/// Human-readable outcome of `run`.
pub fn print_report(report: &ApplyReport) {
    for (path, reason) in report.skipped.iter().take(20) {
        println!("  skipped {path}: {reason}");
    }
    if report.skipped.len() > 20 {
        println!("  ... and {} more skipped", report.skipped.len() - 20);
    }
    if report.requested == 0 {
        println!("Nothing to delete.");
        return;
    }
    if report.recycled.deleted > 0 {
        println!(
            "Moved {} items ({}) to the Recycle Bin.",
            report.recycled.deleted,
            human_bytes(report.recycled.bytes)
        );
    }
    if report.removed_empty.deleted > 0 {
        println!(
            "Removed {} empty folders / zero-byte files directly.",
            report.removed_empty.deleted
        );
    }
    if report.permanent.deleted > 0 {
        println!(
            "Permanently deleted {} folders ({}).",
            report.permanent.deleted,
            human_bytes(report.permanent.bytes)
        );
    }
    let failed = report.failed();
    if !failed.is_empty() {
        println!(
            "Could not delete {} items (in use, changed, or already gone):",
            failed.len()
        );
        for (path, reason) in failed.iter().take(10) {
            println!("  {path}: {reason}");
        }
        if failed.len() > 10 {
            println!("  ... and {} more", failed.len() - 10);
        }
    }
    if let Some(line) = free_space_line(report.free_before, report.free_after) {
        println!("{line}");
    }
    if report.recycled.bytes > 0 {
        println!(
            "Note: recycled files keep using disk space until the Recycle Bin is emptied \
             (`clean sys --empty-recycle-bin`, which also ends undo for them)."
        );
    }
    if let Some(p) = &report.manifest {
        println!("Undo manifest: {}", p.display());
        if report.recycled.deleted > 0 {
            println!("Run `clean undo` to restore the recycled items from this session.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keep manifests, the operations log and the whitelist out of the real
    /// %LOCALAPPDATA%\CleanMaster: every test runs against one temp data dir.
    fn sandbox() {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        let d = DIR.get_or_init(|| {
            let d = std::env::temp_dir().join(format!("clean-cli-unit-{}", std::process::id()));
            std::fs::create_dir_all(&d).unwrap();
            d
        });
        std::env::set_var("LOCALAPPDATA", d);
        std::env::set_var("HOME", d);
        std::env::set_var("CLEAN_NO_OPLOG", "1");
    }

    #[test]
    fn free_space_line_shows_signed_delta() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(
            free_space_line(Some(2 * gib), Some(5 * gib)).unwrap(),
            "Free space: 2.0 GiB -> 5.0 GiB (+3.0 GiB)"
        );
        assert!(free_space_line(Some(5 * gib), Some(4 * gib))
            .unwrap()
            .ends_with("(-1.0 GiB)"));
        assert!(free_space_line(None, Some(1)).is_none());
    }

    #[test]
    fn empty_plan_reports_nothing_and_writes_no_manifest() {
        sandbox();
        let plan = Plan {
            skipped: vec![("C:\\x".into(), "protected".into())],
            ..Default::default()
        };
        let r = run(plan, true, "test").unwrap().unwrap();
        assert_eq!(r.requested, 0);
        assert!(r.manifest.is_none());
        assert_eq!(r.skipped.len(), 1);
        assert_eq!(r.to_json()["skipped"][0]["reason"], "protected");
    }

    #[test]
    fn plan_executes_each_part_into_one_manifest() {
        sandbox();
        let dir = tempfile::tempdir().unwrap();
        let empty_dir = dir.path().join("empty");
        std::fs::create_dir(&empty_dir).unwrap();
        let tree = dir.path().join("node_modules");
        std::fs::create_dir_all(tree.join("a")).unwrap();
        std::fs::write(tree.join("a").join("i.js"), vec![1u8; 64]).unwrap();

        let plan = Plan {
            empty: vec![(empty_dir.display().to_string(), 0)],
            permanent_dirs: vec![(tree.display().to_string(), 64)],
            ..Default::default()
        };
        let r = run(plan, true, "test").unwrap().unwrap();
        assert_eq!(r.requested, 2);
        assert_eq!(r.deleted(), 2);
        assert_eq!(r.bytes(), 64);
        assert!(!empty_dir.exists() && !tree.exists());
        let m = ActionManifest::load(r.manifest.as_ref().unwrap()).unwrap();
        assert_eq!(m.actions.len(), 2);
        assert!(r.manifest.unwrap().starts_with(safety::data_dir()));
        assert!(r.free_before.is_some() && r.free_after.is_some());
    }
}
