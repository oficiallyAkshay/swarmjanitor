//! Constants that more than one part uses. Same values as the Node engine (`src/daemon.mjs`, `docs/rust.md`).

/// The settings folder under the home folder, the same one the Node engine uses.
pub const SETTINGS_DIR_NAME: &str = ".swarmjanitor";
/// The Rust engine's own lock file in the settings folder. It is not `engine.pid`, so a Rust run never blocks or
/// confuses the Node engine's lock.
pub const LOCK_FILE: &str = "rust.lock";
/// The one-second watch: the length of one turn of the run loop, in milliseconds.
pub const WATCH_MS: u64 = 1_000;
/// The process list and the look at every process are read every 60 seconds.
pub const PROCESS_LIST_EVERY_S: u64 = 60;
/// The transcript reader is asked its question every 60 seconds (turns of one second).
pub const TRANSCRIPT_EVERY_S: u64 = 60;
/// The transcript history is looked at every 30 seconds; the file event stream says which folders to open.
pub const TRANSCRIPT_LOOK_EVERY_S: u64 = 30;
/// The disk walk runs every 15 minutes.
pub const WALK_EVERY_S: u64 = 900;
/// The owner readers' pass was measured on a 2 minute pass at 500 sessions (docs/rust.md, "Owner readers cadence").
pub const OWNER_PASS_MEASURED_S: u64 = 120;
/// Pass of the desktop reader: 9 times the measured pass, so the four owner readers together stay under the bar of 0.03 ms each second.
pub const DESKTOP_PASS_EVERY_S: u64 = 9 * OWNER_PASS_MEASURED_S;
/// Pass of the headless reader: 36 times the measured pass.
pub const HEADLESS_PASS_EVERY_S: u64 = 36 * OWNER_PASS_MEASURED_S;
/// Pass of the transcript reader: 3 times the measured pass.
pub const TRANSCRIPTS_PASS_EVERY_S: u64 = 3 * OWNER_PASS_MEASURED_S;
/// Pass of the board reader: 6 times the measured pass (the real board file costs up to 21 ms a pass on a Mac: 0.029 ms each second).
pub const BOARD_PASS_EVERY_S: u64 = 6 * OWNER_PASS_MEASURED_S;
/// The gap `Transcripts::limit_misses` is given when the loop calls the headless reader: one full look over every
/// transcript for one path in each walk pass, not more (docs/rust.md, "Full-miss question"). A question inside the gap
/// answers "named", which keeps the item.
pub const FULL_MISS_GAP_S: u64 = WALK_EVERY_S;
/// Memory bar of the whole engine at its highest, in bytes (docs/rust.md, 5 MB).
pub const MEMORY_BAR_BYTES: u64 = 5 * 1024 * 1024;
/// Memory bar of the idle binary, in bytes (2 MB).
pub const IDLE_MEMORY_BAR_BYTES: u64 = 2 * 1024 * 1024;
/// The report file the preview rewrites each turn, in the settings folder (`rust-report.json`).
pub const REPORT_FILE: &str = "rust-report.json";
/// The engine version in the log.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// The three constants the walk takes from the judge (src/judge.mjs). They live here, in the shared part, so the judge
// port (a separate ticket) reads the same values and the walk does not wait for it.

/// Branches no rule may end, whatever the remote's default branch is (`PROTECTED_BRANCHES` in the Node judge).
pub const PROTECTED_BRANCHES: [&str; 2] = ["main", "master"];
/// Git in a folder anyone may have written: no hook, no file monitor, no `ext::` remote, no index write (`GIT_SAFE`).
pub const GIT_SAFE: [&str; 7] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "protocol.ext.allow=never",
];
/// Variables that point git at another repository; each is removed before git runs (`GIT_POINTERS`).
pub const GIT_POINTERS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_CONFIG_PARAMETERS",
];

// Constants of the slow walk (src/slow.mjs, src/engine.mjs).

/// A keep for a recent change is reused this long, in milliseconds (`AGING_MS`).
pub const AGING_MS: i64 = 15 * 60_000;
/// The longest a keep given by a failed check is held (`FAILED_MAX_MS`).
pub const FAILED_MAX_MS: i64 = 24 * 60 * 60_000;
/// The walk rests this long after each slice of work (`walkRestMs`).
pub const WALK_REST_MS: u64 = 1_000;
/// The longest stretch the walk runs before it rests (`SLICE_MS`).
pub const SLICE_MS: u64 = 50;
/// Git answers unused for this long leave the memo (`MEMO_DAYS_MS`).
pub const MEMO_MS: i64 = 24 * 60 * 60_000;
