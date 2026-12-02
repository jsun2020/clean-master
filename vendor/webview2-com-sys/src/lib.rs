//! Patched copy of webview2-com-sys 0.38.2.
//!
//! The only change vs upstream: `link_webview2!` no longer emits an
//! `extern` block bound to `WebView2Loader.dll` at link time. Instead each
//! exported function is a small wrapper that resolves its symbol at run time
//! from an EMBEDDED copy of the loader DLL (see `embedded_loader`).

mod embedded_loader {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    #[cfg(target_arch = "x86_64")]
    static DLL: &[u8] = include_bytes!("../x64/WebView2Loader.dll");
    #[cfg(target_arch = "x86")]
    static DLL: &[u8] = include_bytes!("../x86/WebView2Loader.dll");
    #[cfg(target_arch = "aarch64")]
    static DLL: &[u8] = include_bytes!("../arm64/WebView2Loader.dll");

    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Extract the DLL to a content-addressed temp path (idempotent, safe for
    /// several concurrent instances) and return the full path.
    fn extract() -> std::io::Result<std::path::PathBuf> {
        // Cheap content tag: length + FNV-1a over the bytes.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in DLL {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        let dir = std::env::temp_dir().join(format!("clean-master-wv2-{:016x}", h));
        let path = dir.join("WebView2Loader.dll");
        if let Ok(m) = std::fs::metadata(&path) {
            if m.len() == DLL.len() as u64 {
                return Ok(path);
            }
        }
        std::fs::create_dir_all(&dir)?;
        // Write to a unique temp name, then rename: never leaves a half file.
        let tmp = dir.join(format!("part-{}.tmp", std::process::id()));
        std::fs::write(&tmp, DLL)?;
        if std::fs::rename(&tmp, &path).is_err() {
            // Another instance won the race (target may be locked by it).
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(path)
    }

    fn module() -> usize {
        static MODULE: OnceLock<usize> = OnceLock::new();
        *MODULE.get_or_init(|| match extract() {
            Ok(p) => unsafe { LoadLibraryW(wide(p.as_os_str()).as_ptr()) as usize },
            Err(_) => 0,
        })
    }

    /// `name` must be NUL-terminated. Returns 0 when the DLL or symbol is missing.
    pub fn symbol(name: &'static str) -> usize {
        let m = module();
        if m == 0 {
            return 0;
        }
        unsafe { GetProcAddress(m as *mut c_void, name.as_ptr()) as usize }
    }
}

#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    dead_code,
    clippy::all
)]
pub mod Microsoft {
    pub mod Web {
        pub mod WebView2 {
            pub mod Win32 {
                mod windows_link {
                    macro_rules! link_webview2 {
                        ($library:literal $abi:literal fn $name:ident($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty) => {
                            #[allow(clippy::too_many_arguments)]
                            pub unsafe fn $name($($arg: $ty),*) -> $ret {
                                static PTR: ::std::sync::OnceLock<usize> = ::std::sync::OnceLock::new();
                                let p = *PTR.get_or_init(|| {
                                    $crate::embedded_symbol(concat!(stringify!($name), "\0"))
                                });
                                if p == 0 {
                                    // ERROR_MOD_NOT_FOUND as HRESULT: loader DLL unavailable.
                                    return windows_core::HRESULT(0x8007007E_u32 as i32);
                                }
                                let f: unsafe extern $abi fn($($ty),*) -> $ret =
                                    ::std::mem::transmute(p);
                                f($($arg),*)
                            }
                        }
                    }

                    pub(crate) use link_webview2 as link;
                }

                include!("bindings.rs");
            }
        }
    }
}

#[doc(hidden)]
pub fn embedded_symbol(name: &'static str) -> usize {
    embedded_loader::symbol(name)
}

pub mod declared_interfaces;
