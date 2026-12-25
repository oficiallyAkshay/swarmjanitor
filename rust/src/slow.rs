//! Port of the loop of `src/slow.mjs` (`slowPass`) for a walk with no look: each candidate whose own kept verdict
//! holds is kept at once (its print is read only once `until` has passed), and the rest are named for the judge.
//! The judge is not ported here (OSS-5003): a candidate that needs asking is returned in `asked` and nothing more
//! happens to it. Keeps found by a look, or held for a while, are reused only with the walk's look (`look !== null`
//! in Node), which this port does not read yet, so they are asked again, which costs time and never removes anything.
//! The walk rests while memory is hot and after each slice, through the same `Pacer` as the disk walk.
//! A whole pass leaves in the cache only the verdicts of the candidates it saw.

use crate::cache::{look_answer, own_keep_after_check, reuse_own, Hit, LookKeep, Reuse, Verdicts};
use crate::types::Verdict;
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
