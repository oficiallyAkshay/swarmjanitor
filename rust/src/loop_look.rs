//! The loop's own look: what the judge is told about the machine, read by the loop itself. Port of the look the Node
//! engine takes before a pass (`src/judge.mjs` `Look`): the process list, the working folder of each process, the
//! files each holds open, the protected list and the boot time. Each reader comes in as a function, so a test gives
//! fixed answers and the binary gives the kernel's (`sys`: `sysctl`, `proc_pidinfo`; no program is started).
//!
//! A part that could not be read is `None`, and the judge keeps what it cannot check. Only processes of the caller's
//! own user are read for their folders and files: the kernel answers for no others. When one of those fails to answer
//! (it ended between the list and the read) `unreadable_may_be_in` is set, so no folder is called idle in that look.

use crate::json::{parse, Json};
use crate::judge::Look;
use crate::types::{ProcRef, Process};

/// The shipped protected list of the Node engine, the one file both engines read.
pub const FACTS: &str = include_str!("../../src/facts.json");

/// What the look reads from the machine.
pub struct Readers<'a> {
    /// Every process of every owner, or empty when the kernel list could not be read.
    pub procs: &'a dyn Fn() -> Vec<Process>,
    pub cwd: &'a dyn Fn(i32) -> Option<String>,
    pub open_paths: &'a dyn Fn(i32) -> Option<Vec<String>>,
    pub boot_ms: &'a dyn Fn() -> Option<i64>,
}

/// The protected list of the facts file as the judge reads it: absolute paths and command names, each matched as a
/// part of a process command. An entry the judge cannot test as a name is turned into the nearest name that keeps at
/// least as much: the app marks `*` and a name become the folder of an app bundle, a `program` pattern loses its
/// anchors. A `tree` mark is not ported (the judge asks each process alone), so the list keeps no more than Node's.
/// `None` when the facts cannot be read.
pub fn protected_list(facts: &str) -> Option<Vec<String>> {
    let list = parse(facts)?;
    let Json::Arr(entries) = list.get("protected")? else {
        return None;
    };
    let mut out = Vec::new();
    for entry in entries {
        if let Some(app) = entry.get("app").and_then(|a| a.as_str()) {
            out.push(if app == "*" {
                "/Applications/".to_string()
            } else {
                format!("{app}.app/Contents/")
            });
        } else if let Some(program) = entry.get("program").and_then(|a| a.as_str()) {
            out.push(
                program
                    .replace("(^|/)", "")
                    .replace('$', "")
                    .replace('^', ""),
            );
        } else if let Some(command) = entry.get("command").and_then(|a| a.as_str()) {
            out.push(command.to_string());
        } else {
            return None;
        }
    }
    Some(out)
}

/// Takes the look at `now_ms` for user `uid`. Starts nothing and writes nothing.
pub fn take_look(r: &Readers, now_ms: i64, uid: u32, protected: Option<Vec<String>>) -> Look {
    let list = (r.procs)();
    let mut look = Look {
        read: true,
        now_ms,
        // A boot time that cannot be read is now: nothing older than now is then called idle.
        boot_ms: (r.boot_ms)().unwrap_or(now_ms),
        user_id: uid,
        protected,
        ..Look::default()
    };
    if list.is_empty() {
        return look;
    }
    let (mut cwds, mut open, mut unreadable) = (Vec::new(), Vec::new(), false);
    for p in list.iter().filter(|p| p.uid == uid && p.pid > 1) {
        match (r.cwd)(p.pid) {
            Some(c) => cwds.push(c),
            None => unreadable = true,
        }
        match (r.open_paths)(p.pid) {
            Some(mut o) => open.append(&mut o),
            None => unreadable = true,
        }
    }
    look.procs = Some(
        list.iter()
            .map(|p| ProcRef {
                pid: p.pid,
                ppid: p.ppid,
                uid: p.uid,
                command: p.command.clone(),
            })
            .collect(),
    );
    look.cwds = Some(cwds);
    look.open_paths = Some(open);
    look.unreadable_may_be_in = unreadable;
    look
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, uid: u32, command: &str) -> Process {
        Process {
            pid,
            ppid: 1,
            uid,
            command: command.to_string(),
            ..Process::default()
        }
    }

    #[test]
    fn the_shipped_facts_give_the_three_protected_names() {
        let list = protected_list(FACTS).unwrap();
        assert!(list.contains(&"/Applications/".to_string()));
        assert!(list.contains(&"claude".to_string()));
        assert!(list.contains(&"/Outcome Factory/engine/".to_string()));
        assert_eq!(protected_list("{}"), None);
        assert_eq!(protected_list("not json"), None);
    }

    #[test]
    fn the_look_holds_the_folders_and_files_of_the_callers_own_processes_only() {
        let procs = || {
            vec![
                proc(1, 0, "launchd"),
                proc(50, 501, "node"),
                proc(60, 0, "root"),
            ]
        };
        let cwd = |pid: i32| -> Option<String> { Some(format!("/work/{pid}")) };
        let open = |pid: i32| -> Option<Vec<String>> { Some(vec![format!("/open/{pid}")]) };
        let boot = || -> Option<i64> { Some(1_000) };
        let r = Readers {
            procs: &procs,
            cwd: &cwd,
            open_paths: &open,
            boot_ms: &boot,
        };
        let look = take_look(&r, 5_000, 501, Some(vec![]));
        assert!(look.read);
        assert_eq!((look.now_ms, look.boot_ms, look.user_id), (5_000, 1_000, 501));
        assert_eq!(look.cwds, Some(vec!["/work/50".to_string()]));
        assert_eq!(look.open_paths, Some(vec!["/open/50".to_string()]));
        assert_eq!(look.procs.as_ref().map(Vec::len), Some(3));
        assert!(!look.unreadable_may_be_in);
        assert_eq!(look.protected, Some(vec![]));
    }

    #[test]
    fn a_process_that_cannot_be_read_stops_every_folder_being_called_idle() {
        let procs = || vec![proc(50, 501, "node"), proc(51, 501, "gone")];
        let cwd = |pid: i32| -> Option<String> { (pid == 50).then(|| "/work".to_string()) };
        let open = |_pid: i32| -> Option<Vec<String>> { Some(Vec::new()) };
        let boot = || -> Option<i64> { None };
        let r = Readers {
            procs: &procs,
            cwd: &cwd,
            open_paths: &open,
            boot_ms: &boot,
        };
        let look = take_look(&r, 7_000, 501, None);
        assert!(look.unreadable_may_be_in);
        assert_eq!(look.boot_ms, 7_000);
        assert_eq!(look.protected, None);
    }

    #[test]
    fn an_unreadable_process_list_leaves_every_part_unread() {
        let procs = || -> Vec<Process> { Vec::new() };
        let cwd = |_pid: i32| -> Option<String> { Some("/x".to_string()) };
        let open = |_pid: i32| -> Option<Vec<String>> { Some(Vec::new()) };
        let boot = || -> Option<i64> { Some(1) };
        let r = Readers {
            procs: &procs,
            cwd: &cwd,
            open_paths: &open,
            boot_ms: &boot,
        };
        let look = take_look(&r, 9, 501, Some(vec![]));
        assert!(look.read);
        assert!(look.procs.is_none() && look.cwds.is_none() && look.open_paths.is_none());
    }
}
