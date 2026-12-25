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

/// The ref to read a repository's top-level names from: the answer of `symbolic-ref -q refs/remotes/origin/HEAD`, else
/// the first line of `for-each-ref --count=1 --sort=-committerdate --format=%(refname) refs/remotes`. `None` when
/// both are empty (no remote branch: nothing is a copy of it).
pub fn remote_ref(symbolic: &str, newest: &str) -> Option<String> {
    let first = |s: &str| s.trim().to_string();
    let (a, b) = (first(symbolic), first(newest));
    [a, b].into_iter().find(|r| !r.is_empty())
}

/// The names `git ls-tree --name-only <ref>` printed, one for each line.
pub fn parse_top_names(out: &str) -> Vec<String> {
    out.split('\n')
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// The known repository a folder with no `.git` is a copy of: the index of the first whose remote top-level names
/// (`None` when it has no remote branch, empty when the branch holds nothing) are all in the folder. A folder that
/// cannot be read is a copy of none. A copy with changed files is still found, and judged.
pub fn copy_of(dir: &Path, tops: &[Option<Vec<String>>]) -> Option<usize> {
    let names: HashSet<String> = fs::read_dir(dir)
        .ok()?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()
        .ok()?;
    tops.iter().position(|t| {
        t.as_ref()
            .is_some_and(|t| !t.is_empty() && t.iter().all(|n| names.contains(n)))
    })
}

/// A file's change print, "-" when it is missing: its change time and inode.
fn stat_print(path: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    match fs::symlink_metadata(path) {
        Ok(m) => format!("{}.{}:{}", m.mtime(), m.mtime_nsec(), m.ino()),
        Err(_) => "-".to_string(),
    }
}

/// What git's answer for a remote default branch's top-level names reads (`topStamp` of `src/worktrees-find.mjs`): the
/// remote HEAD, the ref it names, and packed refs. `None` when the remote HEAD names no remote ref.
pub fn top_stamp(repo: &Path) -> Option<String> {
    let dot_git = repo.join(".git");
    let text = fs::read_to_string(dot_git.join("refs/remotes/origin/HEAD")).ok()?;
    let r = text.lines().find_map(|l| {
        let r = l.strip_prefix("ref: ")?;
        (r.starts_with("refs/remotes/") && !r.contains(char::is_whitespace)).then_some(r)
    })?;
    Some(format!(
        "{r}|{}|{}",
        stat_print(&dot_git.join(r)),
        stat_print(&dot_git.join("packed-refs"))
    ))
}

/// The top-level names kept for each repository while its `top_stamp` holds. Not kept across a restart.
#[derive(Debug, Default)]
pub struct TopMemo {
    held: std::collections::HashMap<String, (String, Option<Vec<String>>)>,
}

impl TopMemo {
    /// The names of `repo`'s remote default branch: the kept answer while the stamp is the same, else `ask`'s answer
    /// (kept when there is a stamp). `None` when it has no remote branch.
    pub fn names(
        &mut self,
        repo: &Path,
        ask: &mut dyn FnMut() -> Option<Vec<String>>,
    ) -> Option<Vec<String>> {
        let stamp = top_stamp(repo);
        let key = repo.to_string_lossy().into_owned();
        if let Some(s) = &stamp {
            if let Some((held, names)) = self.held.get(&key) {
                if held == s {
                    return names.clone();
                }
            }
        }
        let names = ask();
        if let Some(s) = stamp {
            self.held.insert(key, (s, names.clone()));
        }
        names
    }
}

/// The top-level names of `repo`'s remote default branch, asking git through `git` (one call for each question, with
/// the arguments after `-C <repo>`) only when the memo does not hold them (`remoteTopNames` of
/// `src/worktrees-find.mjs`). `None` when it has no remote branch, or git gave no answer.
pub fn remote_top_names(
    repo: &Path,
    memo: &mut TopMemo,
    git: &mut dyn FnMut(&[&str]) -> String,
) -> Option<Vec<String>> {
    memo.names(repo, &mut || {
        let symbolic = git(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
        // Node asks the second question only when the first printed nothing.
        let newest = if symbolic.trim().is_empty() {
            git(&[
                "for-each-ref",
                "--count=1",
                "--sort=-committerdate",
                "--format=%(refname)",
                "refs/remotes",
            ])
        } else {
            String::new()
        };
        let r = remote_ref(&symbolic, &newest)?;
        Some(parse_top_names(&git(&["ls-tree", "--name-only", &r])))
    })
}

/// The folders with no `.git` that copy a known repository (`plainCopies` of `src/worktrees-find.mjs`), by their real
/// paths: a folder that cannot be resolved, or is a known repository itself, is left out. `git` answers the questions
/// for a repository path, only when its memo stamp changed. The top-level names of every known repository are
/// read once, then each folder is matched against them in order.
pub fn plain_copies(
    plain: &[String],
    known: &[String],
    memo: &mut TopMemo,
    git: &mut dyn FnMut(&str, &[&str]) -> String,
) -> Vec<String> {
    let real_known: Vec<PathBuf> = known
        .iter()
        .map(|k| fs::canonicalize(k).unwrap_or_else(|_| PathBuf::from(k)))
        .collect();
    let mut out = Vec::new();
    let mut tops: Option<Vec<Option<Vec<String>>>> = None;
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        if real_known.contains(&real) {
            continue;
        }
        let tops = tops.get_or_insert_with(|| {
            real_known
                .iter()
                .map(|r| {
                    let repo = r.to_string_lossy().into_owned();
                    remote_top_names(r, memo, &mut |a: &[&str]| git(&repo, a))
                })
                .collect()
        });
        if copy_of(&real, tops).is_some() {
            out.push(real.to_string_lossy().into_owned());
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
