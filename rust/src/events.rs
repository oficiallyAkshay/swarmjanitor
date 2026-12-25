//! The file event stream as a source of dirty folders for `Walker::apply`. The stream itself is in `sys` (macOS
//! only); this part holds what the stream hands over until the engine turn takes it, and is pure, so a test feeds it
//! with no Mac. Memory is bounded: past `MAX_DIRTY` folders the queue drops the list and asks for one full pass.

use std::collections::BTreeSet;

/// Event flag `kFSEventStreamEventFlagMustScanSubDirs`: the kernel dropped events below the path.
pub const MUST_SCAN_SUB_DIRS: u32 = 0x01;
/// Flag `kFSEventStreamEventFlagUserDropped` and `KernelDropped`: events were lost.
pub const DROPPED: u32 = 0x02 | 0x04;
/// The most folders the queue keeps between two turns.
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
}

/// Folders named by the stream and not yet taken.
#[derive(Debug)]
pub struct Queue {
    folders: BTreeSet<String>,
    rescan: bool,
    limit: usize,
}

impl Default for Queue {
    fn default() -> Self {
        Queue::with_limit(MAX_DIRTY)
    }
}

impl Queue {
    /// A queue that asks for a full pass past `limit` folders.
    pub fn with_limit(limit: usize) -> Queue {
        Queue {
            folders: BTreeSet::new(),
            rescan: false,
            limit,
        }
    }

    /// The queue the stream feeds: the limit is `MAX_DIRTY`, or the number in `SWARMJANITOR_MAX_DIRTY` (a measure
    /// forces the rescan turn with a small flood, since the stream folds a big one into the parent folder).
    pub fn from_env() -> Queue {
        let limit = std::env::var("SWARMJANITOR_MAX_DIRTY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(MAX_DIRTY);
        Queue::with_limit(limit)
    }

    /// One event of the stream: a folder path and its flags.
    pub fn push(&mut self, path: &str, flags: u32) {
        if flags & (MUST_SCAN_SUB_DIRS | DROPPED) != 0 {
            self.rescan = true;
        }
        if self.rescan {
            self.folders.clear();
        } else if self.folders.len() >= self.limit {
            self.rescan = true;
            self.folders.clear();
        } else {
            self.folders.insert(path.trim_end_matches('/').to_string());
        }
    }

    /// Gives what was queued and empties the queue.
    pub fn take(&mut self) -> Dirty {
        Dirty {
            folders: std::mem::take(&mut self.folders).into_iter().collect(),
            rescan: std::mem::take(&mut self.rescan),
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
    fn a_flood_past_the_bound_asks_for_a_full_pass() {
        let mut q = Queue::default();
        for i in 0..=MAX_DIRTY {
            q.push(&format!("/r/{i}"), 0);
        }
        assert!(q.take().rescan);
    }

    #[test]
    fn a_smaller_limit_asks_for_the_full_pass_sooner() {
        let mut q = Queue::with_limit(3);
        for i in 0..3 {
            q.push(&format!("/r/{i}"), 0);
        }
        assert!(!q.take().rescan);
        for i in 0..4 {
            q.push(&format!("/r/{i}"), 0);
        }
        let d = q.take();
        assert!(d.rescan);
        assert!(d.folders.is_empty());
    }
}
