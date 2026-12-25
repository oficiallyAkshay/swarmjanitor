//! Port of the loop of `src/slow.mjs` (`slowPass`) for a walk with no look: each candidate whose own kept verdict
//! holds is kept at once (its print is read only once `until` has passed), and the rest are named for the judge.
//! A candidate that needs asking is returned in `asked`; `judge_asked` then asks the judge about each one and records
//! the keeps worth caching. Keeps found by a look, or held for a while, are reused only with the walk's look (`look !== null`
//! in Node), which this port does not read yet, so they are asked again, which costs time and never removes anything.
//! The walk rests while memory is hot and after each slice, through the same `Pacer` as the disk walk.
//! A whole pass leaves in the cache only the verdicts of the candidates it saw.

use crate::cache::{
    look_answer, own_keep_after_check, record_own_judged, reuse_own, Hit, LookKeep, Reuse, Verdicts,
};
use crate::judge::judge_with;
use crate::types::{Item, Verdict};
use crate::walk::Pacer;

/// One item for the pass: its path and a reader of its print (what changes when the item changes). The reader is
/// called only when the cached keep's time has passed.
pub struct Candidate<'a> {
    pub path: String,
    pub print: Box<dyn FnOnce() -> Option<String> + 'a>,
}

/// What a pass counted, as `slowPass` does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlowPass {
    pub candidates: usize,
    pub cached: usize,
    pub checked: usize,
    /// The paths that were not answered by the cache, in order.
    pub asked: Vec<String>,
    /// Candidates the Node engine's cache held a verdict for and this pass could not reproduce (so it asked again).
    pub differs: usize,
}

/// The walk's look and the cache's look keeps: a verdict that is the number of a look keep (or a keep held for a while)
/// answers only under `look`, for the rule `rule_of` names for the item, and a held one only before its time.
pub struct Look<'a> {
    pub look: &'a str,
    pub keeps: &'a [Option<LookKeep>],
    /// Space is low: a keep found with room is asked again.
    pub low: bool,
    pub rule_of: &'a dyn Fn(&str) -> Option<String>,
}

/// Runs the pass over `candidates` at `now` (ms) with no look: only the keeps of the item's own are reused.
pub fn slow_pass<'a>(
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    verdicts: &mut Verdicts,
    now: i64,
    pacer: &mut Pacer,
) -> SlowPass {
    slow_pass_with(candidates, verdicts, now, pacer, None)
}

/// Runs the pass over `candidates` at `now` (ms). `verdicts` becomes the verdicts of the candidates seen. With a
/// `look`, a look keep that answers under it keeps the item at once, as `slowPass` does when `look !== null`.
pub fn slow_pass_with<'a>(
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    verdicts: &mut Verdicts,
    now: i64,
    pacer: &mut Pacer,
    look: Option<&Look>,
) -> SlowPass {
    let mut fresh = Verdicts::default();
    let mut out = SlowPass::default();
    for c in candidates {
        pacer.before_folder();
        out.candidates += 1;
        let known = verdicts.take(&c.path);
        let had_verdict = known.is_some();
        let reuse = match known {
            Some(Hit::Own(mut own)) => match reuse_own(&c.path, &mut own, now, c.print) {
                Reuse::Hold => {
                    fresh.put(&c.path, Hit::Own(own));
                    Reuse::Hold
                }
                Reuse::Ask => Reuse::Ask,
            },
            Some(hit @ (Hit::Look(_) | Hit::Held(_))) => {
                let rule = look.and_then(|l| (l.rule_of)(&c.path));
                let answers = look.is_some_and(|l| {
                    look_answer(l.keeps, &hit, rule.as_deref(), l.look, now, l.low).is_some()
                });
                if answers {
                    fresh.put(&c.path, hit);
                    Reuse::Hold
                } else {
                    Reuse::Ask
                }
            }
            _ => Reuse::Ask,
        };
        match reuse {
            Reuse::Hold => out.cached += 1,
            Reuse::Ask => {
                out.checked += 1;
                out.differs += usize::from(had_verdict);
                out.asked.push(c.path);
            }
        }
    }
    *verdicts = fresh;
    out
}

/// Records what the judge answered for an asked candidate, as `slowPass` does after the check: a keep that is of the
/// item's own (see `own_keep_after_check`) is cached with the print read before the check, when the print read again
/// after it is the same. A removal and every other keep are not cached. Gives true when a keep was recorded.
pub fn record_judged(
    verdicts: &mut Verdicts,
    path: &str,
    judged: &(Verdict, u8),
    print_before: Option<&str>,
    print_after: Option<&str>,
    now: i64,
) -> bool {
    let (Verdict::Keep(why), question) = judged else {
        return false;
    };
    match own_keep_after_check(path, why, *question, print_before, print_after, now) {
        Some(own) => {
            verdicts.put(path, Hit::Own(own));
            true
        }
        None => false,
    }
}

/// Asks the judge about each path of `asked` (the `asked` of a pass) with the item `item_of` builds for it and the
/// `look` the other parts took, and records each keep worth caching in `verdicts` with the print `print_of` reads.
/// A path `item_of` gives no item for is left unasked. Gives every verdict, in the order of `asked`. It never acts.
pub fn judge_asked(
    asked: &[String],
    verdicts: &mut Verdicts,
    now: i64,
    look: &crate::judge::Look,
    item_of: &mut dyn FnMut(&str) -> Option<Item>,
    print_of: &mut dyn FnMut(&str) -> Option<String>,
) -> Vec<(String, Verdict)> {
    let mut out = Vec::new();
    for path in asked {
        let Some(item) = item_of(path) else { continue };
        let verdict = judge_with(&item, look);
        record_own_judged(verdicts, path, &verdict, print_of(path), now);
        out.push((path.clone(), verdict));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::Look as JudgeLook;
    use crate::types::{Folder, GitAnswer, OwnerAnswer};

    fn folder_item() -> Item {
        Item::Folder(
            Folder::default(),
            OwnerAnswer::default(),
            GitAnswer::default(),
        )
    }

    #[test]
    fn judge_asked_keeps_with_no_look_and_caches_nothing_transient() {
        let mut v = Verdicts::default();
        let asked = vec!["/a/b".to_string()];
        let look = JudgeLook::default();
        let got = judge_asked(
            &asked,
            &mut v,
            1000,
            &look,
            &mut |_| Some(folder_item()),
            &mut |_| Some("p".into()),
        );
        assert_eq!(got.len(), 1);
        assert!(got[0].1.is_keep());
        // "the look could not be read" is a transient keep: not cached.
        assert!(v.is_empty());
    }

    #[test]
    fn judge_asked_skips_a_path_with_no_item() {
        let mut v = Verdicts::default();
        let look = JudgeLook::default();
        let got = judge_asked(
            &["/gone".to_string()],
            &mut v,
            0,
            &look,
            &mut |_| None,
            &mut |_| None,
        );
        assert!(got.is_empty());
    }

    #[test]
    fn record_judged_caches_an_own_keep_only() {
        let mut v = Verdicts::default();
        let keep = Verdict::keep("protected branch");
        assert!(record_own_judged(&mut v, "/x", &keep, Some("p".into()), 5));
        match v.take("/x") {
            Some(Hit::Own(o)) => {
                assert_eq!(o.keep, "protected branch");
                assert_eq!(o.print, "p");
                assert!(o.until > 5);
            }
            other => panic!("expected an own keep, got {other:?}"),
        }
        let rm = Verdict::Remove("idle".into());
        assert!(!record_own_judged(&mut v, "/y", &rm, Some("p".into()), 5));
        assert!(!record_own_judged(&mut v, "/z", &keep, None, 5));
        assert!(!record_own_judged(
            &mut v,
            "/w",
            &Verdict::keep("changed too recently"),
            Some("p".into()),
            5
        ));
        assert!(v.is_empty());
    }
}
