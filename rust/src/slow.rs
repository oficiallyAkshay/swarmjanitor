//! Port of the loop of `src/slow.mjs` (`slowPass`) for a walk with no look: each candidate whose own kept verdict
//! holds is kept at once (its print is read only once `until` has passed), and the rest are named for the judge.
//! A candidate that needs asking is returned in `asked`; the loop (`run.rs`) asks the judge about each one, and
//! `record_judged` is how a keep worth caching is stored. Keeps found by a look, or held for a while, are reused only with the walk's look (`look !== null`
//! in Node), which this port does not read yet, so they are asked again, which costs time and never removes anything.
//! The walk rests while memory is hot and after each slice, through the same `Pacer` as the disk walk.
//! A whole pass leaves in the cache only the verdicts of the candidates it saw.

use crate::cache::{look_answer, reuse_own, Hit, LookKeep, Reuse, Verdicts};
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
    pass(candidates, verdicts, now, pacer, look, true)
}

/// As `slow_pass`, for a caller that only needs the counts and the asked paths: the verdicts that hold are dropped, not
/// copied into a second map, so `verdicts` is empty after it and its table is not held beside a new one.
pub fn slow_pass_ask<'a>(
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    verdicts: &mut Verdicts,
    now: i64,
    pacer: &mut Pacer,
) -> SlowPass {
    pass(candidates, verdicts, now, pacer, None, false)
}

/// As `slow_pass_ask`, for verdicts already judged as they were read (`cachefile::read_holding`): a candidate whose
/// `hash` is in the sorted `held` is cached, any other is asked. `seen` is the number of candidates the cache held a
/// verdict for, so the ones asked that had one are `differs`. Nothing is held per verdict, only 8 bytes per hold.
pub fn slow_pass_held<'a>(
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    held: &[u64],
    seen: usize,
    hash: fn(&str) -> u64,
    pacer: &mut Pacer,
) -> SlowPass {
    let mut out = SlowPass::default();
    for c in candidates {
        pacer.before_folder();
        out.candidates += 1;
        if held.binary_search(&hash(&c.path)).is_ok() {
            out.cached += 1;
        } else {
            out.checked += 1;
            out.asked.push(c.path);
        }
    }
    out.differs = seen.saturating_sub(out.cached);
    out
}

fn pass<'a>(
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    verdicts: &mut Verdicts,
    now: i64,
    pacer: &mut Pacer,
    look: Option<&Look>,
    keep_held: bool,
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
                    if keep_held {
                        fresh.put(&c.path, Hit::Own(own));
                    }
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
                    if keep_held {
                        fresh.put(&c.path, hit);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::record_judged;
    use crate::types::Verdict;

    #[test]
    fn record_judged_caches_an_own_keep_only() {
        let mut v = Verdicts::default();
        let keep = Verdict::keep("protected branch");
        assert!(record_judged(&mut v, "/x", &keep, Some("p".into()), 5));
        match v.take("/x") {
            Some(Hit::Own(o)) => {
                assert_eq!(o.keep, "protected branch");
                assert_eq!(o.print, "p");
                assert!(o.until > 5);
            }
            other => panic!("expected an own keep, got {other:?}"),
        }
        let rm = Verdict::Remove("idle".into());
        assert!(!record_judged(&mut v, "/y", &rm, Some("p".into()), 5));
        assert!(!record_judged(&mut v, "/z", &keep, None, 5));
        assert!(!record_judged(
            &mut v,
            "/w",
            &Verdict::keep("changed too recently"),
            Some("p".into()),
            5
        ));
        assert!(v.is_empty());
    }
}
