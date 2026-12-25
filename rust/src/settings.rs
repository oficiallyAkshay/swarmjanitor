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
}
