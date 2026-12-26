//! Port of the finding half of `src/worktrees-find.mjs` and of `src/walk.mjs`: which folders hold a git repository,
//! which hold none (a possible plain copy), and which folders of the scratch root group sessions. Finding only: the
//! judge decides. An unreadable folder has no entries and is skipped, as in Node.

use crate::packed::Packed;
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

/// What changes when a folder changes, as the print of a repository in the Node engine's `cache.json` is written
/// (`folderPrint` of `src/rules.mjs`): `mtimeMs:ctimeMs:ino`, the times in milliseconds as a number with a fraction.
/// `None` when it cannot be read or is no folder (never cached). The order differs from `folderPrint` of
/// `src/act.mjs` (`ino:mtimeMs:ctimeMs`, `lookread::folder_print`), which keys the act check and not the cache.
pub fn folder_print(path: &str) -> Option<String> {
    crate::lookread::folder_print(path)
}

/// Git repositories up to two levels under each root, and the folders there that hold no `.git` and are inside no
/// checkout. A name that starts with a dot and `node_modules` are skipped.
pub fn find_code_repos(roots: &[String]) -> CodeRepos {
    let mut res = CodeRepos::default();
    let mut found = Vec::new();
    let mut plain = Vec::new();
    for_each_root(roots, &mut res.refused, &mut |root, checkouts| {
        let mut on_found = |p: &Path| found.push(p.to_string_lossy().into_owned());
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut on_found,
            &mut Some(&mut plain),
        );
    });
    res.found = found;
    res.plain = plain;
    res
}

/// The folders `find_code_repos` names as `plain`, alone: the repositories are not listed, so a caller that holds them
/// another way (`find_found`) does not hold them twice.
pub fn find_plain(roots: &[String]) -> Vec<String> {
    let mut refused = Vec::new();
    let mut plain = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut |_| {},
            &mut Some(&mut plain),
        );
    });
    plain
}

/// The repositories `find_code_repos` found, kept for a caller that only asks about them: for each root one packed,
/// sorted list of the paths under it with the root's own text left off, so no path is held as a `String` and the root
/// is held once.
#[derive(Debug, Default)]
pub struct Found {
    roots: Vec<(String, Packed)>,
}

impl Found {
    pub fn len(&self) -> usize {
        self.roots.iter().map(|(_, p)| p.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.roots.iter().all(|(_, p)| p.is_empty())
    }

    /// Number of `path` in this list (the lists of the roots follow one another), if it was found.
    pub fn find(&self, path: &str) -> Option<usize> {
        let mut base = 0;
        for (root, list) in &self.roots {
            let rest = path
                .strip_prefix(root.as_str())
                .and_then(|r| r.strip_prefix('/'));
            if let Some(i) = rest.and_then(|r| list.find(r)) {
                return Some(base + i);
            }
            base += list.len();
        }
        None
    }

    /// The path number `i`, joined back to its root.
    pub fn get(&self, mut i: usize) -> String {
        for (root, list) in &self.roots {
            if i < list.len() {
                return format!("{root}/{}", list.get(i));
            }
            i -= list.len();
        }
        String::new()
    }
}

/// The repositories `find_code_repos` names as `found`, as a `Found`: no folder list is built for a folder read.
pub fn find_found(roots: &[String]) -> Found {
    let mut out = Found::default();
    let mut refused = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        let pre = root.trim_end_matches('/').to_string();
        let mut list = Packed::default();
        let mut on_found = |p: &Path| {
            let full = p.to_string_lossy();
            // Every path here is the root joined with a name, so the root's text and a slash always lead it.
            if let Some(rest) = full
                .strip_prefix(pre.as_str())
                .and_then(|r| r.strip_prefix('/'))
            {
                list.push(rest);
            }
        };
        walk(Path::new(root), 1, checkouts, &mut on_found, &mut None);
        list.sort();
        out.roots.push((pre, list));
    });
    out
}

fn for_each_root(
    roots: &[String],
    refused: &mut Vec<String>,
    each: &mut dyn FnMut(&str, &mut HashSet<PathBuf>),
) {
    let mut checkouts: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        match fs::symlink_metadata(root) {
            Err(_) => refused.push(format!("{root} (missing)")),
            Ok(m) if m.file_type().is_symlink() => refused.push(format!("{root} (a link)")),
            Ok(m) if !m.is_dir() => refused.push(format!("{root} (not a folder)")),
            Ok(_) => each(root, &mut checkouts),
        }
    }
}

/// Goes through the folders under `dir` one entry at a time (no list of them is built): each folder with a `.git`
/// directory goes to `on_found`, and, when `plain` is given, each plain copy is added to it.
fn walk(
    dir: &Path,
    depth: u32,
    checkouts: &mut HashSet<PathBuf>,
    on_found: &mut dyn FnMut(&Path),
    plain: &mut Option<&mut Vec<String>>,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        if !ent.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = ent.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = ent.path();
        let dot_git = fs::symlink_metadata(path.join(".git")).ok();
        if dot_git.as_ref().is_some_and(|m| m.is_dir()) {
            on_found(&path);
            continue;
        }
        if dot_git.is_some() {
            checkouts.insert(path.clone());
        }
        if path.parent().is_some_and(|p| checkouts.contains(p)) {
            checkouts.insert(path.clone());
        } else if dot_git.is_none() {
            if let Some(p) = plain.as_mut() {
                p.push(path.to_string_lossy().into_owned());
            }
        }
        if depth < 2 {
            walk(&path, depth + 1, checkouts, on_found, plain);
        }
    }
}

/// The linked worktrees of the repositories, as `linkedCopies` lists them: each folder named by a `gitdir` file in a
/// repository's `.git/worktrees/*`, never the repository's own checkout, each once, and only a folder that still
/// exists. Read from those files, so no git program runs. Sorted by repository, then by the worktree's name.
pub fn linked_worktrees(repos: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for repo in repos {
        let repo = repo.as_ref();
        let main = fs::canonicalize(repo).ok();
        let Ok(rd) = fs::read_dir(Path::new(repo).join(".git").join("worktrees")) else {
            continue;
        };
        let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        names.sort();
        for dir in names {
            let Ok(text) = fs::read_to_string(dir.join("gitdir")) else {
                continue;
            };
            let Some(wt) = text.trim_end().strip_suffix("/.git") else {
                continue;
            };
            let Ok(real) = fs::canonicalize(wt) else {
                continue;
            };
            if Some(&real) == main.as_ref() || !seen.insert(real) {
                continue;
            }
            out.push(wt.to_string());
        }
    }
    out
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
    plain_copies_of(plain, known, top)
        .into_iter()
        .map(|(copy, _)| copy)
        .collect()
}

/// As `plain_copies`, with the known repository each copy matches beside it: (the copy's real path, the repository).
/// The plain-copy judge asks that repository's git about the copy.
pub fn plain_copies_of(
    plain: &[String],
    known: &[String],
    top: &mut TopNames,
) -> Vec<(String, String)> {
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
        if let Some(repo) = copy_of(&names, known, top) {
            out.push((real.to_string_lossy().into_owned(), repo));
        }
    }
    out
}

/// As `plain_copies_of`, with the known repositories held as a `Found`. A folder is no copy when it holds a `.git`
/// folder itself (it is a known repository, reached through a link), so no set of the repositories' real paths is built.
pub fn plain_copies_in(
    plain: &[String],
    known: &Found,
    top: &mut TopNames,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        if fs::symlink_metadata(real.join(".git")).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        let repo = (0..known.len())
            .map(|i| known.get(i))
            .find(|r| top(r).is_some_and(|t| !t.is_empty() && t.iter().all(|n| names.contains(n))));
        if let Some(repo) = repo {
            out.push((real.to_string_lossy().into_owned(), repo));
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
    fn plain_copies_in_names_the_same_copies_as_plain_copies_of() {
        let root = tmp("copiesin");
        for d in ["copy", "other", "repo/.git"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("copy/a.txt"), "").unwrap();
        fs::write(root.join("other/b.txt"), "").unwrap();
        let r = root.to_string_lossy().into_owned();
        let found = find_found(std::slice::from_ref(&r));
        let known = vec![root.join("repo").to_string_lossy().into_owned()];
        let plain = find_plain(std::slice::from_ref(&r));
        assert_eq!(plain.len(), 2, "{plain:?}");
        let mut top = |_: &str| Some(vec!["a.txt".to_string()]);
        let want = plain_copies_of(&plain, &known, &mut top);
        let got = plain_copies_in(&plain, &found, &mut top);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got, want);
        // A link to a known repository is no copy.
        std::os::unix::fs::symlink(root.join("repo"), root.join("link")).unwrap();
        let mut all = |_: &str| Some(vec![".git".to_string()]);
        let linked = vec![root.join("link").to_string_lossy().into_owned()];
        assert!(plain_copies_in(&linked, &found, &mut all).is_empty());
        assert!(plain_copies_of(&linked, &known, &mut all).is_empty());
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
