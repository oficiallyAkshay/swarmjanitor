//! Port of the reuse rules of `src/cache.mjs` and `src/slow.mjs`: when a cached keep answers for an item without a
//! look at it. Pure. The cache here lives in memory for one run; the Node engine's `cache.json` is not read or written
//! (the preview never writes the Node engine's files).
//!
//! A keep of the item's own is cached with its print (what changes when the item changes) and the time its print is
//! next read (`until`). Until then nothing of the item is read; after it the keep holds on while the print matches.

use crate::consts::{AGING_MS, FAILED_MAX_MS};
use std::collections::HashMap;

/// A kept verdict of the item's own, as cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnKeep {
    pub keep: String,
    /// The judge's question number, 0 when the keep names none.
    pub question: u8,
    pub print: String,
    /// When the keep was made (`at` in the file); written back as it was read.
    pub at: i64,
    pub until: i64,
}

/// A keep held for a while (a recent change, an open file, a failed check): `[look keep number, until, hold?]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldKeep {
    pub number: u32,
    pub until: i64,
    /// Set for a failed check: how long its last hold was, so the next one doubles it.
    pub hold: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// The number of a look keep; reused only with the walk's look, which this port does not read yet.
    Look(u32),
    Own(OwnKeep),
    Held(HeldKeep),
}

/// When a keep found at `now` is next asked: `ms / 2` plus up to `ms / 2` more, spread over the paths by a hash of
/// the path (31 times the last, over UTF-16 units, 32 bits), so walks after a restart do not all ask at once.
pub fn aging_until(path: &str, now: i64, ms: i64) -> i64 {
    let mut h: i32 = 0;
    for u in path.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    let frac = (h as u32) as f64 / 4_294_967_296.0;
    // JavaScript's Math.round: halves go up.
    now + ((ms as f64 / 2.0) * (1.0 + frac) + 0.5).floor() as i64
}

/// How long the keep of a check that failed is held: `AGING_MS` at first, twice the last hold when the check before
/// failed too, up to `FAILED_MAX_MS`.
pub fn failed_hold(hit: Option<&Hit>) -> i64 {
    match hit {
        Some(Hit::Held(HeldKeep { hold: Some(h), .. })) => FAILED_MAX_MS.min(h * 2),
        _ => AGING_MS,
    }
}

/// A keep that says only that something could not be read is not about the item: never cached.
pub fn transient_keep(keep: &str) -> bool {
    keep == "ps failed"
        || keep == "lsof failed"
        || keep.contains("unreadable")
        || keep.contains("could not be read")
        || keep.contains("could not be checked")
        || keep.contains("cannot be read")
        || keep.contains("is unknown")
}

/// A keep that a session's end (question 2) or the passing of time (question 7) lifts while the item stays the same.
pub fn passing_keep(question: u8) -> bool {
    question == 2 || question == 7
}

/// A keep that says only that the walk's look could not read the owners, or that space is not low.
pub fn look_keep(keep: &str) -> bool {
    let rest = keep
        .strip_prefix("its owner cannot be read: ")
        .unwrap_or(keep);
    rest == "session records unreadable"
        || rest == "the process list is unknown"
        || keep == "space is not low"
}

fn use_keep(k: &str) -> bool {
    if let Some(r) = k.strip_prefix("a live process names ") {
        return r == "it" || r == "an environment linked to it";
    }
    if let Some(r) = k.strip_prefix("a process has ") {
        return r == "a file open inside" || r == "it open or works inside";
    }
    if let Some(r) = k.strip_prefix("process ") {
        return r
            .strip_suffix(" is running")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    }
    k == "holds the folder of a running process"
        || k == "a lock is held inside"
        || k == "in use"
        || k == "in use, or an install runs in it"
        || k == "a Chrome started before it is running"
}

fn eased_keep(k: &str) -> bool {
    k == "changed too recently"
        || k == "changed in the last day"
        || k == "its checkout changed since the last restart or within the idle days"
        || k.ends_with("space is not low")
}

/// A keep that ends while the item stays the same (in use, a recent change, rebuildable): held for a while, never
/// cached with the item's print.
pub fn while_keep(keep: &str, question: u8) -> bool {
    !look_keep(keep)
        && (question == 3 || question == 7 || question == 8 || use_keep(keep) || eased_keep(keep))
}

/// What the cache says of one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reuse {
    /// The keep holds: the item is kept at once.
    Hold,
    /// Nothing cached answers: the item is asked.
    Ask,
}

/// Port of the own-keep branch of `slowPass`: a kept verdict of its own holds without a look at the item until
/// `until`; then `read_print` is asked, and while the print still matches the keep holds on, with `until` moved.
/// `read_print` gives `None` when the item cannot be read: it is then asked.
pub fn reuse_own(
    path: &str,
    hit: &mut OwnKeep,
    now: i64,
    read_print: impl FnOnce() -> Option<String>,
) -> Reuse {
    if transient_keep(&hit.keep)
        || passing_keep(hit.question)
        || while_keep(&hit.keep, hit.question)
    {
        return Reuse::Ask;
    }
    let mut holds = hit.until > now;
    if !holds {
        holds = read_print().is_some_and(|p| p == hit.print);
        if holds {
            hit.until = aging_until(path, now, AGING_MS);
        }
    }
    if holds {
        Reuse::Hold
    } else {
        Reuse::Ask
    }
}

/// Port of the own-keep branch of `slowPass` that records a keep after the item was judged: a keep that is not
/// transient, not a passing one and not held for a while is cached with the print read before the check, when the
/// print read again after it is the same (the item did not change meanwhile). Gives `None` when the keep is not
/// cached as an own keep (the held and look keeps need the walk's look, which this port does not have yet).
pub fn own_keep_after_check(
    path: &str,
    keep: &str,
    question: u8,
    print_before: Option<&str>,
    print_after: Option<&str>,
    now: i64,
) -> Option<OwnKeep> {
    if look_keep(keep)
        || while_keep(keep, question)
        || transient_keep(keep)
        || passing_keep(question)
    {
        return None;
    }
    let print = print_before?;
    if print_after? != print {
        return None;
    }
    Some(OwnKeep {
        keep: keep.to_string(),
        question,
        print: print.to_string(),
        at: now,
        until: aging_until(path, now, AGING_MS),
    })
}

#[cfg(test)]
mod own_keep_tests {
    use super::*;

    #[test]
    fn a_plain_keep_is_cached_with_its_print_and_an_aging_time() {
        let k = own_keep_after_check("/a/b", "protected", 6, Some("p"), Some("p"), 1000).unwrap();
        assert_eq!((k.print.as_str(), k.at), ("p", 1000));
        assert_eq!(k.until, aging_until("/a/b", 1000, AGING_MS));
    }

    #[test]
    fn a_changed_print_a_missing_print_or_a_transient_keep_is_not_cached() {
        assert!(own_keep_after_check("/a", "protected", 6, Some("p"), Some("q"), 0).is_none());
        assert!(own_keep_after_check("/a", "protected", 6, None, None, 0).is_none());
        assert!(own_keep_after_check("/a", "ps failed", 6, Some("p"), Some("p"), 0).is_none());
        let same = (Some("p"), Some("p"));
        assert!(own_keep_after_check("/a", "its owner is alive", 2, same.0, same.1, 0).is_none());
        assert!(
            own_keep_after_check("/a", "changed too recently", 4, same.0, same.1, 0).is_none()
        );
    }
}

/// The verdicts of one run, by path. After a whole walk only the paths it saw stay (`retain_seen`), so the cache
/// never outgrows one walk's keeps.
#[derive(Debug, Default)]
pub struct Verdicts {
    map: HashMap<String, Hit>,
}

impl Verdicts {
    pub fn get_mut(&mut self, path: &str) -> Option<&mut Hit> {
        self.map.get_mut(path)
    }
    pub fn take(&mut self, path: &str) -> Option<Hit> {
        self.map.remove(path)
    }
    pub fn put(&mut self, path: &str, hit: Hit) {
        self.map.insert(path.to_string(), hit);
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    /// Every verdict with its path, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Hit)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v))
    }
    /// After a whole walk: drop every verdict of a path the walk did not see.
    pub fn retain_seen(&mut self, seen: &std::collections::HashSet<String>) {
        self.map.retain(|k, _| seen.contains(k));
    }
}
