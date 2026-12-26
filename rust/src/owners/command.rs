//! A third party's reader: a command from the setting `ownerCommands`. Port of `src/owners/command.mjs`. The command
//! gets the item's path as its last argument and the session id in `SWARMJANITOR_SESSION_ID`, and prints `yes`, `no`
//! or `not mine`; anything but those three words, or a failure or a wait of more than 10 seconds, keeps the item.
//! This is the one place the crate starts a program (`tests/no_harm.rs` allows it here only); it never ends any other.

use super::{Answer, OwnerError};
use crate::types::OwnerAnswer;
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
    cmd.args(args).arg(path).env("SWARMJANITOR_SESSION_ID", id);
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
    cmd.arg("-C")
        .arg(repo)
        .args(crate::gitq::guarded_args(args));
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

/// Starts one command: its argv, the item's path and the session id; gives what it printed.
pub type RunFn = dyn Fn(&[String], &str, &str) -> Result<String, String>;

/// The owner of one item as every command in `commands` says it, in the Node order (`askOwners` in `src/judge.mjs`):
/// the first `no` keeps it (`Mine`), a failure or an unreadable answer is `Unknown` (keeps it), a `yes` from any
/// command and no `no` is `Over`, and none of them claiming it is `NotMine`. With no command named it is `NotMine`.
/// `run` starts one command (`run_command` with its limit, or a fake in a test).
pub fn owner_of_commands(
    commands: &[Vec<String>],
    path: &str,
    id: Option<&str>,
    run: &RunFn,
) -> OwnerAnswer {
    let mut over = false;
    for (i, argv) in commands.iter().enumerate() {
        let who = format!("command {}", i + 1);
        match ask_command(&|p, s| run(argv, p, s), path, id) {
            Err(_) => return OwnerAnswer::Unknown,
            Ok(Answer::No(_)) => return OwnerAnswer::Mine { who },
            Ok(Answer::Yes(_)) => over = true,
            Ok(Answer::NotMine) => {}
        }
    }
    if over {
        OwnerAnswer::Over {
            who: "command".into(),
        }
    } else {
        OwnerAnswer::NotMine
    }
}

/// As `owner_of_commands`, starting each command itself with the 10 second limit.
pub fn owner_of_programs(commands: &[Vec<String>], path: &str, id: Option<&str>) -> OwnerAnswer {
    owner_of_commands(commands, path, id, &|argv, p, i| {
        run_command(argv, p, i, TIMEOUT)
    })
}
