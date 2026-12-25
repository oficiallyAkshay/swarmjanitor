//! Port of the finding half of `src/worktrees-find.mjs` and of `src/walk.mjs`: which folders hold a git repository,
//! which hold none (a possible plain copy), and which folders of the scratch root group sessions. Finding only: the
//! judge decides. An unreadable folder has no entries and is skipped, as in Node.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Where `find_code_repos` looked and what it found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodeRepos {
    /// Folders with a `.git` directory (never a worktree's `.git` file).
    pub found: Vec<String>,
    /// Folders with no `.git` that sit inside no checkout: each a possible plain copy.
    pub plain: Vec<String>,
    /// A root that is missing, a link or no folder, named with the reason.
    pub refused: Vec<String>,
}

/// The names of the folders in `dir` (a link is no folder), `[]` when it cannot be read. Order is the system's.
fn subfolders(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        if ent.file_type().is_ok_and(|t| t.is_dir()) {
            if let Some(name) = ent.file_name().to_str() {
                out.push((name.to_string(), ent.path()));
            }
        }
    }
    out
}

/// Git repositories up to two levels under each root, and the folders there that hold no `.git` and are inside no
/// checkout. A name that starts with a dot and `node_modules` are skipped.
pub fn find_code_repos(roots: &[String]) -> CodeRepos {
    let mut res = CodeRepos::default();
    let mut checkouts: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        match fs::symlink_metadata(root) {
            Err(_) => res.refused.push(format!("{root} (missing)")),
            Ok(m) if m.file_type().is_symlink() => res.refused.push(format!("{root} (a link)")),
            Ok(m) if !m.is_dir() => res.refused.push(format!("{root} (not a folder)")),
            Ok(_) => walk(Path::new(root), 1, &mut res, &mut checkouts),
        }
    }
    res
}

fn walk(dir: &Path, depth: u32, res: &mut CodeRepos, checkouts: &mut HashSet<PathBuf>) {
    for (name, path) in subfolders(dir) {
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let dot_git = fs::symlink_metadata(path.join(".git")).ok();
        if dot_git.as_ref().is_some_and(|m| m.is_dir()) {
            res.found.push(path.to_string_lossy().into_owned());
            continue;
        }
        if dot_git.is_some() {
            checkouts.insert(path.clone());
        }
        if path.parent().is_some_and(|p| checkouts.contains(p)) {
            checkouts.insert(path.clone());
        } else if dot_git.is_none() {
            res.plain.push(path.to_string_lossy().into_owned());
        }
        if depth < 2 {
            walk(&path, depth + 1, res, checkouts);
        }
    }
}

/// The `repoRoots` mark as a list: `None` for "" (use the known repositories' parent folders), an empty list for
/// "none", else the absolute paths named.
pub fn roots_of(mark: &str) -> Option<Vec<String>> {
    let m = mark.trim();
    if m.is_empty() {
        None
    } else if m == "none" {
        Some(Vec::new())
    } else {
        Some(
            m.split(':')
                .filter(|p| p.starts_with('/'))
                .map(String::from)
                .collect(),
        )
    }
}

/// A scratch folder name that groups sessions: `-...`, `X--...` (one letter) or `s`.
pub fn is_scratch_group(name: &str) -> bool {
    let b = name.as_bytes();
    name == "s"
        || b.first() == Some(&b'-')
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b"--")
}

/// Every session scratch folder under `root`: the folders and links inside each group folder.
pub fn scratch_candidates(root: &str) -> Vec<String> {
    let Ok(real) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Ok(top) = fs::read_dir(&real) else {
        return out;
    };
    for t in top.flatten() {
        let Some(name) = t.file_name().to_str().map(String::from) else {
            continue;
        };
        if !t.file_type().is_ok_and(|ft| ft.is_dir()) || !is_scratch_group(&name) {
            continue;
        }
        let Ok(inner) = fs::read_dir(t.path()) else {
            continue;
        };
        for e in inner.flatten() {
            if e.file_type().is_ok_and(|ft| ft.is_dir() || ft.is_symlink()) {
                out.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    out
}

/// The top-level names of a known repository's remote default branch, or `None` when it has none or cannot be read.
/// The caller supplies it: reading the names takes a git program, which the preview does not start.
pub type TopNames<'a> = dyn FnMut(&str) -> Option<Vec<String>> + 'a;

/// The first known repository whose remote default branch has every one of its top-level names in `names`.
pub fn copy_of(names: &HashSet<String>, repos: &[String], top: &mut TopNames) -> Option<String> {
    repos
        .iter()
        .find(|r| top(r).is_some_and(|t| !t.is_empty() && t.iter().all(|n| names.contains(n))))
        .cloned()
}

/// Every folder of `plain` that is no known repository and copies one (a folder that cannot be read is skipped),
/// as the real path of the folder.
pub fn plain_copies(plain: &[String], known: &[String], top: &mut TopNames) -> Vec<String> {
    let known_real: HashSet<PathBuf> = known
        .iter()
        .filter_map(|k| fs::canonicalize(k).ok())
        .collect();
    let mut out = Vec::new();
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        if known_real.contains(&real) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        if copy_of(&names, known, top).is_some() {
            out.push(real.to_string_lossy().into_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sj-find-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_folder_with_every_top_name_is_a_plain_copy_of_the_first_repo_that_fits() {
        let root = tmp("copies");
        for d in ["copy", "other", "repo"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("copy/a.txt"), "").unwrap();
        fs::write(root.join("copy/b.txt"), "").unwrap();
        fs::write(root.join("other/a.txt"), "").unwrap();
        let known = vec![root.join("repo").to_string_lossy().into_owned()];
        let plain: Vec<String> = ["copy", "other", "repo"]
            .iter()
            .map(|d| root.join(d).to_string_lossy().into_owned())
            .collect();
        let mut top = |_: &str| Some(vec!["a.txt".to_string(), "b.txt".to_string()]);
        let got = plain_copies(&plain, &known, &mut top);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].ends_with("/copy"));
        let mut none = |_: &str| None;
        assert!(plain_copies(&plain, &known, &mut none).is_empty());
        let mut empty = |_: &str| Some(Vec::new());
        assert!(plain_copies(&plain, &known, &mut empty).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scratch_folders_are_the_entries_of_the_group_folders() {
        let root = tmp("scratch");
        for d in ["-work-a/s1", "s/42", "X--b/s2", "plain/s3"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut got = scratch_candidates(root.to_str().unwrap());
        got.sort();
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got.iter().all(|p| !p.contains("/plain/")));
        let _ = fs::remove_dir_all(&root);
    }
}
