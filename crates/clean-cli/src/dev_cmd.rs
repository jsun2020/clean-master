//! `clean dev`: regenerable developer build artifacts (node_modules, target,
//! virtualenvs, ...). CLI parity with the GUI Developer screen. Targets are
//! selected by PATH, never by index: an index is only meaningful against one
//! specific scan, and an agent or script may run the scan and the apply as
//! two separate invocations.

use crate::fmt::human_bytes;
use clean_core::devscan::{
    classify, is_recommended, protection_reasons, scan_projects, DevArtifact, DevProject,
};
use clean_core::safety::deletion_allowed;
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

pub fn scan(root: &Path) -> Result<Vec<DevProject>, String> {
    if !root.is_dir() {
        return Err(format!("Not a folder: {}", root.display()));
    }
    let bar = ProgressBar::new_spinner();
    bar.set_style(
        ProgressStyle::with_template("{spinner} scanning projects... {msg}")
            .expect("valid template"),
    );
    bar.enable_steady_tick(Duration::from_millis(120));
    let projects = scan_projects(root, &|seen| {
        if seen % 1024 == 0 {
            bar.set_message(format!("{seen} entries"));
        }
    });
    bar.finish_and_clear();
    Ok(projects)
}

/// Machine-readable report (`clean dev --json`).
pub fn to_json(root: &Path, projects: &[DevProject], now: i64, dry: bool) -> Value {
    let artifact_count: usize = projects.iter().map(|p| p.artifacts.len()).sum();
    let total_bytes: u64 = projects.iter().map(|p| p.total_bytes).sum();
    let recommended_bytes: u64 = projects
        .iter()
        .flat_map(|p| p.artifacts.iter())
        .filter(|a| is_recommended(now, a.last_used_unix))
        .map(|a| a.bytes)
        .sum();
    let projects_json: Vec<Value> = projects
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "root": p.root,
                "total_bytes": p.total_bytes,
                "artifacts": p.artifacts.iter().map(|a| json!({
                    "kind": a.kind_id,
                    "label": a.kind_label,
                    "path": a.path,
                    "bytes": a.bytes,
                    "files": a.files,
                    "last_used_unix": a.last_used_unix,
                    "recommended": is_recommended(now, a.last_used_unix),
                    "restore_hint": a.restore_hint,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "root": root.display().to_string(),
        "dry_run": dry,
        "project_count": projects.len(),
        "artifact_count": artifact_count,
        "total_bytes": total_bytes,
        "recommended_bytes": recommended_bytes,
        "projects": projects_json,
    })
}

fn age_label(now: i64, last_used_unix: i64) -> String {
    if last_used_unix <= 0 {
        return "unknown".to_string();
    }
    let days = (now - last_used_unix).max(0) / 86400;
    format!("{days}d ago")
}

/// Human-readable report.
pub fn print_report(root: &Path, projects: &[DevProject], now: i64, dry: bool, top: usize) {
    if projects.is_empty() {
        println!(
            "No developer build artifacts found under {}.",
            root.display()
        );
        return;
    }
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(vec!["Project", "Artifact", "Last used", "Rec.", "Size"]);
    for p in projects.iter().take(top) {
        for a in &p.artifacts {
            t.add_row(vec![
                Cell::new(&p.name),
                Cell::new(&a.path),
                Cell::new(age_label(now, a.last_used_unix)),
                Cell::new(if is_recommended(now, a.last_used_unix) {
                    "yes"
                } else {
                    ""
                }),
                Cell::new(human_bytes(a.bytes)).set_alignment(CellAlignment::Right),
            ]);
        }
    }
    println!("{t}");
    if projects.len() > top {
        println!(
            "... and {} more projects (raise --top to see them).",
            projects.len() - top
        );
    }
    let total: u64 = projects.iter().map(|p| p.total_bytes).sum();
    let count: usize = projects.iter().map(|p| p.artifacts.len()).sum();
    println!();
    println!(
        "{} artifacts in {} projects, {} regenerable.",
        count,
        projects.len(),
        human_bytes(total)
    );
    println!("Rec. = untouched for more than 30 days; everything listed is regenerable by a rebuild/reinstall.");
    if dry {
        println!(
            "This was a DRY RUN. Re-run with --apply --delete <path> (repeatable) or --apply --recommended."
        );
    }
}

/// Canonical comparison key for an artifact path.
fn key(p: &str) -> String {
    let s = p.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s.to_string()
    }
}

/// Resolve `--delete` paths (exact artifacts from this scan) and/or every
/// recommended artifact into deletable targets. Unknown paths are an error:
/// the caller must copy them from the report, never guess.
pub fn select_targets(
    projects: &[DevProject],
    deletes: &[String],
    recommended: bool,
    now: i64,
) -> Result<Vec<DevArtifact>, String> {
    let all: Vec<_> = projects.iter().flat_map(|p| p.artifacts.iter()).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut chosen: Vec<DevArtifact> = Vec::new();
    for want in deletes {
        let k = key(want);
        let Some(a) = all.iter().find(|a| key(&a.path) == k) else {
            return Err(format!(
                "--delete {want}: not an artifact found by this scan (copy the exact path from the report)"
            ));
        };
        if seen.insert(k) {
            chosen.push((*a).clone());
        }
    }
    if recommended {
        for a in &all {
            if is_recommended(now, a.last_used_unix) && seen.insert(key(&a.path)) {
                chosen.push((*a).clone());
            }
        }
    }
    Ok(chosen)
}

/// `--delete` paths recognized one by one, without scanning their root
/// (the dry run that produced them already did). Same catalog rules as the
/// scan: a path that is not a manifest-backed artifact is an error.
pub fn classify_paths(deletes: &[String]) -> Result<Vec<DevArtifact>, String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for want in deletes {
        if !seen.insert(key(want)) {
            continue;
        }
        let a = classify(Path::new(want)).ok_or_else(|| {
            format!(
                "--delete {want}: not an artifact (it must be a build/dependency folder next to its project manifest; copy the exact path from `clean dev <root> --json`)"
            )
        })?;
        out.push(a);
    }
    Ok(out)
}

/// Group already-known artifacts into projects for the JSON report of a
/// targets-only apply (no scan ran).
pub fn projects_from(artifacts: &[DevArtifact]) -> Vec<DevProject> {
    let mut by_root: std::collections::BTreeMap<String, Vec<DevArtifact>> = Default::default();
    for a in artifacts {
        let root = Path::new(&a.path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        by_root.entry(root).or_default().push(a.clone());
    }
    by_root
        .into_iter()
        .map(|(root, artifacts)| DevProject {
            name: Path::new(&root)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.clone()),
            total_bytes: artifacts.iter().map(|a| a.bytes).sum(),
            root,
            artifacts,
        })
        .collect()
}

/// Above this many files the Recycle Bin is the wrong tool: on the target
/// EDR machine recycling runs at a few hundred to ~1,000 files/s and the
/// recycled data still occupies the disk until the bin is emptied. The
/// 2026-09-20 run of ~1M artifact files never finished.
pub const RECYCLE_FILE_LIMIT: u64 = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevMode {
    Recycle,
    Permanent,
}

/// Pick how artifacts leave the disk. Explicit flags win; without one, a
/// large selection is refused with guidance instead of silently taking an
/// hour (or silently skipping the Recycle Bin).
pub fn choose_mode(total_files: u64, permanent: bool, recycle: bool) -> Result<DevMode, String> {
    if permanent {
        return Ok(DevMode::Permanent);
    }
    if recycle || total_files <= RECYCLE_FILE_LIMIT {
        return Ok(DevMode::Recycle);
    }
    Err(format!(
        "the selected artifacts hold {} files. Recycling that many is very slow on Windows \
         with endpoint security (roughly 1,000 files/s at best, ~{} min here) and the data keeps \
         using disk space until the Recycle Bin is emptied. Re-run with --permanent (these \
         folders are regenerable by a rebuild/reinstall; ~4x faster than Explorer's delete) \
         or with --recycle to recycle anyway.",
        total_files,
        total_files / 1000 / 60 + 1
    ))
}

/// Turn the selection into an apply plan: protected roots, Git-tracked
/// contents and nested repositories are skipped with a reason.
pub fn build_plan(artifacts: &[DevArtifact], mode: DevMode) -> crate::apply::Plan {
    let paths: Vec<String> = artifacts.iter().map(|a| a.path.clone()).collect();
    let reasons = protection_reasons(&paths);
    let mut plan = crate::apply::Plan::default();
    for a in artifacts {
        // Artifact directories live in user space; the protected-root guard
        // still applies (nothing under Windows / Program Files is touched).
        if !deletion_allowed(Path::new(&a.path), &[]) {
            plan.skipped
                .push((a.path.clone(), "protected: system location".into()));
        } else if let Some(r) = reasons.get(&a.path) {
            plan.skipped.push((a.path.clone(), r.clone()));
        } else {
            match mode {
                DevMode::Recycle => plan.recycle.push((a.path.clone(), a.bytes)),
                DevMode::Permanent => plan.permanent_dirs.push((a.path.clone(), a.bytes)),
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use clean_core::devscan::DevArtifact;

    fn artifact(path: &str, bytes: u64, last_used_unix: i64) -> DevArtifact {
        DevArtifact {
            kind_id: "node_modules".into(),
            kind_label: "npm packages".into(),
            dir_name: "node_modules".into(),
            path: path.into(),
            bytes,
            files: 1,
            restore_hint: "npm install".into(),
            last_used_unix,
        }
    }

    fn fixture(now: i64) -> Vec<DevProject> {
        let base = if cfg!(windows) {
            "C:\\Users\\me\\src"
        } else {
            "/home/me/src"
        };
        let sep = if cfg!(windows) { "\\" } else { "/" };
        let fresh = format!("{base}{sep}app{sep}node_modules");
        let stale = format!("{base}{sep}old{sep}node_modules");
        vec![
            DevProject {
                root: format!("{base}{sep}app"),
                name: "app".into(),
                artifacts: vec![artifact(&fresh, 100, now - 86400)],
                total_bytes: 100,
            },
            DevProject {
                root: format!("{base}{sep}old"),
                name: "old".into(),
                artifacts: vec![artifact(&stale, 500, now - 90 * 86400)],
                total_bytes: 500,
            },
        ]
    }

    #[test]
    fn exact_path_selects_that_artifact() {
        let now = 1_800_000_000;
        let projects = fixture(now);
        let p = projects[0].artifacts[0].path.clone();
        let t = select_targets(&projects, std::slice::from_ref(&p), false, now).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].path.clone(), t[0].bytes), (p, 100));
    }

    #[test]
    fn unknown_path_is_an_error() {
        let now = 1_800_000_000;
        let projects = fixture(now);
        let err =
            select_targets(&projects, &["/nope/node_modules".into()], false, now).unwrap_err();
        assert!(err.contains("not an artifact"), "{err}");
    }

    #[test]
    fn recommended_selects_only_stale_and_dedups() {
        let now = 1_800_000_000;
        let projects = fixture(now);
        let stale = projects[1].artifacts[0].path.clone();
        let t = select_targets(&projects, std::slice::from_ref(&stale), true, now).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].path.clone(), t[0].bytes), (stale, 500));
    }

    #[test]
    fn large_selections_need_an_explicit_mode() {
        let big = RECYCLE_FILE_LIMIT + 1;
        let err = choose_mode(big, false, false).unwrap_err();
        assert!(
            err.contains("--permanent") && err.contains("--recycle"),
            "{err}"
        );
        assert_eq!(choose_mode(big, true, false).unwrap(), DevMode::Permanent);
        assert_eq!(choose_mode(big, false, true).unwrap(), DevMode::Recycle);
        assert_eq!(
            choose_mode(RECYCLE_FILE_LIMIT, false, false).unwrap(),
            DevMode::Recycle,
            "small selections keep the undoable default"
        );
    }

    #[test]
    fn plan_routes_by_mode_and_skips_protected_roots() {
        let now = 1_800_000_000;
        let arts: Vec<DevArtifact> = fixture(now).into_iter().flat_map(|p| p.artifacts).collect();
        let plan = build_plan(&arts, DevMode::Permanent);
        assert_eq!(plan.permanent_dirs.len(), 2);
        assert!(plan.recycle.is_empty());
        let plan = build_plan(&arts, DevMode::Recycle);
        assert_eq!(plan.recycle.len(), 2);

        #[cfg(windows)]
        {
            let sys = artifact("C:\\Windows\\Temp\\proj\\node_modules", 5, now);
            let plan = build_plan(&[sys], DevMode::Permanent);
            assert!(plan.permanent_dirs.is_empty());
            assert!(plan.skipped[0].1.contains("system location"));
        }
    }

    #[test]
    fn projects_from_groups_by_parent() {
        let now = 1_800_000_000;
        let arts: Vec<DevArtifact> = fixture(now).into_iter().flat_map(|p| p.artifacts).collect();
        let projects = projects_from(&arts);
        assert_eq!(projects.len(), 2);
        assert!(projects.iter().all(|p| p.artifacts.len() == 1));
    }

    #[test]
    fn json_reports_recommended_bytes() {
        let now = 1_800_000_000;
        let projects = fixture(now);
        let v = to_json(Path::new("root"), &projects, now, true);
        assert_eq!(v["project_count"], 2);
        assert_eq!(v["artifact_count"], 2);
        assert_eq!(v["total_bytes"], 600);
        assert_eq!(v["recommended_bytes"], 500);
        assert_eq!(v["projects"][1]["artifacts"][0]["recommended"], true);
        assert_eq!(v["projects"][0]["artifacts"][0]["recommended"], false);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_match_case_insensitively_with_either_separator() {
        let now = 1_800_000_000;
        let projects = fixture(now);
        let t = select_targets(
            &projects,
            &["c:/users/ME/src/app/node_modules/".into()],
            false,
            now,
        )
        .unwrap();
        assert_eq!(t.len(), 1);
    }
}
