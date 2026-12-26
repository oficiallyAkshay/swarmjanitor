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
