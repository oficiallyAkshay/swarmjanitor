//! The settings folder: the same `~/.swarmjanitor` the Node engine uses.

use crate::consts::SETTINGS_DIR_NAME;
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

/// The owner commands of `settings.json` text (the setting `ownerCommands`, as `readOwnerCommands` in
/// `src/settings.mjs`): each a non-empty list of strings with an absolute program path first. Gives them with a line
/// for each refused one. Text that is not JSON gives none.
pub fn owner_commands(text: &str) -> (Vec<Vec<String>>, Vec<String>) {
    use crate::json::{parse, Json};
    let Some(list) = parse(text).and_then(|j| j.get("ownerCommands").cloned()) else {
        return (Vec::new(), Vec::new());
    };
    let Json::Arr(items) = list else {
        return (Vec::new(), vec!["ownerCommands: not a list".into()]);
    };
    let (mut good, mut refused) = (Vec::new(), Vec::new());
    for (i, c) in items.iter().enumerate() {
        let argv: Option<Vec<String>> = match c {
            Json::Arr(a) => a.iter().map(|x| x.as_str().map(String::from)).collect(),
            _ => None,
        };
        match argv {
            Some(v) if v.first().is_some_and(|p| p.starts_with('/')) => good.push(v),
            _ => refused.push(format!(
                "ownerCommands[{i}]: not a list of strings with an absolute program path first"
            )),
        }
    }
    (good, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_commands_keep_only_absolute_lists_of_strings() {
        let (good, refused) = owner_commands(
            r#"{"ownerCommands":[["/bin/sh","-c","echo yes"],["sh"],[],"x",["/a",1]]}"#,
        );
        assert_eq!(good, vec![vec!["/bin/sh", "-c", "echo yes"]]);
        assert_eq!(refused.len(), 4);
        assert_eq!(owner_commands("{}"), (vec![], vec![]));
        assert_eq!(owner_commands("nope"), (vec![], vec![]));
        assert_eq!(owner_commands(r#"{"ownerCommands":3}"#).1.len(), 1);
    }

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
}
