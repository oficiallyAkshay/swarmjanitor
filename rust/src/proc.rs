//! The process table as a tree: children, descendants and the processes above one (`src/proc.mjs`, and the shape
//! helpers of `src/virama.mjs`). Pure: they read a list already read and start nothing.

use crate::types::Process;
use std::collections::{HashMap, HashSet};

/// The processes by process id.
pub fn pid_map(procs: &[Process]) -> HashMap<i32, &Process> {
    procs.iter().map(|p| (p.pid, p)).collect()
}

/// The children of each process id, in list order.
pub fn child_map(procs: &[Process]) -> HashMap<i32, Vec<&Process>> {
    let mut kids: HashMap<i32, Vec<&Process>> = HashMap::new();
    for p in procs {
        kids.entry(p.ppid).or_default().push(p);
    }
    kids
}

/// Every descendant of `root`, root first, each once (a loop in the table is cut).
pub fn subtree<'a>(root: &'a Process, kids: &HashMap<i32, Vec<&'a Process>>) -> Vec<&'a Process> {
    let (mut out, mut stack, mut seen) = (Vec::new(), vec![root], HashSet::new());
    while let Some(p) = stack.pop() {
        if !seen.insert(p.pid) {
            continue;
        }
        out.push(p);
        if let Some(children) = kids.get(&p.pid) {
            stack.extend(children.iter().copied());
        }
    }
    out
}

/// `pid@start`: one process for good, as `keyOf` of `src/virama.mjs` (the start is the start time in milliseconds).
pub fn key_of(p: &Process) -> String {
    format!("{}@{}", p.pid, p.started_ms)
}

/// True while `p` is in `procs` as the same process: same number, same start (guards pid reuse).
pub fn same_process(procs: &[Process], p: &Process) -> bool {
    procs
        .iter()
        .any(|q| q.pid == p.pid && q.started_ms == p.started_ms)
}

/// The processes above `p`, nearest first, up to but not including pid 1.
pub fn above<'a>(p: &Process, by_pid: &HashMap<i32, &'a Process>) -> Vec<&'a Process> {
    let mut out: Vec<&Process> = Vec::new();
    let mut cur = by_pid.get(&p.ppid).copied();
    while let Some(c) = cur {
        if c.pid <= 1 || out.iter().any(|o| o.pid == c.pid) {
            break;
        }
        out.push(c);
        cur = by_pid.get(&c.ppid).copied();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            started_ms: 5,
            ..Process::default()
        }
    }

    #[test]
    fn a_subtree_holds_every_descendant_once_root_first_and_survives_a_loop() {
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 10), p(13, 12), p(20, 1)];
        let kids = child_map(&procs);
        let pids: Vec<i32> = subtree(&procs[1], &kids).iter().map(|x| x.pid).collect();
        assert_eq!(pids[0], 10);
        assert_eq!(
            {
                let mut s = pids.clone();
                s.sort();
                s
            },
            [10, 11, 12, 13]
        );
        let looped = [p(5, 6), p(6, 5)];
        assert_eq!(subtree(&looped[0], &child_map(&looped)).len(), 2);
    }

    #[test]
    fn above_stops_before_pid_one_and_at_a_loop() {
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 11)];
        let by = pid_map(&procs);
        assert_eq!(
            above(&procs[3], &by)
                .iter()
                .map(|x| x.pid)
                .collect::<Vec<_>>(),
            [11, 10]
        );
        let looped = [p(5, 6), p(6, 5)];
        assert_eq!(above(&looped[0], &pid_map(&looped)).len(), 2);
    }

    #[test]
    fn a_process_is_the_same_only_with_the_same_start() {
        let a = p(9, 1);
        let mut b = p(9, 1);
        assert!(same_process(&[b.clone()], &a));
        b.started_ms = 6;
        assert!(!same_process(&[b], &a));
        assert_eq!(key_of(&a), "9@5");
    }
}
