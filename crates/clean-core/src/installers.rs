//! Leftover installer files (`clean installers`), after Mole's `mo installer`:
//! setup packages and disk images that were downloaded, run once, and forgotten.
//! Only Downloads and Desktop are searched, a few levels deep; matches are user
//! files, so callers recycle them (undoable) rather than delete.

use std::path::{Path, PathBuf};

/// Levels below each search root that are examined.
const MAX_DEPTH: usize = 3;

#[derive(Debug, Clone)]
pub struct InstallerFile {
    pub path: String,
    pub bytes: u64,
    pub modified_unix: i64,
    /// "msi", "iso", "setup exe", ...
    pub kind: String,
    /// "Downloads" or "Desktop".
    pub location: String,
}

/// Search roots with a display label, existing ones only.
pub fn roots() -> Vec<(String, PathBuf)> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let Some(home) = home.map(PathBuf::from) else {
        return Vec::new();
    };
    let mut out = vec![
        ("Downloads".to_string(), home.join("Downloads")),
        ("Desktop".to_string(), home.join("Desktop")),
    ];
    // OneDrive folder backup moves Desktop under the OneDrive root.
    if let Some(od) = std::env::var_os("OneDrive").map(PathBuf::from) {
        out.push(("Desktop".to_string(), od.join("Desktop")));
    }
    out.into_iter().filter(|(_, p)| p.is_dir()).collect()
}

/// Classify a file name; `None` when it is not an installer.
pub fn classify_name(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let (stem, ext) = match lower.rsplit_once('.') {
        Some((s, e)) => (s, e),
        None => return None,
    };
    let package = match ext {
        "msi" => Some("msi"),
        "msix" | "msixbundle" => Some("msix"),
        "appx" | "appxbundle" => Some("appx"),
        "iso" => Some("disk image (iso)"),
        "dmg" => Some("disk image (dmg)"),
        "pkg" | "mpkg" => Some("pkg"),
        "xip" => Some("xip"),
        _ => None,
    };
    if package.is_some() {
        return package;
    }
    // Executables and archives only count when the name says "installer";
    // a portable tool such as `putty.exe` must never be listed.
    let installer_word = ["setup", "install", "installer", "update"]
        .iter()
        .any(|w| stem.contains(w));
    let arch_word = [
        "x64", "x86", "amd64", "win64", "win32", "arm64", "64bit", "32bit", "64-bit", "32-bit",
    ]
    .iter()
    .any(|w| stem.contains(w));
    match ext {
        "exe" if installer_word || arch_word => Some("setup exe"),
        "zip" if installer_word => Some("installer zip"),
        _ => None,
    }
}

fn walk(dir: &Path, depth: usize, location: &str, out: &mut Vec<InstallerFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                walk(&entry.path(), depth + 1, location, out);
            }
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(kind) = classify_name(&name) else {
            continue;
        };
        // DirEntry::metadata comes from the directory enumeration on Windows
        // (no per-file open; LL-021).
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        out.push(InstallerFile {
            path: entry.path().display().to_string(),
            bytes: meta.len(),
            modified_unix: crate::types::systime_to_unix(meta.modified()),
            kind: kind.to_string(),
            location: location.to_string(),
        });
    }
}

/// Installer files under `roots` last modified more than `older_than_days`
/// ago, biggest first. Read-only.
pub fn find(
    roots: &[(String, PathBuf)],
    older_than_days: u32,
    now_unix: i64,
) -> Vec<InstallerFile> {
    let mut out = Vec::new();
    for (label, root) in roots {
        walk(root, 1, label, &mut out);
    }
    let cutoff = now_unix - i64::from(older_than_days) * 86_400;
    out.retain(|f| f.modified_unix <= cutoff);
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    // The same folder can be reachable twice (Desktop and OneDrive\Desktop).
    out.dedup_by(|a, b| a.path.eq_ignore_ascii_case(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_classified_conservatively() {
        assert_eq!(classify_name("Git-2.45.1-64-bit.exe"), Some("setup exe"));
        assert_eq!(
            classify_name("mytool-1.2.exe"),
            None,
            "version alone is not enough"
        );
        assert_eq!(classify_name("python-3.12.4-amd64.exe"), Some("setup exe"));
        assert_eq!(
            classify_name("VSCodeUserSetup-x64-1.90.exe"),
            Some("setup exe")
        );
        assert_eq!(classify_name("node-v20.14.0-x64.MSI"), Some("msi"));
        assert_eq!(classify_name("Win11_23H2.iso"), Some("disk image (iso)"));
        assert_eq!(classify_name("putty.exe"), None, "portable tool");
        assert_eq!(classify_name("driver_installer.zip"), Some("installer zip"));
        assert_eq!(classify_name("photos-2024.zip"), None);
        assert_eq!(classify_name("README"), None);
    }

    #[test]
    fn find_filters_by_age_and_depth_and_sorts_by_size() {
        let dir = tempfile::tempdir().unwrap();
        let dl = dir.path().join("Downloads");
        std::fs::create_dir_all(dl.join("a").join("b").join("c").join("d")).unwrap();
        std::fs::write(dl.join("big-setup.exe"), vec![0u8; 3000]).unwrap();
        std::fs::write(dl.join("a").join("tool.msi"), vec![0u8; 1000]).unwrap();
        std::fs::write(dl.join("notes.txt"), b"x").unwrap();
        // Depth 5: beyond MAX_DEPTH, never listed.
        std::fs::write(
            dl.join("a").join("b").join("c").join("d").join("deep.msi"),
            vec![0u8; 9000],
        )
        .unwrap();
        let roots = vec![("Downloads".to_string(), dl.clone())];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        let all = find(&roots, 0, now + 10);
        let names: Vec<&str> = all
            .iter()
            .map(|f| Path::new(&f.path).file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, vec!["big-setup.exe", "tool.msi"]);
        assert_eq!(all[0].location, "Downloads");
        // Everything was just written: a 7-day filter hides it all.
        assert!(find(&roots, 7, now).is_empty());
    }
}
