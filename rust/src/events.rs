//! The file event stream as the walk's source of changes (OSS-5600). The stream (macOS FSEvents, `sys::fsevents`)
//! pushes the folders it names, with their flags and ids, into an `EventSink` from its own thread; the run loop takes
//! them at the next walk and feeds `Walker::pass_events`. The last event id is stored in a small file, so a restart
//! asks the stream to replay what happened meanwhile (docs/rust.md, "The file event stream"). Pure and testable on
//! Linux; only the stream itself needs a Mac.

use std::path::Path;
use std::sync::Mutex;

/// Flag of the stream: the folder's whole subtree must be scanned (events were dropped).
pub const MUST_SCAN_SUB_DIRS: u32 = 0x01;
/// Flags that say the stream cannot name the folders exactly: user or kernel dropped events, or the root changed.
pub const LOST: u32 = 0x01 | 0x02 | 0x04 | 0x20;

/// What the stream said since the last take.
#[derive(Debug, Default, PartialEq)]
pub struct Taken {
    /// Folders that changed, as the stream named them.
    pub dirty: Vec<String>,
    /// The stream lost events or asked for a rescan: take the full pass.
    pub rescan: bool,
    /// The highest event id seen so far (0 when none).
    pub last_id: u64,
}

#[derive(Default)]
pub struct EventSink {
    inner: Mutex<Taken>,
}

impl EventSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one batch from the stream: a path, its flags and its id for each event.
    pub fn push(&self, batch: &[(String, u32, u64)]) {
        let mut t = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (path, flags, id) in batch {
            if flags & LOST != 0 {
                t.rescan = true;
            }
            t.dirty.push(path.trim_end_matches('/').to_string());
            t.last_id = t.last_id.max(*id);
        }
    }

    /// Takes what was said, and empties the sink (the id stays, so it never goes back).
    pub fn take(&self) -> Taken {
        let mut t = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let last_id = t.last_id;
        let mut out = std::mem::take(&mut *t);
        t.last_id = last_id;
        out.dirty.sort();
        out.dirty.dedup();
        out
    }
}

/// Reads the stored event id; `None` when the file is absent or holds no number.
pub fn read_event_id(file: &Path) -> Option<u64> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// Stores the event id in the engine's own file, in one write of a few bytes (never the verdict or status file).
pub fn write_event_id(file: &Path, id: u64) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(file)?;
    f.write_all(format!("{id}\n").as_bytes())
}
