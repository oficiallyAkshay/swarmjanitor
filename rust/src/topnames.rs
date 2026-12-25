//! The top-level names of a repository's remote default branch, kept in the `git` entry of the first line of
//! `cache.json` as `src/worktrees-find.mjs` keeps them (`remoteTopNames`): `git[<repository>].top = { stamp, names }`.
//! A restart reads the entry back and asks git again only when the stamp (the remote HEAD, the ref it names and the
//! packed refs) changed. `names` is `null` when the repository has no remote branch. The fields Node keeps beside
//! `top` in the same entry (`stamp`, `defaultBranch`, `records`, `used`) are left as they were read. Git itself is
//! asked through the `ask` the caller gives, so this file starts no program.

use crate::json::Json;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// `statPrint` of Node: `<mtime in ms>:<inode>`, or `-` for a path that cannot be read.
fn stat_print(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            let ms = m.mtime() as f64 * 1000.0 + m.mtime_nsec() as f64 / 1e6;
            format!("{ms}:{}", m.ino())
        }
        Err(_) => "-".to_string(),
    }
}

/// What git's answer reads, as Node's `topStamp`: the remote HEAD, the ref it names and the packed refs. `None`
/// when the repository has no `refs/remotes/origin/HEAD`.
pub fn top_stamp(real_repo: &Path) -> Option<String> {
    let dot_git = real_repo.join(".git");
    let text = fs::read_to_string(dot_git.join("refs/remotes/origin/HEAD")).ok()?;
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("ref: refs/remotes/"))?;
    if line.is_empty() || line.contains(char::is_whitespace) {
        return None;
    }
    let reference = format!("refs/remotes/{line}");
    Some(format!(
        "{reference}|{}|{}",
        stat_print(&dot_git.join(&reference)),
        stat_print(&dot_git.join("packed-refs"))
    ))
}

/// The memo held in the first line: the `git` entry, `{ [repository]: { ..., top } }`.
fn git_entry<'a>(head: &'a [(String, Json)], repo: &str) -> Option<&'a Json> {
    head.iter().find(|(k, _)| k == "git")?.1.get(repo)
}

/// The names kept for `repo` under `stamp`: `Some(None)` is a kept "no remote branch", `None` is nothing kept (or a
/// kept answer under another stamp).
pub fn kept_names(head: &[(String, Json)], repo: &str, stamp: &str) -> Option<Option<Vec<String>>> {
    let top = git_entry(head, repo)?.get("top")?;
    if top.get("stamp")?.as_str()? != stamp {
        return None;
    }
    match top.get("names")? {
        Json::Arr(list) => Some(Some(
            list.iter()
                .map(|n| n.as_str().map(String::from))
                .collect::<Option<Vec<_>>>()?,
        )),
        Json::Null => Some(None),
        _ => None,
    }
}

/// Keeps `names` for `repo` under `stamp`. An entry Node wrote keeps its other fields; a repository Node has not
/// seen gets an entry of `top` alone. Nothing is kept when the entry cannot be an object.
pub fn keep_names(
    head: &mut Vec<(String, Json)>,
    repo: &str,
    stamp: &str,
    names: Option<&[String]>,
) {
    let top = Json::Obj(vec![
        ("stamp".to_string(), Json::Str(stamp.to_string())),
        (
            "names".to_string(),
            names.map_or(Json::Null, |n| {
                Json::Arr(n.iter().cloned().map(Json::Str).collect())
            }),
        ),
    ]);
    if !head.iter().any(|(k, _)| k == "git") {
        head.push(("git".to_string(), Json::Obj(Vec::new())));
    }
    let Some((_, Json::Obj(repos))) = head.iter_mut().find(|(k, _)| k == "git") else {
        return;
    };
    if !repos.iter().any(|(k, _)| k == repo) {
        repos.push((repo.to_string(), Json::Obj(Vec::new())));
    }
    let Some((_, Json::Obj(entry))) = repos.iter_mut().find(|(k, _)| k == repo) else {
        return;
    };
    entry.retain(|(k, _)| k != "top");
    entry.push(("top".to_string(), top));
}

/// The top-level names of the remote default branch of `repo`, from the memo in `head` while its stamp holds, else
/// from git through `ask` (the arguments after `-C <repo>`; `None` is a failed run), and then kept in `head`.
/// `None` is "no remote branch, or a git that fails": nothing is a copy of it. A failed git is not kept.
pub fn remote_top_names(
    head: &mut Vec<(String, Json)>,
    repo: &Path,
    ask: &dyn Fn(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    let key = repo.to_string_lossy();
    let stamp = top_stamp(repo);
    if let Some(s) = &stamp {
        if let Some(names) = kept_names(head, &key, s) {
            return names;
        }
    }
    let text = |args: &[&str]| ask(args).map(|t| t.trim().to_string());
    let symbolic =
        text(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]).filter(|r| !r.is_empty());
    // A failed git is not "no remote branch": only an answer that is empty is.
    let (reference, mut sure) = match symbolic {
        Some(r) => (Some(r), true),
        None => match text(&[
            "for-each-ref",
            "--count=1",
            "--sort=-committerdate",
            "--format=%(refname)",
            "refs/remotes",
        ]) {
            Some(r) if !r.is_empty() => (Some(r), true),
            Some(_) => (None, true),
            None => (None, false),
        },
    };
    let names = reference.and_then(|r| match ask(&["ls-tree", "--name-only", &r]) {
        Some(out) => Some(
            out.split('\n')
                .filter(|n| !n.is_empty())
                .map(String::from)
                .collect::<Vec<_>>(),
        ),
        None => {
            sure = false;
            None
        }
    });
    if let (Some(s), true) = (&stamp, sure) {
        keep_names(head, &key, s, names.as_deref());
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;
    use std::cell::Cell;

    fn repo_with_remote(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sj-top-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let remotes = dir.join(".git/refs/remotes/origin");
        fs::create_dir_all(&remotes).unwrap();
        fs::write(remotes.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
        fs::write(remotes.join("main"), "0".repeat(40)).unwrap();
        dir
    }

    #[test]
    fn a_restart_reads_the_kept_names_and_does_not_ask_git_again() {
        let repo = repo_with_remote("keep");
        let asked = Cell::new(0);
        let ask = |a: &[&str]| {
            asked.set(asked.get() + 1);
            Some(match a[0] {
                "symbolic-ref" => "refs/remotes/origin/main\n".to_string(),
                _ => "src\nREADME.md\n".to_string(),
            })
        };
        let mut head = Vec::new();
        let first = remote_top_names(&mut head, &repo, &ask).unwrap();
        assert_eq!(first, ["src", "README.md"]);
        assert_eq!(asked.get(), 2);
        // The first line goes to disk and comes back, as a restart does.
        let line = Json::Obj(head).render();
        let Some(Json::Obj(mut again)) = parse(&line) else {
            panic!("the first line is an object")
        };
        let second = remote_top_names(&mut again, &repo, &ask).unwrap();
        assert_eq!(second, first);
        assert_eq!(asked.get(), 2, "a restart asked git again");
        fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn a_moved_remote_ref_asks_git_again_and_a_failed_git_is_not_kept() {
        let repo = repo_with_remote("moved");
        let mut head = Vec::new();
        let ok = |a: &[&str]| {
            Some(match a[0] {
                "symbolic-ref" => "refs/remotes/origin/main".to_string(),
                _ => "a\n".to_string(),
            })
        };
        remote_top_names(&mut head, &repo, &ok);
        fs::write(repo.join(".git/packed-refs"), "# packed\n").unwrap();
        let ok2 = |a: &[&str]| {
            Some(match a[0] {
                "symbolic-ref" => "refs/remotes/origin/main".to_string(),
                _ => "b\n".to_string(),
            })
        };
        assert_eq!(remote_top_names(&mut head, &repo, &ok2).unwrap(), ["b"]);
        fs::write(repo.join(".git/packed-refs"), "# packed again, longer\n").unwrap();
        let failing = |_: &[&str]| -> Option<String> { None };
        assert_eq!(remote_top_names(&mut head, &repo, &failing), None);
        // The failed run kept nothing: the earlier answer (another stamp) is still there, not overwritten with null.
        let key = repo.to_string_lossy().to_string();
        let top = git_entry(&head, &key).unwrap().get("top").unwrap();
        assert!(matches!(top.get("names"), Some(Json::Arr(_))));
        fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn node_fields_beside_top_stay_as_they_were_read() {
        let line = r#"{"git":{"/r":{"stamp":"s","defaultBranch":"main","used":5}},"walkedAt":1}"#;
        let Some(Json::Obj(mut head)) = parse(line) else {
            panic!("the first line is an object")
        };
        keep_names(&mut head, "/r", "t", None);
        let text = Json::Obj(head.clone()).render();
        assert!(text.contains(r#""defaultBranch":"main""#) && text.contains(r#""walkedAt":1"#));
        assert_eq!(kept_names(&head, "/r", "t"), Some(None));
        assert_eq!(kept_names(&head, "/r", "other"), None);
    }
}
