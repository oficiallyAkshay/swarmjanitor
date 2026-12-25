//! Who owns a process, from one process list alone (no record is read). Port of `src/owners/process.mjs`.
//!
//!   yes       its session process is gone, or its parent is gone (parent pid 1, or a parent not in the list)
//!   no        its parent process runs
//!   not mine  the process is not in the list (it vanished: never over)

use super::{Answer, Item};
use crate::types::Process;
use std::collections::HashMap;

pub struct ProcessOwner {
    ppid_of: HashMap<i32, i32>,
}

impl ProcessOwner {
    pub fn new(procs: &[Process]) -> ProcessOwner {
        ProcessOwner {
            ppid_of: procs.iter().map(|p| (p.pid, p.ppid)).collect(),
        }
    }

    pub fn ask(&self, item: &Item) -> Answer {
        let Some(pid) = item.pid else {
            return Answer::NotMine;
        };
        let Some(&ppid) = self.ppid_of.get(&pid) else {
            return Answer::NotMine;
        };
        if item
            .session_pid
            .is_some_and(|s| !self.ppid_of.contains_key(&s))
        {
            return Answer::yes_because("its session process is gone");
        }
        if ppid <= 1 || !self.ppid_of.contains_key(&ppid) {
            return Answer::yes_because("its parent process is gone");
        }
        Answer::no("its parent process runs")
    }
}
