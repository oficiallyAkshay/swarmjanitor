//! The settings folder: the same `~/.swarmjanitor` the Node engine uses.

use crate::consts::SETTINGS_DIR_NAME;
use crate::json::Json;
use std::path::PathBuf;

/// The settings folder: `explicit` when given, else `home` joined with the folder name. `None` when neither is known.
pub fn settings_dir(explicit: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match (explicit, home) {
        (Some(dir), _) if !dir.is_empty() => Some(PathBuf::from(dir)),
        (_, Some(home)) if !home.is_empty() => Some(PathBuf::from(home).join(SETTINGS_DIR_NAME)),
        _ => None,
    }
}

/// Claude's transcript history folder: `<config>/projects`, where `config` is `claude_config` when given, else
/// `<home>/.claude` (as `src/protected.mjs` reads it). `None` when neither is known.
pub fn history_dir(claude_config: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match (claude_config, home) {
        (Some(c), _) if !c.is_empty() => Some(PathBuf::from(c).join("projects")),
        (_, Some(h)) if !h.is_empty() => Some(PathBuf::from(h).join(".claude").join("projects")),
        _ => None,
    }
}

/// Makes the folder when it is missing.
pub fn ensure_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// A board the setting `boards` names: absolute paths of its records file and its worktrees, and its `work` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSetting {
    pub db: String,
    pub worktrees: String,
    pub work: Option<String>,
}

/// The owner parts of `settings.json`: the boards, the owner commands, and each part refused with why. Port of
/// `readBoards` and `readOwnerCommands` of `src/settings.mjs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerSettings {
    pub boards: Vec<BoardSetting>,
    pub commands: Vec<Vec<String>>,
    pub refused: Vec<String>,
}

fn absolute(j: Option<&Json>) -> Option<String> {
    j.and_then(Json::as_str)
        .filter(|p| p.starts_with('/'))
        .map(str::to_string)
}

/// Reads the boards and owner commands of the settings text. Text that is not JSON gives `None` (the last good
/// settings hold, as in Node).
pub fn parse_owner_settings(text: &str) -> Option<OwnerSettings> {
    let parsed = crate::json::parse(text)?;
    let mut out = OwnerSettings::default();
    match parsed.get("boards") {
        None => {}
        Some(Json::Arr(list)) => {
            for (i, b) in list.iter().enumerate() {
                match (absolute(b.get("db")), absolute(b.get("worktrees"))) {
                    (Some(db), Some(worktrees)) => out.boards.push(BoardSetting {
                        db,
                        worktrees,
                        work: absolute(b.get("work")),
                    }),
                    _ => out.refused.push(format!(
                        "boards[{i}]: not {{ db, worktrees }} as absolute paths"
                    )),
                }
            }
        }
        Some(_) => out.refused.push("boards: not a list".to_string()),
    }
    match parsed.get("ownerCommands") {
        None => {}
        Some(Json::Arr(list)) => {
            for (i, c) in list.iter().enumerate() {
                let argv: Option<Vec<String>> = match c {
                    Json::Arr(a) if !a.is_empty() => {
                        a.iter().map(|x| x.as_str().map(str::to_string)).collect()
                    }
                    _ => None,
                };
                match argv {
                    Some(argv) if argv[0].starts_with('/') => out.commands.push(argv),
                    _ => out.refused.push(format!(
                        "ownerCommands[{i}]: not a list of strings with an absolute program path first"
                    )),
                }
            }
        }
        Some(_) => out.refused.push("ownerCommands: not a list".to_string()),
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_history_folder_is_below_the_claude_config_or_home() {
        assert_eq!(
            history_dir(Some("/c"), Some("/h")),
            Some(PathBuf::from("/c/projects"))
        );
        assert_eq!(
            history_dir(None, Some("/h")),
            Some(PathBuf::from("/h/.claude/projects"))
        );
        assert_eq!(history_dir(Some(""), None), None);
    }

    #[test]
    fn the_folder_is_the_explicit_one_or_home_joined() {
        assert_eq!(
            settings_dir(Some("/a"), Some("/h")),
            Some(PathBuf::from("/a"))
        );
        assert_eq!(
            settings_dir(None, Some("/h")),
            Some(PathBuf::from("/h/.swarmjanitor"))
        );
        assert_eq!(
            settings_dir(Some(""), Some("/h")),
            Some(PathBuf::from("/h/.swarmjanitor"))
        );
        assert_eq!(settings_dir(None, None), None);
    }

    #[test]
    fn boards_and_owner_commands_are_read_and_bad_ones_named() {
        let text = r#"{"boards":[{"db":"/b/x.db","worktrees":"/b/wt","work":"/b/w"},{"db":"rel","worktrees":"/b"}],
            "ownerCommands":[["/bin/ask","-x"],["rel"],[],"no"]}"#;
        let s = parse_owner_settings(text).unwrap();
        assert_eq!(s.boards.len(), 1);
        assert_eq!(s.boards[0].work.as_deref(), Some("/b/w"));
        assert_eq!(
            s.commands,
            vec![vec!["/bin/ask".to_string(), "-x".to_string()]]
        );
        assert_eq!(s.refused.len(), 4);
        assert!(parse_owner_settings("not json").is_none());
        assert_eq!(
            parse_owner_settings("{}").unwrap(),
            OwnerSettings::default()
        );
        let bad = parse_owner_settings(r#"{"boards":1,"ownerCommands":2}"#).unwrap();
        assert_eq!(
            bad.refused,
            vec!["boards: not a list", "ownerCommands: not a list"]
        );
    }
}
