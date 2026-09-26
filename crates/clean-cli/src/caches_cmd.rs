//! `clean caches`: package-manager, IDE, app and GPU caches.

use crate::apply::{confirm, free_space_line};
use crate::fmt::human_bytes;
use clean_core::caches::{self, CacheReport, CacheResult, CacheStatus};
use clean_core::safety::{self, Action, ActionManifest, Disposition};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A tool cleaner waiting on its own lock must not hang the run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(600);

pub struct Args {
    pub all: bool,
    pub only: Vec<String>,
    pub apply: bool,
    pub yes: bool,
    pub json: bool,
}

/// `--only` picks exactly the named caches (opt-in or not); otherwise every
/// default cache, plus opt-in ones with `--all`.
fn is_selected(r: &CacheReport, a: &Args) -> bool {
    if a.only.is_empty() {
        !r.spec.opt_in || a.all
    } else {
        a.only.iter().any(|id| id.eq_ignore_ascii_case(&r.spec.id))
    }
}

fn validate_only(only: &[String]) -> Result<(), String> {
    let known: Vec<String> = caches::catalog().into_iter().map(|s| s.id).collect();
    for id in only {
        if !known.iter().any(|k| k.eq_ignore_ascii_case(id)) {
            return Err(format!(
                "--only {id}: unknown cache id. Known ids: {}",
                known.join(", ")
            ));
        }
    }
    Ok(())
}

fn cleaner(r: &CacheReport) -> String {
    match (&r.spec.tool, &r.tool_path) {
        (Some(t), Some(_)) => t.command_line(),
        (Some(t), None) if r.spec.require_tool => format!("needs `{}`", t.program),
        _ => "remove contents".into(),
    }
}

fn status(r: &CacheReport, a: &Args) -> String {
    if !r.busy_by.is_empty() {
        format!("in use: {}", r.busy_by.join(", "))
    } else if r.spec.require_tool && r.tool_path.is_none() {
        "skipped (tool missing)".into()
    } else if is_selected(r, a) {
        "selected".into()
    } else if r.spec.opt_in {
        "opt-in (--all or --only)".into()
    } else {
        "not selected".into()
    }
}

fn report_json(reports: &[CacheReport], a: &Args) -> Value {
    let selected_bytes: u64 = reports
        .iter()
        .filter(|r| is_selected(r, a) && r.busy_by.is_empty())
        .map(|r| r.bytes)
        .sum();
    json!({
        "dry_run": !a.apply,
        "include_opt_in": a.all,
        "selected_bytes": selected_bytes,
        "caches": reports.iter().map(|r| json!({
            "id": r.spec.id,
            "label": r.spec.label,
            "group": r.spec.group.label(),
            "bytes": r.bytes,
            "files": r.files,
            "locations": r.locations.iter().map(|l| json!({
                "path": l.path, "bytes": l.bytes, "files": l.files
            })).collect::<Vec<_>>(),
            "cleaner": cleaner(r),
            "busy_by": r.busy_by,
            "opt_in": r.spec.opt_in,
            "selected": is_selected(r, a),
            "note": r.spec.note,
        })).collect::<Vec<_>>(),
    })
}

fn print_table(reports: &[CacheReport], a: &Args) {
    if reports.is_empty() {
        println!("No known caches found on this machine.");
        return;
    }
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(vec![
        "Group",
        "Cache (id)",
        "Size",
        "Files",
        "Cleaner",
        "Status",
    ]);
    for r in reports {
        t.add_row(vec![
            Cell::new(r.spec.group.label()),
            Cell::new(format!("{} ({})", r.spec.label, r.spec.id)),
            Cell::new(human_bytes(r.bytes)).set_alignment(CellAlignment::Right),
            Cell::new(r.files).set_alignment(CellAlignment::Right),
            Cell::new(cleaner(r)),
            Cell::new(status(r, a)),
        ]);
    }
    println!("{t}");
    let sel: Vec<&CacheReport> = reports
        .iter()
        .filter(|r| is_selected(r, a) && r.busy_by.is_empty())
        .collect();
    println!(
        "Selected: {} caches, {} reclaimable. Cache contents are removed permanently; \
         each owner rebuilds its cache on demand.",
        sel.len(),
        human_bytes(sel.iter().map(|r| r.bytes).sum())
    );
    if !a.apply {
        println!("This was a DRY RUN. Re-run with --apply (add --all for opt-in caches, or --only id1,id2).");
    }
}

fn result_json(r: &CacheResult) -> Value {
    let (status, detail) = match &r.status {
        CacheStatus::Cleaned { by } => ("cleaned", by.clone()),
        CacheStatus::Skipped(why) => ("skipped", why.clone()),
        CacheStatus::Failed(why) => ("failed", why.clone()),
    };
    json!({
        "id": r.id,
        "status": status,
        "detail": detail,
        "bytes_before": r.bytes_before,
        "bytes_after": r.bytes_after,
        "reclaimed": r.reclaimed(),
    })
}

pub fn run(a: Args) -> Result<(), String> {
    if a.json && a.apply && !a.yes {
        return Err(
            "--json with --apply requires --yes (machine-readable mode has no interactive prompt)"
                .into(),
        );
    }
    validate_only(&a.only)?;
    if !a.json {
        println!("Measuring developer-tool and app caches (read-only)...");
    }
    let running = caches::running_processes();
    let reports = caches::scan(&caches::catalog(), &running);
    if !a.json {
        print_table(&reports, &a);
    }
    let mut out = report_json(&reports, &a);
    if !a.apply {
        if a.json {
            println!("{}", serde_json::to_string_pretty(&out).expect("json"));
        }
        return Ok(());
    }

    let targets: Vec<&CacheReport> = reports.iter().filter(|r| is_selected(r, &a)).collect();
    let bytes: u64 = targets.iter().map(|r| r.bytes).sum();
    let summary = format!(
        "About to clean {} caches ({}). Contents are removed permanently (owners rebuild them).",
        targets.len(),
        human_bytes(bytes)
    );
    if targets.is_empty() || !confirm(&summary, a.yes) {
        if a.json {
            out["aborted"] = Value::Bool(!targets.is_empty());
            out["apply"] = Value::Null;
            println!("{}", serde_json::to_string_pretty(&out).expect("json"));
        } else if targets.is_empty() {
            println!("Nothing selected.");
        } else {
            println!("Aborted. Nothing was deleted.");
        }
        return Ok(());
    }

    let volume = safety::data_dir();
    let free_before = clean_core::disk::free_space(&volume);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let wl = clean_core::whitelist::Whitelist::load();
    let mut manifest = ActionManifest::new();
    let mut results = Vec::new();
    for r in &targets {
        if !a.json {
            eprintln!("cleaning {} ({}) ...", r.spec.label, human_bytes(r.bytes));
        }
        let res = if r.locations.iter().any(|l| wl.protects(&l.path)) {
            CacheResult {
                id: r.spec.id.clone(),
                status: CacheStatus::Skipped("whitelisted".into()),
                bytes_before: r.bytes,
                bytes_after: r.bytes,
                locked: 0,
            }
        } else {
            caches::clean(r, TOOL_TIMEOUT)
        };
        if res.reclaimed() > 0 {
            // Audit record only: cache contents are not restorable.
            manifest.actions.push(Action {
                from: r.locations[0].path.clone(),
                disposition: Disposition::Permanent,
                size: res.reclaimed(),
                at_unix: now,
            });
        }
        if !a.json {
            let (mark, text) = match &res.status {
                CacheStatus::Cleaned { by } => {
                    ("ok  ", format!("{} ({by})", human_bytes(res.reclaimed())))
                }
                CacheStatus::Skipped(why) => ("skip", why.clone()),
                CacheStatus::Failed(why) => ("FAIL", why.clone()),
            };
            println!("  [{mark}] {:<40} {text}", r.spec.label);
        }
        results.push(res);
    }
    let manifest_path = if manifest.actions.is_empty() {
        None
    } else {
        manifest.save(&safety::data_dir()).ok()
    };
    let free_after = clean_core::disk::free_space(&volume);
    let reclaimed: u64 = results.iter().map(|r| r.reclaimed()).sum();
    let count = |f: fn(&CacheStatus) -> bool| results.iter().filter(|r| f(&r.status)).count();
    clean_core::oplog::append(&clean_core::oplog::OpRecord {
        at_unix: now,
        command: "caches".into(),
        deleted: count(|s| matches!(s, CacheStatus::Cleaned { .. })),
        bytes: reclaimed,
        failed: count(|s| matches!(s, CacheStatus::Failed(_))),
        skipped: count(|s| matches!(s, CacheStatus::Skipped(_))),
        manifest: manifest_path.as_ref().map(|p| p.display().to_string()),
        free_before,
        free_after,
    });
    if a.json {
        out["aborted"] = Value::Bool(false);
        out["apply"] = json!({
            "results": results.iter().map(result_json).collect::<Vec<_>>(),
            "reclaimed_bytes": reclaimed,
            "free_before": free_before,
            "free_after": free_after,
            "manifest": manifest_path.as_ref().map(|p| p.display().to_string()),
        });
        println!("{}", serde_json::to_string_pretty(&out).expect("json"));
    } else {
        println!(
            "Reclaimed {} from {} caches.",
            human_bytes(reclaimed),
            results.len()
        );
        if let Some(line) = free_space_line(free_before, free_after) {
            println!("{line}");
        }
    }
    Ok(())
}
