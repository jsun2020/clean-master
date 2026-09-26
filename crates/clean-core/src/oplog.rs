//! Operations history (`clean history`), after Mole's operations log: one
//! JSON line per apply in `<data_dir>/operations.log`, newest last. Set
//! `CLEAN_NO_OPLOG=1` to disable. Logging never fails an apply.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpRecord {
    pub at_unix: i64,
    /// e.g. "junk", "dev", "caches", "installers", "dupes", "sys --empty-recycle-bin"
    pub command: String,
    pub deleted: usize,
    pub bytes: u64,
    pub failed: usize,
    pub skipped: usize,
    pub manifest: Option<String>,
    pub free_before: Option<u64>,
    pub free_after: Option<u64>,
}

pub fn log_path() -> PathBuf {
    crate::safety::data_dir().join("operations.log")
}

fn disabled() -> bool {
    std::env::var("CLEAN_NO_OPLOG")
        .map(|v| v == "1")
        .unwrap_or(false)
}

/// Append one record to `path`.
pub fn append_to(path: &Path, rec: &OpRecord) -> std::io::Result<()> {
    let line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")
}

/// Append to the shared log unless disabled. Errors are swallowed on
/// purpose: a full disk must not turn a successful cleanup into a failure.
pub fn append(rec: &OpRecord) {
    if !disabled() {
        let _ = append_to(&log_path(), rec);
    }
}

/// The newest `limit` records from `path`, newest first. Unparseable lines
/// (a torn write, a future format) are skipped.
pub fn read_from(path: &Path, limit: usize) -> Vec<OpRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str(l).ok())
        .take(limit)
        .collect()
}

pub fn read(limit: usize) -> Vec<OpRecord> {
    read_from(&log_path(), limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(cmd: &str, at: i64) -> OpRecord {
        OpRecord {
            at_unix: at,
            command: cmd.into(),
            deleted: 3,
            bytes: 4096,
            failed: 0,
            skipped: 1,
            manifest: None,
            free_before: Some(10),
            free_after: Some(20),
        }
    }

    #[test]
    fn append_and_read_newest_first_skipping_torn_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("operations.log");
        append_to(&log, &rec("junk", 1)).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"{\"torn\": \n")
            .unwrap();
        append_to(&log, &rec("dev", 2)).unwrap();
        append_to(&log, &rec("caches", 3)).unwrap();

        let all = read_from(&log, 10);
        assert_eq!(
            all.iter().map(|r| r.command.as_str()).collect::<Vec<_>>(),
            vec!["caches", "dev", "junk"]
        );
        assert_eq!(read_from(&log, 1)[0], rec("caches", 3));
        assert!(read_from(&dir.path().join("missing.log"), 5).is_empty());
    }
}
