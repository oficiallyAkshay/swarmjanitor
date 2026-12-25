//! Port of the reuse rules of `src/cache.mjs` and `src/slow.mjs`: when a cached keep answers for an item without a
//! look at it. Pure. The cache here lives in memory for one run; the Node engine's `cache.json` is not read or written
//! (the preview never writes the Node engine's files).
//!
//! A keep of the item's own is cached with its print (what changes when the item changes) and the time its print is
//! next read (`until`). Until then nothing of the item is read; after it the keep holds on while the print matches.

use crate::consts::{AGING_MS, FAILED_MAX_MS};
use crate::json::Json;
use crate::types::Verdict;
use std::collections::HashMap;

/// A kept verdict of the item's own, as cached.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OwnKeep {
    pub keep: String,
    /// The judge's question number, 0 when the keep names none.
    pub question: u8,
    pub print: String,
    pub until: i64,
    /// Every other field of the verdict as Node wrote it (`liftsAt`, `at`, ...): `(name, JSON text)`, written back as
    /// it was read, so Node reuses the verdict as it was.
    pub extra: Vec<(String, String)>,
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
        extra: vec![("at".to_string(), now.to_string())],
        until: aging_until(path, now, AGING_MS),
    })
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
    pub fn contains(&self, path: &str) -> bool {
        self.map.contains_key(path)
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    /// Every path with its verdict, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Hit)> {
        self.map.iter()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    /// Every verdict, to be changed in place (the look keep numbers are renumbered after a walk).
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut Hit)> {
        self.map.iter_mut()
    }
    /// After a whole walk: drop every verdict of a path the walk did not see.
    pub fn retain_seen(&mut self, seen: &std::collections::HashSet<String>) {
        self.map.retain(|k, _| seen.contains(k));
    }
}

/// One look keep of the cache's first line (`keeps`): the verdict a walk's look decided, and the look and rule it holds
/// for. `verdict` is kept as the text of its JSON, so it is written back as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookKeep {
    pub look: String,
    pub rule: Option<String>,
    pub verdict: String,
    /// Found while space was low.
    pub low: bool,
}

/// The look keeps a walk reads by number: a whole list, or only the entries its verdicts name (a cache with 90,000
/// keeps is never held whole by a walk that finds a few hundred repositories).
pub trait KeepAt {
    fn keep_at(&self, number: u32) -> Option<&LookKeep>;
    /// Whether it holds any keep.
    fn any(&self) -> bool;
}

impl KeepAt for Vec<Option<LookKeep>> {
    fn keep_at(&self, number: u32) -> Option<&LookKeep> {
        self.get(number as usize)?.as_ref()
    }
    fn any(&self) -> bool {
        !self.is_empty()
    }
}

impl KeepAt for std::collections::HashMap<u32, LookKeep> {
    fn keep_at(&self, number: u32) -> Option<&LookKeep> {
        self.get(&number)
    }
    fn any(&self) -> bool {
        !self.is_empty()
    }
}

/// Port of `of` of `lookKeeps` in `src/slow.mjs`: the verdict a cached look keep gives for an item whose cached value is
/// `hit` (a number, or a keep held for a while with its time), or `None` when it does not answer. It answers only under
/// the walk's own `look` and for the item's `rule`, and a held one only before its `until`. A entry that was not whole
/// is `None` in `keeps`, so every other number still names its own entry. When space is `low`, a keep found with room
/// is asked again: that only costs a look and never keeps what Node would let go.
pub fn look_answer<'a>(
    keeps: &'a dyn KeepAt,
    hit: &Hit,
    rule: Option<&str>,
    look: &str,
    now: i64,
    low: bool,
) -> Option<&'a LookKeep> {
    let number = match hit {
        Hit::Look(n) => *n,
        Hit::Held(h) if h.until > now => h.number,
        _ => return None,
    };
    let k = keeps.keep_at(number)?;
    if k.look != look || k.rule.as_deref() != rule || (low && !k.low) {
        return None;
    }
    Some(k)
}

/// Records the judge's answer for `path` found at `now`, as the slow loop does after it asks: a keep of the item's own
/// is cached with its print and the time the print is next read. A removal is never cached (the item is asked again
/// before anything acts), and neither is a keep that ends while the item stays the same, a keep that only says
/// something could not be read, or an item whose print cannot be read. Gives whether a verdict was recorded.
pub fn record_judged(
    verdicts: &mut Verdicts,
    path: &str,
    verdict: &Verdict,
    print: Option<String>,
    now: i64,
) -> bool {
    let Verdict::Keep(why) = verdict else {
        return false;
    };
    let Some(print) = print else {
        return false;
    };
    if transient_keep(why) || while_keep(why, 0) {
        return false;
    }
    verdicts.put(
        path,
        Hit::Own(OwnKeep {
            keep: why.clone(),
            question: 0,
            print,
            until: aging_until(path, now, AGING_MS),
            extra: Vec::new(),
        }),
    );
    true
}

/// The look keeps of the cache's first line as a list that grows: the entries are kept as Node wrote them (a field
/// this port does not know, such as `sooner`, is written back), and `add` gives the number of a keep, adding it when
/// it is new, as `lookKeeps` of `src/slow.mjs` does.
#[derive(Debug, Default)]
pub struct LookKeeps {
    list: Vec<Json>,
    index: HashMap<String, u32>,
}

fn keep_id(e: &Json) -> Option<String> {
    let rule = e.get("rule").map_or("null".to_string(), Json::render);
    Some(format!(
        "{}\0{rule}\0{}\0{}\0{}",
        e.get("look")?.as_str()?,
        e.get("verdict")?.render(),
        e.get("low").and_then(Json::as_bool).unwrap_or(false),
        e.get("sooner").map_or(0.0, |s| s.as_f64().unwrap_or(0.0))
    ))
}

impl LookKeeps {
    /// The entries of the `keeps` field of the first line; anything else is no list.
    pub fn from_head(head: &[(String, Json)]) -> LookKeeps {
        let list = match head.iter().find(|(k, _)| k == "keeps") {
            Some((_, Json::Arr(a))) => a.clone(),
            _ => Vec::new(),
        };
        let mut index = HashMap::new();
        for (n, e) in list.iter().enumerate() {
            if let Some(id) = keep_id(e) {
                index.entry(id).or_insert(n as u32);
            }
        }
        LookKeeps { list, index }
    }

    /// The number of the keep `{ look, rule, verdict, low? }`: the entry that is the same, else a new one.
    pub fn add(&mut self, look: &str, rule: Option<&str>, verdict: &Json, low: bool) -> u32 {
        let mut e = vec![
            ("look".to_string(), Json::Str(look.to_string())),
            (
                "rule".to_string(),
                rule.map_or(Json::Null, |r| Json::Str(r.to_string())),
            ),
            ("verdict".to_string(), verdict.clone()),
        ];
        if low {
            e.push(("low".to_string(), Json::Bool(true)));
        }
        let e = Json::Obj(e);
        let Some(id) = keep_id(&e) else { return 0 };
        if let Some(n) = self.index.get(&id) {
            return *n;
        }
        self.list.push(e);
        let n = (self.list.len() - 1) as u32;
        self.index.insert(id, n);
        n
    }

    /// After a whole walk: only the entries the verdicts name stay, numbered again in the order they are first named.
    pub fn compact(&mut self, verdicts: &mut Verdicts) {
        let mut order: Vec<u32> = Vec::new();
        let mut seen: HashMap<u32, u32> = HashMap::new();
        let mut number = |n: u32| {
            *seen.entry(n).or_insert_with(|| {
                order.push(n);
                (order.len() - 1) as u32
            })
        };
        for (_, hit) in verdicts.iter_mut() {
            match hit {
                Hit::Look(n) => *n = number(*n),
                Hit::Held(h) => h.number = number(h.number),
                Hit::Own(_) => {}
            }
        }
        let old = std::mem::take(&mut self.list);
        self.list = order
            .iter()
            .filter_map(|n| old.get(*n as usize).cloned())
            .collect();
        self.index.clear();
        for (n, e) in self.list.iter().enumerate() {
            if let Some(id) = keep_id(e) {
                self.index.entry(id).or_insert(n as u32);
            }
        }
    }

    /// The `keeps` field for the first line.
    pub fn to_json(&self) -> Json {
        Json::Arr(self.list.clone())
    }
}

/// The walk's look as the cache records it: its print, whether space is low, and the rule the candidates are found by.
pub struct LookNote<'a> {
    pub look: &'a str,
    pub rule: Option<&'a str>,
    pub low: bool,
}

/// Port of the look branches of `slowPass`: a keep that only says the look could not read something is cached as the
/// number of its look keep; a keep that ends while the item stays the same (in use, a recent change) is cached as
/// `[number, until]`, held until its aging time. (A failed check and `liftsAt` are not in this port.) Gives whether a
/// verdict was recorded.
pub fn record_look_judged(
    verdicts: &mut Verdicts,
    keeps: &mut LookKeeps,
    path: &str,
    judged: &(Verdict, u8),
    note: &LookNote,
    now: i64,
) -> bool {
    let (Verdict::Keep(why), question) = judged else {
        return false;
    };
    let verdict = Json::Obj(
        std::iter::once(("keep".to_string(), Json::Str(why.clone())))
            .chain((*question > 0).then(|| ("question".to_string(), Json::Num(*question as f64))))
            .collect(),
    );
    if look_keep(why) {
        let n = keeps.add(note.look, note.rule, &verdict, note.low);
        verdicts.put(path, Hit::Look(n));
        return true;
    }
    if while_keep(why, *question) {
        if *question != 7 && transient_keep(why) {
            return false;
        }
        let n = keeps.add(note.look, note.rule, &verdict, note.low);
        let until = aging_until(path, now, AGING_MS);
        verdicts.put(
            path,
            Hit::Held(HeldKeep {
                number: n,
                until,
                hold: None,
            }),
        );
        return true;
    }
    false
}

#[cfg(test)]
mod own_keep_tests {
    use super::*;

    #[test]
    fn a_plain_keep_is_cached_with_its_print_and_an_aging_time() {
        let k = own_keep_after_check("/a/b", "protected", 6, Some("p"), Some("p"), 1000).unwrap();
        assert_eq!(
            (k.print.as_str(), k.extra.clone()),
            ("p", vec![("at".to_string(), "1000".to_string())])
        );
        assert_eq!(k.until, aging_until("/a/b", 1000, AGING_MS));
    }

    #[test]
    fn a_changed_print_a_missing_print_or_a_transient_keep_is_not_cached() {
        assert!(own_keep_after_check("/a", "protected", 6, Some("p"), Some("q"), 0).is_none());
        assert!(own_keep_after_check("/a", "protected", 6, None, None, 0).is_none());
        assert!(own_keep_after_check("/a", "ps failed", 6, Some("p"), Some("p"), 0).is_none());
        let same = (Some("p"), Some("p"));
        assert!(own_keep_after_check("/a", "its owner is alive", 2, same.0, same.1, 0).is_none());
        assert!(own_keep_after_check("/a", "changed too recently", 4, same.0, same.1, 0).is_none());
    }
}
