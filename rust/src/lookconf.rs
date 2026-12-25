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

fn read_json(file: &Path) -> Result<Option<Json>, ()> {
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
