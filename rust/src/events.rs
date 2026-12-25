//! The file event stream as a source of dirty folders for `Walker::apply`. The stream itself is in `sys` (macOS
//! only); this part holds what the stream hands over until the engine turn takes it, and is pure, so a test feeds it
//! with no Mac. Memory is bounded: past `MAX_DIRTY` folders the queue drops the list and asks for one full pass.

use std::collections::BTreeSet;

/// Event flag `kFSEventStreamEventFlagMustScanSubDirs`: the kernel dropped events below the path.
pub const MUST_SCAN_SUB_DIRS: u32 = 0x01;
/// Flag `kFSEventStreamEventFlagUserDropped` and `KernelDropped`: events were lost.
pub const DROPPED: u32 = 0x02 | 0x04;
/// Event flag `kFSEventStreamEventFlagItemIsFile`: a file-level event names a file, not a folder.
pub const ITEM_IS_FILE: u32 = 0x0001_0000;
/// The most folders (and the most files) the queue keeps between two turns.
pub const MAX_DIRTY: usize = 10_000;

/// The roots as the stream names paths: with every symlink resolved (the stream says `/private/tmp`, never `/tmp`).
/// A root that cannot be resolved stays as given.
pub fn real_roots(roots: Vec<String>) -> Vec<String> {
    roots
        .into_iter()
        .map(|r| {
            std::fs::canonicalize(&r)
                .ok()
                .and_then(|p| p.to_str().map(str::to_string))
                .unwrap_or(r)
        })
        .collect()
}

/// What the stream said since the last turn.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Dirty {
    /// Folders whose entries changed, sorted, each once.
    pub folders: Vec<String>,
    /// True when events were lost: the turn runs a full pass instead of `apply`.
    pub rescan: bool,
    /// Files that changed, sorted, each once (file-level events only; each one's folder is also in `folders`).
    pub files: Vec<String>,
    /// True when more files changed than the queue keeps: the list is dropped, so a reader of single files must
    /// check every file again.
    pub files_lost: bool,
}

/// Folders and files named by the stream and not yet taken.
#[derive(Debug, Default)]
pub struct Queue {
    folders: BTreeSet<String>,
    files: BTreeSet<String>,
    files_lost: bool,
    rescan: bool,
}

impl Queue {
    /// One event of the stream: a folder path and its flags.
    pub fn push(&mut self, path: &str, flags: u32) {
        if flags & ITEM_IS_FILE != 0 {
            // A file event names the file, and its folder as a folder-level event would.
            self.push_file(path);
            if let Some((dir, _)) = path.rsplit_once('/') {
                self.push(dir, flags & !ITEM_IS_FILE);
            }
            return;
        }
        if flags & (MUST_SCAN_SUB_DIRS | DROPPED) != 0 {
            self.rescan = true;
        }
        if self.rescan {
            self.folders.clear();
        } else if self.folders.len() >= MAX_DIRTY {
            self.rescan = true;
            self.folders.clear();
        } else {
            self.folders.insert(path.trim_end_matches('/').to_string());
        }
    }

    fn push_file(&mut self, path: &str) {
        if self.files_lost {
            return;
        }
        if self.files.len() >= MAX_DIRTY {
            self.files_lost = true;
            self.files.clear();
        } else {
            self.files.insert(path.to_string());
        }
    }

    /// Gives what was queued and empties the queue.
    pub fn take(&mut self) -> Dirty {
        Dirty {
            folders: std::mem::take(&mut self.folders).into_iter().collect(),
            rescan: std::mem::take(&mut self.rescan),
            files: std::mem::take(&mut self.files).into_iter().collect(),
            files_lost: std::mem::take(&mut self.files_lost),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_are_given_with_symlinks_resolved() {
        let base = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("sj-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::os::unix::fs::symlink(base.join("a"), base.join("link")).unwrap();
        let got = real_roots(vec![
            base.join("link").to_str().unwrap().to_string(),
            "/no/such/folder".to_string(),
        ]);
        assert_eq!(
            got,
            vec![
                base.join("a").to_str().unwrap().to_string(),
                "/no/such/folder".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn keeps_each_folder_once_sorted_and_empties_on_take() {
        let mut q = Queue::default();
        q.push("/r/b/", 0);
        q.push("/r/a", 0);
        q.push("/r/b", 0);
        let d = q.take();
        assert_eq!(d.folders, vec!["/r/a", "/r/b"]);
        assert!(!d.rescan);
        assert_eq!(q.take(), Dirty::default());
    }

    #[test]
    fn a_dropped_event_asks_for_a_full_pass_and_drops_the_list() {
        let mut q = Queue::default();
        q.push("/r/a", 0);
        q.push("/r", MUST_SCAN_SUB_DIRS);
        q.push("/r/c", 0);
        let d = q.take();
        assert!(d.rescan);
        assert!(d.folders.is_empty());
    }

    #[test]
    fn a_file_event_names_the_file_and_its_folder() {
        let mut q = Queue::default();
        q.push("/r/a/s1.jsonl", ITEM_IS_FILE | 0x1000);
        q.push("/r/a/s1.jsonl", ITEM_IS_FILE | 0x1000);
        q.push("/r/b", 0x20000);
        let d = q.take();
        assert_eq!(d.files, vec!["/r/a/s1.jsonl"]);
        assert_eq!(d.folders, vec!["/r/a", "/r/b"]);
        assert!(!d.rescan && !d.files_lost);
    }

    #[test]
    fn a_flood_of_files_drops_the_file_list_and_keeps_the_folders() {
        let mut q = Queue::default();
        for i in 0..=MAX_DIRTY {
            q.push(&format!("/r/a/{i}.jsonl"), ITEM_IS_FILE);
        }
        let d = q.take();
        assert!(d.files_lost && d.files.is_empty() && !d.rescan);
        assert_eq!(d.folders, vec!["/r/a"]);
        assert!(!q.take().files_lost, "taking clears the loss");
    }

    #[test]
    fn a_flood_past_the_bound_asks_for_a_full_pass() {
        let mut q = Queue::default();
        for i in 0..=MAX_DIRTY {
            q.push(&format!("/r/{i}"), 0);
        }
        assert!(q.take().rescan);
    }
}
