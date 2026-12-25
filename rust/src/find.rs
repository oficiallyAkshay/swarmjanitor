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

/// The linked worktrees of a repository, read from `.git/worktrees/<name>/gitdir` (each holds the path of the
/// worktree's own `.git` file), with no program started. Node asks `git worktree list --porcelain` and judges the
/// worktrees that sit in the repository's `.claude/worktrees` folder; so does this. The main checkout is never one.
/// Paths are real paths, as Node keys its verdicts by them.
pub fn linked_worktrees(repo: &str) -> Vec<String> {
    let Ok(real_repo) = fs::canonicalize(repo) else {
        return Vec::new();
    };
    let Ok(real_root) = fs::canonicalize(real_repo.join(".claude").join("worktrees")) else {
        return Vec::new();
    };
    let Ok(rd) = fs::read_dir(real_repo.join(".git").join("worktrees")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let Ok(text) = fs::read_to_string(ent.path().join("gitdir")) else {
            continue;
        };
        let Some(dir) = Path::new(text.trim_end()).parent() else {
            continue;
        };
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        if real.parent() == Some(real_root.as_path()) && real != real_repo {
            out.push(real.to_string_lossy().into_owned());
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_linked_worktree_in_the_session_folder_is_an_item_and_the_checkout_is_not() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("sj-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let repo = root.join("repoA");
        let wt = repo.join(".claude/worktrees/w1");
        let admin = repo.join(".git/worktrees/w1");
        fs::create_dir_all(&wt).unwrap();
        fs::create_dir_all(&admin).unwrap();
        fs::write(admin.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
        // A worktree outside the session folder is not judged, as in Node.
        let other = root.join("elsewhere");
        let admin2 = repo.join(".git/worktrees/w2");
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(&admin2).unwrap();
        fs::write(admin2.join("gitdir"), format!("{}/.git\n", other.display())).unwrap();
        let got = linked_worktrees(&repo.to_string_lossy());
        assert_eq!(got, vec![wt.to_string_lossy().into_owned()]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_session_scratch_folder_is_keyed_by_its_real_path_and_a_plain_entry_is_not() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("sj-scratch-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let session = root.join("-work-proj/abc123");
        fs::create_dir_all(&session).unwrap();
        fs::create_dir_all(root.join("other/xyz")).unwrap();
        let got = scratch_candidates(&root.to_string_lossy());
        assert_eq!(got, vec![session.to_string_lossy().into_owned()]);
        let _ = fs::remove_dir_all(&root);
    }
}
