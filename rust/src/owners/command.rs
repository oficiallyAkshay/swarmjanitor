//! A third party's reader: a command from the setting `ownerCommands`. Port of `src/owners/command.mjs`. The command
//! gets the item's path as its last argument and the session id in `SWARMJANITOR_SESSION_ID`, and prints `yes`, `no`
//! or `not mine`; anything but those three words, or a failure or a wait of more than 10 seconds, keeps the item.
//! This is the one place the crate starts a program (`tests/no_harm.rs` allows it here only); it never ends any other.

use super::{Answer, OwnerError};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The answer a command printed.
pub fn command_answer(stdout: &str) -> Result<Answer, OwnerError> {
    match stdout.trim() {
        "yes" => Ok(Answer::yes()),
        "no" => Ok(Answer::no("an owner command says its session is not over")),
        "not mine" => Ok(Answer::NotMine),
        _ => Err(OwnerError::new("an owner command gave no answer")),
    }
}

/// Starts `argv` (the program and its arguments) with `path` as the last argument and `id` in the environment, and
/// gives what it printed. A command that fails or takes longer than `timeout` is an error; a late one is stopped.
pub fn run_command(
    argv: &[String],
    path: &str,
    id: &str,
    timeout: Duration,
) -> Result<String, String> {
    let (bin, args) = argv.split_first().ok_or("an owner command is empty")?;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .arg(path)
        .env("SWARMJANITOR_SESSION_ID", id);
    finish(cmd, timeout, "an owner command")
}

/// Runs `cmd` with no input, within `timeout`, and gives what it printed; `what` names it in an error.
fn finish(mut cmd: Command, timeout: Duration, what: &str) -> Result<String, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| format!("{what} did not start"))?;
    let mut pipe = child.stdout.take().ok_or(format!("{what} has no output"))?;
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = pipe.read_to_string(&mut out);
        out
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{what} took too long"));
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else {
        Err(format!("{what} failed"))
    }
}

/// One read-only git run in `repo` (`-C repo`, then the guarded arguments, then `args`), with the variables that
/// point git at another repository removed. Gives what it printed, or an error for a failure or a wait over 10 s.
pub fn run_git(repo: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(crate::gitq::guarded_args(args));
    for name in crate::consts::GIT_POINTERS {
        cmd.env_remove(name);
    }
    finish(cmd, TIMEOUT, "git")
}

/// Asks through `run`, which gets the item's path and session id and gives what the command printed, or a failure.
pub fn ask_command(
    run: &dyn Fn(&str, &str) -> Result<String, String>,
    path: &str,
    id: Option<&str>,
) -> Result<Answer, OwnerError> {
    let out = run(path, id.unwrap_or("")).map_err(OwnerError)?;
    command_answer(&out)
}

/// Asks the command `argv` itself, with the 10 second limit.
pub fn ask_program(argv: &[String], path: &str, id: Option<&str>) -> Result<Answer, OwnerError> {
    ask_command(&|p, i| run_command(argv, p, i, TIMEOUT), path, id)
}
