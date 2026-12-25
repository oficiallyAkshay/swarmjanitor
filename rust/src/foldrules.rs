//! The folder rules that carry a proven judge kind, ported from `src/rules/dev-caches.mjs`,
//! `src/rules/claude-vm-images.mjs` and the `devCache` and `vm` checks of `src/judge.mjs` (`proven`): the kind's checks in
//! the Node order, then the rule's own, then the answer. It reads and answers; a `Remove` is only the answer. A state
//! that cannot be read (a look nobody took, open files, processes, a folder gone) keeps the folder.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::judge::{in_use, Look};
use crate::rulejudge::rule;
use crate::types::Verdict;

/// The folder rules whose finding code and checks are ported here.
pub const FOLDER_PORTED: [&str; 2] = ["dev-caches", "claude-vm-images"];

/// The least a developer cache must hold to be worth removing (`RELIEF.backMinBytes`).
pub const BACK_MIN_BYTES: u64 = 1024 * 1024;

/// One developer cache found: `go_mod_cache` marks Go's read-only module cache, which only `go clean -modcache` clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevCache {
    pub path: String,
    pub go_mod_cache: bool,
    pub go_bin: Option<String>,
}

/// The listed cache folders that exist and belong to `uid` (`find` of dev-caches). One that cannot be read is not found.
pub fn find_dev_caches(
    dirs: &[String],
    go_mod_dir: Option<&str>,
    go_bin: Option<&str>,
    uid: u32,
) -> Vec<DevCache> {
    dirs.iter()
        .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.uid() == uid))
        .map(|p| {
            let go = go_mod_dir == Some(p.as_str());
            DevCache {
                path: p.clone(),
                go_mod_cache: go,
                go_bin: if go { go_bin.map(str::to_string) } else { None },
            }
        })
        .collect()
}

/// The `claudevm.bundle` of each `vm_bundles` root that exists and belongs to `uid` (`find` of claude-vm-images).
pub fn find_vm_images(roots: &[String], uid: u32) -> Vec<String> {
    roots
        .iter()
        .filter(|r| {
            fs::metadata(r).is_ok_and(|m| m.uid() == uid)
                && fs::symlink_metadata(Path::new(r).join("claudevm.bundle")).is_ok()
        })
        .map(|r| format!("{r}/claudevm.bundle"))
        .collect()
}

/// `plainDir`: a folder that is not a link; a path that cannot be read keeps.
fn plain_dir(path: &str) -> Option<&'static str> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() && m.is_dir() => None,
        _ => Some("not a plain directory"),
    }
}

/// `holdsBytes`: at least `want` bytes of blocks in the folder; counting stops at `want`. No link is followed.
pub fn holds_bytes(path: &str, want: u64) -> bool {
    let mut bytes = 0u64;
    let mut stack = vec![std::path::PathBuf::from(path)];
    while let Some(at) = stack.pop() {
        let Ok(m) = fs::symlink_metadata(&at) else {
            break;
        };
        bytes += m.blocks() * 512;
        if bytes >= want {
            return true;
        }
        if m.is_dir() {
            let Ok(entries) = fs::read_dir(&at) else {
                break;
            };
            stack.extend(entries.flatten().map(|e| e.path()));
        }
    }
    bytes >= want
}

fn unreadable_inside(look: &Look) -> Option<&'static str> {
    look.unreadable_may_be_in
        .then_some("a process that could not be read may be inside")
}

fn gone(rule_name: &str) -> Verdict {
    let about = rule(rule_name).map_or("", |r| r.about.as_str());
    Verdict::Remove(format!(
        "rule {rule_name}: {about}, its owner is gone or it is idle"
    ))
}

fn keep(why: &str) -> Verdict {
    Verdict::keep(why)
}

/// dev-caches: space is low, a plain folder, worth removing, not in use; then Go's module cache needs a go to run.
pub fn judge_dev_cache(c: &DevCache, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if !look.low_space {
        return keep("space is not low");
    }
    if let Some(w) = plain_dir(&c.path) {
        return keep(w);
    }
    if !holds_bytes(&c.path, BACK_MIN_BYTES) {
        return keep("it is under 1 MB, too small to free anything");
    }
    if let Some(w) = in_use(&c.path, look).or_else(|| unreadable_inside(look)) {
        return keep(w);
    }
    if c.go_mod_cache && c.go_bin.is_none() {
        return keep("go not found");
    }
    gone("dev-caches")
}

/// claude-vm-images: not in use, and not a link.
pub fn judge_vm_image(path: &str, look: &Look) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    if let Some(w) = in_use(path, look) {
        return keep(w);
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return keep("not a plain directory");
    }
    gone("claude-vm-images")
}
