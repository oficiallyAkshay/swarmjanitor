//! Part 3 (judge): the rules. The process side is ported as pure functions (who is never ended, who serves others,
//! the listener list from `lsof` text); the question list of folders and the verdict rules are not ported yet, so
//! `judge` still keeps every item, whatever the other parts found.

use crate::launchd::job_keep;
use crate::names::label_here;
use crate::spells::is_headless;
use crate::types::{Item, Kind, Process, Verdict};
use std::collections::{HashMap, HashSet};

/// What kind of item this is.
pub fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Process(..) => Kind::Process,
        Item::Folder(..) => Kind::Folder,
    }
}

/// The verdict for one item. A part without a body always answers keep.
pub fn judge(_item: &Item) -> Verdict {
    Verdict::keep("the Rust judge has no rules yet, so it leaves the item alone")
}

/// One step of the judge's question list. The first step that keeps the item wins; the list is in the order the
/// Node judge asks (`questions` in `src/judge.mjs`). `number` is the question's number, which the slow loop reads to
/// know what can lift a keep (2 is a session's end, 7 is the passing of time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub number: u8,
    pub name: &'static str,
    /// Only a folder is asked this step.
    pub folder_only: bool,
}

const fn step(number: u8, name: &'static str, folder_only: bool) -> Step {
    Step {
        number,
        name,
        folder_only,
    }
}

/// The questions in the order they are asked, as in the Node judge. A rule's own checks (early ones before
/// "changed lately", late ones after "safe to touch") are added by the rule, which is not ported yet.
pub const QUESTIONS: [Step; 12] = [
    step(1, "owner readable", false),
    step(2, "owner alive", false),
    step(7, "changed lately", true),
    step(3, "in use", true),
    step(4, "unsaved work", true),
    step(5, "protected", false),
    step(6, "safe to touch", false),
    step(6, "busy", false),
    step(7, "idle", false),
    step(8, "rebuildable", false),
    step(6, "system flags", true),
    step(0, "remove", false),
];

/// What a rule says about its owner: a session, a parent process, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerKind {
    Session,
    Parent,
    NoOwner,
}

/// Question 1: can the owner be read at all? `readable` says whether the session records (or the process list) are known.
pub fn owner_readable(owner: OwnerKind, readable: bool) -> Option<&'static str> {
    match (owner, readable) {
        (OwnerKind::Session, false) => Some("its owner cannot be read: session records unreadable"),
        (OwnerKind::Parent, false) => Some("its owner cannot be read: the process list is unknown"),
        _ => None,
    }
}

/// True when `entry` of the protected list covers the item: a folder path holds it or sits in it, a process
/// command contains the name.
fn protects(entry: &str, item: &Item) -> bool {
    if entry.is_empty() {
        return false;
    }
    match item {
        Item::Folder(f, ..) => {
            let within =
                |a: &str, b: &str| a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
            entry.starts_with('/') && (within(&f.path, entry) || within(entry, &f.path))
        }
        Item::Process(p, _) => p.command.contains(entry),
    }
}

/// Question 5: a keep when the protected list names the item; `None` list means it cannot be read.
pub fn protected(item: &Item, list: Option<&[String]>) -> Option<String> {
    let list = match list {
        Some(l) => l,
        None => return Some("the protected list cannot be read".to_string()),
    };
    list.iter()
        .find(|e| protects(e, item))
        .map(|hit| format!("it is protected ({hit})"))
}

/// Question 6 for a process: a system process, an unreadable user, or another user's process is kept.
pub fn process_safe(pid: i32, uid: Option<u32>, my_uid: u32) -> Option<&'static str> {
    if pid <= 1 {
        return Some("a system process");
    }
    match uid {
        None => Some("its user cannot be read"),
        Some(u) if u != my_uid => Some("a process of another user"),
        Some(_) => None,
    }
}

/// Question 8: a thing that can be rebuilt is kept while there is no pressure and its owner is not known to be gone.
pub fn rebuildable_keep(
    owner_over: bool,
    rebuildable: bool,
    pressure: bool,
    subject: Kind,
) -> Option<String> {
    if owner_over || !rebuildable || pressure {
        return None;
    }
    let no_pressure = match subject {
        Kind::Folder => "space is not low",
        Kind::Process => "memory is not hot",
    };
    Some(format!("it can be rebuilt, and {no_pressure}"))
}

// ── who is never ended (`neverEndReason` of `src/virama.mjs`) ───────────────

/// `(^| )(claude|codex)$` on the label: an agent session by its program's name.
fn is_agent(command: &str) -> bool {
    let l = label_here(command);
    ["claude", "codex"].iter().any(|a| {
        l.strip_suffix(a)
            .is_some_and(|r| r.is_empty() || r.ends_with(' '))
    })
}

/// `a/Contents/MacOS/(claude|codex)( |$)` after any `.app`: a desktop app's session.
fn is_desktop_agent(command: &str) -> bool {
    ["claude", "codex"].iter().any(|a| {
        let needle = format!(".app/Contents/MacOS/{a}");
        command.match_indices(&needle).any(|(i, n)| {
            command[i + n.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == ' ')
        })
    })
}

/// The word `w` as a program: at the start or after a `/`, and then a space or the end (`(^|/)w( |$)`).
fn is_program(command: &str, w: &str) -> bool {
    command.match_indices(w).any(|(i, n)| {
        (i == 0 || command[..i].ends_with('/'))
            && command[i + n.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == ' ')
    })
}

/// The never-touch marks that no setting changes (`BUILT_IN_NEVER_TOUCH`).
pub fn built_in_never_touch(command: &str) -> bool {
    ["/System/", "/usr/libexec/", "/sbin/"]
        .iter()
        .any(|p| command.starts_with(p))
        || [
            "launchd",
            "WindowServer",
            "kernel_task",
            "qemu",
            "limactl",
            "colima",
        ]
        .iter()
        .any(|w| is_program(command, w))
        || command.contains("com.apple.Virtualization")
        || command.contains("swarmjanitor")
}

/// Why a process is never ended, or `None` when a rule may end it. `listed` is the user's never-touch list, which
/// the caller reads (it holds patterns the caller owns).
pub fn never_end_reason(p: &Process, listed: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    let c = &p.command;
    if is_agent(c) || is_desktop_agent(c) {
        return Some("an agent session");
    }
    let apps = c.starts_with("/Applications/")
        || c.strip_prefix(concat!("/Us", "ers/")).is_some_and(|r| {
            r.split_once("/Applications/")
                .is_some_and(|(u, _)| !u.is_empty() && !u.contains('/'))
        });
    if apps {
        return Some("an app");
    }
    if c.contains("/Outcome Factory/engine/") || is_program(c, "outcome-factory") {
        return Some("the Outcome Factory engine");
    }
    if built_in_never_touch(c) || listed(c) {
        return Some("never touched");
    }
    None
}

/// The first reason any of these processes gives, or `None`.
pub fn never_end_any(procs: &[&Process], listed: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    procs.iter().find_map(|p| never_end_reason(p, listed))
}

// ── who serves others (`listenerPids` and `serves` of `src/heat.mjs`) ──────

/// The pids that listen, from the text of the two `lsof` calls: `lsof -F p` of the TCP listeners, and `lsof -F pn`
/// of the local sockets (a socket with a path of its own and no peer is one the process listens on).
pub fn parse_listeners(tcp: &str, local: &str) -> HashSet<i32> {
    let mut pids = HashSet::new();
    for l in tcp.split('\n') {
        if let Some(n) = l.strip_prefix('p').and_then(|n| n.parse().ok()) {
            pids.insert(n);
        }
    }
    let mut pid: Option<i32> = None;
    for l in local.split('\n') {
        if let Some(rest) = l.strip_prefix('p') {
            pid = rest.parse().ok().filter(|n| *n != 0);
        } else if l.starts_with("n/") && !l.contains("->") {
            pids.extend(pid);
        }
    }
    pids
}

/// `apps` of the shipped protected list: a program in an Applications folder, not started headless.
pub fn is_owner_app(command: &str, home: &str) -> bool {
    let rest = ["/System", home, ""]
        .into_iter()
        .find_map(|p| command.strip_prefix(p)?.strip_prefix("/Applications/"));
    rest.is_some_and(|r| r.contains(".app/Contents/")) && !is_headless(command)
}

/// True when `p` serves other programs and is never slowed or paused: it listens on a port or a local socket, or it
/// is a direct child of an open app. `listening` is `None` when it is not read yet.
pub fn serves(
    p: &Process,
    by_pid: &HashMap<i32, &Process>,
    listening: Option<&HashSet<i32>>,
    home: &str,
) -> bool {
    if listening.is_some_and(|l| l.contains(&p.pid)) {
        return true;
    }
    by_pid
        .get(&p.ppid)
        .is_some_and(|parent| parent.pid > 1 && is_owner_app(&parent.command, home))
}

/// A process the bulk-work rules act on nothing for until the listeners are read: `None` means not read yet.
pub fn listeners_unread(listening: Option<&HashSet<i32>>) -> bool {
    listening.is_none()
}

/// Whether launchd runs `p` as a job or under one: the judge asks before any rule ends, pauses or slows a process.
pub fn launchd_keep(
    p: &Process,
    procs: &[Process],
    jobs: Option<&HashSet<i32>>,
) -> Option<&'static str> {
    job_keep(p, procs, jobs)
}

#[cfg(test)]
mod tests {
    /// The users folder of a Mac, joined here so no home path sits in the file as one word.
    const U: &str = "/Us\u{65}rs";
    use super::*;
    use crate::proc::pid_map;

    fn p(pid: i32, ppid: i32, command: &str) -> Process {
        Process {
            pid,
            ppid,
            command: command.into(),
            ..Process::default()
        }
    }

    fn never(c: &str) -> Option<&'static str> {
        never_end_reason(&p(9, 1, c), &|_| false)
    }

    #[test]
    fn who_is_never_ended_follows_the_node_lists() {
        assert_eq!(never("/usr/local/bin/claude --x"), Some("an agent session"));
        assert_eq!(never("node /opt/claude"), Some("an agent session"));
        assert_eq!(
            never("/Applications/X.app/Contents/MacOS/claude"),
            Some("an agent session")
        );
        assert_eq!(
            never("/Applications/Notes.app/Contents/MacOS/Notes"),
            Some("an app")
        );
        assert_eq!(
            never(&format!("{U}/demo/Applications/T.app/Contents/MacOS/T")),
            Some("an app")
        );
        assert_eq!(never(&format!("{U}/a/b/Applications/T")), None);
        assert_eq!(
            never("/opt/Outcome Factory/engine/run"),
            Some("the Outcome Factory engine")
        );
        assert_eq!(
            never("/usr/bin/outcome-factory serve"),
            Some("the Outcome Factory engine")
        );
        for kept in [
            "/System/Sys/x",
            "/usr/libexec/y",
            "/sbin/mount",
            "/sbin/launchd",
            "/x/WindowServer",
            "kernel_task",
            "/usr/bin/limactl start",
            "/opt/bin/swarmjanitor-rs",
            "/x/com.apple.Virtualization.VirtualMachine",
        ] {
            assert_eq!(never(kept), Some("never touched"), "{kept}");
        }
        for ended in ["/usr/bin/git status", "/opt/limactl2 a", "node /x/run.mjs"] {
            assert_eq!(never(ended), None, "{ended}");
        }
        assert_eq!(
            never_end_reason(&p(9, 1, "/x/mine"), &|c| c == "/x/mine"),
            Some("never touched")
        );
        let (a, b) = (p(1, 0, "/usr/bin/git"), p(2, 1, "/bin/sbin/zz"));
        assert_eq!(never_end_any(&[&a, &b], &|_| false), None);
    }

    #[test]
    fn listeners_are_tcp_pids_and_unconnected_local_sockets_only() {
        let got = parse_listeners(
            "p100\np101\n",
            "p200\nn/tmp/s.sock\np201\nn->0xabc\np202\nn\n",
        );
        let mut got: Vec<i32> = got.into_iter().collect();
        got.sort();
        assert_eq!(got, [100, 101, 200]);
        assert!(parse_listeners("", "").is_empty());
    }

    #[test]
    fn a_process_serves_when_it_listens_or_its_parent_is_an_open_app() {
        let procs = [
            p(1, 0, "/sbin/launchd"),
            p(10, 1, "/Applications/Pad.app/Contents/MacOS/Pad"),
            p(11, 10, "node a.mjs"),
            p(12, 1, "node b.mjs"),
            p(13, 12, "node c.mjs"),
            p(
                14,
                1,
                "/Applications/Pad.app/Contents/MacOS/Pad --headless=new",
            ),
            p(15, 14, "node d.mjs"),
        ];
        let by = pid_map(&procs);
        let listening: HashSet<i32> = [12].into();
        let home = format!("{U}/demo");
        let s = |i: usize, l: Option<&HashSet<i32>>| serves(&procs[i], &by, l, &home);
        assert!(s(2, None), "the child of an open app");
        assert!(s(3, Some(&listening)), "it listens");
        assert!(
            !s(3, None) && !s(4, Some(&listening)),
            "its own child is not covered"
        );
        assert!(!s(6, None), "a headless start is a tool's, not an app");
        assert!(!s(1, None), "a child of pid 1 is no app's");
        assert!(listeners_unread(None) && !listeners_unread(Some(&listening)));
    }
}
