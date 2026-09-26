//! `clean sys`: Windows space hogs that need administrator rights (report
//! only, with the documented command), plus emptying the Recycle Bin.

use crate::apply::{confirm, free_space_line};
use crate::fmt::human_bytes;
use clean_core::sysreport::{self, SysItem};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use serde_json::{json, Value};

fn item_json(i: &SysItem) -> Value {
    json!({
        "id": i.id,
        "label": i.label,
        "path": i.path,
        "bytes": i.bytes,
        "size_hint": i.size_hint,
        "how": i.how,
        "needs_admin": i.needs_admin,
        "note": i.note,
    })
}

fn size_text(i: &SysItem) -> String {
    i.bytes
        .map(human_bytes)
        .unwrap_or_else(|| i.size_hint.to_string())
}

pub fn run(empty_bin: bool, yes: bool, json: bool) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("`clean sys` is Windows-only".into());
    }
    if json && empty_bin && !yes {
        return Err("--json with --empty-recycle-bin requires --yes".into());
    }
    if !json {
        println!(
            "Measuring Windows system space (read-only; a Windows.old folder can take a minute)..."
        );
    }
    let elevated = sysreport::is_elevated();
    let bin = sysreport::recycle_bin().unwrap_or_default();
    let items = sysreport::report();

    let mut out = json!({
        "elevated": elevated,
        "recycle_bin": { "bytes": bin.bytes, "items": bin.items },
        "items": items.iter().map(item_json).collect::<Vec<_>>(),
    });

    if !json {
        let mut t = Table::new();
        t.load_preset(UTF8_FULL_CONDENSED);
        t.set_header(vec!["Item", "Size", "Reclaim with", "Note"]);
        t.add_row(vec![
            Cell::new(format!("Recycle Bin ({} items)", bin.items)),
            Cell::new(human_bytes(bin.bytes)).set_alignment(CellAlignment::Right),
            Cell::new("clean sys --empty-recycle-bin"),
            Cell::new("recycled files still occupy the disk until emptied"),
        ]);
        for i in &items {
            t.add_row(vec![
                Cell::new(i.label),
                Cell::new(size_text(i)).set_alignment(CellAlignment::Right),
                Cell::new(if i.how.is_empty() {
                    "(leave it)"
                } else {
                    i.how
                }),
                Cell::new(i.note),
            ]);
        }
        println!("{t}");
        println!(
            "Everything except the Recycle Bin needs an elevated prompt (you are {}). \
             The commands are Microsoft's own tools; nothing here is changed by `clean sys`.",
            if elevated { "elevated" } else { "not elevated" }
        );
    }

    if !empty_bin {
        if json {
            println!("{}", serde_json::to_string_pretty(&out).expect("json"));
        }
        return Ok(());
    }

    let summary = format!(
        "Permanently delete {} items ({}) from the Recycle Bin on all drives? \
         Earlier recycled cleanups can no longer be undone afterwards.",
        bin.items,
        human_bytes(bin.bytes)
    );
    if bin.items == 0 || !confirm(&summary, yes) {
        if json {
            out["emptied"] = Value::Null;
            out["aborted"] = Value::Bool(bin.items > 0);
            println!("{}", serde_json::to_string_pretty(&out).expect("json"));
        } else if bin.items == 0 {
            println!("The Recycle Bin is already empty.");
        } else {
            println!("Aborted. Nothing was deleted.");
        }
        return Ok(());
    }
    let volume = clean_core::safety::data_dir();
    let free_before = clean_core::disk::free_space(&volume);
    sysreport::empty_recycle_bin()?;
    let after = sysreport::recycle_bin().unwrap_or_default();
    let free_after = clean_core::disk::free_space(&volume);
    clean_core::oplog::append(&clean_core::oplog::OpRecord {
        at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
        command: "sys --empty-recycle-bin".into(),
        deleted: bin.items.saturating_sub(after.items) as usize,
        bytes: bin.bytes.saturating_sub(after.bytes),
        failed: 0,
        skipped: 0,
        manifest: None,
        free_before,
        free_after,
    });
    if json {
        out["aborted"] = Value::Bool(false);
        out["emptied"] = json!({
            "freed_bytes": bin.bytes.saturating_sub(after.bytes),
            "remaining_items": after.items,
            "free_before": free_before,
            "free_after": free_after,
        });
        println!("{}", serde_json::to_string_pretty(&out).expect("json"));
    } else {
        println!(
            "Emptied the Recycle Bin: {} freed.",
            human_bytes(bin.bytes.saturating_sub(after.bytes))
        );
        if let Some(line) = free_space_line(free_before, free_after) {
            println!("{line}");
        }
    }
    Ok(())
}
