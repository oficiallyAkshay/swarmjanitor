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

/// A known repository, with git's answer for the top-level names of its remote default branch (`None` when it has no
/// remote branch or git failed: nothing is a copy of it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownRepo {
    pub real: String,
    pub top_names: Option<Vec<String>>,
}

/// A folder with no `.git` that copies a known repository: its real path and the index of that repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainCopy {
    pub path: String,
    pub repo: usize,
}

/// The first known repository whose remote top-level names are all in `names`. A copy with changed files is still
/// found, and judged. A repository with an empty or unknown list is never copied.
pub fn copy_of(names: &HashSet<String>, repos: &[KnownRepo]) -> Option<usize> {
    repos.iter().position(|r| {
        r.top_names
            .as_ref()
            .is_some_and(|top| !top.is_empty() && top.iter().all(|n| names.contains(n)))
    })
}

/// Every folder of `plain` that copies a known repository, as loop candidates. Port of `plainCopies`: a folder that
/// cannot be resolved or listed is skipped, and so is one that is a known repository itself.
pub fn plain_copies(plain: &[String], repos: &[KnownRepo]) -> Vec<PlainCopy> {
    let known: HashSet<&str> = repos.iter().map(|r| r.real.as_str()).collect();
    let mut out = Vec::new();
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        let real = real.to_string_lossy().into_owned();
        if known.contains(real.as_str()) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        if let Some(repo) = copy_of(&names, repos) {
            out.push(PlainCopy { path: real, repo });
        }
    }
    out
}
