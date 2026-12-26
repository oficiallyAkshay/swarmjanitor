//! The Rust engine of Swarm Janitor, in preview.
//!
//! The `engine` setting picks the engine that cleans, "node" or "rust" (`engineswitch.rs`). The acts of `act.rs` run
//! only while the setting names "rust" at the moment of the act; with "node" this crate reads and logs, writes `spell.json`
//! (`spellfile.rs`) and never ends a process, removes a folder, or writes the hot or cool verdict or the status file.
//! `tests/no_harm.rs` fails the build if a code path outside `act.rs` and `engineswitch.rs` could. Read `docs/rust.md` before editing.
//!
//! Layout: `types` and `consts` are shared by every part; `readings`, `owners`, `judge` and `walk` are the four parts
//! that are ported one by one (each has public functions and no body yet); `settings`, `lock`, `log` and `run` are the
//! shell; `sys` holds every `unsafe` call, one small function each.

#![deny(unsafe_code)]

pub mod act;
pub mod before;
pub mod bulk;
pub mod cache;
pub mod cachefile;
pub mod canary;
pub mod cli;
pub mod clifiles;
pub mod consts;
pub mod copyrules;
pub mod deadruns;
pub mod engineswitch;
pub mod events;
pub mod find;
pub mod foldrules;
pub mod fseventsd;
pub mod gitcli;
pub mod gitobj;
pub mod gitq;
pub mod guards;
pub mod heat;
pub mod json;
pub mod jsonv;
pub mod judge;
pub mod kernel;
pub mod launchd;
pub mod listeners;
pub mod liveness;
pub mod lock;
pub mod log;
pub mod look;
pub mod lookconf;
pub mod lookloop;
pub mod lookprint;
pub mod lookread;
pub mod names;
pub mod owners;
pub mod ownlook;
pub mod packed;
pub mod plaincopy;
pub mod proc;
pub mod procread;
pub mod protect;
pub mod protected;
pub mod readings;
pub mod registry;
pub mod relief;
pub mod repofolders;
pub mod report;
pub mod rulejudge;
pub mod rules;
pub mod run;
pub mod services;
pub mod settings;
pub mod shapes;
pub mod slow;
pub mod spell;
pub mod spellfile;
pub mod spells;
pub mod spotlight;
#[allow(unsafe_code)]
pub mod sys;
pub mod temprules;
pub mod topnames;
pub mod types;
pub mod walk;

pub use sys::{
    cpu_ms, current_uid, footprint_bytes, give_back_memory, parent_pid, peak_rss_bytes,
    pressure_level, start_events, start_events_with_files, start_history_events, take_dirty,
    take_history_dirty, thread_cpu_ms,
};
