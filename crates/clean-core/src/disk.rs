//! Volume-level facts: free space for the before/after summary every apply
//! prints ("Free space: 6.6 GiB -> 21.3 GiB (+14.7 GiB)").

use std::path::Path;

/// Bytes available to the current user on the volume holding `path`, or
/// `None` when the platform call fails (the summary is then omitted).
pub fn free_space(path: &Path) -> Option<u64> {
    imp::free_space(path)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    pub fn free_space(path: &Path) -> Option<u64> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated and outlives the call; the three
        // out-pointers reference live u64 locals.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        (ok != 0).then_some(avail)
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    /// `df -Pk` is POSIX and present on every macOS; avoids a libc dependency.
    pub fn free_space(path: &Path) -> Option<u64> {
        let out = std::process::Command::new("df")
            .arg("-Pk")
            .arg(path)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().nth(1)?;
        let avail_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
        Some(avail_kb * 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_of_temp_dir_is_known_and_positive() {
        let free = free_space(&std::env::temp_dir()).expect("free space");
        assert!(free > 0);
    }

    #[test]
    fn free_space_of_missing_path_is_none() {
        let p = std::env::temp_dir()
            .join("clean-no-such-dir-8f3a1c")
            .join("x");
        // Windows resolves the volume from the path root even for missing
        // leaves, so only assert "does not panic" there.
        let v = free_space(&p);
        if cfg!(not(windows)) {
            assert!(v.is_none());
        }
    }
}
