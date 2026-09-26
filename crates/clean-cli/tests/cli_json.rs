//! End-to-end tests of the `--json` contract against the real `clean` binary.
//! An automated operator (the Clean Master skill) drives these commands and
//! parses stdout, so the shape asserted here is a public interface.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// Every invocation gets a throwaway data dir: undo manifests, the
/// operations log and the whitelist must never land in (or be read from)
/// the real user's %LOCALAPPDATA%\CleanMaster.
fn clean() -> Command {
    let data = std::env::temp_dir().join("clean-cli-test-data");
    let mut c = Command::new(env!("CARGO_BIN_EXE_clean"));
    c.env("LOCALAPPDATA", &data)
        .env("HOME", &data)
        .env("CLEAN_NO_OPLOG", "1");
    c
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
    assert_eq!(v["scope"], "targets", "exact paths need no rescan");
    assert_eq!(v["apply"]["requested"], 1);
    assert_eq!(v["apply"]["deleted"], 1);
    assert_eq!(v["apply"]["permanent_bytes"], 4096);
    assert_eq!(v["apply"]["failed"].as_array().unwrap().len(), 0);
    assert!(v["apply"]["free_after"].is_u64());
    assert!(!nm.exists(), "artifact removed from disk");
    assert!(
        proj.join("package.json").is_file(),
        "project itself untouched"
    );
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn dev_apply_skips_folders_with_git_tracked_files() {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path().join("legacy");
    write(&proj.join("App.csproj"), 10, b'<');
    let bin = proj.join("bin");
    write(&bin.join("vendored.dll"), 300, 1);
    if !git(dir.path(), &["init", "-q"]) {
        eprintln!("git not available; skipping");
        return;
    }
    git(dir.path(), &["config", "user.email", "t@example.com"]);
    git(dir.path(), &["config", "user.name", "t"]);
    assert!(git(dir.path(), &["add", "."]));
    assert!(git(dir.path(), &["commit", "-q", "-m", "vendored dll"]));

    let (ok, v, _) = run_json(clean().args([
        "dev",
        dir.path().to_str().unwrap(),
        "--apply",
        "--permanent",
        "--yes",
        "--json",
        "--delete",
        bin.to_str().unwrap(),
    ]));
    assert!(ok);
    assert_eq!(v["apply"]["deleted"], 0);
    let skipped = v["apply"]["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0]["reason"]
        .as_str()
        .unwrap()
        .contains("tracked by Git"));
    assert!(bin.join("vendored.dll").is_file(), "tracked file untouched");
}

#[test]
fn dev_permanent_and_recycle_are_mutually_exclusive() {
    // The >50k-file guard's arithmetic is unit-tested in dev_cmd; here the
    // parser must reject asking for both modes at once.
    let dir = tempfile::tempdir().unwrap();
    let out = clean()
        .args([
            "dev",
            dir.path().to_str().unwrap(),
            "--apply",
            "--yes",
            "--permanent",
            "--recycle",
            "--delete",
            "x",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be used with"));
}

/// Point every profile variable the cache catalog reads at a temp dir, so
/// the real machine's caches are never touched by the test.
#[cfg(windows)]
fn sandboxed_profile(cmd: &mut Command, root: &Path) {
    cmd.env("LOCALAPPDATA", root.join("Local"))
        .env("APPDATA", root.join("Roaming"))
        .env("USERPROFILE", root.join("home"));
}

#[test]
fn whitelisted_artifacts_are_skipped_and_history_records_the_apply() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(data.join("CleanMaster")).unwrap();
    let proj = dir.path().join("keepme");
    write(&proj.join("package.json"), 10, b'{');
    let nm = proj.join("node_modules");
    write(&nm.join("x.js"), 100, 1);
    let other = dir.path().join("other");
    write(&other.join("package.json"), 10, b'{');
    write(&other.join("node_modules").join("y.js"), 50, 1);

    let mut wl = clean();
    wl.args(["whitelist", "--add", proj.to_str().unwrap()])
        .env("LOCALAPPDATA", &data)
        .env("HOME", &data);
    assert!(wl.output().unwrap().status.success());

    let mut apply = clean();
    apply
        .args([
            "dev",
            dir.path().to_str().unwrap(),
            "--apply",
            "--yes",
            "--permanent",
            "--json",
        ])
        .args(["--delete", nm.to_str().unwrap()])
        .args(["--delete", other.join("node_modules").to_str().unwrap()])
        .env("LOCALAPPDATA", &data)
        .env("HOME", &data)
        .env_remove("CLEAN_NO_OPLOG");
    let (ok, v, _) = run_json(&mut apply);
    assert!(ok);
    assert_eq!(v["apply"]["deleted"], 1);
    assert_eq!(v["apply"]["skipped"][0]["reason"], "whitelisted");
    assert!(nm.join("x.js").is_file(), "whitelisted artifact untouched");
    assert!(!other.join("node_modules").exists());

    let mut hist = clean();
    hist.args(["history", "--json"])
        .env("LOCALAPPDATA", &data)
        .env("HOME", &data);
    let (ok, v, _) = run_json(&mut hist);
    assert!(ok);
    let ops = v["operations"].as_array().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["command"], "dev");
    assert_eq!(ops[0]["deleted"], 1);
    assert_eq!(ops[0]["skipped"], 1);
}

#[cfg(windows)]
#[test]
fn caches_only_cleans_the_named_cache_and_keeps_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let gyp = dir.path().join("Local").join("node-gyp").join("Cache");
    write(&gyp.join("20.11.0").join("include").join("node.h"), 3000, 1);
    let ts = dir
        .path()
        .join("Local")
        .join("Microsoft")
        .join("TypeScript");
    write(&ts.join("5.4").join("typings.json"), 200, 2);

    let mut dry = clean();
    dry.args(["caches", "--json"]);
    sandboxed_profile(&mut dry, dir.path());
    let (ok, v, _) = run_json(&mut dry);
    assert!(ok);
    let ids: Vec<&str> = v["caches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"node_gyp") && ids.contains(&"typescript"),
        "{ids:?}"
    );
    assert!(gyp.join("20.11.0").exists(), "dry run touches nothing");

    let mut apply = clean();
    apply.args(["caches", "--apply", "--yes", "--json", "--only", "node_gyp"]);
    sandboxed_profile(&mut apply, dir.path());
    let (ok, v, _) = run_json(&mut apply);
    assert!(ok);
    let results = v["apply"]["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"], "node_gyp");
    assert_eq!(results[0]["status"], "cleaned");
    assert_eq!(results[0]["reclaimed"], 3000);
    assert!(gyp.is_dir(), "cache folder itself is kept");
    assert!(!gyp.join("20.11.0").exists(), "contents removed");
    assert!(
        ts.join("5.4").join("typings.json").is_file(),
        "unselected cache untouched"
    );
    let manifest = v["apply"]["manifest"].as_str().unwrap();
    assert!(manifest.starts_with(dir.path().join("Local").to_str().unwrap()));
}

#[test]
fn caches_rejects_unknown_ids() {
    let out = clean()
        .args(["caches", "--only", "not-a-cache"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown cache id"));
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
