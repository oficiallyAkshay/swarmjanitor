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
    let (mut found, mut plain) = (Vec::new(), Vec::new());
    let refused = find_each(
        roots,
        &mut |p| found.push(p.to_string()),
        &mut |p| plain.push(p.to_string()),
    );
    CodeRepos {
        found,
        plain,
        refused,
    }
}

/// As `find_code_repos`, but each repository and each plain folder goes to its callback as it is found and none is
/// kept: the finder holds only the checkout folders it is inside. Gives the roots it refused.
pub fn find_each(
    roots: &[String],
    on_found: &mut dyn FnMut(&str),
    on_plain: &mut dyn FnMut(&str),
) -> Vec<String> {
    let mut sink = Sink {
        on_found,
        on_plain,
        refused: Vec::new(),
    };
    let mut checkouts: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        match fs::symlink_metadata(root) {
            Err(_) => sink.refused.push(format!("{root} (missing)")),
            Ok(m) if m.file_type().is_symlink() => sink.refused.push(format!("{root} (a link)")),
            Ok(m) if !m.is_dir() => sink.refused.push(format!("{root} (not a folder)")),
            Ok(_) => walk(Path::new(root), 1, &mut sink, &mut checkouts),
        }
    }
    sink.refused
}

struct Sink<'a> {
    on_found: &'a mut dyn FnMut(&str),
    on_plain: &'a mut dyn FnMut(&str),
    refused: Vec<String>,
}

fn walk(dir: &Path, depth: u32, res: &mut Sink, checkouts: &mut HashSet<PathBuf>) {
    for (name, path) in subfolders(dir) {
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let dot_git = fs::symlink_metadata(path.join(".git")).ok();
        if dot_git.as_ref().is_some_and(|m| m.is_dir()) {
            (res.on_found)(&path.to_string_lossy());
            continue;
        }
        if dot_git.is_some() {
            checkouts.insert(path.clone());
        }
        if path.parent().is_some_and(|p| checkouts.contains(p)) {
            checkouts.insert(path.clone());
        } else if dot_git.is_none() {
            (res.on_plain)(&path.to_string_lossy());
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
