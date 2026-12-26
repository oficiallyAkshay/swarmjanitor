//! The five folder rules that look in repositories: worktrees, plain-copies, rebuildable-folders, idle-node-modules
//! and session-scratch. Ported from `src/worktrees-find.mjs`, `src/rebuildables.mjs`, `src/worktree-git.mjs` and the
//! `worktree`, `rebuildable`, `scratch` and `plainCopy` kinds of `src/judge.mjs`.
//!
//! No program is started. What git would print is read from the `.git` folder (the worktree records, the default
//! branch, the remote's top names). What only git can say (`status`, `check-ignore`, `ls-files`, whether a copy's files
//! are one pushed commit) comes in as `GitFacts`; a fact that is `None` was not read, and the judge keeps the item.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::foldrules::{not_plain_folder, LOCKFILES, OPEN_FILES_FAILED};
use crate::gitq::{protected_branches, WorktreeRecord};
use crate::jsonv::{self, Value};
use crate::judge::{backstop, change_after, in_use, Change, Look};
use crate::liveness::{dir_has_live_cwd, within};
use crate::types::{GitAnswer, OwnerAnswer, Verdict};

const HALF_DONE: [&str; 6] = [
    "rebase-merge",
    "rebase-apply",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
];

// ── the repositories ────────────────────────────────────────────────────────

/// One known repository: its real path, its remote default branch and the worktrees git lists for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub real_repo: String,
    pub real_wt_root: Option<String>,
    pub default_branch: Option<String>,
    pub protected_branches: Vec<String>,
    pub records: Vec<WorktreeRecord>,
}

fn read_trim(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// The default branch git names: the target of `refs/remotes/origin/HEAD`, without the `origin/` part.
pub fn default_branch_of(dot_git: &Path) -> Option<String> {
    let text = read_trim(&dot_git.join("refs/remotes/origin/HEAD"))?;
    let r = text.strip_prefix("ref: refs/remotes/")?;
    Some(r.strip_prefix("origin/").unwrap_or(r).to_string())
}

fn head_of(dir: &Path) -> (Option<String>, Option<String>, bool) {
    match read_trim(&dir.join("HEAD")) {
        Some(h) => match h.strip_prefix("ref: refs/heads/") {
            Some(b) => (None, Some(b.to_string()), false),
            None => (Some(h), None, true),
        },
        None => (None, None, false),
    }
}

/// `git worktree list --porcelain` read from the `.git` folder: the main checkout first, then each linked worktree by
/// the name of its administrative folder. A repository whose `.git` is no folder gives `None`.
pub fn worktree_records(real_repo: &str) -> Option<Vec<WorktreeRecord>> {
    let dot = Path::new(real_repo).join(".git");
    if !fs::symlink_metadata(&dot).ok()?.is_dir() {
        return None;
    }
    let (sha, branch, detached) = head_of(&dot);
    let mut out = vec![WorktreeRecord {
        path: real_repo.to_string(),
        head_sha: sha,
        branch,
        detached,
        ..WorktreeRecord::default()
    }];
    let mut names: Vec<String> = fs::read_dir(dot.join("worktrees"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for n in names {
        let dir = dot.join("worktrees").join(&n);
        let Some(gitdir) = read_trim(&dir.join("gitdir")) else {
            continue;
        };
        let path = gitdir.strip_suffix("/.git").unwrap_or(&gitdir).to_string();
        let (sha, branch, detached) = head_of(&dir);
        out.push(WorktreeRecord {
            prunable: fs::symlink_metadata(&gitdir).is_err(),
            locked: dir.join("locked").exists(),
            path,
            head_sha: sha,
            branch,
            detached,
        });
    }
    Some(out)
}

/// `resolveRepo`: the repository must be inside the home folder and a git folder. Anything unreadable gives `None`.
pub fn resolve_repo(base_repo: &str, home: &str) -> Option<Repo> {
    let real = fs::canonicalize(base_repo).ok()?;
    let real_home = fs::canonicalize(home).ok()?;
    if !real.starts_with(&real_home) || real == real_home {
        return None;
    }
    let real_repo = real.to_string_lossy().to_string();
    let wt = real.join(".claude/worktrees");
    let real_wt_root = fs::symlink_metadata(&wt)
        .ok()
        .filter(|m| m.is_dir())
        .and_then(|_| fs::canonicalize(&wt).ok())
        .map(|p| p.to_string_lossy().to_string());
    let records = worktree_records(&real_repo)?;
    let default_branch = default_branch_of(&real.join(".git"));
    Some(Repo {
        real_repo,
        real_wt_root,
        protected_branches: protected_branches(default_branch.as_deref()),
        default_branch,
        records,
    })
}

/// The `baseRepo` and `path` of each entry of the app's worktree registry; `None` when it cannot be read whole (it
/// cannot say which copies are leased, so nothing is found).
pub fn registry_entries(file: &str) -> Option<Vec<(Option<String>, Option<String>)>> {
    let v = jsonv::parse(&fs::read_to_string(file).ok()?)?;
    let Some(Value::Obj(map)) = v.get("worktrees") else {
        return None;
    };
    Some(
        map.values()
            .map(|e| {
                (
                    e.get("baseRepo").and_then(Value::str).map(String::from),
                    e.get("path").and_then(Value::str).map(String::from),
                )
            })
            .collect(),
    )
}

/// What `findCodeRepos` found: git repositories, folders with no `.git` inside no checkout, and roots refused.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CodeRepos {
    pub found: Vec<String>,
    pub plain: Vec<String>,
    pub refused: Vec<String>,
}

/// Repositories (a `.git` folder) up to two levels under each root, and the folders there with no `.git`.
pub fn find_code_repos(roots: &[String]) -> CodeRepos {
    let mut out = CodeRepos::default();
    let mut checkouts: HashSet<PathBuf> = HashSet::new();
    for root in roots {
        match fs::symlink_metadata(root) {
            Err(_) => out.refused.push(format!("{root} (missing)")),
            Ok(m) if m.file_type().is_symlink() => out.refused.push(format!("{root} (a link)")),
            Ok(m) if !m.is_dir() => out.refused.push(format!("{root} (not a folder)")),
            Ok(_) => visit(Path::new(root), 1, &mut out, &mut checkouts),
        }
    }
    out
}

fn visit(dir: &Path, depth: usize, out: &mut CodeRepos, checkouts: &mut HashSet<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut kids: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            !n.starts_with('.') && n != "node_modules"
        })
        .map(|e| e.path())
        .collect();
    kids.sort();
    for p in kids {
        let dot = fs::symlink_metadata(p.join(".git")).ok();
        let s = p.to_string_lossy().to_string();
        if dot.as_ref().is_some_and(|m| m.is_dir()) {
            out.found.push(s);
            continue;
        }
        if dot.is_some() || p.parent().is_some_and(|q| checkouts.contains(q)) {
            checkouts.insert(p.clone());
        } else {
            out.plain.push(s);
        }
        if depth < 2 {
            visit(&p, depth + 1, out, checkouts);
        }
    }
}

/// What a scan of the repositories found.
#[derive(Debug, Default, Clone)]
pub struct Scan {
    pub ok: bool,
    pub repos: Vec<Repo>,
    pub code_repos: Vec<Repo>,
    pub plain: Vec<String>,
    pub refused: Vec<String>,
    /// The paths the registry lists, for the owner test of a worktree.
    pub listed: Vec<String>,
}

/// `scanOnce`: the registry's repositories, then those under `roots` (`None`: the known repositories' parent folders;
/// an empty list: no search). A registry that cannot be read gives `ok` false and nothing found.
pub fn scan_repos(registry: &str, roots: Option<Vec<String>>, home: &str) -> Scan {
    let Some(entries) = registry_entries(registry) else {
        return Scan::default();
    };
    let mut repos: Vec<Repo> = Vec::new();
    let mut seen_base: HashSet<String> = HashSet::new();
    for base in entries.iter().filter_map(|e| e.0.clone()) {
        if !seen_base.insert(base.clone()) {
            continue;
        }
        if let Some(r) = resolve_repo(&base, home) {
            if !repos.iter().any(|x| x.real_repo == r.real_repo) {
                repos.push(r);
            }
        }
    }
    let real_home =
        fs::canonicalize(home).map_or(home.to_string(), |p| p.to_string_lossy().to_string());
    let roots = roots.unwrap_or_else(|| {
        let mut v: Vec<String> = Vec::new();
        for r in &repos {
            if let Some(d) = Path::new(&r.real_repo)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
            {
                if d != real_home && within(&d, &real_home) && !v.contains(&d) {
                    v.push(d);
                }
            }
        }
        v
    });
    let found = find_code_repos(&roots);
    let mut seen: HashSet<String> = repos.iter().map(|r| r.real_repo.clone()).collect();
    let mut code_repos = Vec::new();
    for p in &found.found {
        if let Some(r) = resolve_repo(p, home) {
            if seen.insert(r.real_repo.clone()) {
                code_repos.push(r);
            }
        }
    }
    Scan {
        ok: true,
        repos,
        code_repos,
        plain: found.plain,
        refused: found.refused,
        listed: entries.into_iter().filter_map(|e| e.1).collect(),
    }
}

/// The `repoRoots` mark: "" is the known repositories' parent folders (`None`), "none" no search.
pub fn roots_of(mark: &str) -> Option<Vec<String>> {
    let t = mark.trim();
    if t.is_empty() {
        return None;
    }
    Some(if t == "none" {
        Vec::new()
    } else {
        t.split(':')
            .filter(|p| p.starts_with('/'))
            .map(String::from)
            .collect()
    })
}

// ── the finders ─────────────────────────────────────────────────────────────

/// A linked worktree found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedCopy {
    pub path: String,
    pub rec: WorktreeRecord,
    pub repo: Repo,
}

/// `linkedCopies`: never the main checkout; outside `.claude/worktrees/` only with `anywhere`.
pub fn linked_copies(scan: &Scan, anywhere: bool) -> Vec<LinkedCopy> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for repo in scan.repos.iter().chain(scan.code_repos.iter()) {
        for rec in &repo.records {
            let Ok(real) = fs::canonicalize(&rec.path) else {
                continue;
            };
            let real = real.to_string_lossy().to_string();
            let outside = Path::new(&real)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                != repo.real_wt_root;
            if real == repo.real_repo
                || (outside
                    && (!anywhere || repo.records.first().map(|r| &r.path) == Some(&rec.path)))
            {
                continue;
            }
            if seen.insert(real) {
                out.push(LinkedCopy {
                    path: rec.path.clone(),
                    rec: rec.clone(),
                    repo: repo.clone(),
                });
            }
        }
    }
    out
}

/// A folder with no `.git` that copies a known repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainCopy {
    pub path: String,
    pub id: String,
    pub repo: String,
}

/// `plainCopies`: the first known repository whose remote default branch has every top-level name in the folder.
pub fn plain_copies(
    scan: &Scan,
    tops: &mut dyn FnMut(&str) -> Option<Vec<String>>,
) -> Vec<PlainCopy> {
    let known: Vec<&Repo> = scan.repos.iter().chain(scan.code_repos.iter()).collect();
    let mut out = Vec::new();
    for dir in &scan.plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        let real = real.to_string_lossy().to_string();
        if known.iter().any(|r| r.real_repo == real) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        for r in &known {
            if let Some(top) = tops(&r.real_repo).filter(|t| !t.is_empty()) {
                if top.iter().all(|n| names.contains(n)) {
                    let id = Path::new(&real)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    out.push(PlainCopy {
                        path: real.clone(),
                        id,
                        repo: r.real_repo.clone(),
                    });
                    break;
                }
            }
        }
    }
    out
}

/// A `node_modules` or `.build` folder of a linked worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebuildable {
    pub path: String,
    pub wt: String,
    pub name: String,
    pub rec: WorktreeRecord,
    pub owned: bool,
}

/// `rebuildableFolders`: the named folders of each linked worktree (never a main checkout) of the visited repositories.
pub fn rebuildable_folders(scan: &Scan, names: &[&str]) -> Vec<Rebuildable> {
    let listed: HashSet<String> = scan
        .listed
        .iter()
        .flat_map(|p| crate::owners::path_keys(p))
        .collect();
    let mut out = Vec::new();
    for repo in scan.repos.iter().chain(scan.code_repos.iter()) {
        for rec in &repo.records {
            let Ok(wt) = fs::canonicalize(&rec.path) else {
                continue;
            };
            let wt = wt.to_string_lossy().to_string();
            if wt == repo.real_repo {
                continue;
            }
            for name in names {
                let path = format!("{wt}/{name}");
                if fs::symlink_metadata(&path).is_err() {
                    continue;
                }
                let owned = scan.ok
                    && crate::owners::path_keys(&wt)
                        .iter()
                        .any(|k| listed.contains(k));
                out.push(Rebuildable {
                    path,
                    wt: wt.clone(),
                    name: (*name).to_string(),
                    rec: rec.clone(),
                    owned,
                });
            }
        }
    }
    out
}

/// A session scratch folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scratch {
    pub path: String,
    pub id: String,
}

/// `scratchCandidates`: the folders right inside each session group (`-…`, `X--…`, `s`) of the scratch root.
pub fn scratch_candidates(root: &str) -> Vec<Scratch> {
    let Ok(real) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let group = |n: &str| {
        let b = n.as_bytes();
        n.starts_with('-')
            || n == "s"
            || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b'-' && b[2] == b'-')
    };
    let mut tops: Vec<(String, PathBuf)> = fs::read_dir(&real)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
                .filter(|(n, _)| group(n))
                .collect()
        })
        .unwrap_or_default();
    tops.sort();
    let mut out = Vec::new();
    for (_, parent) in tops {
        let mut kids: Vec<String> = fs::read_dir(&parent)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()))
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default();
        kids.sort();
        for n in kids {
            out.push(Scratch {
                path: format!("{}/{n}", parent.to_string_lossy()),
                id: n,
            });
        }
    }
    out
}

// ── the judges ──────────────────────────────────────────────────────────────

/// What only git can say of a folder. A `None` was not read, and the judge keeps the item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitFacts {
    /// `git status --porcelain --untracked-files=all` printed nothing.
    pub clean: Option<bool>,
    /// A detached HEAD is held by a branch, tag or remote ref.
    pub head_held: Option<bool>,
    /// `git check-ignore -q` accepted the folder.
    pub ignored: Option<bool>,
    /// `git ls-files` lists a file in the folder.
    pub tracked: Option<bool>,
    /// Every package file is committed and unchanged.
    pub files_committed: Option<bool>,
    /// The commit whose tree is the folder's files and that a remote still holds.
    pub pushed_commit: Option<String>,
}

const UNREAD: &str = "the look could not be read, so the judge leaves the item alone";

fn keep(why: &str) -> Verdict {
    Verdict::keep(why)
}

fn remove(rule: &str, why: &str) -> Verdict {
    let about = crate::rulejudge::rule(rule).map_or("", |r| r.about.as_str());
    Verdict::Remove(format!("rule {rule}: {about}; {why}"))
}

/// The session question: over proves the session ended; mine keeps; unread records keep.
fn session_over(owner: &OwnerAnswer, look: &Look) -> Result<bool, String> {
    if !look.owners_readable {
        return Err("session records unreadable".into());
    }
    match owner {
        OwnerAnswer::Over { .. } => Ok(true),
        OwnerAnswer::NotMine => Ok(false),
        OwnerAnswer::Mine { .. } => Err("its owner is alive: its session is not over".into()),
        OwnerAnswer::Unknown => Err("no reader could say who owns it".into()),
    }
}

fn unchanged_since(path: &str, since: i64) -> Option<bool> {
    match change_after(path, since) {
        Change::Nothing => Some(true),
        Change::At(_) => Some(false),
        Change::Unreadable => None,
    }
}

fn admin_dir(wt: &str) -> Option<PathBuf> {
    let text = fs::read_to_string(format!("{wt}/.git")).ok()?;
    let g = text
        .lines()
        .find_map(|l| l.strip_prefix("gitdir: "))?
        .trim()
        .to_string();
    Some(Path::new(wt).join(g))
}

/// `worktreeChange` is null: nothing in the files (leaving out `skip`) or in the git HEAD and reflog changed after the
/// backstop. `None` when that could not be read.
fn worktree_idle(wt: &str, skip: Option<&str>, look: &Look) -> Option<bool> {
    let since = backstop(look);
    let rd = fs::read_dir(wt).ok()?;
    if let Ok(m) = fs::symlink_metadata(wt) {
        let _ = m;
    }
    for e in rd.flatten() {
        if skip.is_some_and(|s| e.file_name().to_string_lossy() == s) {
            continue;
        }
        if !unchanged_since(&e.path().to_string_lossy(), since)? {
            return Some(false);
        }
    }
    let admin = admin_dir(wt)?;
    for f in ["HEAD", "logs/HEAD"] {
        let p = admin.join(f);
        if p.exists() && !unchanged_since(&p.to_string_lossy(), since)? {
            return Some(false);
        }
    }
    Some(true)
}

/// `worktree`: a linked worktree whose session is over, or that no session owns and that was idle; git does not lock it;
/// its repository keeps its commits; it is clean; nothing uses it.
pub fn judge_worktree(c: &LinkedCopy, owner: &OwnerAnswer, git: &GitFacts, look: &Look) -> Verdict {
    if !look.read {
        return keep(UNREAD);
    }
    if let Some(w) = not_plain_folder(&c.path).filter(|w| *w == "gone") {
        return keep(w);
    }
    let over = match session_over(owner, look) {
        Ok(o) => o,
        Err(w) => return keep(&w),
    };
    match fs::symlink_metadata(format!("{}/.git", c.path)) {
        Ok(m) if m.is_file() => {}
        _ => return keep("not a linked worktree"),
    }
    if c.rec.locked {
        return keep("locked");
    }
    if c.rec.prunable {
        return keep("registration only");
    }
    if !c.rec.detached
        && c.rec
            .branch
            .as_ref()
            .is_some_and(|b| c.repo.protected_branches.contains(b))
    {
        return keep("default branch");
    }
    if let Some(w) = in_use(&c.path, look) {
        return keep(w);
    }
    let Some(admin) = admin_dir(&c.path) else {
        return keep("git could not be read");
    };
    if HALF_DONE.iter().any(|n| admin.join(n).exists()) {
        return keep("a git operation is half done");
    }
    if c.rec.detached && git.head_held != Some(true) {
        return keep("detached HEAD that no ref holds");
    }
    if !over && worktree_idle(&c.path, None, look) != Some(true) {
        return keep("no session owns it, and it changed since the last restart and within the idle days, or that could not be checked");
    }
    if git.clean != Some(true) {
        return keep("it holds unsaved work, or git could not say");
    }
    remove(
        "worktrees",
        if over {
            "its session is over, it is clean, and the repository keeps its commits"
        } else {
            "no session owns it and it was unchanged since the last restart or for the idle days, it is clean, and the repository keeps its commits"
        },
    )
}

/// The `rebuildable` checks shared by rebuildable-folders and idle-node-modules. `Ok(idle)` says whether the checkout
/// was on the idle branch; `Err` is the keep.
fn rebuildable_checks(r: &Rebuildable, git: &GitFacts, look: &Look) -> Result<bool, String> {
    let (Some(_), Some(open)) = (look.cwds.as_ref(), look.open_paths.as_ref()) else {
        return Err(OPEN_FILES_FAILED.into());
    };
    let m = fs::symlink_metadata(&r.path).map_err(|_| "gone".to_string())?;
    if m.file_type().is_symlink() {
        return Err("a link".into());
    }
    if !m.is_dir() {
        return Err("not a directory".into());
    }
    if r.rec.locked {
        return Err("locked".into());
    }
    if r.rec.prunable {
        return Err("registration only".into());
    }
    if dir_has_live_cwd(look.cwds.as_deref(), &r.wt, look.unreadable_may_be_in) != Some(false)
        || open.iter().any(|p| within(p, &r.wt))
    {
        return Err("in use".into());
    }
    let files: Vec<String> = if r.name == "node_modules" {
        let lock = LOCKFILES
            .iter()
            .find(|f| Path::new(&r.wt).join(f).exists())
            .copied()
            .unwrap_or("no-lockfile");
        vec!["package.json".into(), lock.into()]
    } else {
        vec!["Package.swift".into(), "Package.resolved".into()]
    };
    // An idle checkout's folder goes even with unsaved work; the folder itself is left out of the walk.
    let idle = look.now_ms > 0 && worktree_idle(&r.wt, Some(&r.name), look) == Some(true);
    if idle {
        if !files.iter().all(|f| Path::new(&r.wt).join(f).exists()) {
            return Err("package file or lockfile missing".into());
        }
    } else if !look.low_space && !r.owned {
        return Err("no owner and space is not low".into());
    } else if git.clean != Some(true) {
        return Err("unfinished: local changes".into());
    }
    if git.ignored != Some(true) {
        return Err("not ignored by git".into());
    }
    if git.tracked != Some(false) {
        return Err("git tracks files in it".into());
    }
    if !idle && git.files_committed != Some(true) {
        return Err("package file or lockfile not committed and unchanged".into());
    }
    Ok(idle)
}

/// rebuildable-folders: keeps an idle `node_modules`, which idle-node-modules decides.
pub fn judge_rebuildable_folder(r: &Rebuildable, git: &GitFacts, look: &Look) -> Verdict {
    if !look.read {
        return keep(UNREAD);
    }
    match rebuildable_checks(r, git, look) {
        Err(w) => keep(&w),
        Ok(true) if r.name == "node_modules" => keep("idle: idle-node-modules decides it"),
        Ok(_) => remove("rebuildable-folders", "it can be made again"),
    }
}

/// idle-node-modules: keeps what is not on the idle branch.
pub fn judge_idle_node_modules(r: &Rebuildable, git: &GitFacts, look: &Look) -> Verdict {
    if !look.read {
        return keep(UNREAD);
    }
    match rebuildable_checks(r, git, look) {
        Err(w) => keep(&w),
        Ok(false) => keep("its checkout changed since the last restart or within the idle days"),
        Ok(true) => remove("idle-node-modules", "its checkout is idle"),
    }
}

/// `scratch`: a session's scratch folder whose session is over, or that was unchanged since the backstop; nothing uses
/// it; and no git copy inside holds unsaved work (a `.git` inside needs `git` to say `Clean`).
pub fn judge_scratch(s: &Scratch, owner: &OwnerAnswer, git: GitAnswer, look: &Look) -> Verdict {
    if !look.read {
        return keep(UNREAD);
    }
    if let Some(w) = not_plain_folder(&s.path) {
        return keep(w);
    }
    let over = match session_over(owner, look) {
        Ok(o) => o,
        Err(w) => return keep(&w),
    };
    if !over && unchanged_since(&s.path, backstop(look)) != Some(true) {
        return keep("it changed since the last restart or within the idle days, or that could not be checked");
    }
    if let Some(w) = in_use(&s.path, look) {
        return keep(w);
    }
    if !matches!(git, GitAnswer::NotARepo | GitAnswer::Clean) {
        return keep("a git copy inside may hold unsaved work, or git could not say");
    }
    remove(
        "session-scratch",
        if over {
            "its session is over, nothing uses it, and no git copy inside holds unsaved work"
        } else {
            "nothing in it changed since the last restart or for the idle days, nothing uses it, and no git copy inside holds unsaved work"
        },
    )
}

/// `plainCopy`: a folder with no `.git` that is one commit a remote still holds, idle, and not in use.
pub fn judge_plain_copy(
    c: &PlainCopy,
    owner: &OwnerAnswer,
    git: &GitFacts,
    look: &Look,
) -> Verdict {
    if !look.read {
        return keep(UNREAD);
    }
    if let Some(w) = not_plain_folder(&c.path) {
        return keep(w);
    }
    if fs::symlink_metadata(format!("{}/.git", c.path)).is_ok() {
        return keep("it holds a git link");
    }
    let over = match session_over(owner, look) {
        Ok(o) => o,
        Err(w) => return keep(&w),
    };
    if let Some(w) = in_use(&c.path, look) {
        return keep(w);
    }
    if !over && unchanged_since(&c.path, backstop(look)) != Some(true) {
        return keep("it changed since the last restart or within the idle days, or that could not be checked");
    }
    if nested_or_link_out(&c.path).is_some() {
        return keep("a nested repository, a link out, or files that could not be read");
    }
    let Some(commit) = git.pushed_commit.as_ref() else {
        return keep("its files are no commit a remote still holds, or git could not say");
    };
    remove(
        "plain-copies",
        &format!(
            "a plain copy whose files all match commit {} on the remote, unchanged since the last restart or for the idle days, and nothing uses it",
            &commit[..commit.len().min(12)]
        ),
    )
}

/// `nestedRepoOrLinkOut`: a `.git` below the top, or a link resolving outside the folder.
pub fn nested_or_link_out(dir: &str) -> Option<&'static str> {
    let Ok(real) = fs::canonicalize(dir) else {
        return Some("files unreadable");
    };
    let real = real.to_string_lossy().to_string();
    let mut stack = vec![PathBuf::from(dir)];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            return Some("files unreadable");
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(t) = e.file_type() else {
                return Some("files unreadable");
            };
            if name == ".git" && cur != Path::new(dir) {
                return Some("a nested repository");
            }
            if t.is_symlink() {
                match fs::canonicalize(&p) {
                    Ok(target) if within(&target.to_string_lossy(), &real) => {}
                    _ => return Some("a link out"),
                }
            } else if t.is_dir() && name != ".git" {
                stack.push(p);
            }
        }
    }
    None
}
