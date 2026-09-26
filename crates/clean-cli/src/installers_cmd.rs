//! `clean installers`: leftover setup packages in Downloads / Desktop.

use crate::fmt::human_bytes;
use clean_core::installers::InstallerFile;
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use serde_json::{json, Value};
use std::collections::HashSet;

fn days(now: i64, then: i64) -> i64 {
    ((now - then) / 86_400).max(0)
}

pub fn to_json(files: &[InstallerFile], older_than: u32, now: i64, dry: bool) -> Value {
    json!({
        "dry_run": dry,
        "older_than_days": older_than,
        "total_bytes": files.iter().map(|f| f.bytes).sum::<u64>(),
        "count": files.len(),
        "files": files.iter().map(|f| json!({
            "path": f.path,
            "bytes": f.bytes,
            "kind": f.kind,
            "location": f.location,
            "age_days": days(now, f.modified_unix),
        })).collect::<Vec<_>>(),
    })
}

pub fn print_report(files: &[InstallerFile], older_than: u32, now: i64, dry: bool) {
    if files.is_empty() {
        println!("No installer files older than {older_than} days in Downloads or Desktop.");
        return;
    }
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(vec!["Installer", "Kind", "Where", "Age", "Size"]);
    for f in files {
        t.add_row(vec![
            Cell::new(&f.path),
            Cell::new(&f.kind),
            Cell::new(&f.location),
            Cell::new(format!("{}d", days(now, f.modified_unix))),
            Cell::new(human_bytes(f.bytes)).set_alignment(CellAlignment::Right),
        ]);
    }
    println!("{t}");
    println!(
        "{} installer files, {} (only files untouched for {older_than}+ days; change with --older-than).",
        files.len(),
        human_bytes(files.iter().map(|f| f.bytes).sum())
    );
    if dry {
        println!("This was a DRY RUN. Re-run with --apply (all listed) or --apply --delete <path> (repeatable). Files go to the Recycle Bin.");
    }
}

fn key(p: &str) -> String {
    let p = p.replace('/', "\\");
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        p
    }
}

/// Every listed file, or exactly the `--delete` paths (each must be listed:
/// the report is the whitelist of what this command may remove).
pub fn select(files: &[InstallerFile], deletes: &[String]) -> Result<Vec<(String, u64)>, String> {
    if deletes.is_empty() {
        return Ok(files.iter().map(|f| (f.path.clone(), f.bytes)).collect());
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for want in deletes {
        let k = key(want);
        let f = files.iter().find(|f| key(&f.path) == k).ok_or_else(|| {
            format!("--delete {want}: not an installer file listed by this report")
        })?;
        if seen.insert(k) {
            out.push((f.path.clone(), f.bytes));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, bytes: u64) -> InstallerFile {
        InstallerFile {
            path: path.into(),
            bytes,
            modified_unix: 0,
            kind: "msi".into(),
            location: "Downloads".into(),
        }
    }

    #[test]
    fn select_all_or_exactly_the_listed_paths() {
        let files = vec![
            file("C:\\U\\Downloads\\a.msi", 5),
            file("C:\\U\\Downloads\\b.msi", 7),
        ];
        assert_eq!(select(&files, &[]).unwrap().len(), 2);
        let one = select(&files, &["c:/u/downloads/B.MSI".into()]);
        if cfg!(windows) {
            assert_eq!(
                one.unwrap(),
                vec![("C:\\U\\Downloads\\b.msi".to_string(), 7)]
            );
        }
        let err = select(&files, &["C:\\U\\Documents\\thesis.docx".into()]).unwrap_err();
        assert!(err.contains("not an installer file"));
    }
}
