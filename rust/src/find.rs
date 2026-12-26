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
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_dir() {
        return None;
    }
    let ms = |s: i64, n: i64| s as f64 * 1000.0 + n as f64 / 1e6;
    Some(format!(
        "{}:{}:{}",
        ms(m.mtime(), m.mtime_nsec()),
        ms(m.ctime(), m.ctime_nsec()),
        m.ino()
    ))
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
    find_found_with_plain(roots, None)
}

/// As `find_found`, and each folder with no `.git` that sits inside no checkout (a possible plain copy) is added to
/// `plain` when it is given.
pub fn find_found_with_plain(roots: &[String], mut plain: Option<&mut Vec<String>>) -> Found {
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
        walk(Path::new(root), 1, checkouts, &mut on_found, &mut plain);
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

/// One git run: the repository and the arguments, what it printed.
pub type GitRun = dyn Fn(&str, &[&str]) -> Result<String, String>;

/// Port of `remoteTopNames` of `src/worktrees-find.mjs`: the top-level names of a repository's remote default branch
/// (`origin/HEAD`, else the newest remote branch), read through `run` (one git run: repository and arguments, what it
/// printed). `None` when there is no remote branch or git fails: nothing is a copy of it.
pub fn remote_top_names(repo: &str, run: &GitRun) -> Option<Vec<String>> {
    let ask = |args: &[&str]| {
        run(repo, args)
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    };
    let mut r = ask(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
    if r.is_empty() {
        r = ask(&[
            "for-each-ref",
            "--count=1",
            "--sort=-committerdate",
            "--format=%(refname)",
            "refs/remotes",
        ]);
    }
    if r.is_empty() {
        return None;
    }
    let out = ask(&["ls-tree", "--name-only", r.as_str()]);
    Some(
        out.split('\n')
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
    )
}

/// Port of `plainCopies` of `src/worktrees-find.mjs`, keys only: the real path of each plain folder that copies a
/// known repository (the first whose remote top-level names are all in the folder), as Node keys its verdicts. A
/// folder that is itself a known repository, or cannot be resolved or read, is no copy. The top-level names of each
/// repository are read once, and only when a plain folder is asked.
pub fn plain_copy_keys(plain: &[String], repos: &[String], run: &GitRun) -> Vec<String> {
    let known: HashSet<String> = repos
        .iter()
        .filter_map(|r| fs::canonicalize(r).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut tops: Vec<Option<Option<Vec<String>>>> = vec![None; repos.len()];
    let mut out = Vec::new();
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        let real = real.to_string_lossy().into_owned();
        if known.contains(&real) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        let is_copy = repos.iter().enumerate().any(|(i, repo)| {
            let top = tops[i].get_or_insert_with(|| remote_top_names(repo, run));
            top.as_ref()
                .is_some_and(|t| !t.is_empty() && t.iter().all(|n| names.contains(n)))
        });
        if is_copy {
            out.push(real);
        }
    }
    out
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

#[cfg(test)]
mod copy_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sj-find-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_plain_folder_with_the_remote_top_names_is_keyed_by_its_real_path() {
        let root = scratch("copy");
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let copy = root.join("copy");
        let other = root.join("other");
        fs::create_dir_all(&copy).unwrap();
        fs::create_dir_all(&other).unwrap();
        for n in ["src", "README.md", "extra"] {
            fs::write(copy.join(n), "").unwrap();
        }
        fs::write(other.join("src"), "").unwrap();
        let run = |_: &str, args: &[&str]| -> Result<String, String> {
            match args[0] {
                "symbolic-ref" => Ok("refs/remotes/origin/main\n".into()),
                "ls-tree" => Ok("src\nREADME.md\n".into()),
                _ => Err("no".into()),
            }
        };
        let repos = vec![repo.to_string_lossy().into_owned()];
        let plain: Vec<String> = [&copy, &other, &repo]
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let keys = plain_copy_keys(&plain, &repos, &run);
        let real = fs::canonicalize(&copy)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(keys, [real]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_remote_branch_or_a_failed_git_makes_no_copy() {
        let run = |_: &str, _: &[&str]| -> Result<String, String> { Err("x".into()) };
        assert_eq!(remote_top_names("/nowhere", &run), None);
        let fallback = |_: &str, a: &[&str]| -> Result<String, String> {
            match a[0] {
                "symbolic-ref" => Err("x".into()),
                "for-each-ref" => Ok("refs/remotes/o/dev\n".into()),
                _ => Ok("a\nb\n".into()),
            }
        };
        assert_eq!(
            remote_top_names("/r", &fallback),
            Some(vec!["a".into(), "b".into()])
        );
    }
}
