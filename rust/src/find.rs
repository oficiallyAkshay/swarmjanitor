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

/// Port of `remoteTopNames` of `src/worktrees-find.mjs`: the top-level names of a repository's remote default branch
/// (`origin/HEAD`, else the newest remote branch), read through `run` (one git run: repository and arguments, what it
/// printed). `None` when there is no remote branch or git fails: nothing is a copy of it.
pub fn remote_top_names(
    repo: &str,
    run: &dyn Fn(&str, &[&str]) -> Result<String, String>,
) -> Option<Vec<String>> {
    let ask = |args: &[&str]| run(repo, args).map(|t| t.trim().to_string()).unwrap_or_default();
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
    Some(out.split('\n').filter(|l| !l.is_empty()).map(String::from).collect())
}

/// Port of `plainCopies` of `src/worktrees-find.mjs`, keys only: the real path of each plain folder that copies a
/// known repository (the first whose remote top-level names are all in the folder), as Node keys its verdicts. A
/// folder that is itself a known repository, or cannot be resolved or read, is no copy. The top-level names of each
/// repository are read once, and only when a plain folder is asked.
pub fn plain_copy_keys(
    plain: &[String],
    repos: &[String],
    run: &dyn Fn(&str, &[&str]) -> Result<String, String>,
) -> Vec<String> {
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
        let real = fs::canonicalize(&copy).unwrap().to_string_lossy().into_owned();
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
        assert_eq!(remote_top_names("/r", &fallback), Some(vec!["a".into(), "b".into()]));
    }
}
