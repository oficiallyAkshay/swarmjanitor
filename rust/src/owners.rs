//! Part 2 (owners): who owns each process and folder. No body yet: it never says anyone owns an item,
//! and `Unknown` keeps the item.

use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};

/// The owner of one process.
pub fn owner_of_process(_process: &Process) -> OwnerAnswer {
    OwnerAnswer::Unknown
}

/// The owner of one folder.
pub fn owner_of_folder(_folder: &Folder) -> OwnerAnswer {
    OwnerAnswer::Unknown
}

/// What git says about one folder, read without starting a program.
pub fn git_of_folder(_folder: &Folder) -> GitAnswer {
    GitAnswer::Unknown
}

fn push_new(pid: i32, out: &mut Vec<i32>) -> bool {
    if out.contains(&pid) {
        false
    } else {
        out.push(pid);
        true
    }
}

/// The pids whose environments are read first: each chosen root, every process above it up to the top, and every
/// process below it. Chosen before any environment is read, so a reader reads these and no other own process.
/// Sorted and without repeats.
pub fn chosen_pids(procs: &[Process], roots: &[i32]) -> Vec<i32> {
    let mut out: Vec<i32> = Vec::new();
    for &root in roots {
        // Above: follow ppid until the top, a missing process or a loop.
        let mut at = root;
        push_new(at, &mut out);
        while let Some(up) = procs.iter().find(|p| p.pid == at).map(|p| p.ppid) {
            if up <= 1 || !push_new(up, &mut out) {
                break;
            }
            at = up;
        }
        // Below: every process whose chain of parents reaches the root.
        let mut todo = vec![root];
        while let Some(parent) = todo.pop() {
            for q in procs.iter().filter(|q| q.ppid == parent && q.pid != parent) {
                if push_new(q.pid, &mut out) {
                    todo.push(q.pid);
                }
            }
        }
    }
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn only_the_chosen_runs_and_their_neighbours_are_read() {
        // 1 launchd; 10 shell > 11 run > 12 child; 20 unrelated shell > 21 unrelated child.
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 11), p(20, 1), p(21, 20)];
        assert_eq!(chosen_pids(&procs, &[11]), vec![10, 11, 12]);
        assert_eq!(chosen_pids(&procs, &[]), Vec::<i32>::new());
        assert_eq!(chosen_pids(&procs, &[11, 12]), vec![10, 11, 12]);
    }

    #[test]
    fn a_parent_loop_ends() {
        let procs = [p(5, 6), p(6, 5)];
        assert_eq!(chosen_pids(&procs, &[5]), vec![5, 6]);
    }
}
