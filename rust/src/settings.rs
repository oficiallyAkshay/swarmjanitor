//! The settings folder: the same `~/.swarmjanitor` the Node engine uses.

use crate::consts::SETTINGS_DIR_NAME;
use crate::json::{parse, Json};
use std::path::{Path, PathBuf};

/// The file of the user's own settings, in the settings folder.
pub const SETTINGS_FILE: &str = "settings.json";

/// One board of `boards`: its records file, its run worktrees folder and, optionally, its folder of ticket folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSetting {
    pub db: String,
    pub worktrees: String,
    pub work: Option<String>,
}

/// The owners the user names in `settings.json`: the boards and the owner commands the loop asks as owner readers.
/// Port of `src/settings.mjs`. `refused` names each part that was left out and why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerSettings {
    pub boards: Vec<BoardSetting>,
    pub owner_commands: Vec<Vec<String>>,
    pub refused: Vec<String>,
}

fn absolute(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str)
        .filter(|p| p.starts_with('/'))
        .map(str::to_string)
}

/// The boards and owner commands in `text`. `None` when the text is not JSON (the last good settings hold).
pub fn read_owner_settings(text: &str) -> Option<OwnerSettings> {
    let parsed = parse(text)?;
    let mut out = OwnerSettings::default();
    match parsed.get("boards") {
        None => {}
        Some(Json::Arr(list)) => {
            for (i, b) in list.iter().enumerate() {
                match (absolute(b.get("db")), absolute(b.get("worktrees"))) {
                    (Some(db), Some(worktrees)) if b.is_object() => {
                        out.boards.push(BoardSetting {
                            db,
                            worktrees,
                            work: absolute(b.get("work")),
                        });
                    }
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
                    Some(argv) if argv[0].starts_with('/') => out.owner_commands.push(argv),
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

/// Reads `settings.json` of `dir`, again only when the file changes. A missing file gives no owners; a file that is
/// not JSON keeps the last good settings and reports one refusal.
#[derive(Debug, Default)]
pub struct OwnerSettingsReader {
    stamp: Option<String>,
    good: OwnerSettings,
}

impl OwnerSettingsReader {
    pub fn current(&mut self, dir: &Path) -> &OwnerSettings {
        let file = dir.join(SETTINGS_FILE);
        let now = match std::fs::metadata(&file) {
            Ok(m) => format!(
                "{:?}:{}",
                m.modified().ok().and_then(|t| t
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_nanos())),
                m.len()
            ),
            Err(_) => "none".to_string(),
        };
        if self.stamp.as_deref() == Some(now.as_str()) {
            return &self.good;
        }
        self.stamp = Some(now.clone());
        if now == "none" {
            self.good = OwnerSettings::default();
            return &self.good;
        }
        match std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| read_owner_settings(&t))
        {
            Some(read) => self.good = read,
            None => {
                self.good.refused =
                    vec!["not read, the last good settings hold: not JSON".to_string()]
            }
        }
        &self.good
    }
}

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
    fn boards_and_owner_commands_are_read_and_a_bad_part_is_named() {
        let text = r#"{"boards":[{"db":"/b/x.db","worktrees":"/b/wt","work":"/b/work"},{"db":"/b/y.db","worktrees":"rel"},{"db":"/c.db","worktrees":"/c/wt","work":"rel"}],
            "ownerCommands":[["/bin/ask","--flag"],["rel"],[],["/bin/x",3]]}"#;
        let got = read_owner_settings(text).unwrap();
        assert_eq!(
            got.boards,
            vec![
                BoardSetting {
                    db: "/b/x.db".into(),
                    worktrees: "/b/wt".into(),
                    work: Some("/b/work".into())
                },
                BoardSetting {
                    db: "/c.db".into(),
                    worktrees: "/c/wt".into(),
                    work: None
                },
            ]
        );
        assert_eq!(
            got.owner_commands,
            vec![vec!["/bin/ask".to_string(), "--flag".to_string()]]
        );
        assert_eq!(
            got.refused,
            vec![
                "boards[1]: not { db, worktrees } as absolute paths",
                "ownerCommands[1]: not a list of strings with an absolute program path first",
                "ownerCommands[2]: not a list of strings with an absolute program path first",
                "ownerCommands[3]: not a list of strings with an absolute program path first",
            ]
        );
    }

    #[test]
    fn a_setting_of_the_wrong_kind_or_text_that_is_not_json_is_refused() {
        let got = read_owner_settings(r#"{"boards":{},"ownerCommands":"x"}"#).unwrap();
        assert!(got.boards.is_empty() && got.owner_commands.is_empty());
        assert_eq!(
            got.refused,
            vec!["boards: not a list", "ownerCommands: not a list"]
        );
        assert_eq!(
            read_owner_settings("{").unwrap_or_default(),
            OwnerSettings::default()
        );
        assert_eq!(read_owner_settings("{}").unwrap(), OwnerSettings::default());
    }

    #[test]
    fn a_missing_settings_file_names_no_owners() {
        let mut r = OwnerSettingsReader::default();
        let got = r.current(Path::new("/no/such/settings/folder"));
        assert_eq!(*got, OwnerSettings::default());
    }
}
