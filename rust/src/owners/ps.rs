//! The live `ps` reads of the owner part: one fixed read-only program, read a line at a time. Starting it is why
//! `tests/no_harm.rs` names this file (and `readings.rs`, which runs the plain list) as the only others that may
//! name `Command`.

use super::{lstart_ms, parse_owners, take_words, SessionMarks};
use crate::types::Process;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long the reader waits for `ps`, as the Node reader does (`READ_TIMEOUT_MS`).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn field<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let end = rest.find(char::is_whitespace)?;
    let f = &rest[..end];
    *rest = rest[end..].trim_start();
    Some(f)
}

/// Splits "pid Www Mmm dd hh:mm:ss yyyy rest" into the pid, the start in ms (read as UTC: the reader runs `ps` with
/// `TZ=UTC`) and the rest of the line. `ps` pads a day under 10 with a second space, so fields are read by whitespace.
pub(crate) fn split_line(line: &str) -> Option<(i32, i64, &str)> {
    let (head, rest) = take_words(line, 6)?;
    let started = lstart_ms(&head[1..].join(" "), 0)?;
    Some((head[0].parse().ok()?, started, rest))
}

/// Runs `ps` and reads its lines one at a time, so the whole environment of every process is never held at once.
/// `None` when `ps` cannot start, ends badly, or takes longer than `READ_TIMEOUT` (then nothing is claimed).
pub fn read_owners(procs: &[Process]) -> Option<Vec<(i32, SessionMarks)>> {
    if procs.is_empty() {
        return Some(Vec::new());
    }
    let program = if cfg!(target_os = "macos") {
        "/bin/ps"
    } else {
        "ps"
    };
    let mut child = Command::new(program)
        .args(["-Eaxww", "-o", "pid=,lstart=,command="])
        .env("TZ", "UTC")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut out: Vec<(i32, SessionMarks)> = Vec::new();
    let mut ok = true;
    let mut lines = BufReader::new(child.stdout.take()?).split(b'\n');
    while let Some(Ok(raw)) = lines.next() {
        if Instant::now() > deadline {
            ok = false;
            break;
        }
        // `ps` ran with `TZ=UTC`, so the offset is 0.
        out.extend(parse_owners(&String::from_utf8_lossy(&raw), procs, 0));
    }
    if !ok {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    (ok && status.success()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_live_reader_runs_and_never_claims_an_unknown_process() {
        let me = Process {
            pid: std::process::id() as i32,
            command: "no-such-command".into(),
            ..Process::default()
        };
        if let Some(out) = read_owners(&[me]) {
            assert!(out.is_empty());
        }
        assert_eq!(read_owners(&[]), Some(Vec::new()));
    }
}
