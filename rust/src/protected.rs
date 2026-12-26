//! What no rule ever touches. Ported from `src/protected.mjs`: the folders no rule reaches, and the protected list of
//! processes (the shipped list is read from `src/facts.json`, the file both engines read). A list entry that cannot be
//! read protects every process: an unreadable list is a keep.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::jsonv::{self, Value};
use crate::shapes::split_exe;
use crate::types::Process;

const FACTS: &str = include_str!("../../src/facts.json");

#[derive(Debug, Clone, PartialEq)]
pub enum Match {
    /// `app: "*"`: a program in an Applications folder, not started headless.
    AnyApp,
    /// `app: "<name>"`: a program inside `<name>.app`, or a program named `<name>`.
    Named(String),
    /// `program: "(^|/)<word>$"`: the program or its first argument ends in `<word>`.
    ProgramEnds(String),
    /// `command`: a literal in the command line.
    Contains(String),
    /// A pattern this port cannot read: it matches every process, so the list keeps.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub how: Match,
    pub tree: bool,
}

fn entry_of(v: &Value) -> Entry {
    let name = v
        .get("name")
        .and_then(Value::str)
        .unwrap_or("an unreadable entry")
        .to_string();
    let tree = v.get("tree").and_then(Value::bool).unwrap_or(false);
    let how = if let Some(app) = v.get("app").and_then(Value::str) {
        if app == "*" {
            Match::AnyApp
        } else {
            Match::Named(app.to_string())
        }
    } else if let Some(p) = v.get("program").and_then(Value::str) {
        match p.strip_prefix("(^|/)").and_then(|r| r.strip_suffix('$')) {
            Some(w)
                if !w.is_empty()
                    && w.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
            {
                Match::ProgramEnds(w.to_string())
            }
            _ => Match::Unreadable,
        }
    } else if let Some(c) = v.get("command").and_then(Value::str) {
        if c.chars().any(|ch| "\\^$.|?*+()[]{}".contains(ch)) {
            Match::Unreadable
        } else {
            Match::Contains(c.to_string())
        }
    } else {
        Match::Unreadable
    };
    Entry { name, how, tree }
}

/// The shipped protected list, from `src/facts.json`. A file that cannot be read gives one entry that protects all.
pub fn default_list() -> &'static [Entry] {
    static LIST: OnceLock<Vec<Entry>> = OnceLock::new();
    LIST.get_or_init(|| {
        match jsonv::parse(FACTS)
            .as_ref()
            .and_then(|f| f.get("protected"))
        {
            Some(Value::Arr(a)) if !a.is_empty() => a.iter().map(entry_of).collect(),
            _ => vec![Entry {
                name: "an unreadable protected list".into(),
                how: Match::Unreadable,
                tree: true,
            }],
        }
    })
}

/// The user's apps (`protected` of rules.json) as list entries.
pub fn user_entries(apps: &[String]) -> Vec<Entry> {
    apps.iter()
        .filter(|a| !a.trim().is_empty())
        .map(|a| Entry {
            name: a.trim().to_string(),
            how: Match::Named(a.trim().to_string()),
            tree: false,
        })
        .collect()
}

fn headless(cmd: &str) -> bool {
    cmd.match_indices("--headless").any(|(i, m)| {
        cmd[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace)
            && cmd[i + m.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '=' || c.is_whitespace())
    })
}

/// `^(?:/System|<home>)?/Applications/(?:[^/]+/)*?[^/]+\.app/Contents/`
fn in_applications(cmd: &str, home: &str) -> bool {
    let mut starts = vec![cmd];
    if let Some(r) = cmd.strip_prefix("/System") {
        starts.push(r);
    }
    if !home.is_empty() {
        if let Some(r) = cmd.strip_prefix(home) {
            starts.push(r);
        }
    }
    starts.iter().any(|s| {
        let Some(rest) = s.strip_prefix("/Applications/") else {
            return false;
        };
        let segs: Vec<&str> = rest.split('/').collect();
        (0..segs.len()).any(|i| {
            segs[..i].iter().all(|s| !s.is_empty())
                && segs[i].len() > 4
                && segs[i].ends_with(".app")
                && segs.get(i + 1) == Some(&"Contents")
                && i + 2 < segs.len()
        })
    })
}

/// `^/(?:[^/]+/)*?NAME\.app/Contents/` or `^(?:\S*/)?NAME(?:\s|$)`, ignoring case.
fn named(cmd: &str, name: &str) -> bool {
    let (c, n) = (cmd.to_lowercase(), name.to_lowercase());
    let bundle = format!("/{n}.app/contents/");
    if c.starts_with('/')
        && c.match_indices(&bundle)
            .any(|(i, _)| i == 0 || c[1..i].split('/').all(|s| !s.is_empty()))
    {
        return true;
    }
    let first = c.split(char::is_whitespace).next().unwrap_or("");
    first == n || first.ends_with(&format!("/{n}"))
}

fn entry_matches(e: &Entry, cmd: &str, home: &str) -> bool {
    match &e.how {
        Match::AnyApp => in_applications(cmd, home) && !headless(cmd),
        Match::Named(n) => named(cmd, n),
        Match::ProgramEnds(w) => split_exe(cmd)
            .iter()
            .take(2)
            .enumerate()
            .filter(|(i, t)| *i == 0 || !t.starts_with('-'))
            .any(|(_, t)| t == w || t.ends_with(&format!("/{w}"))),
        Match::Contains(s) => cmd.contains(s.as_str()),
        Match::Unreadable => true,
    }
}

/// The name of the list entry that protects `proc`, or None. `procs` is read for the processes above it (a `tree` entry).
pub fn protected_by(
    proc: &Process,
    procs: &[Process],
    list: &[Entry],
    home: &str,
) -> Option<String> {
    let hit = |p: &Process, es: &[&Entry]| {
        es.iter()
            .find(|e| entry_matches(e, &p.command, home))
            .map(|e| e.name.clone())
    };
    let all: Vec<&Entry> = list.iter().collect();
    if let Some(n) = hit(proc, &all) {
        return Some(n);
    }
    let trees: Vec<&Entry> = list.iter().filter(|e| e.tree).collect();
    if trees.is_empty() {
        return None;
    }
    let by_pid: HashMap<i32, &Process> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut seen: HashSet<i32> = HashSet::from([proc.pid]);
    let mut cur = by_pid.get(&proc.ppid).copied();
    while let Some(c) = cur {
        if c.pid <= 1 || !seen.insert(c.pid) {
            break;
        }
        if let Some(n) = hit(c, &trees) {
            return Some(n);
        }
        cur = by_pid.get(&c.ppid).copied();
    }
    None
}

// ── never reached ───────────────────────────────────────────────────────────

const BROWSERS: [&str; 10] = [
    "Google/Chrome",
    "Google/Chrome Beta",
    "Google/Chrome Canary",
    "Chromium",
    "BraveSoftware",
    "Microsoft Edge",
    "Arc",
    "Vivaldi",
    "Firefox",
    "zen",
];

fn roots(home: &str, claude_config: Option<&str>) -> Vec<(&'static str, String)> {
    let lib = format!("{home}/Library");
    let mut out = vec![
        ("Downloads", format!("{home}/Downloads")),
        ("the Trash", format!("{home}/.Trash")),
    ];
    out.extend(BROWSERS.iter().map(|b| {
        (
            "a browser profile",
            format!("{lib}/Application Support/{b}"),
        )
    }));
    out.extend([
        ("a browser profile", format!("{lib}/Safari")),
        (
            "a browser profile",
            format!("{lib}/Containers/com.apple.Safari"),
        ),
        ("a browser profile", format!("{lib}/Mozilla")),
        ("app data", format!("{lib}/Application Support")),
        ("app data", format!("{lib}/Containers")),
        ("app data", format!("{lib}/Group Containers")),
        ("app data", "/Library/Application Support".to_string()),
    ]);
    let mut dirs = vec![format!("{home}/.claude")];
    dirs.extend(claude_config.filter(|c| !c.is_empty()).map(str::to_string));
    dirs.dedup();
    for d in dirs {
        for f in ["projects", "history.jsonl", "sessions"] {
            out.push(("Claude session history", format!("{d}/{f}")));
        }
    }
    out
}

fn key(p: &str) -> String {
    (if p.len() > 1 {
        p.trim_end_matches('/')
    } else {
        p
    })
    .to_lowercase()
}

fn in_or_equal(a: &str, b: &str) -> bool {
    a == b
        || a.starts_with(&if b == "/" {
            "/".to_string()
        } else {
            format!("{b}/")
        })
}

fn real(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|r| r.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.to_string())
}

fn is_trash(p: &str) -> bool {
    p.match_indices("/.trash").any(|(i, m)| {
        let r = &p[i + m.len()..];
        let r = r.strip_prefix("es").unwrap_or(r);
        r.is_empty() || r.starts_with('/')
    })
}

/// The name of the never-reached folder `path` is in or holds, or None. Links are followed.
pub fn never_reached(path: &str, home: &str, claude_config: Option<&str>) -> Option<&'static str> {
    let paths: Vec<String> = [path.to_string(), real(path)]
        .iter()
        .map(|p| key(p))
        .collect();
    if paths.iter().any(|p| is_trash(p)) {
        return Some("the Trash");
    }
    for (name, root) in roots(home, claude_config) {
        let rs: Vec<String> = [root.clone(), real(&root)].iter().map(|p| key(p)).collect();
        if paths
            .iter()
            .any(|p| rs.iter().any(|r| in_or_equal(p, r) || in_or_equal(r, p)))
        {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32, command: &str) -> Process {
        Process {
            pid,
            ppid,
            command: command.into(),
            ..Process::default()
        }
    }

    #[test]
    fn the_shipped_list_reads_and_matches_a_session_and_its_tree() {
        let list = default_list();
        assert_eq!(
            list.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["apps", "open sessions", "Outcome Factory engine"]
        );
        assert!(list.iter().all(|e| e.how != Match::Unreadable));
        let procs = [
            p(300, 1, "claude"),
            p(200, 300, "/bin/zsh -c x"),
            p(5, 1, "node x.js"),
        ];
        assert_eq!(
            protected_by(&procs[0], &procs, list, "/h").as_deref(),
            Some("open sessions")
        );
        assert_eq!(
            protected_by(&procs[1], &procs, list, "/h").as_deref(),
            Some("open sessions")
        );
        assert_eq!(protected_by(&procs[1], &[], list, "/h"), None);
        assert_eq!(protected_by(&procs[2], &procs, list, "/h"), None);
    }

    #[test]
    fn apps_are_protected_unless_headless_and_a_user_app_adds() {
        let list = default_list();
        let app = p(9, 1, "/Applications/Notes.app/Contents/MacOS/Notes");
        assert_eq!(protected_by(&app, &[], list, "/h").as_deref(), Some("apps"));
        let hl = p(
            9,
            1,
            "/Applications/Chrome.app/Contents/MacOS/Chrome --headless=new",
        );
        assert_eq!(protected_by(&hl, &[], list, "/h"), None);
        let mine = user_entries(&["Notes Plus".to_string()]);
        assert!(protected_by(
            &p(1, 1, "/x/Notes Plus.app/Contents/MacOS/n"),
            &[],
            &mine,
            "/h"
        )
        .is_some());
        assert!(protected_by(&p(1, 1, "notes-plus"), &[], &mine, "/h").is_none());
    }

    #[test]
    fn an_entry_the_port_cannot_read_protects_everything() {
        let v = jsonv::parse(r#"{"name":"odd","command":"a.*b"}"#).unwrap();
        let list = [entry_of(&v)];
        assert_eq!(
            protected_by(&p(7, 1, "anything"), &[], &list, "/h").as_deref(),
            Some("odd")
        );
    }

    #[test]
    fn folders_no_rule_reaches() {
        assert_eq!(
            never_reached("/h/Downloads/x", "/h", None),
            Some("Downloads")
        );
        assert_eq!(
            never_reached("/vol/.Trashes/501/x", "/h", None),
            Some("the Trash")
        );
        assert_eq!(
            never_reached("/h/.claude/projects/a", "/h", None),
            Some("Claude session history")
        );
        assert_eq!(never_reached("/tmp/work", "/h", None), None);
    }
}
