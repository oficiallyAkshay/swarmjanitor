//! The protected list of the judge, read from the real process list. Port of `protectedBy` and the shipped entries of
//! `src/protected.mjs` (`facts.json`): an app in an Applications folder (not started headless), a running Claude
//! session and everything under it, and the Outcome Factory engine and everything under it. It reads command lines that
//! the caller passes in; it starts no program.
//!
//! `Look.protected` is a list of command lines, and the judge keeps a process whose command holds one of them, so the
//! list is the command line of every process an entry covers, descendants of a `tree` entry included.

use crate::judge::Look;
use crate::types::{ProcRef, Process};
use std::collections::{HashMap, HashSet};

/// Where `command` has `.app/Contents/` under an Applications folder (of the system or of `home`), as the `*` entry.
fn in_an_app(command: &str, home: &str) -> bool {
    let sys = "/System";
    let rest = [sys, home, ""].iter().find_map(|pre| {
        command
            .strip_prefix(pre)
            .and_then(|r| r.strip_prefix("/Applications/"))
    });
    let Some(rest) = rest else { return false };
    let seg: Vec<&str> = rest.split('/').collect();
    seg.iter().enumerate().any(|(i, s)| {
        s.len() > 4
            && s.ends_with(".app")
            && seg.get(i + 1) == Some(&"Contents")
            && seg.len() > i + 2
    })
}

/// `--headless` as a word of the command line.
fn headless(command: &str) -> bool {
    command
        .split(" --headless")
        .skip(1)
        .any(|r| r.is_empty() || r.starts_with('=') || r.starts_with(char::is_whitespace))
}

/// The program is `claude`: the command, or a prefix of it before its first flag, is `claude` or ends in `/claude`.
/// A path with a space in it ("Application Support") is read as a prefix, never split in two.
fn runs_claude(command: &str) -> bool {
    let head = command.find(" -").map_or(command, |i| &command[..i]);
    let is = |s: &str| s == "claude" || s.ends_with("/claude");
    is(head) || head.match_indices(' ').any(|(i, _)| is(&head[..i]))
}

fn engine(command: &str) -> bool {
    command.contains("/Outcome Factory/engine/")
}

/// The command lines of the processes a shipped entry covers. `home` is the user's home folder.
pub fn protected_commands(procs: &[ProcRef], home: &str) -> Vec<String> {
    let by_pid: HashMap<i32, &ProcRef> = procs.iter().map(|p| (p.pid, p)).collect();
    let own = |c: &str| {
        (
            in_an_app(c, home) && !headless(c),
            runs_claude(c) || engine(c),
        )
    };
    let mut out = Vec::new();
    for p in procs {
        let (app, tree) = own(&p.command);
        let mut hit = app || tree;
        if !hit {
            let mut seen = HashSet::from([p.pid]);
            let mut cur = by_pid.get(&p.ppid).copied();
            while let Some(c) = cur {
                if c.pid <= 1 || !seen.insert(c.pid) {
                    break;
                }
                if own(&c.command).1 {
                    hit = true;
                    break;
                }
                cur = by_pid.get(&c.ppid).copied();
            }
        }
        if hit && !p.command.is_empty() && !out.contains(&p.command) {
            out.push(p.command.clone());
        }
    }
    out
}

/// The look for the process judge: the process list, the protected list read from it and the user. `home` `None` (no
/// home folder known) leaves the protected list unread, so the judge keeps.
pub fn process_look(procs: Vec<ProcRef>, home: Option<&str>, uid: u32, now_ms: i64) -> Look {
    Look {
        read: true,
        now_ms,
        user_id: uid,
        protected: home.map(|h| protected_commands(&procs, h)),
        home: home.map(str::to_string),
        procs: Some(procs),
        ..Look::default()
    }
}

/// A candidate with the command line the list holds for it (the kernel table gives only the 16-byte name).
pub fn with_line(p: &Process, procs: &[ProcRef]) -> Process {
    let mut q = p.clone();
    if let Some(r) = procs.iter().find(|r| r.pid == p.pid) {
        q.command = r.command.clone();
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(pid: i32, ppid: i32, command: &str) -> ProcRef {
        ProcRef {
            pid,
            ppid,
            uid: 501,
            command: command.to_string(),
            started_ms: 0,
        }
    }

    #[test]
    fn apps_claude_and_engine_trees_are_listed_and_the_rest_is_not() {
        let procs = vec![
            r(10, 1, "/Applications/Notes.app/Contents/MacOS/Notes"),
            r(
                11,
                1,
                "/Applications/Browser.app/Contents/MacOS/Browser --headless=new",
            ),
            r(
                20,
                1,
                "/opt/sample/Library/Application Support/Claude/claude-code/1.0/claude --resume",
            ),
            r(21, 20, "node /tmp/server.js"),
            r(22, 21, "sleep 99"),
            r(30, 1, "node /opt/sample/Outcome Factory/engine/main.mjs"),
            r(31, 30, "git status"),
            r(40, 1, "node /tmp/stray.js"),
        ];
        let got = protected_commands(&procs, "/opt/sample");
        let has = |pid: i32| got.contains(&procs.iter().find(|p| p.pid == pid).unwrap().command);
        for pid in [10, 20, 21, 22, 30, 31] {
            assert!(has(pid), "{pid} should be protected");
        }
        for pid in [11, 40] {
            assert!(!has(pid), "{pid} should not be protected");
        }
    }

    #[test]
    fn the_judge_keeps_a_protected_orphan_and_says_a_stray_one_would_go() {
        use crate::judge::judge_with;
        use crate::types::{Item, OwnerAnswer};
        let procs = vec![
            r(20, 1, "/x/claude"),
            r(21, 20, "node /tmp/a.js"),
            r(40, 1, "node /tmp/b.js"),
        ];
        let look = process_look(procs.clone(), Some("/opt/sample"), 501, 0);
        let ask = |pid: i32| {
            let p = with_line(
                &Process {
                    pid,
                    ppid: 1,
                    uid: 501,
                    command: "node".into(),
                    ..Process::default()
                },
                &procs,
            );
            judge_with(
                &Item::Process(p, OwnerAnswer::Over { who: "s".into() }),
                &look,
            )
        };
        assert!(ask(21).is_keep());
        assert!(!ask(40).is_keep());
        let none = process_look(procs, None, 501, 0);
        assert!(none.protected.is_none());
    }

    #[test]
    fn a_headless_word_is_a_word() {
        assert!(headless("/A/b --headless"));
        assert!(headless("/A/b --headless=new x"));
        assert!(!headless("/A/b --headlessish"));
    }
}
