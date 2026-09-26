//! User whitelist (`clean whitelist`), after Mole's `--whitelist`: paths and
//! globs that every destructive command must leave alone, in
//! `<data_dir>/whitelist.txt`. One entry per line, `#` starts a comment.
//!
//! * a plain path protects itself and everything below it
//!   (`C:\Users\me\project\keep-this\node_modules`);
//! * an entry with `*`, `?` or `[` is a glob over the full path
//!   (`**\important-cache\**`).
//!
//! Matching is case-insensitive with either slash on Windows.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Whitelist {
    prefixes: Vec<String>,
    globs: Option<GlobSet>,
    pub entries: Vec<String>,
}

pub fn file_path() -> PathBuf {
    crate::safety::data_dir().join("whitelist.txt")
}

fn norm(p: &str) -> String {
    let s = p.replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

impl Whitelist {
    pub fn parse(text: &str) -> Whitelist {
        let entries: Vec<String> = text
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect();
        let mut prefixes = Vec::new();
        let mut builder = GlobSetBuilder::new();
        let mut any_glob = false;
        for e in &entries {
            if e.contains(['*', '?', '[']) {
                if let Ok(g) = GlobBuilder::new(&norm(e))
                    .case_insensitive(cfg!(windows))
                    .literal_separator(true)
                    .build()
                {
                    builder.add(g);
                    any_glob = true;
                }
            } else {
                prefixes.push(norm(e));
            }
        }
        Whitelist {
            prefixes,
            globs: any_glob.then(|| builder.build().ok()).flatten(),
            entries,
        }
    }

    pub fn load_from(path: &Path) -> Whitelist {
        std::fs::read_to_string(path)
            .map(|t| Whitelist::parse(&t))
            .unwrap_or_default()
    }

    pub fn load() -> Whitelist {
        Self::load_from(&file_path())
    }

    /// True when `path` (or an ancestor) is whitelisted.
    pub fn protects(&self, path: &str) -> bool {
        let p = norm(path);
        self.prefixes
            .iter()
            .any(|pre| p == *pre || p.starts_with(&format!("{pre}/")))
            || self.globs.as_ref().is_some_and(|g| g.is_match(&p))
    }
}

/// Add or remove one entry in `path`, preserving comments and order.
pub fn edit(path: &Path, add: Option<&str>, remove: Option<&str>) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| {
        "# Clean Master whitelist: one path or glob per line.\n\
         # Paths protect themselves and everything below them.\n"
            .to_string()
    });
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some(r) = remove {
        lines.retain(|l| norm(l.trim()) != norm(r));
    }
    if let Some(a) = add {
        if !lines.iter().any(|l| norm(l.trim()) == norm(a)) {
            lines.push(a.to_string());
        }
    }
    std::fs::write(path, lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_protect_their_subtree_and_globs_match_anywhere() {
        let w = Whitelist::parse(
            "# comment\n\
             C:\\Users\\me\\keep\n\
             \n\
             **/important-cache/**\n",
        );
        assert_eq!(w.entries.len(), 2);
        let keep = if cfg!(windows) {
            "c:/users/ME/keep/node_modules"
        } else {
            "C:/Users/me/keep/node_modules"
        };
        assert!(w.protects(keep));
        assert!(w.protects("C:\\Users\\me\\keep"));
        assert!(
            !w.protects("C:\\Users\\me\\keeper\\node_modules"),
            "prefix is per component"
        );
        assert!(w.protects("D:\\x\\important-cache\\blob"));
        assert!(!w.protects("D:\\x\\other\\blob"));
    }

    #[test]
    fn edit_adds_once_and_removes_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("whitelist.txt");
        edit(&f, Some("C:\\A\\b"), None).unwrap();
        edit(&f, Some("C:\\A\\b"), None).unwrap();
        let w = Whitelist::load_from(&f);
        assert_eq!(w.entries, vec!["C:\\A\\b".to_string()]);
        let gone = if cfg!(windows) { "c:/a/B" } else { "C:\\A\\b" };
        edit(&f, None, Some(gone)).unwrap();
        assert!(Whitelist::load_from(&f).entries.is_empty());
        assert!(std::fs::read_to_string(&f)
            .unwrap()
            .starts_with("# Clean Master whitelist"));
    }
}
