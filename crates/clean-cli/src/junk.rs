use crate::fmt::human_bytes;
use clean_core::rules::{self, RuleReport};
use comfy_table::{presets::UTF8_FULL_CONDENSED, Cell, CellAlignment, Table};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn collect_reports() -> Vec<RuleReport> {
    rules::evaluate_all(&rules::builtin_rules(), now_unix())
}

/// Opt-in rules (`default_apply == false`, e.g. browser history / cookies) are
/// always shown so the user knows they exist, but their files only become
/// targets when `include_optional` is set (`clean junk --all`).
fn is_selected(r: &RuleReport, include_optional: bool) -> bool {
    r.rule.default_apply || include_optional
}

/// Deletable junk, split by how it leaves the disk, plus the rule bases the
/// targets are authorized under. Only selected rules contribute.
pub struct JunkTargets {
    /// Files with content: Recycle Bin (undoable).
    pub recycle: Vec<(String, u64)>,
    /// Empty folders and zero-byte files: removed directly (no data).
    pub empty: Vec<(String, u64)>,
    pub bases: Vec<PathBuf>,
}

pub fn targets_and_bases(reports: &[RuleReport], include_optional: bool) -> JunkTargets {
    let mut out = JunkTargets {
        recycle: Vec::new(),
        empty: Vec::new(),
        bases: Vec::new(),
    };
    for r in reports.iter().filter(|r| is_selected(r, include_optional)) {
        out.bases.push(PathBuf::from(&r.base));
        let bucket = if r.rule.predicate.holds_no_data() {
            &mut out.empty
        } else {
            &mut out.recycle
        };
        bucket.extend(
            r.findings
                .iter()
                .map(|f| (f.record.path.clone(), f.record.size)),
        );
    }
    out
}

/// Machine-readable junk report (`clean junk --json`). Rules with no findings
/// are omitted to keep the payload small for automated consumers.
pub fn to_json(reports: &[RuleReport], include_optional: bool, dry: bool) -> Value {
    let mut rows = Vec::new();
    let (mut total_files, mut total_bytes) = (0usize, 0u64);
    let (mut skipped_files, mut skipped_bytes) = (0usize, 0u64);
    for r in reports {
        if r.findings.is_empty() {
            continue;
        }
        let selected = is_selected(r, include_optional);
        if selected {
            total_files += r.findings.len();
            total_bytes += r.bytes;
        } else {
            skipped_files += r.findings.len();
            skipped_bytes += r.bytes;
        }
        rows.push(json!({
            "id": r.rule.id,
            "category": r.rule.category.label(),
            "risk": format!("{:?}", r.rule.risk).to_lowercase(),
            "apply": if r.rule.default_apply { "default" } else { "opt-in" },
            "selected": selected,
            "base": r.base,
            "files": r.findings.len(),
            "bytes": r.bytes,
            "min_age_days": r.rule.min_age_days,
            "rationale": r.rule.rationale,
        }));
    }
    json!({
        "dry_run": dry,
        "include_optional": include_optional,
        "total_files": total_files,
        "total_bytes": total_bytes,
        "optional_files_skipped": skipped_files,
        "optional_bytes_skipped": skipped_bytes,
        "rules": rows,
    })
}

/// Human-readable report of what would be (or is about to be) reclaimed.
pub fn print_report(reports: &[RuleReport], dry: bool, include_optional: bool) {
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(vec![
        "Category",
        "Rule",
        "Apply",
        "Location",
        "Files",
        "Reclaimable",
    ]);

    let mut total_files = 0usize;
    let mut total_bytes = 0u64;
    let mut skipped_optional = 0usize;
    for r in reports {
        if r.findings.is_empty() {
            continue;
        }
        let selected = is_selected(r, include_optional);
        let apply_cell = if r.rule.default_apply {
            "default"
        } else if include_optional {
            "opt-in*"
        } else {
            "opt-in"
        };
        if selected {
            total_files += r.findings.len();
            total_bytes += r.bytes;
        } else {
            skipped_optional += r.findings.len();
        }
        t.add_row(vec![
            Cell::new(r.rule.category.label()),
            Cell::new(&r.rule.id),
            Cell::new(apply_cell),
            Cell::new(&r.base),
            Cell::new(r.findings.len()).set_alignment(CellAlignment::Right),
            Cell::new(human_bytes(r.bytes)).set_alignment(CellAlignment::Right),
        ]);
    }

    if total_files == 0 && skipped_optional == 0 {
        println!("No junk found in the known-safe locations. Nice and tidy.");
        return;
    }
    println!("{t}");
    println!();
    println!(
        "Total reclaimable: {} across {} files.",
        human_bytes(total_bytes),
        total_files
    );
    if skipped_optional > 0 && !include_optional {
        println!(
            "Plus {skipped_optional} files in opt-in privacy-trace rules (not selected). \
             Add --all to include them."
        );
    }
    if dry {
        println!("This was a DRY RUN. Nothing was deleted. Re-run with --apply to clean.");
        println!("Use `clean rules list` to see why each location is considered safe.");
    }
}

/// `clean rules list`
pub fn list_rules() {
    let mut t = Table::new();
    t.load_preset(UTF8_FULL_CONDENSED);
    t.set_header(vec![
        "Rule",
        "Category",
        "Match",
        "Apply",
        "Min age",
        "Location",
        "Why it is safe",
    ]);
    for rule in rules::builtin_rules() {
        let base = rules::expand_env(&rule.base).unwrap_or_else(|| rule.base.clone());
        let apply = if rule.default_apply {
            "default"
        } else {
            "opt-in"
        };
        t.add_row(vec![
            Cell::new(&rule.id),
            Cell::new(rule.category.label()),
            Cell::new(format!("{:?}", rule.predicate).to_lowercase()),
            Cell::new(apply),
            Cell::new(format!("{}d", rule.min_age_days)),
            Cell::new(base),
            Cell::new(&rule.rationale),
        ]);
    }
    println!("{t}");
    println!("Match: glob = by pattern; zerobyte/brokenshortcut/emptydir = predicate.");
    println!("Apply: default rules run on `clean junk`; opt-in rules need `clean junk --all`.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use clean_core::rules::{JunkCategory, JunkFinding, JunkRule, MatchPredicate, RiskTier};
    use clean_core::types::FileRecord;

    // Synthetic reports: evaluating the real rule pack walks the whole
    // machine's temp/cache trees, which is slow and environment-dependent.
    fn rule(id: &str, default_apply: bool) -> JunkRule {
        JunkRule {
            id: id.into(),
            category: if default_apply {
                JunkCategory::Temp
            } else {
                JunkCategory::Trace
            },
            risk: RiskTier::Safe,
            rationale: "test".into(),
            base: "%TEMP%".into(),
            include: vec!["*".into()],
            min_age_days: 1,
            predicate: MatchPredicate::default(),
            default_apply,
        }
    }

    fn report(id: &str, default_apply: bool, sizes: &[u64]) -> RuleReport {
        let findings: Vec<JunkFinding> = sizes
            .iter()
            .enumerate()
            .map(|(i, &size)| JunkFinding {
                record: FileRecord {
                    id: i as u64,
                    path: format!("C:\\tmp\\{id}\\f{i}"),
                    name: format!("f{i}"),
                    ext: None,
                    size,
                    created: 0,
                    modified: 0,
                    accessed: 0,
                    is_dir: false,
                    attributes: 0,
                },
                rule_id: id.into(),
                category: JunkCategory::Temp,
                risk: RiskTier::Safe,
            })
            .collect();
        RuleReport {
            rule: rule(id, default_apply),
            base: format!("C:\\tmp\\{id}"),
            bytes: sizes.iter().sum(),
            findings,
        }
    }

    fn fixture() -> Vec<RuleReport> {
        vec![
            report("temp", true, &[100, 200]),
            report("empty-rule", true, &[]),
            report("browser-history", false, &[1000]),
        ]
    }

    #[test]
    fn data_free_rules_go_to_direct_removal_not_the_recycle_bin() {
        let mut empties = report("empty-folders", true, &[0, 0, 0]);
        empties.rule.predicate = MatchPredicate::EmptyDir;
        let reports = vec![report("temp", true, &[100]), empties];
        let t = targets_and_bases(&reports, false);
        assert_eq!(t.recycle.len(), 1);
        assert_eq!(t.empty.len(), 3);
        assert_eq!(t.bases.len(), 2);
    }

    #[test]
    fn json_counts_default_rules_and_parks_opt_in() {
        let v = to_json(&fixture(), false, true);
        assert_eq!(v["dry_run"], true);
        assert_eq!(v["total_files"], 2);
        assert_eq!(v["total_bytes"], 300);
        assert_eq!(v["optional_files_skipped"], 1);
        assert_eq!(v["optional_bytes_skipped"], 1000);
        let rows = v["rules"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "rules without findings are omitted");
        assert_eq!(rows[0]["id"], "temp");
        assert_eq!(rows[0]["selected"], true);
        assert_eq!(rows[0]["apply"], "default");
        assert_eq!(rows[0]["risk"], "safe");
        assert_eq!(rows[1]["id"], "browser-history");
        assert_eq!(rows[1]["selected"], false);
        assert_eq!(rows[1]["apply"], "opt-in");

        let t = targets_and_bases(&fixture(), false);
        assert_eq!(t.recycle.len(), 2);
        assert_eq!(t.bases.len(), 2, "one base per selected rule");
    }

    #[test]
    fn include_optional_selects_everything() {
        let v = to_json(&fixture(), true, false);
        assert_eq!(v["dry_run"], false);
        assert_eq!(v["total_files"], 3);
        assert_eq!(v["total_bytes"], 1300);
        assert_eq!(v["optional_files_skipped"], 0);
        assert!(v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["selected"] == true));
        let t = targets_and_bases(&fixture(), true);
        assert_eq!(t.recycle.len(), 3);
    }
}
