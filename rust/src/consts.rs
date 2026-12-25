//! Constants that more than one part uses. Same values as the Node engine (`src/daemon.mjs`, `docs/rust.md`).

/// The settings folder under the home folder, the same one the Node engine uses.
pub const SETTINGS_DIR_NAME: &str = ".swarmjanitor";
/// The Rust engine's own lock file in the settings folder. It is not `engine.pid`, so a Rust run never blocks or
/// confuses the Node engine's lock.
pub const LOCK_FILE: &str = "rust.lock";
/// The one-second watch: the length of one turn of the run loop, in milliseconds.
pub const WATCH_MS: u64 = 1_000;
/// The process list is read every 30 seconds.
pub const PROCESS_LIST_EVERY_S: u64 = 30;
/// The disk walk runs every 15 minutes.
pub const WALK_EVERY_S: u64 = 900;
/// Memory bar of the whole engine at its highest, in bytes (docs/rust.md, 5 MB).
pub const MEMORY_BAR_BYTES: u64 = 5 * 1024 * 1024;
/// Memory bar of the idle binary, in bytes (2 MB).
pub const IDLE_MEMORY_BAR_BYTES: u64 = 2 * 1024 * 1024;
/// The engine version in the log.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
