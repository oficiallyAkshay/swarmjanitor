//! What the user's settings add to the look: the boards whose runs own folders (`settings.json`, `boards`), the owner
//! commands it names (`ownerCommands`) and the apps the user protects (`rules.json`, `protected`). Port of the readers
//! in `src/settings.mjs` and `userProtected` of `src/protected.mjs`. It only reads. The preview starts no program, so an
//! owner command is kept as named (`commands`); the look runs it for each folder it judges.

use crate::json::{parse, Json};
use std::path::Path;

/// One board as `settings.json` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSpec {
    pub db: String,
    pub worktrees: String,
    pub work: Option<String>,
}

/// The settings that reach the look.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LookConf {
    pub boards: Vec<BoardSpec>,
    /// The owner commands named (valid ones only): each a program path first, then its arguments.
    pub commands: Vec<Vec<String>>,
    /// The apps the user added to the protected list; `None` when `rules.json` is there and cannot be read.
    pub protected: Option<Vec<String>>,
}

fn absolute(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str)
        .filter(|s| s.starts_with('/'))
        .map(str::to_string)
}

/// The boards in a parsed `settings.json`; an entry that is not two absolute paths is left out (Node names it).
pub fn boards_of(parsed: &Json) -> Vec<BoardSpec> {
    let Some(Json::Arr(list)) = parsed.get("boards") else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| {
            Some(BoardSpec {
                db: absolute(b.get("db"))?,
                worktrees: absolute(b.get("worktrees"))?,
                work: absolute(b.get("work")),
            })
        })
        .collect()
}

/// The owner commands in a parsed `settings.json`: each a list of strings with an absolute program first.
pub fn commands_of(parsed: &Json) -> Vec<Vec<String>> {
    let Some(Json::Arr(list)) = parsed.get("ownerCommands") else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            let Json::Arr(a) = c else { return None };
            let argv: Vec<String> = a
                .iter()
                .map(|x| x.as_str().map(str::to_string))
                .collect::<Option<_>>()?;
            argv.first()
                .is_some_and(|p| p.starts_with('/'))
                .then_some(argv)
        })
        .collect()
}

/// The shipped protected list of the Node engine, the one file both engines read.
pub const FACTS: &str = include_str!("../../src/facts.json");

/// The shipped protected list as names the judge matches inside a process command: the app mark `*` becomes the
/// folder of the apps, a named app the folder of its bundle, and a `program` pattern loses its anchors. Each keeps at
/// least what Node keeps; the `tree` mark is not ported. `None` when the facts cannot be read.
pub fn shipped_protected(facts: &str) -> Option<Vec<String>> {
    let list = parse(facts)?;
    let Json::Arr(entries) = list.get("protected")? else {
        return None;
    };
    let mut out = Vec::new();
    for e in entries {
        if let Some(app) = e.get("app").and_then(Json::as_str) {
            out.push(if app == "*" {
                "/Applications/".to_string()
            } else {
                format!("{app}.app/Contents/")
            });
        } else if let Some(p) = e.get("program").and_then(Json::as_str) {
            out.push(p.replace("(^|/)", "").replace(['$', '^'], ""));
        } else {
            out.push(e.get("command").and_then(Json::as_str)?.to_string());
        }
    }
    Some(out)
}

/// The user's list with the shipped one before it; `None` when either cannot be read.
pub fn with_shipped(user: Option<Vec<String>>, facts: &str) -> Option<Vec<String>> {
    let mut all = shipped_protected(facts)?;
    all.extend(user?);
    Some(all)
}

/// The app names in a parsed `rules.json`'s `protected` list; a part that is not a name is left out, and a `protected`
/// that is no list adds nothing.
pub fn protected_of(parsed: &Json) -> Vec<String> {
    let Some(Json::Arr(list)) = parsed.get("protected") else {
        return Vec::new();
    };
    list.iter()
        .filter_map(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub(crate) fn read_json(file: &Path) -> Result<Option<Json>, ()> {
    match std::fs::read_to_string(file) {
        Ok(text) => parse(&text).map(Some).ok_or(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Reads `settings.json` and `rules.json` of the settings folder `dir`. A missing file adds nothing; a `settings.json`
/// that cannot be read names no board (the Node engine holds its last good one, which a new start does not have); a
/// `rules.json` that cannot be read leaves the protected list unread, which keeps everything.
pub fn read_conf(dir: &Path) -> LookConf {
    let settings = read_json(&dir.join("settings.json")).ok().flatten();
    let protected = match read_json(&dir.join("rules.json")) {
        Ok(Some(j)) if j.is_object() => Some(protected_of(&j)),
        Ok(Some(_)) | Err(()) => None,
        Ok(None) => Some(Vec::new()),
    };
    LookConf {
        boards: settings.as_ref().map(boards_of).unwrap_or_default(),
        commands: settings.as_ref().map(commands_of).unwrap_or_default(),
        protected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf_in(settings: Option<&str>, rules: Option<&str>) -> LookConf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("sj-conf-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if let Some(s) = settings {
            std::fs::write(d.join("settings.json"), s).unwrap();
        }
        if let Some(r) = rules {
            std::fs::write(d.join("rules.json"), r).unwrap();
        }
        let c = read_conf(&d);
        let _ = std::fs::remove_dir_all(&d);
        c
    }

    #[test]
    fn the_shipped_list_comes_before_the_users_and_a_bad_one_is_unread() {
        let facts = r#"{"protected":[{"app":"*"},{"app":"Mail"},{"program":"(^|/)node$"},{"command":"sshd"}]}"#;
        let got = with_shipped(Some(vec!["Notes".into()]), facts).unwrap();
        assert_eq!(
            got,
            [
                "/Applications/",
                "Mail.app/Contents/",
                "node",
                "sshd",
                "Notes"
            ]
        );
        assert_eq!(with_shipped(None, facts), None);
        assert_eq!(with_shipped(Some(vec![]), "{nope"), None);
        let shipped = shipped_protected(FACTS).unwrap();
        assert!(!shipped.is_empty());
    }

    #[test]
    fn no_files_add_nothing_and_leave_the_protected_list_empty_but_read() {
        let c = conf_in(None, None);
        assert!(c.boards.is_empty() && c.commands.is_empty());
        assert_eq!(c.protected, Some(vec![]));
    }

    #[test]
    fn boards_need_two_absolute_paths_and_work_is_optional() {
        let c = conf_in(
            Some(
                r#"{"boards":[{"db":"/b/x.db","worktrees":"/b/wt","work":"/b/w"},{"db":"rel","worktrees":"/b"},{"db":"/c.db","worktrees":"/c","work":"rel"}]}"#,
            ),
            None,
        );
        assert_eq!(c.boards.len(), 2);
        assert_eq!(c.boards[0].work.as_deref(), Some("/b/w"));
        assert_eq!(c.boards[1].work, None);
    }

    #[test]
    fn owner_commands_keep_only_lists_of_strings_with_an_absolute_program() {
        let c = conf_in(
            Some(r#"{"ownerCommands":[["/bin/x","a"],["x"],[],["/y",1],"/z"]}"#),
            None,
        );
        assert_eq!(
            c.commands,
            vec![vec!["/bin/x".to_string(), "a".to_string()]]
        );
    }

    #[test]
    fn the_users_protected_apps_are_trimmed_names_and_a_bad_file_is_unread() {
        let c = conf_in(None, Some(r#"{"protected":[" Notes ","",3,"Mail"]}"#));
        assert_eq!(
            c.protected,
            Some(vec!["Notes".to_string(), "Mail".to_string()])
        );
        let not_a_list = conf_in(None, Some(r#"{"protected":"Notes"}"#));
        assert_eq!(not_a_list.protected, Some(vec![]));
        assert_eq!(conf_in(None, Some("{not json")).protected, None);
    }
}
