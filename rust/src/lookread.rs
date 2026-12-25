//! The look of the Rust loop: the readers of the session folders, and the rest of what the judge is told (working
//! folders, open files, processes, git answer, file flags). `judge_folder` asks the judge about one folder with a real
//! owner. It only reads and starts no program; the verdict is logged, never acted on.
//!
//! Read from the settings folder (`lookconf`): the boards' runs, and the apps of the user's `rules.json` protected
//! list. Owner commands are not run (the preview starts no program): when the settings name one, the look keeps every
//! folder. Not read here: the scratch-folder number of an item. The git
//! answer cannot run git (no program is started): a folder with a `.git` entry in it or above it answers `Unknown`,
//! which keeps it, and only a folder with none answers `NotARepo`.

use crate::judge::{judge_asked, Look};
use crate::lookconf::{read_conf, LookConf};
use crate::owners::board::{Board, BoardOwner};
use crate::owners::desktop::{DesktopCache, DesktopOwner};
use crate::owners::headless::HeadlessOwner;
use crate::owners::transcripts::Transcripts;
use crate::owners::{Answer, Item as OwnerItem};
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, ProcRef, Verdict};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::rc::Rc;

/// Where the session records are (`platform.appSessionsDir`, `historyDir`, `headlessSessionsDir`, the registry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPaths {
    pub sessions_dir: String,
    pub registry: String,
    pub history_dir: String,
    pub headless_dir: String,
    pub home: String,
}

impl SessionPaths {
    /// The places on a Mac, under `home`.
    pub fn under(home: &str) -> SessionPaths {
        let app = format!("{home}/Library/Application Support/Claude");
        SessionPaths {
            sessions_dir: format!("{app}/claude-code-sessions"),
            registry: format!("{app}/git-worktrees.json"),
            history_dir: format!("{home}/.claude/projects"),
            headless_dir: format!("{home}/.claude/sessions"),
            home: home.to_string(),
        }
    }
}

/// The folders no rule reaches, as (name, root): `neverReachedRoots` of `src/protected.mjs`.
pub fn never_reached_roots(home: &str, claude_config: Option<&str>) -> Vec<(String, String)> {
    let lib = format!("{home}/Library");
    let mut out: Vec<(String, String)> = vec![
        ("Downloads".into(), format!("{home}/Downloads")),
        ("the Trash".into(), format!("{home}/.Trash")),
    ];
    for b in [
        "Google/Chrome",
        "Google/Chrome Beta",
        "Google/Chrome Canary",
        "Chromium",
        "BraveSoftware",
        "Microsoft Edge",
        "Arc",
        "Vivaldi",
        "Firefox",
        "zen",
    ] {
        out.push((
            "a browser profile".into(),
            format!("{lib}/Application Support/{b}"),
        ));
    }
    for p in [
        format!("{lib}/Safari"),
        format!("{lib}/Containers/com.apple.Safari"),
        format!("{lib}/Mozilla"),
    ] {
        out.push(("a browser profile".into(), p));
    }
    for p in [
        format!("{lib}/Application Support"),
        format!("{lib}/Containers"),
        format!("{lib}/Group Containers"),
        "/Library/Application Support".to_string(),
    ] {
        out.push(("app data".into(), p));
    }
    let mut configs = vec![format!("{home}/.claude")];
    if let Some(c) = claude_config.filter(|c| !c.is_empty()) {
        if !configs.iter().any(|x| x == c) {
            configs.push(c.to_string());
        }
    }
    for c in configs {
        for f in ["projects", "history.jsonl", "sessions"] {
            out.push(("Claude session history".into(), format!("{c}/{f}")));
        }
    }
    out
}

/// The owner readers of one look: the desktop app's records and the headless session files, asked in that order.
pub struct Owners {
    desktop: DesktopOwner,
    headless: HeadlessOwner,
    boards: BoardOwner,
}

/// What stays between two looks: the readers' own caches.
#[derive(Default)]
pub struct Kept {
    desktop: DesktopCache,
    headless: HashMap<String, Option<String>>,
    cwds: CwdCache,
    /// The loop's own transcript reader, when it has one: every look asks it, so its kept folders and the file event
    /// stream carry from one look to the next. `None` builds a fresh reader for each look.
    transcripts: Option<Rc<RefCell<Transcripts>>>,
}

/// A working folder is read again after this long: a process can change folder, so an old reading is not trusted.
pub const CWD_MAX_AGE_MS: i64 = 300_000;

/// The working folder of each process already read, by pid and start time (which name one process for good) and the
/// time of the reading. A process is read when it is new, or when its reading is older than `CWD_MAX_AGE_MS`. A read
/// that failed is never kept: that process is tried again at the next look.
#[derive(Default)]
pub struct CwdCache {
    seen: HashMap<(i32, i64), (Option<String>, i64)>,
    /// Readings made since the cache was built: the calls that were not answered from the cache.
    pub reads: u64,
}

impl CwdCache {
    pub fn get(
        &mut self,
        pid: i32,
        started_ms: i64,
        now_ms: i64,
        read: impl FnOnce() -> Option<Option<String>>,
    ) -> Option<Option<String>> {
        if let Some((cwd, at)) = self.seen.get(&(pid, started_ms)) {
            if now_ms - at < CWD_MAX_AGE_MS {
                return Some(cwd.clone());
            }
        }
        self.reads += 1;
        let got = read()?;
        self.seen.insert((pid, started_ms), (got.clone(), now_ms));
        Some(got)
    }

    /// Forgets every process that is not in `live`, so the cache never holds more than the list.
    pub fn retain(&mut self, live: &HashSet<(i32, i64)>) {
        self.seen.retain(|k, _| live.contains(k));
    }
}

impl Owners {
    /// `None` when a reader cannot read its records: the judge then keeps every folder. A board that cannot be read,
    /// or an owner command that cannot be run, is such a reader.
    pub fn load(
        paths: &SessionPaths,
        kept: &mut Kept,
        alive: &dyn Fn(i32) -> bool,
        conf: &LookConf,
    ) -> Option<Owners> {
        if conf.commands > 0 {
            return None;
        }
        let mut boards = Vec::new();
        for b in &conf.boards {
            boards.push(Board::from_file(&b.db, &b.worktrees, b.work.as_deref()).ok()?);
        }
        let transcripts = match &kept.transcripts {
            Some(shared) => {
                shared.borrow_mut().end_look();
                shared.clone()
            }
            None => Rc::new(RefCell::new(Transcripts::new(&paths.history_dir, None))),
        };
        let registry = std::path::Path::new(&paths.registry)
            .exists()
            .then_some(paths.registry.as_str());
        let desktop = DesktopOwner::new(
            &paths.sessions_dir,
            registry,
            &mut kept.desktop,
            transcripts.clone(),
        )
        .ok()?;
        let headless =
            HeadlessOwner::new(&paths.headless_dir, &mut kept.headless, alive, transcripts).ok()?;
        Some(Owners {
            desktop,
            headless,
            boards: BoardOwner::new(&boards),
        })
    }

    /// `askOwners` of `src/judge.mjs`: one `no` is enough, else one `yes` is over, else no reader claims it.
    pub fn ask(&mut self, path: &str) -> OwnerAnswer {
        let item = OwnerItem {
            path: path.to_string(),
            ..OwnerItem::default()
        };
        let mut over = false;
        let answers = [
            self.desktop.ask(&item),
            self.headless.ask(&item),
            self.boards.ask(&item),
        ];
        for a in answers {
            match a {
                Answer::No(why) => return OwnerAnswer::Mine { who: why },
                Answer::Yes(_) => over = true,
                Answer::NotMine => {}
            }
        }
        if over {
            OwnerAnswer::Over {
                who: "its session".to_string(),
            }
        } else {
            OwnerAnswer::NotMine
        }
    }
}

// ── processes, working folders, open files ──────────────────────────────────

/// `proc_vnodepathinfo`: the current folder's path starts after its 152-byte `vnode_info`, 1024 bytes long.
const CWD_AT: usize = 152;
const PATH_LEN: usize = 1024;
/// `PROC_PIDVNODEPATHINFO` and the size of `proc_vnodepathinfo` (two `vnode_info_path` of 1176 bytes).
const PIDVNODEPATHINFO: i32 = 9;
const VNODEPATHINFO_SIZE: usize = 2352;
/// `PROC_PIDLISTFDS`, and the entry of `proc_fdinfo` (fd, type) with the type of a vnode.
const PIDLISTFDS: i32 = 1;
const FDINFO_SIZE: usize = 8;
const FDTYPE_VNODE: u32 = 1;
/// `vnode_fdinfowithpath`: a 24-byte `proc_fileinfo`, a 152-byte `vnode_info`, then the path.
const FD_PATH_AT: usize = 24 + 152;
const FD_PATH_SIZE: usize = FD_PATH_AT + PATH_LEN;

fn c_str(b: &[u8]) -> Option<String> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    (end > 0).then(|| String::from_utf8_lossy(&b[..end]).into_owned())
}

/// The current folder in a `proc_vnodepathinfo` answer.
pub fn parse_cwd(buf: &[u8]) -> Option<String> {
    c_str(buf.get(CWD_AT..CWD_AT + PATH_LEN)?)
}

/// The descriptors of vnodes (files and folders) in a `PROC_PIDLISTFDS` answer.
pub fn parse_vnode_fds(buf: &[u8]) -> Vec<i32> {
    buf.as_chunks::<FDINFO_SIZE>()
        .0
        .iter()
        .filter_map(|c| {
            let fd = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let kind = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            (kind == FDTYPE_VNODE).then_some(fd)
        })
        .collect()
}

/// The path in a `PROC_PIDFDVNODEPATHINFO` answer.
pub fn parse_fd_path(buf: &[u8]) -> Option<String> {
    c_str(buf.get(FD_PATH_AT..FD_PATH_AT + PATH_LEN)?)
}

/// What the kernel gives of every process, in the shape the judge reads.
#[derive(Debug, Default)]
pub struct Processes {
    pub procs: Option<Vec<ProcRef>>,
    pub cwds: Option<Vec<String>>,
    pub open_paths: Option<Vec<String>>,
    /// A process of this user could not be read: it may be inside any folder.
    pub unreadable_may_be_in: bool,
}

/// Reads the processes, their working folders and their open files. Other users' processes cannot be read by this
/// user: only the ones of `uid` count as unreadable when they fail.
pub fn read_processes(uid: u32, cache: &mut CwdCache, now_ms: i64) -> Processes {
    let mut table = crate::readings::processes_where(&|_| true);
    if table.is_empty() {
        return Processes::default();
    }
    // Full command lines of this user's processes: the protected entries and the home folder are matched in them.
    crate::readings::command_lines_where(&mut table, &|p| p.uid == uid);
    let (mut cwds, mut open, mut unreadable) = (Vec::new(), Vec::new(), false);
    cache.retain(&table.iter().map(|p| (p.pid, p.started_ms)).collect());
    for p in table.iter().filter(|p| p.uid == uid) {
        let read = || {
            crate::sys::proc_info(p.pid, PIDVNODEPATHINFO, 0, VNODEPATHINFO_SIZE)
                .map(|info| parse_cwd(&info))
        };
        let Some(cwd) = cache.get(p.pid, p.started_ms, now_ms, read) else {
            unreadable = true;
            continue;
        };
        cwds.extend(cwd);
        let Some(fds) = crate::sys::proc_info(p.pid, PIDLISTFDS, 0, 0) else {
            unreadable = true;
            continue;
        };
        for fd in parse_vnode_fds(&fds) {
            if let Some(path) = crate::sys::proc_fd_path_info(p.pid, fd, FD_PATH_SIZE)
                .as_deref()
                .and_then(parse_fd_path)
            {
                open.push(path);
            }
        }
    }
    Processes {
        procs: Some(
            table
                .iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command.clone(),
                })
                .collect(),
        ),
        cwds: Some(cwds),
        open_paths: Some(open),
        unreadable_may_be_in: unreadable,
    }
}

// ── git, file flags ─────────────────────────────────────────────────────────

const SCAN_DEPTH: usize = 8;
const SCAN_ENTRIES: usize = 20_000;

/// What git says of `path` with no program started: `NotARepo` only when neither the folder, nor anything inside it,
/// nor a folder above it holds a `.git` entry, and the scan was whole. Else `Unknown`, which keeps.
pub fn git_of_folder(path: &str) -> GitAnswer {
    let mut up = std::path::Path::new(path);
    loop {
        if up.join(".git").symlink_metadata().is_ok() {
            return GitAnswer::Unknown;
        }
        match up.parent() {
            Some(p) => up = p,
            None => break,
        }
    }
    let mut seen = 0;
    let mut stack = vec![(std::path::PathBuf::from(path), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            return GitAnswer::Unknown;
        };
        for e in rd {
            let Ok(e) = e else {
                return GitAnswer::Unknown;
            };
            seen += 1;
            if seen > SCAN_ENTRIES || e.file_name() == ".git" {
                return GitAnswer::Unknown;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth + 1 >= SCAN_DEPTH {
                    return GitAnswer::Unknown;
                }
                stack.push((e.path(), depth + 1));
            }
        }
    }
    GitAnswer::NotARepo
}

/// `uchg`, `uappnd` (user) and `schg`, `sappnd` (system) file flags: each forbids removal. `sunlnk` has no value
/// on a Mac the standard library names, so it is read as bit `0x00100000`.
const NO_REMOVE_FLAGS: u32 = 0x2 | 0x4 | 0x2_0000 | 0x4_0000 | 0x10_0000;

/// True when `flags` forbid removal.
pub fn forbids_removal(flags: u32) -> bool {
    flags & NO_REMOVE_FLAGS != 0
}

#[cfg(target_os = "macos")]
fn flags_of(m: &fs::Metadata) -> u32 {
    use std::os::macos::fs::MetadataExt;
    m.st_flags()
}

#[cfg(not(target_os = "macos"))]
fn flags_of(_m: &fs::Metadata) -> u32 {
    0
}

/// The paths inside `path` (itself included) under a flag that forbids removal. A scan that cannot finish names
/// `path` itself, which keeps the folder.
pub fn flagged_in(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = 0;
    let mut stack = vec![std::path::PathBuf::from(path)];
    while let Some(p) = stack.pop() {
        let Ok(m) = p.symlink_metadata() else {
            return vec![path.to_string()];
        };
        if forbids_removal(flags_of(&m)) {
            out.push(p.to_string_lossy().into_owned());
        }
        if m.is_dir() {
            let Ok(rd) = fs::read_dir(&p) else {
                return vec![path.to_string()];
            };
            for e in rd.flatten() {
                seen += 1;
                if seen > SCAN_ENTRIES {
                    return vec![path.to_string()];
                }
                stack.push(e.path());
            }
        }
    }
    out
}

// ── the look and the judge ──────────────────────────────────────────────────

/// One look at the machine, taken once for the folders of one walk.
pub struct Taken {
    pub look: Look,
    owners: Option<Owners>,
}

/// Takes the look with no settings (no board, no owner command, an empty protected list).
pub fn take_look(
    paths: &SessionPaths,
    kept: &mut Kept,
    now_ms: i64,
    boot_ms: i64,
    uid: u32,
    claude_config: Option<&str>,
) -> Taken {
    let conf = LookConf {
        protected: Some(Vec::new()),
        ..LookConf::default()
    };
    take_look_with(paths, kept, now_ms, boot_ms, uid, claude_config, &conf)
}

/// Takes the look: the clock, the processes, the session readers, the boards, the protected list and the folders no
/// rule reaches.
pub fn take_look_with(
    paths: &SessionPaths,
    kept: &mut Kept,
    now_ms: i64,
    boot_ms: i64,
    uid: u32,
    claude_config: Option<&str>,
    conf: &LookConf,
) -> Taken {
    let p = read_processes(uid, &mut kept.cwds, now_ms);
    let alive: HashSet<i32> = p.procs.iter().flatten().map(|r| r.pid).collect();
    let owners = Owners::load(paths, kept, &|pid| alive.contains(&pid), conf);
    Taken {
        look: Look {
            read: true,
            now_ms,
            boot_ms,
            idle_days: crate::judge::DEFAULT_IDLE_DAYS,
            low_space: false,
            user_id: uid,
            owners_readable: owners.is_some(),
            cwds: p.cwds,
            open_paths: p.open_paths,
            unreadable_may_be_in: p.unreadable_may_be_in,
            procs: p.procs,
            protected: conf.protected.clone(),
            never_reached: never_reached_roots(&paths.home, claude_config),
            system_flagged: Vec::new(),
        },
        owners,
    }
}

/// What changes when the folder at `path` is replaced or changed: its inode and times, as `folderPrint` of
/// `src/act.mjs` writes them; `None` when it cannot be read or is no folder.
pub fn folder_print(path: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_dir() {
        return None;
    }
    let ms = |s: i64, ns: i64| s as f64 * 1000.0 + ns as f64 / 1e6;
    Some(format!(
        "{}:{}:{}",
        m.ino(),
        ms(m.mtime(), m.mtime_nsec()),
        ms(m.ctime(), m.ctime_nsec())
    ))
}

/// The verdict of the judge for the folder at `path`, with a real owner read from the session folders.
pub fn judge_folder(taken: &mut Taken, path: &str) -> Verdict {
    judge_folder_asked(taken, path).0
}

/// As `judge_folder`, with the number of the question that decided it (what the cache records beside a keep).
pub fn judge_folder_asked(taken: &mut Taken, path: &str) -> (Verdict, u8) {
    let owner = taken
        .owners
        .as_mut()
        .map_or(OwnerAnswer::Unknown, |o| o.ask(path));
    let mut look = taken.look.clone();
    look.system_flagged = flagged_in(path);
    let folder = Folder {
        path: path.to_string(),
        ..Folder::default()
    };
    judge_asked(&Item::Folder(folder, owner, git_of_folder(path)), &look)
}

/// The judge of the loop: one look for each walk, then a verdict for each folder asked.
pub struct Judging {
    paths: SessionPaths,
    claude_config: Option<String>,
    uid: u32,
    /// The settings folder, read again at each look.
    dir: Option<std::path::PathBuf>,
    kept: Kept,
    taken: Option<Taken>,
    /// The look was taken for its print: the next `begin` keeps it.
    fresh: bool,
}

impl Judging {
    pub fn new(
        paths: SessionPaths,
        claude_config: Option<String>,
        uid: u32,
        dir: Option<std::path::PathBuf>,
    ) -> Judging {
        Judging {
            paths,
            claude_config,
            uid,
            dir,
            kept: Kept::default(),
            taken: None,
            fresh: false,
        }
    }

    /// Makes every look ask the loop's transcript reader, so a running engine reads the history folders once and
    /// afterwards only the ones the event stream names.
    pub fn with_transcripts(mut self, transcripts: Rc<RefCell<Transcripts>>) -> Judging {
        self.kept.transcripts = Some(transcripts);
        self
    }
}

impl crate::run::Judge for Judging {
    fn look_print(&mut self) -> Option<String> {
        self.begin();
        self.fresh = true;
        let look = &self.taken.as_ref()?.look;
        Some(crate::lookprint::look_print(
            look.owners_readable,
            look.procs.is_some(),
            None,
            look.low_space,
        ))
    }

    fn begin(&mut self) {
        if std::mem::take(&mut self.fresh) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        // The boot time is left at 0: the backstop is then the idle days alone, which keeps at least as much.
        let conf = match self.dir.as_deref() {
            Some(dir) => read_conf(dir),
            None => LookConf {
                protected: Some(Vec::new()),
                ..LookConf::default()
            },
        };
        // The shipped protected list (`src/facts.json`) comes before the user's own.
        let shipped = crate::lookconf::with_shipped(conf.protected.clone(), crate::lookconf::FACTS);
        let conf = LookConf {
            protected: shipped,
            ..conf
        };
        self.taken = Some(take_look_with(
            &self.paths,
            &mut self.kept,
            now,
            0,
            self.uid,
            self.claude_config.as_deref(),
            &conf,
        ));
    }

    fn ask(&mut self, path: &str) -> Verdict {
        self.ask_asked(path).0
    }

    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        match self.taken.as_mut() {
            Some(t) => judge_folder_asked(t, path),
            None => crate::judge::judge_asked(
                &Item::Folder(
                    Folder {
                        path: path.to_string(),
                        ..Folder::default()
                    },
                    OwnerAnswer::Unknown,
                    GitAnswer::Unknown,
                ),
                &crate::judge::Look::default(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("sj-look-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_working_folder_is_read_only_when_the_process_is_new_or_its_reading_is_old() {
        let mut c = CwdCache::default();
        let folder = || Some(Some("/a".to_string()));
        assert_eq!(c.get(7, 100, 0, folder), folder());
        assert_eq!(c.reads, 1);
        // Same process, young reading: answered from the cache, the reader is not called.
        let again = c.get(7, 100, CWD_MAX_AGE_MS - 1, || panic!("read again"));
        assert_eq!(again, folder());
        assert_eq!(c.reads, 1);
        // A new process on the same pid is read.
        c.get(7, 200, 1, folder);
        assert_eq!(c.reads, 2);
        // An old reading is read again.
        c.get(7, 100, CWD_MAX_AGE_MS, folder);
        assert_eq!(c.reads, 3);
        // A failed read is not kept: the next look tries again.
        assert_eq!(c.get(9, 1, 0, || None), None);
        assert_eq!(c.get(9, 1, 1, folder), folder());
        assert_eq!(c.reads, 5);
        // A process that left the list is forgotten.
        c.retain(&HashSet::from([(9, 1)]));
        c.get(7, 100, CWD_MAX_AGE_MS + 1, folder);
        assert_eq!(c.reads, 6);
    }

    #[test]
    fn a_working_folder_is_read_after_the_vnode_info_and_stops_at_the_nul() {
        let mut b = vec![0u8; VNODEPATHINFO_SIZE];
        b[CWD_AT..CWD_AT + 6].copy_from_slice(b"/a/b/c");
        assert_eq!(parse_cwd(&b).as_deref(), Some("/a/b/c"));
        assert_eq!(parse_cwd(&[0u8; 10]), None);
        assert_eq!(parse_cwd(&vec![0u8; VNODEPATHINFO_SIZE]), None);
    }

    #[test]
    fn only_the_vnode_descriptors_are_listed_and_a_path_is_read_after_its_header() {
        let mut b = Vec::new();
        for (fd, kind) in [(0i32, 1u32), (3, 2), (4, 1)] {
            b.extend(fd.to_le_bytes());
            b.extend(kind.to_le_bytes());
        }
        assert_eq!(parse_vnode_fds(&b), vec![0, 4]);
        let mut p = vec![0u8; FD_PATH_SIZE];
        p[FD_PATH_AT..FD_PATH_AT + 4].copy_from_slice(b"/x/y");
        assert_eq!(parse_fd_path(&p).as_deref(), Some("/x/y"));
    }

    #[test]
    fn git_is_unknown_with_a_git_entry_inside_and_not_a_repo_without() {
        let plain = scratch("plain");
        fs::create_dir_all(plain.join("a/b")).unwrap();
        let with = scratch("with");
        fs::create_dir_all(with.join("a/.git")).unwrap();
        // The temp folder itself sits in no repository on a build machine.
        let above = std::env::temp_dir().join(".git").exists();
        if !above {
            assert_eq!(git_of_folder(plain.to_str().unwrap()), GitAnswer::NotARepo);
        }
        assert_eq!(git_of_folder(with.to_str().unwrap()), GitAnswer::Unknown);
        assert_eq!(git_of_folder("/no/such/folder"), GitAnswer::Unknown);
    }

    #[test]
    fn the_flags_that_forbid_removal_are_named_and_a_plain_folder_has_none() {
        assert!(forbids_removal(0x2) && forbids_removal(0x2_0000) && forbids_removal(0x4));
        assert!(!forbids_removal(0) && !forbids_removal(0x1));
        let d = scratch("flags");
        assert!(flagged_in(d.to_str().unwrap()).is_empty());
        assert_eq!(flagged_in("/no/such/folder"), vec!["/no/such/folder"]);
    }

    #[test]
    fn the_roots_no_rule_reaches_name_the_downloads_and_the_session_history() {
        let roots = never_reached_roots("/h", Some("/c"));
        assert!(roots.contains(&("Downloads".to_string(), "/h/Downloads".to_string())));
        assert!(roots.contains(&(
            "Claude session history".to_string(),
            "/c/projects".to_string()
        )));
        assert!(roots.contains(&("app data".to_string(), "/h/Library/Containers".to_string())));
    }

    #[test]
    fn session_places_sit_under_the_home() {
        let p = SessionPaths::under("/h");
        assert_eq!(p.history_dir, "/h/.claude/projects");
        assert!(p.sessions_dir.ends_with("Claude/claude-code-sessions"));
    }
}

#[cfg(test)]
mod print_tests {
    use super::folder_print;

    #[test]
    fn a_folder_has_a_print_and_a_file_or_a_missing_path_has_none() {
        let dir = std::env::temp_dir().join(format!("sj-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = folder_print(dir.to_str().unwrap()).unwrap();
        assert_eq!(p.split(':').count(), 3);
        let f = dir.join("f");
        std::fs::write(&f, "x").unwrap();
        assert!(folder_print(f.to_str().unwrap()).is_none());
        assert!(folder_print("/no/such/path").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
