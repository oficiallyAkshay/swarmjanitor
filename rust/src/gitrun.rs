//! Runs git for the top-level names of a remote branch (`remoteTopNames` in `src/worktrees-find.mjs`). With
//! `owners/command.rs` it is one of the two places the crate starts a program. It runs only `git` with the guarded
//! flags (`GIT_SAFE`), with every variable that points git elsewhere removed, and ends only its own child.

use crate::consts::GIT_POINTERS;
use crate::gitq::guarded_args;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A git question that takes longer than this is stopped and answers nothing.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// What git printed for `args` (the arguments after the guarded flags); an empty string when it fails, is not found or
/// takes longer than `timeout`: nothing is then a copy of the repository.
pub fn run_git(args: &[String], timeout: Duration) -> String {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = Command::new("git");
    cmd.args(guarded_args(&refs));
    for v in GIT_POINTERS {
        cmd.env_remove(v);
    }
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    let Some(mut pipe) = child.stdout.take() else {
        let _ = child.wait();
        return String::new();
    };
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = pipe.read_to_string(&mut out);
        out
    });
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    if ok {
        out
    } else {
        String::new()
    }
}
