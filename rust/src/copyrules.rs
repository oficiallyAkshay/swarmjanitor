//! The own checks of the `session-scratch` rule, ported from the `scratch` kind of `src/judge.mjs` (`plainDir`,
//! `sessionsReadable`, `sessionOver`, `scratchWalk` with `inspect`, `notInUse`, `unreadableInside`, `checkoutsSaved`).
//! It reads and answers; a `Remove` is only the answer. A state that cannot be read keeps the folder.
//!
//! Not ported: a git checkout or bare repository inside the folder. Its unsaved-work check starts git, which this
//! engine never does, so such a folder is kept and says so. The `worktrees` and `plain-copies` kinds need the same
//! git status and a commit lookup, so they keep their folder (`rulejudge::gate_folder`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;

use crate::judge::{backstop, in_use, never_reached, protected_hit, Look};
use crate::rulejudge::rule;
use crate::types::{OwnerAnswer, Verdict};

const TOO_YOUNG: &str = "changed too recently";
const OTHER_USERS_FILE: &str = "holds a file of another user";
const BARE_PARTS: [&str; 3] = ["head", "objects", "refs"];
const NO_GIT_PORT: &str =
    "a git checkout that could not be checked (its checks are not ported to Rust yet)";

/// What one walk of a scratch folder saw: the space it takes and the git folders inside.
#[derive(Debug, Default)]
pub struct Seen {
    pub bytes: u64,
    pub checkouts: usize,
    pub bares: usize,
}

fn changed_all(m: &fs::Metadata) -> i64 {
    let at = |s: i64, n: i64| s * 1000 + n / 1_000_000;
    let birth = m
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    birth
        .max(at(m.mtime(), m.mtime_nsec()))
        .max(at(m.ctime(), m.ctime_nsec()))
}

/// `inspect` of `src/judge.mjs`: one walk, no link followed. `Err` is the keep.
pub fn inspect(path: &str, cutoff: i64, uid: u32) -> Result<Seen, String> {
    let top = fs::symlink_metadata(path).map_err(|_| "gone since it was listed".to_string())?;
    if !top.is_dir() && !top.is_file() {
        return Err("a link, socket or pipe".into());
    }
    if top.uid() != uid {
        return Err("owned by another user".into());
    }
    let unreadable = || "the folder could not be read".to_string();
    let mut seen = Seen::default();
    // A file with several names takes its space once, and frees it only when every name is inside the folder.
    let mut linked: HashMap<u64, (u64, u64, u64)> = HashMap::new();
    let mut stack = vec![(std::path::PathBuf::from(path), top.clone(), false)];
    while let Some((at, st, in_git)) = stack.pop() {
        if changed_all(&st) >= cutoff {
            return Err(TOO_YOUNG.into());
        }
        if st.dev() != top.dev() {
            return Err("holds another volume".into());
        }
        if st.uid() != uid {
            return Err(OTHER_USERS_FILE.into());
        }
        let size = st.blocks() * 512;
        if st.nlink() < 2 || st.is_dir() {
            seen.bytes += size;
        } else {
            linked.entry(st.ino()).or_insert((size, 0, st.nlink())).1 += 1;
        }
        if !st.is_dir() {
            continue;
        }
        let names: Vec<String> = fs::read_dir(&at)
            .map_err(|_| unreadable())?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().to_string()))
            .collect::<Result<_, _>>()
            .map_err(|_| unreadable())?;
        let lower: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
        let base = at.file_name().map(|n| n.to_string_lossy().to_lowercase());
        if !in_git
            && base.as_deref() != Some(".git")
            && BARE_PARTS.iter().all(|n| lower.contains(*n))
        {
            seen.bares += 1;
        }
        for n in names {
            let is_git = n.to_lowercase() == ".git";
            if is_git {
                seen.checkouts += 1;
            }
            let child = at.join(&n);
            let m = fs::symlink_metadata(&child).map_err(|_| unreadable())?;
            stack.push((child, m, in_git || is_git));
        }
    }
    for (size, names, nlink) in linked.values() {
        if names >= nlink {
            seen.bytes += size;
        }
    }
    Ok(seen)
}

fn keep(why: &str, question: u8) -> (Verdict, u8) {
    (Verdict::keep(why), question)
}

/// session-scratch: a plain folder, session records readable, its session not alive, one walk (a session that is over
/// lets it go at once; any other must be unchanged since the backstop), nothing uses it, no git checkout inside, and no
/// file flag forbids removal. Gives the verdict and the number of the question that kept it.
pub fn judge_scratch(path: &str, owner: &OwnerAnswer, look: &Look) -> (Verdict, u8) {
    if !look.read {
        return keep(
            "the look could not be read, so the judge leaves the item alone",
            0,
        );
    }
    if let Some(name) = never_reached(path, &look.never_reached) {
        return (Verdict::Keep(format!("no rule reaches {name}")), 0);
    }
    match protected_hit(look, Some(path), "") {
        Err(()) => return keep("the protected list cannot be read", 5),
        Ok(Some(hit)) => return (Verdict::Keep(format!("it is protected ({hit})")), 5),
        Ok(None) => {}
    }
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_dir() => {}
        _ => return keep("not a plain directory", 0),
    }
    if !look.owners_readable {
        return keep("session records unreadable", 1);
    }
    let over = match owner {
        OwnerAnswer::Mine { who } => {
            return (Verdict::Keep(format!("its owner is alive: {who}")), 2)
        }
        OwnerAnswer::Unknown => return keep("session records unreadable", 1),
        OwnerAnswer::Over { .. } => true,
        OwnerAnswer::NotMine => false,
    };
    let cutoff = if over { i64::MAX } else { backstop(look) };
    let seen = match inspect(path, cutoff, look.user_id) {
        Ok(s) => s,
        Err(why) => return (Verdict::Keep(why), 7),
    };
    if let Some(why) = in_use(path, look) {
        return keep(why, 3);
    }
    if look.unreadable_may_be_in {
        return keep("a process that could not be read may be inside", 3);
    }
    if seen.checkouts > 0 || seen.bares > 0 {
        return keep(NO_GIT_PORT, 4);
    }
    if look
        .system_flagged
        .iter()
        .any(|p| crate::liveness::within(p, path))
    {
        return keep("the system protects it from removal", 6);
    }
    let about = rule("session-scratch").map_or("", |r| r.about.as_str());
    let why = if over {
        "its session is over"
    } else {
        "nothing in it changed since the last restart or for the idle days"
    };
    (
        Verdict::Remove(format!(
            "rule session-scratch: {about}; {why}, nothing uses it, and no git copy inside holds unsaved work"
        )),
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-copy-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_walk_counts_git_folders_and_bare_repositories() {
        let d = tmp("walk");
        fs::create_dir_all(d.join("a/.git")).unwrap();
        fs::create_dir_all(d.join("bare/objects")).unwrap();
        fs::create_dir_all(d.join("bare/refs")).unwrap();
        fs::write(d.join("bare/HEAD"), "x").unwrap();
        let uid = fs::metadata(&d).unwrap().uid();
        let seen = inspect(d.to_str().unwrap(), i64::MAX, uid).unwrap();
        assert_eq!((seen.checkouts, seen.bares), (1, 1));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_walk_stops_at_a_change_newer_than_the_cutoff() {
        let d = tmp("young");
        fs::write(d.join("f"), "x").unwrap();
        let uid = fs::metadata(&d).unwrap().uid();
        assert_eq!(inspect(d.to_str().unwrap(), 1, uid).unwrap_err(), TOO_YOUNG);
        let _ = fs::remove_dir_all(&d);
    }
}
