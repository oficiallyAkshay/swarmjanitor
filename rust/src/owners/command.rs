//! A third party's reader: a command from the setting `ownerCommands`. Port of `src/owners/command.mjs`. The command
//! gets the item's path as its last argument and the session id in `SWARMJANITOR_SESSION_ID`, and prints `yes`, `no`
//! or `not mine`. The preview never starts a program, so the caller runs it and hands the text in; anything but those
//! three words, or a failure, keeps the item.

use super::{Answer, OwnerError};

/// The answer a command printed.
pub fn command_answer(stdout: &str) -> Result<Answer, OwnerError> {
    match stdout.trim() {
        "yes" => Ok(Answer::yes()),
        "no" => Ok(Answer::no("an owner command says its session is not over")),
        "not mine" => Ok(Answer::NotMine),
        _ => Err(OwnerError::new("an owner command gave no answer")),
    }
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
