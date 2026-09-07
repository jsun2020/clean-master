//! End-to-end tests of the `--json` contract against the real `clean` binary.
//! An automated operator (the Clean Master skill) drives these commands and
//! parses stdout, so the shape asserted here is a public interface.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn clean() -> Command {
    Command::new(env!("CARGO_BIN_EXE_clean"))
}

fn run_json(cmd: &mut Command) -> (bool, Value, String) {
    let out = cmd.output().expect("spawn clean");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let v = serde_json::from_str::<Value>(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{stdout}\nstderr:\n{stderr}"));
    (out.status.success(), v, stderr)
}

fn write(path: &Path, bytes: usize, fill: u8) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![fill; bytes]).unwrap();
}

#[test]
fn scan_then_analyze_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    write(&root.join("big.iso"), 5000, 1);
    write(&root.join("logs").join("a.log"), 1000, 2);
    write(&root.join("logs").join("b.log"), 500, 3);
    let session = dir.path().join("session.json");

    let (ok, v, _) = run_json(clean().args([
        "scan",
        root.to_str().unwrap(),
        "--json",
        "-o",
        session.to_str().unwrap(),
    ]));
    assert!(ok);
    assert_eq!(v["files"], 3);
    assert_eq!(v["total_bytes"], 6500);
    assert!(v["elapsed_secs"].is_number());
    assert!(session.is_file(), "session file written");

    let (ok, v, _) = run_json(clean().args([
        "analyze",
        "--json",
        "-s",
        session.to_str().unwrap(),
        "--top",
        "2",
    ]));
    assert!(ok);
    assert_eq!(v["top_files"].as_array().unwrap().len(), 2);
    assert_eq!(v["top_files"][0]["bytes"], 5000);
    assert_eq!(v["top_dirs"][0]["files"], 2);
    assert!(v["by_extension"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["ext"] == "log" && e["count"] == 2));
    assert!(v["by_age"].is_array());
}

#[test]
fn dev_json_lists_and_deletes_by_path() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path().join("proj");
    write(&proj.join("package.json"), 20, b'{');
    let nm = proj.join("node_modules");
    write(&nm.join("dep").join("index.js"), 4096, b'x');

    let (ok, v, _) = run_json(clean().args(["dev", dir.path().to_str().unwrap(), "--json"]));
    assert!(ok);
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["project_count"], 1);
    assert_eq!(v["artifact_count"], 1);
    let art = &v["projects"][0]["artifacts"][0];
    assert_eq!(art["kind"], "node_modules");
    assert_eq!(art["bytes"], 4096);
    let path = art["path"].as_str().unwrap().to_string();
    assert!(nm.is_dir(), "dry run must not delete");

    // Unknown path is rejected before anything is touched.
    let out = clean()
        .args([
            "dev",
            dir.path().to_str().unwrap(),
            "--apply",
            "--yes",
            "--json",
            "--delete",
            dir.path().join("not-an-artifact").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not an artifact"));
    assert!(nm.is_dir());

    let (ok, v, _) = run_json(clean().args([
        "dev",
        dir.path().to_str().unwrap(),
        "--apply",
        "--permanent",
        "--yes",
        "--json",
        "--delete",
        &path,
    ]));
    assert!(ok);
    assert_eq!(v["dry_run"], false);
    assert_eq!(v["aborted"], false);
    assert_eq!(v["apply"]["requested"], 1);
    assert_eq!(v["apply"]["deleted"], 1);
    assert_eq!(v["apply"]["failed"].as_array().unwrap().len(), 0);
    assert!(!nm.exists(), "artifact removed from disk");
    assert!(
        proj.join("package.json").is_file(),
        "project itself untouched"
    );
}

#[test]
fn json_apply_without_yes_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let out = clean()
        .args(["dev", dir.path().to_str().unwrap(), "--apply", "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("requires --yes"));
}

#[test]
fn dupes_json_reports_groups() {
    let dir = tempfile::tempdir().unwrap();
    let body = 2 * 1024 * 1024; // above the default 1 MiB floor
    write(&dir.path().join("keep").join("photo.raw"), body, 9);
    write(&dir.path().join("copy").join("photo (1).raw"), body, 9);
    write(&dir.path().join("unique.raw"), body, 4);

    let (ok, v, _) = run_json(clean().args(["dupes", dir.path().to_str().unwrap(), "--json"]));
    assert!(ok);
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["group_count"], 1);
    assert_eq!(v["redundant_files"], 1);
    assert_eq!(v["reclaimable_bytes"], body);
    assert_eq!(v["groups"][0]["delete"].as_array().unwrap().len(), 1);
}

#[test]
fn junk_json_dry_run_parses() {
    // Read-only against the real machine; only the shape is asserted.
    let (ok, v, _) = run_json(clean().args(["junk", "--json"]));
    assert!(ok);
    assert_eq!(v["dry_run"], true);
    assert!(v["rules"].is_array());
    assert!(v["total_bytes"].is_u64());
}
