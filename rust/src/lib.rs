//! The Rust engine of Swarm Janitor, in preview.
//!
//! The Node engine in `src/` is the reference and the one that cleans (the `engine` setting picks it). This crate
//! reads and logs only: it never ends a process, removes a folder, or writes the hot or cool verdict or the status
//! file. `tests/no_harm.rs` fails the build if a code path appears that could. Read `docs/rust.md` before editing.
//!
//! Layout: `types` and `consts` are shared by every part; `readings`, `owners`, `judge` and `walk` are the four parts
//! that are ported one by one (each has public functions and no body yet); `settings`, `lock`, `log` and `run` are the
//! shell; `cache` reads and writes the Node `cache.json` (the one part that writes a file); `sys` holds every `unsafe` call, one small function each.

#![deny(unsafe_code)]

pub mod cache;
pub mod consts;
pub mod judge;
pub mod lock;
pub mod log;
pub mod owners;
pub mod readings;
pub mod run;
pub mod settings;
#[allow(unsafe_code)]
pub mod sys;
pub mod types;
pub mod walk;

pub use sys::{cpu_ms, peak_rss_bytes};
