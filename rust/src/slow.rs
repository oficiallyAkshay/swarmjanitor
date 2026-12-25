//! Port of the loop of `src/slow.mjs` (`slowPass`) for a walk with no look: each candidate whose own kept verdict
//! holds is kept at once (its print is read only once `until` has passed), and the rest are named for the judge.
//! The judge is not ported here (OSS-5003): a candidate that needs asking is returned in `asked` and nothing more
//! happens to it. Keeps found by a look, or held for a while, are reused only with the walk's look (`look !== null`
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
    let mut run = SlowRun::new(true);
    for c in candidates {
        pacer.before_folder();
        run.step(c, verdicts, now, look);
    }
    run.finish(verdicts)
}

/// The pass one candidate at a time, so a caller that finds its candidates as it walks never holds them as a list.
/// With `keep_asked` false the paths that need asking are counted and not kept (`SlowPass::asked` stays empty).
pub struct SlowRun {
    fresh: Verdicts,
    out: SlowPass,
    keep_asked: bool,
    keep_fresh: bool,
}

impl SlowRun {
    pub fn new(keep_asked: bool) -> Self {
        SlowRun {
            fresh: Verdicts::default(),
            out: SlowPass::default(),
            keep_asked,
            keep_fresh: true,
        }
    }

    /// A run that only counts: the paths that need asking and the verdicts it holds are not kept, so its memory does
    /// not grow with the number of candidates.
    pub fn counting() -> Self {
        SlowRun {
            keep_fresh: false,
            ..SlowRun::new(false)
        }
    }

    /// `n` candidates that the cache holds no verdict for: each is counted and asked.
    pub fn unknown(&mut self, n: usize) {
        self.out.candidates += n;
        self.out.checked += n;
    }

    /// One candidate against the cached verdicts (the caller rests the walk, `pacer.before_folder()`, before it).
    pub fn step(&mut self, c: Candidate, verdicts: &mut Verdicts, now: i64, look: Option<&Look>) {
        self.out.candidates += 1;
        let known = verdicts.take(&c.path);
        let had_verdict = known.is_some();
        let reuse = match known {
            Some(Hit::Own(mut own)) => match reuse_own(&c.path, &mut own, now, c.print) {
                Reuse::Hold => {
                    if self.keep_fresh {
                        self.fresh.put(&c.path, Hit::Own(own));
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
                    if self.keep_fresh {
                        self.fresh.put(&c.path, hit);
                    }
                    Reuse::Hold
                } else {
                    Reuse::Ask
                }
            }
            _ => Reuse::Ask,
        };
        match reuse {
            Reuse::Hold => self.out.cached += 1,
            Reuse::Ask => {
                self.out.checked += 1;
                self.out.differs += usize::from(had_verdict);
                if self.keep_asked {
                    self.out.asked.push(c.path);
                }
            }
        }
    }

    /// `verdicts` becomes the verdicts of the candidates seen.
    pub fn finish(self, verdicts: &mut Verdicts) -> SlowPass {
        *verdicts = self.fresh;
        self.out
    }
}
