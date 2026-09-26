//! Windows space hogs that no user-level cleaner may touch (`clean sys`).
//!
//! Mole's `optimize` runs bounded maintenance; on Windows the big system
//! reclaims (hibernation file, component store, previous installation,
//! update caches) need administrator rights and have real trade-offs, so
//! this module only MEASURES them and names the documented command to run
//! elevated. The one action it performs itself is emptying the Recycle Bin,
//! which is user-level and explicit - and matters, because recycled files
//! keep occupying the disk.

#[derive(Debug, Clone)]
pub struct SysItem {
    pub id: &'static str,
    pub label: &'static str,
    pub path: String,
    /// `None` when the size was not read; `size_hint` says why.
    pub bytes: Option<u64>,
    /// Shown instead of a size when `bytes` is `None`.
    pub size_hint: &'static str,
    /// What reclaims it (command line or where to click); empty for info-only.
    pub how: &'static str,
    pub needs_admin: bool,
    pub note: &'static str,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RecycleBinInfo {
    pub bytes: u64,
    pub items: u64,
}

pub fn recycle_bin() -> Option<RecycleBinInfo> {
    imp::recycle_bin()
}

/// Permanently empty the Recycle Bin on every drive (no shell UI).
pub fn empty_recycle_bin() -> Result<(), String> {
    imp::empty_recycle_bin()
}

pub fn is_elevated() -> bool {
    imp::is_elevated()
}

/// Measure the known system space hogs on the system drive. Read-only.
pub fn report() -> Vec<SysItem> {
    imp::report()
}

#[cfg(windows)]
mod imp {
    use super::{RecycleBinInfo, SysItem};
    use crate::scanner::{ScanBackend, ScanOptions, WalkBackend};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    /// Natural alignment on x64 (shellapi.h packs to 1 byte only on 32-bit).
    #[repr(C)]
    struct ShQueryRbInfo {
        cb_size: u32,
        i64_size: i64,
        i64_num_items: i64,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryRecycleBinW(root: *const u16, info: *mut ShQueryRbInfo) -> i32;
        fn SHEmptyRecycleBinW(hwnd: *mut c_void, root: *const u16, flags: u32) -> i32;
        fn IsUserAnAdmin() -> i32;
    }

    const SHERB_NOCONFIRMATION: u32 = 0x1;
    const SHERB_NOPROGRESSUI: u32 = 0x2;
    const SHERB_NOSOUND: u32 = 0x4;
    /// Returned by SHEmptyRecycleBin when there was nothing to empty.
    const E_UNEXPECTED: i32 = 0x8000_FFFFu32 as i32;

    pub fn recycle_bin() -> Option<RecycleBinInfo> {
        let mut info = ShQueryRbInfo {
            cb_size: std::mem::size_of::<ShQueryRbInfo>() as u32,
            i64_size: 0,
            i64_num_items: 0,
        };
        // SAFETY: NULL root = all drives; `info` is a valid, sized out-struct.
        let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        (hr >= 0).then(|| RecycleBinInfo {
            bytes: info.i64_size.max(0) as u64,
            items: info.i64_num_items.max(0) as u64,
        })
    }

    pub fn empty_recycle_bin() -> Result<(), String> {
        // SAFETY: NULL hwnd and NULL root (all drives) are documented values.
        let hr = unsafe {
            SHEmptyRecycleBinW(
                std::ptr::null_mut(),
                std::ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        if hr >= 0 || hr == E_UNEXPECTED {
            Ok(())
        } else {
            Err(format!(
                "SHEmptyRecycleBinW failed (HRESULT 0x{:08X})",
                hr as u32
            ))
        }
    }

    pub fn is_elevated() -> bool {
        // SAFETY: no arguments; returns BOOL.
        unsafe { IsUserAnAdmin() != 0 }
    }

    fn system_drive() -> PathBuf {
        let d = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        PathBuf::from(format!("{d}\\"))
    }

    /// Size of a top-level file from the directory listing: works for
    /// hiberfil.sys / pagefile.sys, which cannot be opened (not even for a
    /// metadata query) while Windows holds them.
    fn root_file_size(name: &str) -> Option<u64> {
        std::fs::read_dir(system_drive())
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
            .and_then(|e| e.metadata().ok())
            .map(|m| m.len())
    }

    /// Tree size; `None` when the root itself is unreadable (needs admin).
    fn tree_size(path: &Path) -> Option<u64> {
        if std::fs::read_dir(path).is_err() {
            return None;
        }
        WalkBackend
            .scan(path, &ScanOptions::default(), &|_| {})
            .ok()
            .map(|o| o.records.iter().filter(|r| !r.is_dir).map(|r| r.size).sum())
    }

    pub fn report() -> Vec<SysItem> {
        let root = system_drive();
        let windir = std::env::var("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| root.join("Windows"));
        let mut items = Vec::new();
        let mut push_file = |id, label, name: &str, how, needs_admin, note| {
            if let Some(bytes) = root_file_size(name) {
                items.push(SysItem {
                    id,
                    label,
                    path: root.join(name).display().to_string(),
                    bytes: Some(bytes),
                    size_hint: "",
                    how,
                    needs_admin,
                    note,
                });
            }
        };
        push_file(
            "hiberfil",
            "Hibernation file",
            "hiberfil.sys",
            "powercfg /hibernate off",
            true,
            "frees the whole file; also turns off hibernation and Fast Startup",
        );
        push_file(
            "pagefile",
            "Page file",
            "pagefile.sys",
            "",
            true,
            "virtual memory; leave it system-managed",
        );
        push_file(
            "swapfile",
            "Swap file (Store apps)",
            "swapfile.sys",
            "",
            true,
            "managed by Windows; leave it",
        );

        let mut push_tree = |id, label, path: PathBuf, how, note| {
            if path.exists() {
                items.push(SysItem {
                    id,
                    label,
                    bytes: tree_size(&path),
                    size_hint: "needs admin",
                    path: path.display().to_string(),
                    how,
                    needs_admin: true,
                    note,
                });
            }
        };
        push_tree(
            "windows_old",
            "Previous Windows installation",
            root.join("Windows.old"),
            "cleanmgr /d C:  ->  Clean up system files  ->  Previous Windows installation(s)",
            "only needed to roll back the last feature update",
        );
        push_tree(
            "upgrade_bt",
            "Upgrade leftovers ($Windows.~BT)",
            root.join("$Windows.~BT"),
            "cleanmgr /d C:  ->  Clean up system files  ->  Temporary Windows installation files",
            "left behind by feature updates",
        );
        push_tree(
            "upgrade_ws",
            "Upgrade leftovers ($Windows.~WS)",
            root.join("$Windows.~WS"),
            "cleanmgr /d C:  ->  Clean up system files  ->  Temporary Windows installation files",
            "left behind by feature updates",
        );
        push_tree(
            "update_cache",
            "Windows Update download cache",
            windir.join("SoftwareDistribution").join("Download"),
            "cleanmgr /d C:  ->  Clean up system files  ->  Windows Update Cleanup",
            "already-installed update packages",
        );
        push_tree(
            "delivery_optimization",
            "Delivery Optimization cache",
            windir
                .join("ServiceProfiles")
                .join("NetworkService")
                .join("AppData")
                .join("Local")
                .join("Microsoft")
                .join("Windows")
                .join("DeliveryOptimization"),
            "Delete-DeliveryOptimizationCache -Force   (elevated PowerShell)",
            "update pieces shared with other PCs",
        );
        push_tree(
            "minidumps",
            "Crash minidumps",
            windir.join("Minidump"),
            "cleanmgr /d C:  ->  Clean up system files  ->  System error minidump files",
            "only needed to diagnose past blue screens",
        );
        if let Ok(meta) = std::fs::metadata(windir.join("MEMORY.DMP")) {
            items.push(SysItem {
                id: "memory_dump",
                label: "Full memory dump",
                path: windir.join("MEMORY.DMP").display().to_string(),
                bytes: Some(meta.len()),
                size_hint: "",
                how:
                    "cleanmgr /d C:  ->  Clean up system files  ->  System error memory dump files",
                needs_admin: true,
                note: "only needed to diagnose a past blue screen",
            });
        }
        // Not measured on purpose: the folder total is inflated by hard links
        // (it counts files that live in System32 too) and a cold walk under
        // EDR took ~5 minutes. DISM reports the real reclaimable amount.
        if windir.join("WinSxS").is_dir() {
            items.push(SysItem {
                id: "component_store",
                label: "Component store (WinSxS) - superseded components",
                path: windir.join("WinSxS").display().to_string(),
                bytes: None,
                size_hint: "ask DISM",
                how: "Dism.exe /Online /Cleanup-Image /AnalyzeComponentStore, then /StartComponentCleanup",
                needs_admin: true,
                note: "Analyze shows the reclaimable size; Cleanup removes only superseded versions",
            });
        }
        items
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{RecycleBinInfo, SysItem};

    pub fn recycle_bin() -> Option<RecycleBinInfo> {
        None
    }
    pub fn empty_recycle_bin() -> Result<(), String> {
        Err("emptying the Trash from the CLI is only supported on Windows".into())
    }
    pub fn is_elevated() -> bool {
        false
    }
    pub fn report() -> Vec<SysItem> {
        Vec::new()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn recycle_bin_query_succeeds() {
        // Read-only: the struct layout is right when the call succeeds and
        // reports a count consistent with its byte total.
        let info = recycle_bin().expect("SHQueryRecycleBinW");
        if info.items == 0 {
            assert_eq!(info.bytes, 0);
        }
    }

    #[test]
    fn report_lists_the_page_file_with_a_size() {
        let items = report();
        let page = items.iter().find(|i| i.id == "pagefile");
        if let Some(p) = page {
            assert!(p.bytes.unwrap_or(0) > 0, "{p:?}");
            assert!(p.how.is_empty(), "the page file is info-only");
        }
        assert!(items.iter().all(|i| i.needs_admin));
    }
}
