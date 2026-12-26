//! The plan of `src/spotlight.mjs`, as a preview: the code folders under the home folder, the list Spotlight would be
//! asked about, and what the hourly check would do with the folders it still indexes. It asks Spotlight nothing and
//! hands nothing to the Mac app's helper: it names the act and the loop logs it.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// How far below the home folder a checkout is looked for.
const DEPTH: usize = 6;
/// Never walked: no repositories there, or the folder is excluded whole.
const SKIP: &[&str] = &[
    "node_modules",
    "Library",
    "Pictures",
    "Music",
    "Movies",
    ".Trash",
    ".git",
    ".claude",
    ".npm",
    ".cache",
];

fn subfolders(dir: &Path) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for e in fs::read_dir(dir).ok()? {
        let Ok(e) = e else { break };
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if let Some(n) = e.file_name().to_str() {
                names.push(n.to_string());
            }
        }
    }
    Some(names)
}

/// The code folders under `home`: a folder whose subfolders are all git checkouts whole, else each checkout in it.
/// Never the home folder itself. In path order.
pub fn code_folders(home: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![(home.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = todo.pop() {
        let Some(names) = subfolders(&dir) else {
            continue;
        };
        let checkouts: BTreeSet<&String> = names
            .iter()
            .filter(|n| dir.join(n).join(".git").exists())
            .collect();
        if !checkouts.is_empty() && checkouts.len() == names.len() && dir != home {
            found.push(dir.clone());
        } else {
            found.extend(checkouts.iter().map(|n| dir.join(n)));
        }
        if depth == DEPTH {
            continue;
        }
        for n in &names {
            if !checkouts.contains(n) && !SKIP.contains(&n.as_str()) && !n.ends_with(".noindex") {
                todo.push((dir.join(n), depth + 1));
            }
        }
    }
    found.sort();
    found
}

fn inside_noindex(p: &str) -> bool {
    p.split('/').any(|s| s.ends_with(".noindex"))
}

/// The folders to exclude that exist now, by real path, without any inside another or inside a `.noindex` folder.
/// `exclude` is the `spotlightExclude` setting when it is set.
pub fn exclude_list(home: &Path, exclude: Option<&[String]>) -> Vec<String> {
    let wanted: Vec<PathBuf> = match exclude {
        Some(list) => list
            .iter()
            .map(|p| match p.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(p),
            })
            .collect(),
        None => {
            let mut w = code_folders(home);
            w.extend([".claude", ".npm", ".cache"].map(|n| home.join(n)));
            w
        }
    };
    let real: BTreeSet<String> = wanted
        .iter()
        .filter_map(|p| fs::canonicalize(p).ok())
        .filter(|r| r.is_dir())
        .filter_map(|r| r.to_str().map(String::from))
        .filter(|r| !inside_noindex(r))
        .collect();
    real.iter()
        .filter(|p| {
            !real
                .iter()
                .any(|o| o != *p && p.starts_with(&format!("{o}/")))
        })
        .cloned()
        .collect()
}

/// The Mac app, where it is installed (the person's own Applications folder first), or `None`.
pub fn find_app(home: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    [
        home.join("Applications/Swarm Janitor.app"),
        PathBuf::from("/Applications/Swarm Janitor.app"),
    ]
    .into_iter()
    .find(|a| exists(&a.join("Contents/MacOS/Swarm Janitor")))
}

/// What the hourly check would do with `still`, the folders Spotlight still indexes: nothing when there are none,
/// `spotlight-named:N` with no app, else `spotlight-add:N` (the app hands them to its helper).
pub fn check_plan(still: &[String], app: bool) -> Vec<String> {
    if still.is_empty() {
        Vec::new()
    } else if app {
        vec![format!("spotlight-add:{}", still.len())]
    } else {
        vec![format!("spotlight-named:{}", still.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_names_or_adds_only_what_is_indexed() {
        assert!(check_plan(&[], true).is_empty());
        assert_eq!(check_plan(&["/a".into()], false), ["spotlight-named:1"]);
        assert_eq!(
            check_plan(&["/a".into(), "/b".into()], true),
            ["spotlight-add:2"]
        );
    }

    #[test]
    fn a_folder_in_a_noindex_folder_is_not_wanted() {
        assert!(inside_noindex("/h/x.noindex/y"));
        assert!(!inside_noindex("/h/x/y"));
    }
}
