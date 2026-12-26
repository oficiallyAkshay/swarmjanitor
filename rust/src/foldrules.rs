//! The folder rules that carry a proven judge kind, ported from `src/rules/dev-caches.mjs`,
//! `src/rules/claude-vm-images.mjs` and the `devCache` and `vm` checks of `src/judge.mjs` (`proven`): the kind's checks in
//! the Node order, then the rule's own, then the answer. It reads and answers; a `Remove` is only the answer. A state
//! that cannot be read (a look nobody took, open files, processes, a folder gone) keeps the folder.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::judge::{in_use, Look};
use crate::rulejudge::rule;
use crate::types::Verdict;
use crate::types::{GitAnswer, OwnerAnswer, ProcRef};

/// The folder rules whose finding code and checks are ported here.
pub const FOLDER_PORTED: [&str; 17] = [
    "idle-node-modules",
    "rebuildable-folders",
    "session-scratch",
    "worktrees",
    "plain-copies",
    "temp-entries",
    "private-tmp-folders",
    "listed-run-folders",
    "finished-board-runs",
    "module-caches",
    "dev-caches",
    "claude-vm-images",
    "uv-cache-entries",
    "chrome-copies",
    "test-folders",
    "closed-ticket-folders",
    "playwright-browsers",
];

/// The least a developer cache must hold to be worth removing (`RELIEF.backMinBytes`).
pub const BACK_MIN_BYTES: u64 = 1024 * 1024;

/// One developer cache found: `go_mod_cache` marks Go's read-only module cache, which only `go clean -modcache` clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevCache {
    pub path: String,
    pub go_mod_cache: bool,
    pub go_bin: Option<String>,
}

/// The listed cache folders that exist and belong to `uid` (`find` of dev-caches). One that cannot be read is not found.
pub fn find_dev_caches(
    dirs: &[String],
    go_mod_dir: Option<&str>,
    go_bin: Option<&str>,
    uid: u32,
) -> Vec<DevCache> {
    dirs.iter()
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.uid() == uid))
        .map(|p| {
            let go = go_mod_dir == Some(p.as_str());
            DevCache {
                path: p.clone(),
                go_mod_cache: go,
                go_bin: if go { go_bin.map(str::to_string) } else { None },
            }
        })
        .collect()
}

/// The `claudevm.bundle` of each `vm_bundles` root that exists and belongs to `uid` (`find` of claude-vm-images).
pub fn find_vm_images(roots: &[String], uid: u32) -> Vec<String> {
    roots
        .iter()
        .filter(|r| {
            fs::metadata(r).is_ok_and(|m| m.uid() == uid)
                && fs::symlink_metadata(Path::new(r).join("claudevm.bundle")).is_ok()
        })
        .map(|r| format!("{r}/claudevm.bundle"))
        .collect()
}

/// `plainDir`: a folder that is not a link; a path that cannot be read keeps.
fn plain_dir(path: &str) -> Option<&'static str> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_dir() => None,
        _ => Some("not a plain directory"),
    }
}

/// `holdsBytes`: at least `want` bytes of blocks in the folder; counting stops at `want`. No link is followed.
pub fn holds_bytes(path: &str, want: u64) -> bool {
    let mut bytes = 0u64;
    let mut stack = vec![std::path::PathBuf::from(path)];
    while let Some(at) = stack.pop() {
        let Ok(m) = fs::symlink_metadata(&at) else {
            break;
        };
        bytes += m.blocks() * 512;
        if bytes >= want {
            return true;
        }
        if m.is_dir() {
            let Ok(entries) = fs::read_dir(&at) else {
                break;
            };
            stack.extend(entries.flatten().map(|e| e.path()));
        }
    }
    bytes >= want
}

fn unreadable_inside(look: &Look) -> Option<&'static str> {
    look.unreadable_may_be_in
        .then_some("a process that could not be read may be inside")
}

pub(crate) fn gone(rule_name: &str) -> Verdict {
    let about = rule(rule_name).map_or("", |r| r.about.as_str());
    Verdict::Remove(format!(
        "rule {rule_name}: {about}, its owner is gone or it is idle"
    ))
}

pub(crate) fn keep(why: &str) -> Verdict {
    Verdict::keep(why)
}

/// dev-caches: space is low, a plain folder, worth removing, not in use; then Go's module cache needs a go to run.
pub fn judge_dev_cache(c: &DevCache, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if !look.low_space {
        return keep("space is not low");
    }
    if let Some(w) = plain_dir(&c.path) {
        return keep(w);
    }
    if !holds_bytes(&c.path, BACK_MIN_BYTES) {
        return keep("it is under 1 MB, too small to free anything");
    }
    if let Some(w) = in_use(&c.path, look).or_else(|| unreadable_inside(look)) {
        return keep(w);
    }
    if c.go_mod_cache && c.go_bin.is_none() {
        return keep("go not found");
    }
    gone("dev-caches")
}

/// claude-vm-images: not in use, and not a link.
pub fn judge_vm_image(path: &str, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if let Some(w) = in_use(path, look) {
        return keep(w);
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return keep("not a plain directory");
    }
    gone("claude-vm-images")
}

/// How long an archive entry of uv's cache must have stayed unchanged (`UV_ENTRY_IDLE_MS`): one day.
pub const UV_ENTRY_IDLE_MS: i64 = 86_400_000;

/// One archive entry of uv's cache, with the environment links that point to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UvEntry {
    pub path: String,
    pub links: Vec<String>,
}

/// A command line that runs uv or uvx, at any path (`UV_COMMAND`).
fn runs_uv(command: &str) -> bool {
    command.split_whitespace().next().is_some_and(|prog| {
        let name = prog.rsplit('/').next().unwrap_or("");
        name == "uv" || name == "uvx"
    })
}

/// `find` of uv-cache-entries. `holders` are the pids that hold the cache lock; `None` (not read) or none gives nothing:
/// with no holder `uv cache prune` is the way. A bucket of `environments-v*` that cannot be read gives nothing, as an
/// entry a live process names could be offered otherwise.
pub fn find_uv_entries(
    cache_dir: &str,
    holders: Option<&[i32]>,
    procs: &[ProcRef],
) -> Vec<UvEntry> {
    if !procs.iter().any(|p| runs_uv(&p.command)) {
        return Vec::new();
    }
    if holders.is_none_or(<[i32]>::is_empty) {
        return Vec::new();
    }
    let Ok(archive) = fs::canonicalize(Path::new(cache_dir).join("archive-v0")) else {
        return Vec::new();
    };
    let Some(links) = uv_env_links(cache_dir) else {
        return Vec::new();
    };
    let Ok(rd) = fs::read_dir(&archive) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let path = archive.join(&n).to_string_lossy().to_string();
            let l = links
                .iter()
                .filter(|(t, _)| *t == path)
                .map(|(_, l)| l.clone())
                .collect();
            UvEntry { path, links: l }
        })
        .collect()
}

/// (target, link) of each link in the cache's `environments-v*` folders; `None` when a bucket cannot be read.
fn uv_env_links(cache_dir: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for b in fs::read_dir(cache_dir).ok()?.flatten() {
        let bucket = b.file_name().to_string_lossy().to_string();
        let digits = bucket.strip_prefix("environments-v");
        if !digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())) {
            continue;
        }
        for e in fs::read_dir(b.path()).ok()?.flatten() {
            if let Ok(t) = fs::canonicalize(e.path()) {
                out.push((
                    t.to_string_lossy().to_string(),
                    e.path().to_string_lossy().to_string(),
                ));
            }
        }
    }
    Some(out)
}

/// uv-cache-entries: still there, space is low, a plain folder, not in use; then no live process names a linked
/// environment and the entry has not changed in a day.
pub fn judge_uv_entry(e: &UvEntry, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    let Ok(meta) = fs::symlink_metadata(&e.path) else {
        return keep("gone since it was listed");
    };
    if !look.low_space {
        return keep("space is not low");
    }
    if let Some(w) = plain_dir(&e.path) {
        return keep(w);
    }
    if let Some(w) = in_use(&e.path, look).or_else(|| unreadable_inside(look)) {
        return keep(w);
    }
    for l in &e.links {
        let open = look
            .open_paths
            .as_ref()
            .is_some_and(|o| o.iter().any(|p| p == l || p.starts_with(&format!("{l}/"))));
        let named = look
            .procs
            .as_ref()
            .is_none_or(|ps| ps.iter().any(|p| p.command.contains(l.as_str())));
        if open || named {
            return keep("a live process names an environment linked to it");
        }
    }
    if look.now_ms - meta.mtime() * 1000 - meta.mtime_nsec() / 1_000_000 < UV_ENTRY_IDLE_MS {
        return keep("changed in the last day");
    }
    gone("uv-cache-entries")
}

/// The failure texts of a list that could not be read (`OPEN_FILES_FAILED`, `PROCESSES_FAILED` of the Mac platform).
pub(crate) const OPEN_FILES_FAILED: &str = "lsof failed";
const PROCESSES_FAILED: &str = "ps failed";

/// `notPlainFolder` of `src/rebuildables.mjs`: why a path that must be a plain folder is not one.
pub(crate) fn not_plain_folder(path: &str) -> Option<&'static str> {
    match fs::symlink_metadata(path) {
        Err(_) => Some("gone"),
        Ok(m) if m.file_type().is_symlink() => Some("a link"),
        Ok(m) if m.is_dir() => None,
        Ok(_) => Some("not a directory"),
    }
}

/// The prefix Chrome gives a copy of its own code folder.
const COPY_PREFIX: &str = "code_sign_clone.";

/// `find` of chrome-copies: each `code_sign_clone.*` right inside a root that exists, belongs to `uid` and resolves to
/// a folder `root_ok` accepts (macOS's own shape). A root that cannot be read has none to find.
pub fn find_chrome_copies(
    roots: &[String],
    root_ok: &dyn Fn(&str) -> bool,
    uid: u32,
) -> Vec<String> {
    let mut found = Vec::new();
    for root in roots {
        let Ok(real) = fs::canonicalize(root) else {
            continue;
        };
        let real_s = real.to_string_lossy().to_string();
        if !root_ok(&real_s) || !fs::metadata(&real).is_ok_and(|m| m.uid() == uid) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(COPY_PREFIX))
            .collect();
        names.sort();
        found.extend(names.into_iter().map(|n| format!("{real_s}/{n}")));
    }
    found
}

/// The browser program itself: the command up to its first option ends in the app's own binary name.
fn is_chrome(command: &str) -> bool {
    let head = command.split(" -").next().unwrap_or("").trim_end();
    ["Google Chrome", "Chromium"].iter().any(|n| {
        head.strip_suffix(*n)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    })
}

/// `ps` gives a start time to the second only: a Chrome this close to the copy's birth counts as started before it.
const PS_CLOCK_SLACK_MS: i64 = 5_000;

/// chrome-copies: both lists known, a plain folder, no file open inside, and no Chrome older than the copy running.
/// A Chrome whose start time could not be read (0) counts as older.
pub fn judge_chrome_copy(path: &str, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    let Some(open) = look.open_paths.as_ref() else {
        return keep(OPEN_FILES_FAILED);
    };
    let Some(procs) = look.procs.as_ref() else {
        return keep(PROCESSES_FAILED);
    };
    let Ok(m) = fs::symlink_metadata(path) else {
        return keep("gone since it was listed");
    };
    if m.file_type().is_symlink() || !m.is_dir() {
        return keep("not a plain directory");
    }
    if open.iter().any(|p| crate::liveness::within(p, path)) {
        return keep("a process has a file open inside");
    }
    // The later of birth and change time: a file system without birth times, or a copy changed since, only makes more
    // running Chromes count as older.
    let birth = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    let ctime = m.ctime() * 1000 + m.ctime_nsec() / 1_000_000;
    let made = birth.max(ctime);
    if procs
        .iter()
        .any(|p| is_chrome(&p.command) && p.started_ms <= made + PS_CLOCK_SLACK_MS)
    {
        return keep("a Chrome started before it is running");
    }
    gone("chrome-copies")
}

/// One `<pid>-<name>` folder inside a listed test folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFolder {
    pub path: String,
    pub test_pid: i32,
}

/// `find` of test-folders: the `<pid>-<name>` entries right inside each listed folder that is an absolute, existing,
/// real directory (a link or a missing one is refused). Nothing is listed by default. A link is never followed.
pub fn find_test_folders(listed: &[String]) -> Vec<TestFolder> {
    let mut out = Vec::new();
    for dir in listed {
        let ok = Path::new(dir).is_absolute()
            && fs::symlink_metadata(dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
        let Some(real) = ok.then(|| fs::canonicalize(dir).ok()).flatten() else {
            continue;
        };
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        for n in names {
            let digits = n.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && n.len() > digits + 1 && n.as_bytes()[digits] == b'-' {
                if let Ok(pid) = n[..digits].parse::<i32>() {
                    out.push(TestFolder {
                        path: format!("{}/{n}", real.to_string_lossy()),
                        test_pid: pid,
                    });
                }
            }
        }
    }
    out
}

/// test-folders: a plain folder, open files known, its run not alive, no file open inside. A process list that cannot
/// be read keeps it: the run may be alive.
pub fn judge_test_folder(t: &TestFolder, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if let Some(w) = not_plain_folder(&t.path) {
        return keep(w);
    }
    let Some(open) = look.open_paths.as_ref() else {
        return keep(OPEN_FILES_FAILED);
    };
    let Some(procs) = look.procs.as_ref() else {
        return keep(PROCESSES_FAILED);
    };
    if procs.iter().any(|p| p.pid == t.test_pid) {
        return keep(&format!("process {} is running", t.test_pid));
    }
    if open.iter().any(|p| crate::liveness::within(p, &t.path)) {
        return keep("a process has a file open inside");
    }
    if let Some(w) = unreadable_inside(look) {
        return keep(w);
    }
    gone("test-folders")
}

/// `find` of closed-ticket-folders: each plain folder right inside a board's `work` folder that can be resolved. A `work`
/// folder that cannot be resolved or listed has none to find, so nothing from it is judged.
pub fn find_closed_ticket_folders(works: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for work in works {
        let Ok(root) = fs::canonicalize(work) else {
            continue;
        };
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        out.extend(
            names
                .into_iter()
                .map(|n| format!("{}/{n}", root.to_string_lossy())),
        );
    }
    out
}

/// closed-ticket-folders: its owner readable and over, not in use, no git work saved only there. A live owner (an open
/// or unknown ticket) keeps it; so does an owner no reader claims, a records file that could not be read and a git
/// answer that is not clean.
pub fn judge_closed_ticket_folder(
    path: &str,
    owner: &OwnerAnswer,
    git: GitAnswer,
    look: &Look,
) -> Verdict {
    judge_board_folder("closed-ticket-folders", path, owner, git, look)
}

/// finished-board-runs: judged as closed-ticket-folders is, with the run's state as the owner.
pub fn judge_finished_board_run(
    path: &str,
    owner: &OwnerAnswer,
    git: GitAnswer,
    look: &Look,
) -> Verdict {
    judge_board_folder("finished-board-runs", path, owner, git, look)
}

fn judge_board_folder(
    rule_name: &str,
    path: &str,
    owner: &OwnerAnswer,
    git: GitAnswer,
    look: &Look,
) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    match owner {
        OwnerAnswer::Unknown => {
            return keep("its owner cannot be read: session records unreadable")
        }
        OwnerAnswer::Mine { who } => return Verdict::Keep(format!("its owner is alive: {who}")),
        OwnerAnswer::NotMine => return keep("no ticket board owns it, so it stays"),
        OwnerAnswer::Over { .. } => {}
    }
    if let Some(w) = in_use(path, look).or_else(|| unreadable_inside(look)) {
        return keep(w);
    }
    match git {
        GitAnswer::Unknown => return keep("a git checkout that could not be checked"),
        GitAnswer::Dirty => return keep("uncommitted or untracked files"),
        GitAnswer::Unpushed => return keep("commits no remote holds"),
        GitAnswer::Clean | GitAnswer::NotARepo => {}
    }
    if let Some(w) = not_plain_folder(path) {
        return keep(w);
    }
    gone(rule_name)
}

fn plain_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// `find` of finished-board-runs: the run folders right inside each board's worktrees folder, or one level down inside a
/// folder no run names (`names_a_run` says whether the board's records name the path). A linked git worktree (its
/// `.git` is a file) is the worktrees rule's. A worktrees folder that cannot be resolved has none to find.
pub fn find_finished_board_runs(
    worktrees: &[String],
    names_a_run: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for w in worktrees {
        let Ok(root) = fs::canonicalize(w) else {
            continue;
        };
        for first in sorted_names(&root) {
            let path = root.join(&first);
            if !plain_real_dir(&path) {
                continue;
            }
            let level: Vec<std::path::PathBuf> = if names_a_run(&path.to_string_lossy()) {
                vec![path]
            } else {
                sorted_names(&path).iter().map(|n| path.join(n)).collect()
            };
            for p in level {
                let linked = fs::symlink_metadata(p.join(".git")).is_ok_and(|m| m.is_file());
                if plain_real_dir(&p) && !linked {
                    out.push(p.to_string_lossy().to_string());
                }
            }
        }
    }
    out
}

/// One browser build (`<name>-<revision>`) found in the Playwright browsers folder, with the builds an installed
/// playwright needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaywrightBuild {
    pub path: String,
    pub name: String,
    pub needed: std::collections::BTreeSet<String>,
}

/// The builds one `browsers.json` names, as (prefix, `<prefix>-<revision>`). `None` when the file exists and cannot be
/// read (`addBrowsers` gives false); `Some(None)` when it does not exist.
type Named = Vec<(String, String)>;
fn read_browsers(file: &str) -> Option<Option<Named>> {
    if !Path::new(file).exists() {
        return Some(None);
    }
    let text = fs::read_to_string(file).ok()?;
    let v = crate::jsonv::parse(&text)?;
    let crate::jsonv::Value::Arr(list) = v.get("browsers")? else {
        return None;
    };
    let mut out = Vec::new();
    for b in list {
        let prefix = b.get("name")?.str()?.replace('-', "_");
        let rev = match b.get("revision")? {
            crate::jsonv::Value::Str(s) => s.clone(),
            crate::jsonv::Value::Num(n) if n.fract() == 0.0 => format!("{}", *n as i64),
            _ => return None,
        };
        out.push((prefix.clone(), format!("{prefix}-{rev}")));
    }
    Some(Some(out))
}

/// `find` of playwright-browsers: the builds in the browsers folder whose family an installed playwright names. The
/// installed playwrights are the folders the `.links` files name and `repo_folders` (each visited repository's
/// `node_modules/playwright-core`). With none found, or one whose `browsers.json` cannot be read, nothing is found:
/// what is needed is not known.
pub fn find_playwright_builds(root: Option<&str>, repo_folders: &[String]) -> Vec<PlaywrightBuild> {
    let Some(root) = root.filter(|r| Path::new(r).exists()) else {
        return Vec::new();
    };
    let Ok(real) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let real_s = real.to_string_lossy().to_string();
    // One link file that cannot be read drops every link, as in Node.
    let links: Vec<String> = fs::read_dir(real.join(".links"))
        .ok()
        .and_then(|rd| {
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
                .iter()
                .map(|n| {
                    fs::read_to_string(real.join(".links").join(n))
                        .ok()
                        .map(|t| t.trim().to_string())
                })
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default();
    let folders = links
        .into_iter()
        .filter(|p| Path::new(p).exists())
        .chain(repo_folders.iter().cloned());
    let mut needed = std::collections::BTreeSet::new();
    let mut named = std::collections::BTreeSet::new();
    let mut found = 0;
    for f in folders {
        match read_browsers(&format!("{f}/browsers.json")) {
            None => return Vec::new(),
            Some(None) => {}
            Some(Some(list)) => {
                for (p, n) in list {
                    named.insert(p);
                    needed.insert(n);
                }
                found += 1;
            }
        }
    }
    if found == 0 {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(&real) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter(|n| {
            n.rsplit_once('-').is_some_and(|(p, rev)| {
                !p.is_empty()
                    && p.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
                    && !rev.is_empty()
                    && rev.bytes().all(|c| c.is_ascii_digit())
                    && named.contains(p)
            })
        })
        .map(|n| PlaywrightBuild {
            path: format!("{real_s}/{n}"),
            name: n,
            needed: needed.clone(),
        })
        .collect()
}

/// playwright-browsers: a plain folder, open files known, not needed by an installed playwright, nothing open inside.
pub fn judge_playwright_build(b: &PlaywrightBuild, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if let Some(w) = not_plain_folder(&b.path) {
        return keep(w);
    }
    let Some(open) = look.open_paths.as_ref() else {
        return keep(OPEN_FILES_FAILED);
    };
    if b.needed.contains(&b.name) {
        return keep("needed by an installed playwright");
    }
    if open.iter().any(|p| crate::liveness::within(p, &b.path)) {
        return keep("in use");
    }
    if let Some(w) = unreadable_inside(look) {
        return keep(w);
    }
    gone("playwright-browsers")
}

/// The lockfiles whose hash may name a module cache (`LOCKFILES` of `src/judge.mjs`).
pub(crate) const LOCKFILES: [&str; 6] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
];

/// One module cache found: a hash-named folder in a listed cache folder, with the repositories that were visited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleCache {
    pub path: String,
    pub name: String,
    pub repo_paths: Vec<String>,
}

/// `find` of module-caches: each hash-named entry (8 or more hex digits) of a listed folder, when it is a link or holds
/// a `node_modules` folder. A listed folder must be absolute, a real folder and no link. With no repository visited
/// nothing is found: any cache could still be in use.
pub fn find_module_caches(dirs: &[String], repo_paths: &[String]) -> Vec<ModuleCache> {
    if repo_paths.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for dir in dirs {
        let plain = Path::new(dir).is_absolute()
            && fs::symlink_metadata(dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
        let Some(real) = plain.then(|| fs::canonicalize(dir).ok()).flatten() else {
            continue;
        };
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let mut names: Vec<(String, bool)> = rd
            .flatten()
            .map(|e| {
                (
                    e.file_name().to_string_lossy().to_string(),
                    e.file_type().is_ok_and(|t| t.is_symlink()),
                )
            })
            .collect();
        names.sort();
        for (name, link) in names {
            let hash = name.len() >= 8 && name.bytes().all(|c| c.is_ascii_hexdigit());
            let path = format!("{}/{name}", real.to_string_lossy());
            let has_nm =
                fs::symlink_metadata(format!("{path}/node_modules")).is_ok_and(|m| m.is_dir());
            if hash && (link || has_nm) {
                out.push(ModuleCache {
                    path,
                    name,
                    repo_paths: repo_paths.to_vec(),
                });
            }
        }
    }
    out
}

/// module-caches: a plain folder, open files and working folders known, no repository links its `node_modules` to it, no
/// lockfile hash names it, nothing in use.
pub fn judge_module_cache(c: &ModuleCache, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if let Some(w) = not_plain_folder(&c.path) {
        return keep(w);
    }
    let (Some(_), Some(open)) = (look.cwds.as_ref(), look.open_paths.as_ref()) else {
        return keep(OPEN_FILES_FAILED);
    };
    for p in &c.repo_paths {
        let link = Path::new(p).join("node_modules");
        let Ok(m) = fs::symlink_metadata(&link) else {
            continue;
        };
        if !m.file_type().is_symlink() {
            continue;
        }
        let Ok(to) = fs::read_link(&link) else {
            continue;
        };
        let at = lexical(&link.parent().unwrap_or(Path::new("/")).join(to));
        if crate::liveness::within(&at, &c.path) {
            return keep("a repository links to it");
        }
    }
    for p in &c.repo_paths {
        for f in LOCKFILES {
            if let Ok(bytes) = fs::read(Path::new(p).join(f)) {
                let hex: String = crate::lookprint::sha256(&bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                if hex.starts_with(&c.name.to_lowercase()) {
                    return keep("a repository's lockfile hash needs it");
                }
            }
        }
    }
    let live =
        crate::liveness::dir_has_live_cwd(look.cwds.as_deref(), &c.path, look.unreadable_may_be_in);
    if live != Some(false) || open.iter().any(|p| crate::liveness::within(p, &c.path)) {
        return keep("in use, or an install runs in it");
    }
    gone("module-caches")
}

/// `path.resolve` without touching the disk: `.` and `..` folded away.
fn lexical(p: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(n) => parts.push(n.to_string_lossy().to_string()),
            _ => {}
        }
    }
    format!("/{}", parts.join("/"))
}
