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
/// The most transcript files the queue keeps between two turns.
pub const MAX_DIRTY_FILES: usize = 100_000;
/// File level flags (`kFSEventStreamEventFlagItem...`): the item is a file, and what happened to it.
pub const ITEM_IS_FILE: u32 = 0x1_0000;
const ITEM_CREATED: u32 = 0x100;
const ITEM_REMOVED: u32 = 0x200;
const ITEM_RENAMED: u32 = 0x800;
/// The only files the queue names: a Claude transcript. A file level stream on a source tree would name every file a
/// build wrote; the queue keeps no other file, and a file that came, went or was renamed counts for its folder.
const TRANSCRIPT_SUFFIX: &str = ".jsonl";
/// The other file the queue names: a desktop app session record. Only the folders the engine asks a file level stream
/// for can name one, so no source tree names a `.json` file here.
const RECORD_SUFFIX: &str = ".json";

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
    /// Transcript files (file level stream only) that were written, made, removed or renamed, sorted, each once.
    pub files: Vec<String>,
    /// True when too many files were named to keep: a reader of files must check each of them again.
    pub files_lost: bool,
    /// App session records (`.json`, file level stream only) that were written, made, removed or renamed, sorted, each once.
    pub records: Vec<String>,
}

/// Folders named by the stream and not yet taken.
#[derive(Debug)]
pub struct Queue {
    folders: BTreeSet<String>,
    rescan: bool,
    limit: usize,
    files: BTreeSet<String>,
    files_lost: bool,
    records: BTreeSet<String>,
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
            files: BTreeSet::new(),
            files_lost: false,
            records: BTreeSet::new(),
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
        if flags & ITEM_IS_FILE != 0 {
            self.push_file(path, flags);
            return;
        }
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

    /// One file event of a file level stream. A transcript is kept by name; a file that was made, removed or renamed
    /// also names its folder, as a folder level stream would have; a file only written names nothing else.
    fn push_file(&mut self, path: &str, flags: u32) {
        if flags & (ITEM_CREATED | ITEM_REMOVED | ITEM_RENAMED) != 0 {
            if let Some((dir, _)) = path.rsplit_once('/') {
                self.push(dir, 0);
            }
        }
        let set = if path.ends_with(TRANSCRIPT_SUFFIX) {
            &mut self.files
        } else if path.ends_with(RECORD_SUFFIX) {
            &mut self.records
        } else {
            return;
        };
        if self.files_lost || set.len() >= MAX_DIRTY_FILES {
            self.files_lost = true;
            self.files.clear();
            self.records.clear();
        } else {
            set.insert(path.to_string());
        }
    }

    /// Gives what was queued and empties the queue.
    pub fn take(&mut self) -> Dirty {
        Dirty {
            folders: std::mem::take(&mut self.folders).into_iter().collect(),
            rescan: std::mem::take(&mut self.rescan),
            files: std::mem::take(&mut self.files).into_iter().collect(),
            files_lost: std::mem::take(&mut self.files_lost),
            records: std::mem::take(&mut self.records).into_iter().collect(),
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
    fn a_record_file_is_named_apart_from_the_transcripts() {
        let mut q = Queue::default();
        q.push("/s/acct/local_1.json", ITEM_IS_FILE | 0x1000);
        q.push("/h/a/s1.jsonl", ITEM_IS_FILE | 0x1000);
        let d = q.take();
        assert_eq!(d.records, vec!["/s/acct/local_1.json"]);
        assert_eq!(d.files, vec!["/h/a/s1.jsonl"]);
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
    fn a_file_level_event_names_the_transcript_and_a_new_file_names_its_folder() {
        let mut q = Queue::default();
        q.push("/h/a/s1.jsonl", ITEM_IS_FILE | 0x1000);
        q.push("/h/a/notes.txt", ITEM_IS_FILE | 0x1000);
        q.push("/h/b/s2.jsonl", ITEM_IS_FILE | ITEM_CREATED);
        q.push("/h/c/out.bin", ITEM_IS_FILE | ITEM_CREATED);
        let d = q.take();
        assert_eq!(d.files, vec!["/h/a/s1.jsonl", "/h/b/s2.jsonl"]);
        assert_eq!(d.folders, vec!["/h/b", "/h/c"]);
        assert!(!d.rescan && !d.files_lost);
    }

    #[test]
    fn a_flood_of_files_asks_the_file_reader_to_check_each_again_and_not_the_walk() {
        let mut q = Queue::default();
        for i in 0..=MAX_DIRTY_FILES {
            q.push(&format!("/h/a/{i}.jsonl"), ITEM_IS_FILE | 0x1000);
        }
        let d = q.take();
        assert!(d.files_lost && !d.rescan);
        assert!(d.files.is_empty());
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
