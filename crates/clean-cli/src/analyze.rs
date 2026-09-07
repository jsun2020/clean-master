use crate::fmt::human_bytes;
use clean_core::report;
use clean_core::session::Session;
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum Section {
    Files,
    Dir,
    Ext,
    Age,
}

fn table_with_header(headers: &[&str]) -> Table {
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(headers.iter().map(Cell::new).collect::<Vec<_>>());
    t
}

fn size_cell(bytes: u64) -> Cell {
    Cell::new(human_bytes(bytes)).set_alignment(CellAlignment::Right)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Machine-readable analysis (`clean analyze --json`). Sections follow the
/// same `--by` filter as the text report so a consumer can ask for one table.
pub fn to_json(session: &Session, top: usize, only: Option<Section>, now: i64) -> Value {
    let show = |s: Section| only.is_none() || only == Some(s);
    let mut v = json!({
        "root": session.root,
        "files": session.file_count(),
        "dirs": session.dir_count(),
        "total_bytes": session.total_file_bytes(),
        "skipped": session.skipped.len(),
    });
    let obj = v.as_object_mut().expect("json object");
    if show(Section::Files) {
        let rows: Vec<Value> = report::top_files(&session.records, top)
            .iter()
            .map(|r| json!({ "path": r.path, "bytes": r.size }))
            .collect();
        obj.insert("top_files".into(), Value::Array(rows));
    }
    if show(Section::Dir) {
        let rows: Vec<Value> = report::top_dirs(&session.records, &session.root, top)
            .iter()
            .map(|d| json!({ "path": d.path, "files": d.files, "bytes": d.bytes }))
            .collect();
        obj.insert("top_dirs".into(), Value::Array(rows));
    }
    if show(Section::Ext) {
        let rows: Vec<Value> = report::by_extension(&session.records, top)
            .iter()
            .map(|e| json!({ "ext": e.ext, "count": e.count, "bytes": e.bytes }))
            .collect();
        obj.insert("by_extension".into(), Value::Array(rows));
    }
    if show(Section::Age) {
        let rows: Vec<Value> = report::by_age(&session.records, now)
            .iter()
            .map(|b| json!({ "label": b.label, "count": b.count, "bytes": b.bytes }))
            .collect();
        obj.insert("by_age".into(), Value::Array(rows));
    }
    v
}

pub fn run(session: &Session, top: usize, only: Option<Section>) {
    println!(
        "Session: {} ({} files, {} in total)",
        session.root,
        session.file_count(),
        human_bytes(session.total_file_bytes())
    );
    println!();

    let show = |s: Section| only.is_none() || only == Some(s);

    if show(Section::Files) {
        let mut t = table_with_header(&["Largest files", "Size"]);
        for r in report::top_files(&session.records, top) {
            t.add_row(vec![Cell::new(&r.path), size_cell(r.size)]);
        }
        println!("{t}");
        println!();
    }

    if show(Section::Dir) {
        let mut t = table_with_header(&["Largest directories (cumulative)", "Files", "Size"]);
        for d in report::top_dirs(&session.records, &session.root, top) {
            t.add_row(vec![
                Cell::new(&d.path),
                Cell::new(d.files).set_alignment(CellAlignment::Right),
                size_cell(d.bytes),
            ]);
        }
        println!("{t}");
        println!();
    }

    if show(Section::Ext) {
        let mut t = table_with_header(&["Extension", "Count", "Size"]);
        for e in report::by_extension(&session.records, top) {
            t.add_row(vec![
                Cell::new(&e.ext),
                Cell::new(e.count).set_alignment(CellAlignment::Right),
                size_cell(e.bytes),
            ]);
        }
        println!("{t}");
        println!();
    }

    if show(Section::Age) {
        let mut t = table_with_header(&["Last modified", "Count", "Size"]);
        for b in report::by_age(&session.records, now_unix()) {
            t.add_row(vec![
                Cell::new(b.label),
                Cell::new(b.count).set_alignment(CellAlignment::Right),
                size_cell(b.bytes),
            ]);
        }
        println!("{t}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clean_core::scanner::{ScanBackend, ScanOptions, WalkBackend};

    fn session_of(dir: &std::path::Path) -> Session {
        let outcome = WalkBackend
            .scan(dir, &ScanOptions::default(), &|_| {})
            .expect("scan");
        Session::from_scan(dir, outcome)
    }

    #[test]
    fn json_has_all_sections_and_totals() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.bin"), vec![1u8; 3000]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("b.log"), vec![1u8; 1000]).unwrap();
        let s = session_of(dir.path());

        let v = to_json(&s, 10, None, 1_800_000_000);
        assert_eq!(v["files"], 2);
        assert_eq!(v["total_bytes"], 4000);
        assert_eq!(v["top_files"][0]["bytes"], 3000);
        assert_eq!(v["top_dirs"][0]["files"], 1);
        assert_eq!(v["by_extension"].as_array().unwrap().len(), 2);
        assert!(v["by_age"].as_array().unwrap().len() >= 4);
    }

    #[test]
    fn json_by_filter_emits_only_that_section() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.bin"), vec![1u8; 10]).unwrap();
        let s = session_of(dir.path());
        let v = to_json(&s, 5, Some(Section::Ext), 0);
        assert!(v.get("by_extension").is_some());
        assert!(v.get("top_files").is_none());
        assert!(v.get("top_dirs").is_none());
        assert!(v.get("by_age").is_none());
    }

    #[test]
    fn json_top_caps_rows() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..5 {
            std::fs::write(dir.path().join(format!("f{i}.dat")), vec![1u8; 10 + i]).unwrap();
        }
        let s = session_of(dir.path());
        let v = to_json(&s, 2, Some(Section::Files), 0);
        assert_eq!(v["top_files"].as_array().unwrap().len(), 2);
        assert_eq!(v["top_files"][0]["bytes"], 14);
    }
}
