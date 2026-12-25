//! Port of `src/worktree-git.mjs` and of `guardedGit` and `protectedBranches` from `src/judge.mjs`: the porcelain
//! parse of `git worktree list`, the arguments git is asked with, and the branches that are never judged.
//! Pure: this file starts no program.

use crate::consts::{GIT_POINTERS, GIT_SAFE, PROTECTED_BRANCHES};

/// One worktree of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeRecord {
    pub path: String,
    pub head_sha: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub prunable: bool,
    pub locked: bool,
}

/// Parse `git worktree list --porcelain`. A line before the first `worktree ` line has nothing to attach to.
pub fn parse_worktree_porcelain(text: &str) -> Vec<WorktreeRecord> {
    let mut out: Vec<WorktreeRecord> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.trim_end();
        if let Some(path) = line.strip_prefix("worktree ") {
            out.push(WorktreeRecord {
                path: path.to_string(),
                ..WorktreeRecord::default()
            });
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        if let Some(sha) = line.strip_prefix("HEAD ") {
            cur.head_sha = Some(sha.to_string());
        } else if line.starts_with("branch ") {
            // Node cuts "branch refs/heads/".len() characters whatever they are; so does this.
            cur.branch = Some(line.chars().skip("branch refs/heads/".len()).collect());
        } else if line == "detached" {
            cur.detached = true;
        } else if line.starts_with("prunable") {
            cur.prunable = true;
        } else if line == "locked" || line.starts_with("locked ") {
            cur.locked = true;
        }
    }
    out
}

/// The branches no rule judges: `main`, `master` and the remote's default branch when it is known.
pub fn protected_branches(default_branch: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = PROTECTED_BRANCHES.iter().map(|b| b.to_string()).collect();
    if let Some(d) = default_branch.filter(|d| !d.is_empty()) {
        if !out.iter().any(|b| b == d) {
            out.push(d.to_string());
        }
    }
    out
}

/// The arguments of one guarded git run: the safe flags, then `args`.
pub fn guarded_args(args: &[&str]) -> Vec<String> {
    GIT_SAFE
        .iter()
        .chain(args.iter())
        .map(|a| a.to_string())
        .collect()
}

/// True for an environment variable that must be removed before git runs.
pub fn is_git_pointer(name: &str) -> bool {
    GIT_POINTERS.contains(&name)
}

/// The git questions that give the top-level names of a repository's remote default branch, in the order Node asks
/// them (`remoteTopNames` in `src/worktrees-find.mjs`). Each is the argument list after the guarded flags.
pub fn top_ref_args(repo: &str) -> [Vec<String>; 2] {
    let c = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    [
        c(&["-C", repo, "symbolic-ref", "-q", "refs/remotes/origin/HEAD"]),
        c(&[
            "-C",
            repo,
            "for-each-ref",
            "--count=1",
            "--sort=-committerdate",
            "--format=%(refname)",
            "refs/remotes",
        ]),
    ]
}

/// The arguments that list the top-level names of `git_ref`.
pub fn top_names_args(repo: &str, git_ref: &str) -> Vec<String> {
    ["-C", repo, "ls-tree", "--name-only", git_ref]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The ref to read: the answer of the first question when it is not empty, else the second's. `None` when both are
/// empty (no remote branch, or git failed): nothing is then a copy of the repository.
pub fn pick_top_ref(symbolic: &str, newest: &str) -> Option<String> {
    let s = symbolic.trim();
    let n = newest.trim();
    if !s.is_empty() {
        Some(s.to_string())
    } else if !n.is_empty() {
        Some(n.to_string())
    } else {
        None
    }
}

/// The names of `git ls-tree --name-only`, one a line, empty lines dropped.
pub fn parse_top_names(text: &str) -> Vec<String> {
    text.split('\n')
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}
