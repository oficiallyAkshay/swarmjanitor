//! Port of the process side of `src/protected.mjs`: the protected list entries (the shipped list of `src/facts.json`:
//! the owner's apps, open sessions and the engine) and `protectedBy`. An entry matches the whole command line (the
//! program and its arguments), so the look must carry the arguments and the application path of each process.
//! No regular expression crate: each shipped pattern is a small match kind.

use crate::types::ProcRef;

/// How an entry matches a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    /// Any program inside a `.app` bundle in an Applications folder, not started headless.
    AnyApp,
    /// A program inside `<name>.app`, or a program named `<name>` (without case).
    App(String),
    /// The program, or its first argument when that is not an option, ends in `name` after a `/` or at the start.
    ProgramEnds(String),
    /// The whole command line holds the text.
    CommandHas(String),
}

/// One entry of the protected list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub how: Match,
    /// Every process under a match is protected too.
    pub tree: bool,
}

/// The shipped list (`protected` in `src/facts.json`), in its order.
pub fn default_entries() -> Vec<Entry> {
    vec![
        Entry {
            name: "apps".into(),
            how: Match::AnyApp,
            tree: false,
        },
        Entry {
            name: "open sessions".into(),
            how: Match::ProgramEnds("claude".into()),
            tree: true,
        },
        Entry {
            name: "Outcome Factory engine".into(),
            how: Match::CommandHas("/Outcome Factory/engine/".into()),
            tree: true,
        },
    ]
}

fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// True when `cmd` starts with `[/System|home]/Applications/<dirs>/<X>.app/Contents/`.
fn in_applications(cmd: &str, home: &str) -> bool {
    let rest = [
        cmd.strip_prefix("/System"),
        (!home.is_empty()).then(|| cmd.strip_prefix(home)).flatten(),
        Some(cmd),
    ];
    rest.into_iter()
        .flatten()
        .filter_map(|r| r.strip_prefix("/Applications/"))
        .any(|r| r.contains(".app/Contents/"))
}

fn headless(cmd: &str) -> bool {
    let mut at = 0;
    while let Some(i) = cmd[at..].find(" --headless") {
        let end = at + i + " --headless".len();
        match cmd[end..].chars().next() {
            None | Some('=') => return true,
            Some(c) if c.is_whitespace() => return true,
            _ => at = end,
        }
    }
    false
}

fn matches(how: &Match, cmd: &str, home: &str) -> bool {
    match how {
        Match::AnyApp => in_applications(cmd, home) && !headless(cmd),
        Match::App(n) => {
            let (c, n) = (lower(cmd), lower(n));
            let bundle = c.starts_with('/') && c.contains(&format!("{n}.app/contents/"));
            let first = c.split_whitespace().next().unwrap_or("");
            let program = first.rsplit('/').next() == Some(n.as_str());
            bundle || program
        }
        Match::ProgramEnds(n) => {
            let mut parts = cmd.split_whitespace();
            let first = parts.next();
            let second = parts.next().filter(|t| !t.starts_with('-'));
            [first, second]
                .into_iter()
                .flatten()
                .any(|t| t == n || t.ends_with(&format!("/{n}")))
        }
        Match::CommandHas(t) => cmd.contains(t.as_str()),
    }
}

/// The name of the entry that protects the process, or `None`. `procs` is read for the processes above it.
pub fn protected_by(
    pid: i32,
    ppid: i32,
    command: &str,
    procs: &[ProcRef],
    list: &[Entry],
    home: &str,
) -> Option<String> {
    if let Some(e) = list.iter().find(|e| matches(&e.how, command, home)) {
        return Some(e.name.clone());
    }
    let trees: Vec<&Entry> = list.iter().filter(|e| e.tree).collect();
    if trees.is_empty() {
        return None;
    }
    let mut seen = vec![pid];
    let mut cur = procs.iter().find(|p| p.pid == ppid);
    while let Some(p) = cur {
        if p.pid <= 1 || seen.contains(&p.pid) {
            break;
        }
        seen.push(p.pid);
        if let Some(e) = trees.iter().find(|e| matches(&e.how, &p.command, home)) {
            return Some(e.name.clone());
        }
        cur = procs.iter().find(|q| q.pid == p.ppid);
    }
    None
}
