//! The finding code of `dead-test-runs`, ported from `src/rules/dead-test-runs.mjs`: a `node --test` run a session
//! left behind when it ended. The rule needs proof that the session owned it (its marks on every process above the
//! run, up to launchd) and goes only while memory is hot. A state that cannot be read (the session marks, the launchd
//! jobs) is no proof: the run is kept. Bulk-work patterns are not matched here: a process above the run that is
//! not a shell counts as no proof, which only ever keeps.

use std::collections::{HashMap, HashSet};

use crate::owners::SessionMarks;
use crate::shapes::{never_end_reason, split_exe};
use crate::types::Process;

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `node`, then only flags up to the first argument that is no flag, with `--test` among them.
pub fn is_test_run(command: &str) -> bool {
    let t = split_exe(command);
    if t.first().map(|x| base(x)) != Some("node") {
        return false;
    }
    t[1..]
        .iter()
        .take_while(|a| a.starts_with('-'))
        .any(|a| a == "--test")
}

/// `^-?(sh|bash|zsh|dash)$` on the program's name.
pub fn is_shell(command: &str) -> bool {
    let t = split_exe(command);
    let name = t.first().map(|x| base(x)).unwrap_or("");
    matches!(
        name.strip_prefix('-').unwrap_or(name),
        "sh" | "bash" | "zsh" | "dash"
    )
}

/// The processes above `p`, nearest first, up to but not including pid 1.
fn above<'a>(p: &Process, procs: &'a [Process]) -> Vec<&'a Process> {
    let mut out: Vec<&Process> = Vec::new();
    let mut cur = procs.iter().find(|q| q.pid == p.ppid);
    while let Some(q) = cur {
        if q.pid <= 1 || out.iter().any(|o| o.pid == q.pid) {
            break;
        }
        out.push(q);
        cur = procs.iter().find(|x| x.pid == q.ppid);
    }
    out
}

fn subtree<'a>(root: &'a Process, procs: &'a [Process]) -> Vec<&'a Process> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let at = out[i].pid;
        for q in procs {
            if q.ppid == at && !out.iter().any(|o| o.pid == q.pid) {
                out.push(q);
            }
        }
        i += 1;
    }
    out
}

/// One test run: its root, the processes above it (nearest first) and its whole tree.
pub struct Run<'a> {
    pub root: &'a Process,
    pub above: Vec<&'a Process>,
    pub tree: Vec<&'a Process>,
}

/// Every test run that has no test run above it.
pub fn test_runs(procs: &[Process]) -> Vec<Run<'_>> {
    procs
        .iter()
        .filter(|p| is_test_run(&p.command))
        .filter_map(|root| {
            let up = above(root, procs);
            (!up.iter().any(|q| is_test_run(&q.command))).then(|| Run {
                root,
                tree: subtree(root, procs),
                above: up,
            })
        })
        .collect()
}

/// What the readers say: the session marks of each process and the pids of launchd's jobs.
pub struct Proof<'a> {
    pub procs: &'a [Process],
    pub marks: &'a HashMap<i32, SessionMarks>,
    pub launchd: &'a HashSet<i32>,
    pub never_touch_set: bool,
}

/// Why a run must be left alone, or None when its session has ended for certain.
pub fn keep_reason(run: &Run, w: &Proof) -> Option<&'static str> {
    let all: Vec<&Process> = run.above.iter().chain(run.tree.iter()).copied().collect();
    let mine: HashSet<i32> = all.iter().map(|p| p.pid).collect();
    // An owner started before what it owns: a process with its number that started later is another one.
    let alive = |m: Option<&SessionMarks>, p: &Process| {
        m.and_then(|m| m.pid).is_some_and(|op| {
            op > 1
                && w.procs
                    .iter()
                    .any(|q| q.pid == op && q.started_ms <= p.started_ms)
        })
    };
    let held = all
        .iter()
        .find_map(|p| never_end_reason(&p.command, w.never_touch_set));
    if held == Some("an agent session") {
        return Some("its session is live");
    }
    if all.iter().any(|p| alive(w.marks.get(&p.pid), p)) {
        return Some("its session is live");
    }
    // The same session may go on in a new process after a resume: its id in any other process keeps the run.
    let ids: HashSet<&str> = all
        .iter()
        .filter_map(|p| w.marks.get(&p.pid).and_then(|m| m.session.as_deref()))
        .collect();
    let shows = |q: &Process, id: &str| {
        q.command.contains(id)
            || w.marks.get(&q.pid).is_some_and(|m| {
                m.session.as_deref() == Some(id)
                    && (m.pid.is_none_or(|n| n == 0) || alive(Some(m), q))
            })
    };
    if ids.iter().any(|id| {
        w.procs
            .iter()
            .any(|q| !mine.contains(&q.pid) && shows(q, id))
    }) {
        return Some("its session is live");
    }
    if held.is_some() {
        return Some("never touched");
    }
    let mut chain = vec![run.root];
    chain.extend(run.above.iter().copied());
    let top = chain[chain.len() - 1];
    if top.ppid != 1 || w.launchd.contains(&top.pid) {
        return Some("no ended session owns it");
    }
    let marked = |p: &Process| {
        w.marks
            .get(&p.pid)
            .is_some_and(|m| m.pid.is_some_and(|n| n != 0) && m.session.is_some())
    };
    if !chain.iter().all(|p| marked(p)) {
        return Some("a session mark is missing");
    }
    let sessions: HashSet<&str> = chain
        .iter()
        .filter_map(|p| w.marks.get(&p.pid).and_then(|m| m.session.as_deref()))
        .collect();
    if sessions.len() != 1 {
        return Some("two sessions in its chain");
    }
    // Bulk patterns are not matched here: only shells above the run are proof.
    if !run.above.iter().all(|p| is_shell(&p.command)) {
        return Some("no ended session owns it");
    }
    None
}

/// The processes of every run whose session has ended for certain, while memory is hot. An unreadable state finds
/// nothing.
pub fn find(
    procs: &[Process],
    mem_hot: bool,
    marks: Option<&HashMap<i32, SessionMarks>>,
    launchd: Option<&HashSet<i32>>,
    never_touch_set: bool,
) -> Vec<Process> {
    let (true, Some(marks), Some(launchd)) = (mem_hot, marks, launchd) else {
        return Vec::new();
    };
    let w = Proof {
        procs,
        marks,
        launchd,
        never_touch_set,
    };
    test_runs(procs)
        .iter()
        .filter(|r| keep_reason(r, &w).is_none())
        .flat_map(|r| r.tree.iter().map(|p| (*p).clone()))
        .collect()
}

/// The check made again at the act: the process is still there and its run still has no reason to be kept.
pub fn proof(p: &Process, w: &Proof) -> Option<&'static str> {
    if !w
        .procs
        .iter()
        .any(|q| q.pid == p.pid && q.started_ms == p.started_ms)
    {
        return Some("the process is gone");
    }
    let runs = test_runs(w.procs);
    let Some(run) = runs.iter().find(|r| r.tree.iter().any(|q| q.pid == p.pid)) else {
        return Some("it is no longer a test run");
    };
    keep_reason(run, w)
}
