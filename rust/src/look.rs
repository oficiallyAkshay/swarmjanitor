//! The look the judge reads, taken once for a walk: the working folders of live processes, the files open, the process
//! list, the protected list and the times. `Look::default()` is a look nobody took and keeps everything; this part takes a
//! real one, with no program started (`sys::procfiles`, `sysctl`).
//!
//! Fails closed. A list that cannot be read is `None`, and the judge keeps what needs it. A process of this user whose
//! working folder or files the kernel refuses may be inside any folder (`unreadable_may_be_in`), and its files are then
//! unknown. A process that ended between the list and its read holds nothing. Processes of other users are not read:
//! the kernel refuses them to a normal user, as it refuses `lsof`.
//!
//! Limits: the command of a process is the kernel's short name (16 characters), so "a live process names it" sees a
//! name and not the arguments; the open-files and working-folder reads are the part measured later on the Mac (see
//! docs/rust.md). The protected list holds the open-sessions entry of `src/facts.json`, by name; the engine entry (a path in the command line) and
//! the app entry (a program in an Applications folder) need arguments or paths and are not ported, and the judge keeps a process it cannot name.

use crate::judge::Look;
use crate::sys::procfiles::Peek;
use crate::types::{ProcRef, Process};

/// What a look is built from: the process list and the three readers, so a test can give them without a Mac.
pub struct Inputs<'a> {
    pub now_ms: i64,
    pub boot_ms: i64,
    pub idle_days: i64,
    pub low_space: bool,
    pub user_id: u32,
    pub owners_readable: bool,
    pub home: &'a str,
    /// `CLAUDE_CONFIG_DIR`, when set.
    pub claude_dir: Option<&'a str>,
    pub procs: Option<Vec<Process>>,
    pub cwd_of: &'a dyn Fn(i32) -> Peek<String>,
    pub open_of: &'a dyn Fn(i32) -> Peek<Vec<String>>,
}

/// The command entry of the protected list a short process name can carry (`protected` in `src/facts.json`).
const PROTECTED_COMMANDS: [&str; 1] = ["claude"];

/// The folders no rule reaches, as (name, root): the roots of `neverReachedRoots` in `src/protected.mjs`.
pub fn never_reached_roots(home: &str, claude_dir: Option<&str>) -> Vec<(String, String)> {
    let lib = format!("{home}/Library");
    let mut v: Vec<(String, String)> = vec![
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
        v.push((
            "a browser profile".into(),
            format!("{lib}/Application Support/{b}"),
        ));
    }
    for r in ["Safari", "Containers/com.apple.Safari", "Mozilla"] {
        v.push(("a browser profile".into(), format!("{lib}/{r}")));
    }
    for r in ["Application Support", "Containers", "Group Containers"] {
        v.push(("app data".into(), format!("{lib}/{r}")));
    }
    v.push(("app data".into(), "/Library/Application Support".into()));
    let mut dirs = vec![format!("{home}/.claude")];
    if let Some(c) = claude_dir.filter(|c| !c.is_empty() && *c != dirs[0]) {
        dirs.push(c.to_string());
    }
    for d in dirs {
        for f in ["projects", "history.jsonl", "sessions"] {
            v.push(("Claude session history".into(), format!("{d}/{f}")));
        }
    }
    v
}

/// The look for `inputs`. Reads the working folder and open files of each process of this user, once.
pub fn assemble(inputs: Inputs) -> Look {
    let mut cwds = Some(Vec::new());
    let mut open = Some(Vec::new());
    let mut unreadable = false;
    if let Some(procs) = inputs.procs.as_ref() {
        for p in procs.iter().filter(|p| p.uid == inputs.user_id) {
            match (inputs.cwd_of)(p.pid) {
                Peek::Got(c) => {
                    if let Some(v) = cwds.as_mut() {
                        v.push(c);
                    }
                }
                Peek::Gone => continue,
                Peek::Denied => unreadable = true,
            }
            match (inputs.open_of)(p.pid) {
                Peek::Got(paths) => {
                    if let Some(v) = open.as_mut() {
                        v.extend(paths);
                    }
                }
                Peek::Gone => {}
                Peek::Denied => open = None,
            }
        }
    } else {
        // No process list: nothing says who is inside any folder.
        cwds = None;
        open = None;
    }
    Look {
        read: true,
        now_ms: inputs.now_ms,
        boot_ms: inputs.boot_ms,
        idle_days: inputs.idle_days,
        low_space: inputs.low_space,
        user_id: inputs.user_id,
        owners_readable: inputs.owners_readable,
        cwds,
        open_paths: open,
        unreadable_may_be_in: unreadable,
        procs: inputs.procs.map(|ps| {
            ps.into_iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command,
                })
                .collect()
        }),
        protected: Some(PROTECTED_COMMANDS.iter().map(|s| s.to_string()).collect()),
        never_reached: never_reached_roots(inputs.home, inputs.claude_dir),
        system_flagged: Vec::new(),
    }
}

/// A look of this machine now, or `None` when the start time cannot be read (the judge then keeps everything).
/// `owners_readable` is whether the session records could be read.
pub fn take_look(idle_days: i64, low_space: bool, owners_readable: bool) -> Option<Look> {
    let boot_ms = crate::sys::procfiles::boot_ms()?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let home = std::env::var("HOME").ok().filter(|h| h.starts_with('/'))?;
    let claude_dir = std::env::var("CLAUDE_CONFIG_DIR").ok();
    let procs = crate::sys::kern_proc_all().map(|t| crate::readings::parse_where(&t, &|_| true));
    Some(assemble(Inputs {
        now_ms,
        boot_ms,
        idle_days,
        low_space,
        user_id: crate::sys::current_uid(),
        owners_readable,
        home: &home,
        claude_dir: claude_dir.as_deref(),
        procs,
        cwd_of: &crate::sys::procfiles::proc_cwd,
        open_of: &crate::sys::procfiles::proc_open_paths,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, uid: u32) -> Process {
        Process {
            pid,
            ppid: 1,
            uid,
            command: format!("cmd{pid}"),
            ..Process::default()
        }
    }

    fn inputs<'a>(
        procs: Option<Vec<Process>>,
        cwd_of: &'a dyn Fn(i32) -> Peek<String>,
        open_of: &'a dyn Fn(i32) -> Peek<Vec<String>>,
    ) -> Inputs<'a> {
        Inputs {
            now_ms: 5_000,
            boot_ms: 1_000,
            idle_days: 7,
            low_space: false,
            user_id: 501,
            owners_readable: true,
            home: "/h",
            claude_dir: None,
            procs,
            cwd_of,
            open_of,
        }
    }

    #[test]
    fn a_full_read_gives_cwds_open_files_processes_protected_list_and_times() {
        let cwd = |pid: i32| Peek::Got(format!("/work/{pid}"));
        let open = |pid: i32| Peek::Got(vec![format!("/open/{pid}")]);
        let l = assemble(inputs(Some(vec![proc(7, 501), proc(8, 0)]), &cwd, &open));
        assert!(l.read);
        assert_eq!(l.cwds, Some(vec!["/work/7".to_string()])); // another user's process is not read
        assert_eq!(l.open_paths, Some(vec!["/open/7".to_string()]));
        assert!(!l.unreadable_may_be_in);
        assert_eq!(l.procs.as_ref().map(|p| p.len()), Some(2));
        assert_eq!((l.now_ms, l.boot_ms, l.idle_days), (5_000, 1_000, 7));
        assert!(l.protected.as_ref().is_some_and(|p| !p.is_empty()));
        assert!(l
            .never_reached
            .contains(&("Downloads".to_string(), "/h/Downloads".to_string())));
    }

    #[test]
    fn a_refused_read_of_a_process_of_this_user_fails_closed() {
        let cwd = |pid: i32| {
            if pid == 7 {
                Peek::Denied
            } else {
                Peek::Got("/a".into())
            }
        };
        let open = |_: i32| Peek::Denied;
        let l = assemble(inputs(Some(vec![proc(7, 501), proc(9, 501)]), &cwd, &open));
        assert!(l.unreadable_may_be_in);
        assert_eq!(l.open_paths, None);
    }

    #[test]
    fn a_process_that_ended_holds_nothing_and_is_not_unknown() {
        let cwd = |_: i32| Peek::Gone;
        let open = |_: i32| Peek::Gone;
        let l = assemble(inputs(Some(vec![proc(7, 501)]), &cwd, &open));
        assert!(!l.unreadable_may_be_in);
        assert_eq!(l.cwds, Some(vec![]));
        assert_eq!(l.open_paths, Some(vec![]));
    }

    #[test]
    fn no_process_list_leaves_everything_unknown() {
        let cwd = |_: i32| Peek::Got("/a".into());
        let open = |_: i32| Peek::Got(vec![]);
        let l = assemble(inputs(None, &cwd, &open));
        assert_eq!((l.cwds, l.open_paths, l.procs), (None, None, None));
    }

    #[test]
    fn the_claude_folder_of_the_environment_is_never_reached() {
        let r = never_reached_roots("/h", Some("/elsewhere"));
        assert!(r.iter().any(|(_, p)| p == "/elsewhere/projects"));
        assert!(r.iter().any(|(_, p)| p == "/h/.claude/sessions"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_real_readers_see_this_process() {
        use crate::sys::procfiles::{proc_cwd, proc_open_paths};
        let pid = std::process::id() as i32;
        let here = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(proc_cwd(pid), Peek::Got(here));
        let f = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        match proc_open_paths(pid) {
            Peek::Got(v) => assert!(v.contains(&exe)),
            other => panic!("{other:?}"),
        }
        drop(f);
        assert_eq!(proc_cwd(i32::MAX), Peek::Gone);
        assert!(crate::sys::procfiles::boot_ms().is_some_and(|b| b > 0));
    }
}
