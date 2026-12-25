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

/// Makes the folder when it is missing.
pub fn ensure_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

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
