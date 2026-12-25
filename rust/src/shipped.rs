//! The shipped protected list of the Node engine (`protected` in `src/facts.json`, matched by `protectedBy` in
//! `src/protected.mjs`), written as code because the crate has no regular-expression crate. Three entries:
//!
//!   apps                     a program in an Applications folder (`/Applications`, the user's own, or under `/System`),
//!                            not started with `--headless`
//!   open sessions            a program named `claude` (the program, or its first argument), and every process under it
//!   Outcome Factory engine   a command holding `/Outcome Factory/engine/`, and every process under it
//!
//! The matches read the command text they are given. The process list of this crate holds the short kernel name
//! until a full command is read, so a name alone matches only the `claude` program.

use crate::types::ProcRef;

const ENGINE_PART: &str = "/Outcome Factory/engine/";

/// True when the command carries `--headless` as a word of its own (`--headless`, `--headless=new`).
fn headless(cmd: &str) -> bool {
    let mut from = 0;
    while let Some(at) = cmd[from..].find(" --headless") {
        let end = from + at + " --headless".len();
        match cmd[end..].chars().next() {
            None | Some('=') => return true,
            Some(c) if c.is_whitespace() => return true,
            _ => from = end,
        }
    }
    false
}

/// A program inside `<name>.app/Contents/` under an Applications folder.
fn in_applications(cmd: &str, home: &str) -> bool {
    let rest = if let Some(r) = cmd.strip_prefix("/System") {
        r
    } else if !home.is_empty() && cmd.starts_with(home) {
        &cmd[home.len()..]
    } else {
        cmd
    };
    let Some(inside) = rest.strip_prefix("/Applications/") else {
        return false;
    };
    let marker = ".app/Contents/";
    let mut from = 0;
    while let Some(at) = inside[from..].find(marker) {
        let at = from + at;
        // The folder name must have at least one character before `.app`.
        if at > 0 && !inside[..at].ends_with('/') {
            return true;
        }
        from = at + 1;
    }
    false
}

/// `claude` as the program, or as the first argument that is not an option.
fn is_claude(cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace();
    let Some(first) = tokens.next() else {
        return false;
    };
    let named = |t: &str| t == "claude" || t.ends_with("/claude");
    named(first)
        || tokens
            .next()
            .is_some_and(|t| !t.starts_with('-') && named(t))
}

/// The name of the shipped entry that protects this command by itself, or `None`.
fn own_entry(cmd: &str, home: &str) -> Option<&'static str> {
    if in_applications(cmd, home) && !headless(cmd) {
        Some("apps")
    } else if is_claude(cmd) {
        Some("open sessions")
    } else if cmd.contains(ENGINE_PART) {
        Some("Outcome Factory engine")
    } else {
        None
    }
}

/// The entry that protects process `pid` (its own command is `command`): its own match, or a match among the
/// processes above it for the two entries that cover a whole tree.
pub fn shipped_hit(
    pid: i32,
    ppid: i32,
    command: &str,
    procs: &[ProcRef],
    home: &str,
) -> Option<&'static str> {
    if let Some(name) = own_entry(command, home) {
        return Some(name);
    }
    let mut seen = vec![pid];
    let mut parent = ppid;
    while parent > 1 && !seen.contains(&parent) {
        seen.push(parent);
        let up = procs.iter().find(|p| p.pid == parent)?;
        if let Some(name) = own_entry(&up.command, home) {
            if name != "apps" {
                return Some(name);
            }
        }
        parent = up.ppid;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/u/pat";

    fn pr(pid: i32, ppid: i32, command: &str) -> ProcRef {
        ProcRef {
            pid,
            ppid,
            uid: 501,
            command: command.into(),
        }
    }

    #[test]
    fn an_app_in_an_applications_folder_is_protected_unless_headless() {
        let app = "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus";
        assert_eq!(shipped_hit(5, 1, app, &[], HOME), Some("apps"));
        let own = "/u/pat/Applications/Zed.app/Contents/MacOS/zed";
        assert_eq!(shipped_hit(5, 1, own, &[], HOME), Some("apps"));
        let sys = "/System/Applications/Mail.app/Contents/MacOS/Mail";
        assert_eq!(shipped_hit(5, 1, sys, &[], HOME), Some("apps"));
        let headless = format!("{app} --headless=new");
        assert_eq!(shipped_hit(5, 1, &headless, &[], HOME), None);
        assert_eq!(shipped_hit(5, 1, "/usr/bin/node a.js", &[], HOME), None);
        assert_eq!(
            shipped_hit(5, 1, "/Applications/.app/Contents/x", &[], HOME),
            None
        );
    }

    #[test]
    fn a_claude_program_or_its_first_argument_is_an_open_session() {
        assert_eq!(
            shipped_hit(5, 1, "claude", &[], HOME),
            Some("open sessions")
        );
        assert_eq!(
            shipped_hit(5, 1, "/u/pat/.local/bin/claude --resume", &[], HOME),
            Some("open sessions")
        );
        assert_eq!(
            shipped_hit(5, 1, "node /opt/bin/claude chat", &[], HOME),
            Some("open sessions")
        );
        assert_eq!(shipped_hit(5, 1, "node a.js claude", &[], HOME), None);
        assert_eq!(shipped_hit(5, 1, "claudette", &[], HOME), None);
    }

    #[test]
    fn the_engine_and_every_process_under_a_session_or_the_engine_are_protected() {
        let engine = "node /x/Outcome Factory/engine/run.mjs";
        assert_eq!(
            shipped_hit(5, 1, engine, &[], HOME),
            Some("Outcome Factory engine")
        );
        let procs = vec![
            pr(10, 1, "claude"),
            pr(11, 10, "zsh"),
            pr(12, 11, "make"),
            pr(20, 1, "/Applications/Foo.app/Contents/MacOS/foo"),
            pr(21, 20, "helper"),
        ];
        assert_eq!(
            shipped_hit(12, 11, "make", &procs, HOME),
            Some("open sessions")
        );
        // An app protects itself, not what it started.
        assert_eq!(shipped_hit(21, 20, "helper", &procs, HOME), None);
        // A parent missing from the list ends the climb with no match.
        assert_eq!(shipped_hit(30, 99, "make", &procs, HOME), None);
        assert_eq!(shipped_hit(31, 1, "make", &procs, HOME), None);
    }
}
