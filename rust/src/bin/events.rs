//! Trial: learn which folders changed from the macOS file event stream, with no walk and no stat of every folder.
//!
//! events watch <root> <seconds> [since]   listen for that long, then print counts, CPU and peak memory;
//!                                          [since] is an event id kept from an earlier run (replays what was missed)
//! events repeat <root> <rounds> <settle s> the event-fed repeat pass: each round waits, then reads the folders the
//!                                          stream named (run `touch` in another process meanwhile)
//! events touch <root> <count>              add a file to <count> folders of the tree (run in another process, so
//!                                          the writer's CPU is not counted as the watcher's)
//!
//! Use the tree that `walk gen <root> <folders>` makes.
//!
//! It needs a Mac (CoreServices); on another system it only says so.

#[cfg(target_os = "macos")]
include!("events/mac.rs");

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("events needs a Mac: the file event stream is macOS only");
}
