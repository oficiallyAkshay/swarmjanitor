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
