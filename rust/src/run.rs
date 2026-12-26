//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk rests while memory is hot (the job's `hot`). None of the parts may end a process or
//! remove a folder. The Node engine's `cache.json` is read, and written only when the job says the Rust engine owns
//! the file (`owns_cache`, for the day it replaces Node) and has a look of its own to judge with. After each walk the
//! file is rewritten a line at a time to keep the verdicts of the repositories the walk found and of any folder that still exists.

use crate::cache::{record_judged, record_look_judged, LookKeeps, LookNote, Verdicts};
use crate::cachefile::{each_chunk, read_cache, rewrite_keeping_with, write_cache, CHUNK};
use crate::consts::VERSION;
use crate::events::Dirty;
use crate::find::{find_found, find_plain, plain_copies_in, scratch_candidates, TopNames};
use crate::heat::{CpuSpells, Marks, Reading, Watch};
use crate::log::{Log, Obj, Value};
use crate::readings::Source;
use crate::report::Report;
use crate::slow::{
    record_judged as record_checked, slow_pass_with, Candidate, Look as SlowLook, SlowPass,
};
use crate::spell::{open_text, parse_open, Closed, Open, Spells};
use crate::spellfile;
use crate::types::Verdict;
use crate::walk::{Pacer, Walker};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The disk walk as a job of the loop. `hot` says memory is hot and `rest` waits one rest; the caller gives both, so a
/// test runs with no clock and the engine gives the Mac's pressure level.
pub struct WalkJob<'a> {
    pub roots: Vec<String>,
    /// Claude's scratch root: each session folder in it is a candidate of the slow pass, as in Node.
    pub scratch_root: Option<String>,
    /// The top-level names of a repository's remote default branch, for the plain-copy finder. `None` finds no plain
    /// copy; the engine gives the reader of `gitobj`, which starts no program.
    pub top_names: Option<&'a mut TopNames<'a>>,
    /// Turns between two walks (`WALK_EVERY_S` of one-second turns).
    pub every_turns: u64,
    /// The Node engine's `cache.json`, read for the verdicts the slow pass may reuse.
    pub cache_file: Option<PathBuf>,
    /// The Rust engine owns `cache.json`: each keep it judges is recorded with the folder's print, and the file is
    /// written whole in format 4 after the walk. Off while the Node engine runs (it owns the file; see docs/rust.md).
    pub owns_cache: bool,
    /// The walk's look print, with the rule its candidates are found by and whether space is low. With it (and
    /// `owns_cache`), the keeps the look decided are cached as look keeps and held keeps, and a cached one answers.
    pub look: Option<LookSpec>,
    pub hot: &'a mut dyn FnMut() -> bool,
    /// The Mac's memory pressure level (1, 2 or 4); a change of it is logged as one `pressure` line.
    pub level: &'a mut dyn FnMut() -> Option<i32>,
    pub rest: &'a mut dyn FnMut(),
    /// The file event stream: gives the folders it named since the last call. With it, the turns between two walks
    /// feed `Walker::apply`; a lost event runs one full pass. `None` keeps the timed walk alone.
    pub events: Option<&'a mut dyn FnMut() -> Dirty>,
    /// The judge for the folders the slow pass asks about; `None` leaves them asked and not judged.
    pub judge: Option<&'a mut dyn Judge>,
    /// The transcript reader, fed by the same stream: it gets the folders named, or the loss of events. Its folders
    /// are read in event mode (`attach_events`), so the caller attaches it before the loop.
    pub transcripts:
        Option<std::rc::Rc<std::cell::RefCell<crate::owners::transcripts::Transcripts>>>,
    /// A question the loop asks that reader every so many turns; it needs `transcripts`.
    pub ask: Option<TranscriptAsk<'a>>,
    /// The JSON text of the walk's rules print (Node's `lookRules`), read once for each walk. With it the slow pass
    /// reuses the cache's look keeps that were found under the same look; `None` reuses only keeps of the item's own.
    pub look_rules: Option<&'a mut dyn FnMut() -> String>,
}

/// One question for the transcript reader, asked on a turn of the loop. `ask` gives how many answers it got.
pub struct TranscriptAsk<'a> {
    pub every_turns: u64,
    pub ask: &'a mut dyn FnMut(&mut crate::owners::transcripts::Transcripts) -> usize,
}

/// One turn of the question: every `every_turns` turns the reader is asked, and one `transcripts` line says how many
/// folders the look trusted with no `lstat`, how many it opened, and the time of the look. A repeat that opens nothing and
/// says what the last line said writes no line.
fn transcript_turn<W: Write>(log: &mut Log<W>, job: &mut WalkJob, done: u64) {
    let (Some(rc), Some(a)) = (job.transcripts.as_ref(), job.ask.as_mut()) else {
        return;
    };
    if !done.is_multiple_of(a.every_turns.max(1)) {
        return;
    }
    let mut t = rc.borrow_mut();
    let start = std::time::Instant::now();
    let (trusted0, read0) = (t.folders_trusted, t.folders_read);
    // The question is the same every turn: a reader that kept its answers and saw nothing change gives the same count.
    let answers = match t.repeat_answers() {
        Some(n) => n,
        None => {
            let n = (a.ask)(&mut t);
            t.remember_answers(n);
            n
        }
    };
    t.end_look();
    let said = (
        answers,
        t.folders_trusted - trusted0,
        t.folders_read - read0,
    );
    // A repeat look that says what the last line said (nothing opened, the same answers) writes no line: a quiet turn
    // costs the look alone, with no clock read, no format and no write.
    if said.2 == 0 && t.last_turn == Some(said) {
        return;
    }
    t.last_turn = Some(said);
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("transcripts")),
        ("answers", Value::Int(said.0 as i64)),
        ("trusted", Value::Int(said.1 as i64)),
        ("opened", Value::Int(said.2 as i64)),
        ("cpuMs", Value::Int(start.elapsed().as_millis() as i64)),
    ]);
}

/// The look of a walk as the cache records it (see `cache::LookNote`).
pub struct LookSpec {
    pub print: String,
    pub low: bool,
}

/// The judge as a job of a walk. `begin` takes one look at the machine when a walk has folders to judge; `ask` gives
/// the verdict for one folder. The verdicts are counted and logged, never acted on.
pub trait Judge {
    fn begin(&mut self);
    fn ask(&mut self, path: &str) -> Verdict;
    /// The verdict with the number of the question that decided it, which the cache records beside a keep. A judge
    /// that gives no number answers 0.
    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        (self.ask(path), 0)
    }
    /// The print of the look this walk would judge under (`lookPrint`), taking the look now; `None` when the judge has
    /// no look. The slow pass reuses a look keep only under the same print, so a different print costs a question and
    /// never removes anything. The look taken here answers the next `begin`.
    fn look_print(&mut self) -> Option<String> {
        None
    }
    /// The verdict for a folder the rule `rule` found. The default asks as `ask_asked` does; a judge that knows the
    /// rules lets the rule have its word.
    fn ask_rule(&mut self, path: &str, _rule: Option<&str>) -> (Verdict, u8) {
        self.ask_asked(path)
    }
    /// What changes when the folder changes, read for a keep worth caching; `None` when it cannot be read.
    fn print(&mut self, path: &str) -> Option<String> {
        crate::find::folder_print(path)
    }
    /// What the file event stream named since the last turn, for a judge whose readers are fed by it.
    fn note_events(&mut self, _dirty: &crate::events::Dirty) {}
    /// The plain copies this walk found, each with the known repository it copies (copy path, repository path). A judge
    /// that knows the `plain-copies` rule asks that repository's git about the copy; the default ignores the list.
    fn note_plain(&mut self, _copies: Vec<(String, String)>) {}
}

/// The process list as a job of the loop: every `every_turns` turns it asks the kernel for the processes `rule`
/// accepts (it never builds the others) and logs one `processes` line. `read` gives the list; the caller passes
/// `readings::processes_where` with the candidate rule, and a test passes a fixed list.
pub struct ProcessJob<'a> {
    pub every_turns: u64,
    pub read: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
    /// The look of the loop: with it, the candidates are put to the judge and one `look` line is logged.
    pub look: Option<LookJob<'a>>,
    /// Where the session records live. With it, each process turn loads the desktop and headless readers and the
    /// `processes` line says how many loaded (`readers`), so a `not mine` of a board can become a firm answer.
    pub owners: Option<crate::owners::set::OwnerPaths>,
}

/// The loop's look as a job of the process turn. `all` gives the whole process list, read only when the turn has
/// candidates; the judge's process question needs nothing more (no file is read, see `look`).
pub struct LookJob<'a> {
    pub source: crate::lookloop::LookSource,
    pub all: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
}

/// One owner reader as a job of the loop: every `every_turns` turns it runs `pass` (one look of the reader over its
/// items; it gives how many it asked) and logs one `owners` line with the reader's `name`, the count and the CPU of
/// the pass. The caller gives the pass from `consts.rs` (`DESKTOP_PASS_EVERY_S` and the others), so each reader runs
/// at the pace that meets the CPU bar. The first pass runs at the first turn.
pub struct OwnerJob<'a> {
    pub name: &'static str,
    pub every_turns: u64,
    pub pass: &'a mut dyn FnMut() -> usize,
}

/// The watch as a job of the loop: each turn it reads memory pressure and CPU from `source`, logs the hot or cool
/// verdict changes and the cpu spell lines, and reads the process list when the watch says a fast pass is due. It
/// starts no program and never writes the verdict or status file.
pub struct WatchJob<'a> {
    pub source: &'a mut dyn Source,
    /// The standing guards, ticked each second with the watch's reading. They only log what they would do.
    pub guards: Option<GuardJob<'a>>,
}

/// The guards as a job of the watch. `dir` is the settings folder (the services record is looked for there), `mb`
/// reads fseventsd's memory in MB and is asked only when a reading is due. Each act the guards name is logged as one
/// preview line; no service, Spotlight setting, process or file is changed.
pub struct GuardJob<'a> {
    pub guards: crate::guards::Guards,
    pub settings: crate::services::Settings,
    pub dir: PathBuf,
    pub app: bool,
    pub verdict: crate::fseventsd::Verdict,
    pub mb: &'a mut dyn FnMut() -> Option<f64>,
}

impl GuardJob<'_> {
    /// One second: the lines of the acts the guards would take.
    pub fn tick(
        &mut self,
        t: i64,
        cpu_pct: Option<f64>,
        pressure: Option<crate::readings::Pressure>,
    ) -> Vec<String> {
        use crate::readings::Pressure;
        let name = match pressure {
            Some(Pressure::Warn) => "warn",
            Some(Pressure::Critical) => "critical",
            _ => "normal",
        };
        let world = crate::guards::World {
            reading: crate::services::Reading {
                cpu_pct,
                pressure: name,
            },
            settings: &self.settings,
            record_present: self.dir.join("services-acted.json").exists(),
            app: self.app,
            verdict: self.verdict.clone(),
        };
        self.guards
            .tick(t, &world, &mut *self.mb)
            .iter()
            .map(|a| crate::guards::preview_line(a))
            .collect()
    }
}

/// One fast pass: reads the process table and counts it (no list is built, to keep memory low); gives the line for the log. Starts no program.
pub fn fast_pass(source: &mut dyn Source, reason: &str) -> String {
    let t0 = source.now_ms();
    let count = source.process_count();
    Obj::new()
        .str("loop", "fast")
        .str("reason", reason)
        .int("processes", count as i64)
        .int("ms", source.now_ms() - t0)
        .build()
}

/// What changes when a folder is replaced or changed (`mtimeMs:ctimeMs:ino`, as Node's rules print it); `None` when it
/// cannot be read or is not a folder.
pub fn folder_print(path: &str) -> Option<String> {
    crate::lookread::folder_print(path)
}

/// The transcript reader as an owner pass of the loop: each turn it takes the history stream (`events`, as the walk
/// does). A turn the stream named nothing reads no folder and logs nothing; a turn it named something calls `refresh`
/// (which gives the folders opened) and logs one `transcripts` line. The first turn refreshes once, to fill the list.
pub struct TranscriptJob<'a> {
    pub events: &'a mut dyn FnMut() -> Dirty,
    pub refresh: &'a mut dyn FnMut() -> u64,
}

fn transcripts_once<W: Write>(log: &mut Log<W>, job: &mut TranscriptJob, first: bool) {
    let dirty = (job.events)();
    if !first && dirty.folders.is_empty() && !dirty.rescan {
        return;
    }
    let cpu0 = crate::cpu_ms();
    let opened = (job.refresh)();
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("transcripts")),
        ("named", Value::Int(dirty.folders.len() as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("opened", Value::Int(opened as i64)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The handler of a memory pressure change: logs one `pressure` line with the level name. `last` is the level
/// logged before; a first normal reading and a repeat of the last level log nothing. Gives the level to keep.
pub fn pressure_event<W: Write>(log: &mut Log<W>, last: i32, level: Option<i32>) -> i32 {
    let Some(now) = level else { return last };
    if now == last {
        return last;
    }
    let name = match now {
        1 => "normal",
        2 => "warn",
        4 => "critical",
        _ => "unknown",
    };
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("pressure")),
        ("level", Value::Str(name)),
    ]);
    now
}

/// The folder that holds the session scratch folders, as the Node engine's `scratchRoot` names it on a Mac.
pub fn scratch_root() -> String {
    let base = std::env::var("CLAUDE_CODE_TMPDIR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/private/tmp".to_string());
    format!("{base}/claude-{}", crate::sys::current_uid())
}

/// The name of the rule that found a candidate (its tag in the walk): Node's registry names, which the cache's keeps
/// record beside a look keep.
fn rule_name(tag: u8) -> &'static str {
    match tag {
        0 => "plain-copies",
        1 => "session-scratch",
        _ => "worktrees",
    }
}

/// The judge, the memory check and the rest of a walk job, lent to `Tally::take`.
type Parts<'p, 'a> = (
    &'p mut Option<&'a mut dyn Judge>,
    &'p mut dyn FnMut() -> bool,
    &'p mut dyn FnMut(),
);

/// What the judge did over the slices of one walk the loop does not own the cache of.
#[derive(Default)]
struct Tally {
    /// A cache file is given, so the keeps judged are written into it; with none, they are not held.
    record: bool,
    begun: bool,
    judged: i64,
    would_remove: i64,
    kept: i64,
    /// The folders the judge kept, with the time, so a keep less than `KEEP_REUSE_MS` old is answered with no look.
    kept_at: HashMap<String, i64>,
    reused: i64,
}

impl Tally {
    /// Adds the counts of one slice of the slow pass to `total` and judges the folders it asked, one at a time, so the
    /// asked paths are never held together.
    #[allow(clippy::too_many_arguments)] // the judge parts, the slice, the three records of the walk, the clock and the rule reader
    fn take(
        &mut self,
        (judge, hot, rest): Parts,
        part: SlowPass,
        total: &mut SlowPass,
        recorded: &mut Verdicts,
        report: &mut Report,
        now: i64,
        rule_of: &dyn Fn(&str) -> Option<String>,
    ) {
        total.candidates += part.candidates;
        total.cached += part.cached;
        total.checked += part.checked;
        total.differs += part.differs;
        total.asked.clear();
        let Some(j) = judge.as_deref_mut() else {
            return;
        };
        for path in &part.asked {
            if self.kept_at.contains_key(path) {
                self.judged += 1;
                self.reused += 1;
                self.kept += 1;
                continue;
            }
            if !self.begun {
                j.begin();
                self.begun = true;
            }
            let mut pacer = Pacer::new(&mut *hot, &mut *rest);
            pacer.before_folder();
            self.judged += 1;
            let answer = j.ask_rule(path, rule_of(path).as_deref()).0;
            if let Some(node) = part.node_keeps.get(path) {
                report.compare(path, node, &answer, folder_print(path).as_deref());
            }
            if self.record {
                record_judged(recorded, path, &answer, j.print(path), now);
            }
            match answer {
                Verdict::Remove(_) => self.would_remove += 1,
                Verdict::Keep(_) | Verdict::Pause(_) => {
                    self.kept += 1;
                    self.kept_at.insert(path.clone(), now);
                }
            }
        }
    }
}

/// How long a keep of the judge is reused, in milliseconds (one hour, four walks). A keep is the safe answer, so
/// reuse can only keep longer, never remove sooner; a `Remove` is always judged again against a fresh look.
const KEEP_REUSE_MS: i64 = 60 * 60 * 1000;

/// One walk: the folder-time pass over each root, then the slow pass over the repositories found, against the cached
/// verdicts. Logs one `walk` line.
fn walk_once<W: Write>(
    log: &mut Log<W>,
    walker: &mut Walker,
    job: &mut WalkJob,
    report: &mut Report,
    kept_at: &mut HashMap<String, i64>,
) {
    let cpu0 = crate::cpu_ms();
    let (mut folders, mut opened, mut changed) = (0, 0, 0);
    for root in &job.roots {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        let pass = walker.pass_with(root, &mut pacer, &mut |_| {});
        folders += pass.folders;
        opened += pass.opened;
        changed += pass.changed_count;
    }
    // The Node engine never judges a repository's main checkout: its candidates are the linked worktrees git lists for
    // each repository and the session scratch folders, and the plain copies when the loop was given the names reader. The
    // repositories are packed and read once; only the candidates are kept, sorted, and asked by search.
    let found = find_found(&job.roots);
    let any_found = !found.is_empty();
    // Each candidate keeps the rule that found it, as Node's `item.rule` does: the rules load by file name, so a folder
    // two rules find is asked under the first (plain copies, then session scratch, then worktrees).
    let mut tagged: Vec<(String, u8)> =
        crate::find::linked_worktrees((0..found.len()).map(|i| found.get(i)))
            .into_iter()
            .map(|p| (p, 2))
            .collect();
    // A plain copy (a folder with no .git) is a candidate when its top-level names match a repository's remote default
    // branch; the names are read from each repository's .git folder, so no program starts. Only a loop given the
    // names reader looks, and it lists the folders once more, because the packed set above keeps no plain copy.
    let mut plain_of: Vec<(String, String)> = Vec::new();
    if let Some(top) = job.top_names.as_deref_mut() {
        let plain = find_plain(&job.roots);
        plain_of = plain_copies_in(&plain, &found, top);
        tagged.extend(plain_of.iter().map(|(p, _)| (p.clone(), 0)));
    }
    // The judge learns each copy's known repository now that the list is there, so it can ask that repository's git.
    if let Some(j) = job.judge.as_deref_mut() {
        j.note_plain(plain_of);
    }
    drop(found);
    if let Some(root) = job.scratch_root.as_deref() {
        tagged.extend(scratch_candidates(root).into_iter().map(|p| (p, 1)));
    }
    tagged.sort_unstable();
    tagged.dedup_by(|b, a| a.0 == b.0);
    let (cands, rule_tags): (Vec<String>, Vec<u8>) = tagged.into_iter().unzip();
    let owns = job.owns_cache;
    let cache = if owns {
        job.cache_file.as_deref().and_then(read_cache)
    } else {
        None
    };
    // The look keeps of the cache answer only under this walk's own look. The Rust loop that owns the file has its
    // look print in `job.look`; otherwise the print is taken (once) from the judge, and only when the cache holds keeps.
    let keep_list = if owns {
        cache.as_ref().map(|c| c.keeps()).unwrap_or_default()
    } else {
        job.cache_file
            .as_deref()
            .and_then(crate::cachefile::read_head)
            .map(|c| c.keeps())
            .unwrap_or_default()
    };
    // Unless the loop owns the file, its verdicts are read a line at a time below, never held together.
    let (head, mut verdicts) = match cache {
        Some(c) => (c.head, c.verdicts),
        None => Default::default(),
    };
    let mut known = verdicts.len();
    let mut keeps = LookKeeps::from_head(&head);
    let now = now_ms();
    let candidate = |p: String| {
        let own = p.clone();
        Candidate {
            path: p,
            print: Box::new(move || crate::find::folder_print(&own))
                as Box<dyn FnOnce() -> Option<String>>,
        }
    };
    // The print of a look the loop recorded keeps under is the one of the look its judge takes (owners and process
    // list read, boot minute), never one made before the look: a keep is reused only under the look that decided it.
    let spec_owned = job.look.as_ref().filter(|_| owns).map(|l| LookSpec {
        print: job
            .judge
            .as_deref_mut()
            .and_then(|j| j.look_print())
            .unwrap_or_else(|| l.print.clone()),
        low: l.low,
    });
    let spec = spec_owned.as_ref();
    let print = match spec {
        Some(l) => Some(l.print.clone()),
        None if keep_list.is_empty() => None,
        None => match job.look_rules.as_deref_mut() {
            // The walk's look print from the rules print (the registered rules are not ported).
            Some(f) => Some(crate::lookprint::look_print(
                job.judge.is_some(),
                job.judge.is_some(),
                Some(f().as_str()),
                false,
            )),
            None => job.judge.as_deref_mut().and_then(|j| j.look_print()),
        },
    };
    let rule_of = |p: &str| {
        cands
            .binary_search_by(|c| c.as_str().cmp(p))
            .ok()
            .map(|i| rule_name(rule_tags[i]).to_string())
    };
    let look = print.as_deref().map(|p| SlowLook {
        look: p,
        keeps: &keep_list,
        low: spec.is_some_and(|l| l.low),
        rule_of: &rule_of,
    });
    let mut slow = SlowPass::default();
    let (mut judged, mut would_remove, mut kept_by_judge, mut recorded_own, mut reused) =
        (0i64, 0i64, 0i64, 0i64, 0i64);
    // The keeps worth caching when the Node engine owns the file, written into it with the rewrite.
    let mut recorded = Verdicts::default();
    if !owns {
        // The cache is read a line at a time. Each line answers the candidates it names and is dropped, and a folder
        // is judged as soon as it is asked, so memory grows with neither the kept verdicts nor the asked paths.
        let mut answered = vec![false; cands.len()];
        kept_at.retain(|_, at| now - *at < KEEP_REUSE_MS);
        let mut tally = Tally {
            record: job.cache_file.is_some(),
            kept_at: std::mem::take(kept_at),
            ..Tally::default()
        };
        let file = job.cache_file.clone();
        if let Some(file) = file.as_deref() {
            each_chunk(file, |mut chunk| {
                known += chunk.len();
                let mut named = Vec::new();
                for (path, _) in chunk.iter() {
                    if let Ok(i) = cands.binary_search_by(|c| c.as_str().cmp(path)) {
                        if !answered[i] {
                            answered[i] = true;
                            named.push(i);
                        }
                    }
                }
                let candidates = named.iter().map(|i| candidate(cands[*i].clone()));
                let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
                let part = slow_pass_with(candidates, &mut chunk, now, &mut pacer, look.as_ref());
                tally.take(
                    (&mut job.judge, &mut *job.hot, &mut *job.rest),
                    part,
                    &mut slow,
                    &mut recorded,
                    report,
                    now,
                    &rule_of,
                );
            });
        }
        // The candidates no cache line named are asked, a slice at a time.
        let rest: Vec<usize> = (0..cands.len()).filter(|i| !answered[*i]).collect();
        for slice in rest.chunks(CHUNK) {
            let candidates = slice.iter().map(|i| candidate(cands[*i].clone()));
            let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
            let part = slow_pass_with(
                candidates,
                &mut Verdicts::default(),
                now,
                &mut pacer,
                look.as_ref(),
            );
            tally.take(
                (&mut job.judge, &mut *job.hot, &mut *job.rest),
                part,
                &mut slow,
                &mut recorded,
                report,
                now,
                &rule_of,
            );
        }
        judged = tally.judged;
        would_remove = tally.would_remove;
        kept_by_judge = tally.kept;
        reused = tally.reused;
        *kept_at = std::mem::take(&mut tally.kept_at);
    } else {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        slow = slow_pass_with(
            (0..cands.len()).map(|i| candidate(cands[i].clone())),
            &mut verdicts,
            now,
            &mut pacer,
            look.as_ref(),
        );
        // The folders the cache did not answer, judged against one look taken now (a keep is the answer when a part of
        // the look cannot be read). Nothing is removed: the counts go in the walk line.
        if let Some(j) = job.judge.as_deref_mut().filter(|_| !slow.asked.is_empty()) {
            j.begin();
            for path in &slow.asked {
                let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
                pacer.before_folder();
                judged += 1;
                let before = owns.then(|| folder_print(path)).flatten();
                let answer = j.ask_rule(path, rule_of(path).as_deref());
                if let Some(node) = slow.node_keeps.get(path) {
                    report.compare(path, node, &answer.0, folder_print(path).as_deref());
                }
                if !owns {
                    let print = j.print(path);
                    record_judged(&mut recorded, path, &answer.0, print, now);
                }
                match answer.0 {
                    Verdict::Remove(_) => would_remove += 1,
                    Verdict::Keep(_) | Verdict::Pause(_) => kept_by_judge += 1,
                }
                if owns {
                    let after = folder_print(path);
                    let own = record_checked(
                        &mut verdicts,
                        path,
                        &answer,
                        before.as_deref(),
                        after.as_deref(),
                        now,
                    );
                    let by_look = !own
                        && spec.is_some_and(|l| {
                            let note = LookNote {
                                look: &l.print,
                                rule: cands
                                    .binary_search_by(|c| c.as_str().cmp(path))
                                    .ok()
                                    .map(|i| rule_name(rule_tags[i])),
                                low: l.low,
                            };
                            record_look_judged(&mut verdicts, &mut keeps, path, &answer, &note, now)
                        });
                    recorded_own += i64::from(own || by_look);
                }
            }
        }
    }
    report.candidates += slow.candidates as u64;
    report.asked += slow.checked as u64;
    // A walk that found nothing (a root that could not be read) never empties the cache.
    let mut written = false;
    drop(std::mem::take(&mut slow.asked));
    let rewrite = match job.cache_file.as_deref() {
        Some(file) if owns && any_found => {
            // The head line is kept as it was read; the verdicts are what this walk saw and judged.
            let mut head = head;
            if spec.is_some() {
                keeps.compact(&mut verdicts);
                head.retain(|(k, _)| k != "keeps");
                head.push(("keeps".to_string(), keeps.to_json()));
            }
            let cache = crate::cachefile::Cache { head, verdicts };
            written = write_cache(file, &cache).is_ok();
            None
        }
        Some(file) if any_found => rewrite_keeping_with(
            file,
            |p| {
                cands.binary_search_by(|c| c.as_str().cmp(p)).is_ok()
                    || std::fs::symlink_metadata(p).is_ok()
            },
            &recorded,
        ),
        _ => None,
    };
    let (kept, dropped) = rewrite.map_or((0, 0), |r| (r.kept, r.dropped));
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("walk")),
        ("folders", Value::Int(folders as i64)),
        ("opened", Value::Int(opened as i64)),
        ("changed", Value::Int(changed as i64)),
        ("cacheVerdicts", Value::Int(known as i64)),
        ("cacheKept", Value::Int(kept as i64)),
        ("cacheDropped", Value::Int(dropped as i64)),
        ("candidates", Value::Int(slow.candidates as i64)),
        ("cached", Value::Int(slow.cached as i64)),
        ("checked", Value::Int(slow.checked as i64)),
        ("differs", Value::Int(slow.differs as i64)),
        ("judged", Value::Int(judged)),
        ("wouldRemove", Value::Int(would_remove)),
        ("keptByJudge", Value::Int(kept_by_judge)),
        ("reused", Value::Int(reused)),
        ("recorded", Value::Int(recorded_own)),
        ("cacheWritten", Value::Bool(written)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// One turn between two walks, fed by the event stream: `Walker::apply` over the folders named, or one full pass when
/// events were lost. Logs one `events` line, only when the stream named something.
fn events_once<W: Write>(log: &mut Log<W>, walker: &mut Walker, job: &mut WalkJob) {
    let Some(source) = job.events.as_mut() else {
        return;
    };
    let dirty = source();
    if let Some(j) = job.judge.as_deref_mut() {
        j.note_events(&dirty);
    }
    if let Some(t) = job.transcripts.as_ref() {
        let mut t = t.borrow_mut();
        if dirty.rescan || dirty.files_lost {
            t.events_lost();
        } else {
            t.note_dirty(&dirty.folders);
            t.note_dirty_files(&dirty.files);
        }
    }
    if dirty.folders.is_empty() && !dirty.rescan {
        return;
    }
    let cpu0 = crate::cpu_ms();
    let (mut folders, mut opened, mut changed) = (0, 0, 0);
    for root in &job.roots {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        let pass = if dirty.rescan {
            walker.pass(root, &mut pacer)
        } else {
            walker.apply(root, &dirty.folders, &mut pacer)
        };
        folders += pass.folders;
        opened += pass.opened;
        changed += pass.changed.len();
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("events")),
        ("named", Value::Int(dirty.folders.len() as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("folders", Value::Int(folders as i64)),
        ("opened", Value::Int(opened as i64)),
        ("changed", Value::Int(changed as i64)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// Runs `turns` turns (forever when `None`), each `wait` long, and logs one start line and one stop line.
/// Gives the number of turns run.
pub fn run<W: Write>(log: &mut Log<W>, turns: Option<u64>, wait: Duration) -> u64 {
    run_with(log, turns, wait, None)
}

/// As `run`, with the disk walk when `job` is given.
pub fn run_with<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
) -> u64 {
    run_spells(log, turns, wait, job, None)
}

/// The memory spell as a job of the loop: `dir` is the settings folder that holds `spell.json`, and `level` reads the
/// kernel's pressure level (2 warn, 4 critical) once each turn.
pub struct SpellJob<'a> {
    pub dir: PathBuf,
    pub level: &'a mut dyn FnMut() -> Option<i32>,
}

fn log_spell<W: Write>(log: &mut Log<W>, c: &Closed) {
    let mut fields = vec![
        ("engine", Value::Str("rust")),
        ("event", Value::Str("memorySpell")),
        ("start", Value::Int(c.start)),
        ("end", Value::Int(c.end)),
        ("sec", Value::Int((c.end - c.start + 500) / 1000)),
        ("peak", Value::Str(&c.peak)),
    ];
    if let Some(cut) = c.cut {
        fields.push(("cut", Value::Str(cut)));
    }
    log.write(&fields);
}

/// As `run_with`, with the memory spell when `spell` is given: a spell open at the stop is kept in `spell.json` and the
/// next start goes on with it, as the Node engine does.
pub fn run_spells<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    spell: Option<SpellJob>,
) -> u64 {
    run_jobs(log, turns, wait, job, None, spell, None, None)
}

/// As `run_jobs`, and the transcript reader when `transcripts` is given.
#[allow(clippy::too_many_arguments)]
pub fn run_all<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    procs: Option<ProcessJob>,
    spell: Option<SpellJob>,
    owners: Vec<OwnerJob>,
    transcripts: Option<TranscriptJob>,
    report_file: Option<&Path>,
    watching: Option<WatchJob>,
) -> u64 {
    run_inner(
        log,
        turns,
        wait,
        job,
        procs,
        spell,
        owners,
        transcripts,
        report_file,
        watching,
    )
}

/// As `run_spells`, and the process list job when `procs` is given, and rewrites `rust-report.json` at `report_file`
/// after each turn when it is given.
#[allow(clippy::too_many_arguments)] // one optional job each: walk, process list, spell, report file, watch
pub fn run_jobs<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    procs: Option<ProcessJob>,
    spell: Option<SpellJob>,
    report_file: Option<&Path>,
    watching: Option<WatchJob>,
) -> u64 {
    run_inner(
        log,
        turns,
        wait,
        job,
        procs,
        spell,
        Vec::new(),
        None,
        report_file,
        watching,
    )
}

/// As `run_jobs`, one pass of each owner reader in `owners` at its own cadence, and the transcript reader when
/// `transcripts` is given.
#[allow(clippy::too_many_arguments)]
fn run_inner<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    mut procs: Option<ProcessJob>,
    mut spell: Option<SpellJob>,
    mut owners: Vec<OwnerJob>,
    mut transcripts: Option<TranscriptJob>,
    report_file: Option<&Path>,
    mut watching: Option<WatchJob>,
) -> u64 {
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("start")),
        ("version", Value::Str(VERSION)),
        ("preview", Value::Bool(true)),
    ]);
    let mut done = 0;
    let mut walker = Walker::new();
    let mut spells = Spells::default();
    let mut carried: Option<Open> = spell
        .as_ref()
        .and_then(|s| spellfile::take(&s.dir))
        .and_then(|text| parse_open(&text));
    let mut last_level = 1;
    let mut report = Report::default();
    let mut kept_at: HashMap<String, i64> = HashMap::new();
    let (mut watch, mut cpu_spells) = (Watch::new(Marks::default()), CpuSpells::default());
    while turns.is_none_or(|n| done < n) {
        if let Some(w) = watching.as_mut() {
            let t = w.source.now_ms();
            let reading = Reading {
                pressure: w.source.pressure(),
                cpu_pct: w.source.cpu_pct(),
            };
            if let Some(g) = w.guards.as_mut() {
                for line in g.tick(t, reading.cpu_pct, reading.pressure) {
                    log.write_object(&line);
                }
            }
            let tick = watch.tick(t, &reading);
            for line in &tick.lines {
                log.write_object(line);
            }
            if let Some(reason) = tick.fast {
                log.write_object(&fast_pass(&mut *w.source, reason));
            }
            if let Some(line) = cpu_spells.tick(t, watch.cpu_hot(), watch.cpu_over_since()) {
                log.write_object(&line);
            }
        }
        if let Some(j) = job.as_mut() {
            last_level = pressure_event(log, last_level, (j.level)());
            if done % j.every_turns.max(1) == 0 {
                walk_once(log, &mut walker, j, &mut report, &mut kept_at);
            } else {
                events_once(log, &mut walker, j);
            }
            transcript_turn(log, j, done);
        }
        if let Some(t) = transcripts.as_mut() {
            transcripts_once(log, t, done == 0);
        }
        if let Some(t) = job.as_ref().and_then(|j| j.transcripts.clone()) {
            if done % crate::consts::TRANSCRIPT_LOOK_EVERY_S == 0 {
                let cpu0 = crate::cpu_ms();
                let opened = t.borrow_mut().look();
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("transcripts")),
                    ("opened", Value::Int(opened as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
            }
        }
        if let Some(p) = procs.as_mut() {
            if done % p.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                let list = (p.read)();
                let mut set = p
                    .owners
                    .as_ref()
                    .map(|paths| crate::owners::set::OwnerSet::load(paths, &list));
                let readers = set.as_ref().map(|s| s.loaded());
                let counts = set.as_mut().map(|s| s.count_processes(&list));
                let c = |f: fn((usize, usize, usize, usize)) -> usize| {
                    Value::Int(counts.map_or(-1, |c| f(c) as i64))
                };
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("processes")),
                    ("candidates", Value::Int(list.len() as i64)),
                    ("readers", Value::Int(readers.map_or(-1, |n| n as i64))),
                    ("mine", c(|c| c.0)),
                    ("over", c(|c| c.1)),
                    ("notMine", c(|c| c.2)),
                    ("unknown", c(|c| c.3)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
                if let (Some(l), false) = (p.look.as_mut(), list.is_empty()) {
                    let cpu0 = crate::cpu_ms();
                    let all = (l.all)();
                    let total = all.len();
                    let judged = l.source.judge_processes(&list, all);
                    log.write(&[
                        ("engine", Value::Str("rust")),
                        ("event", Value::Str("look")),
                        ("asked", Value::Int(judged.asked as i64)),
                        ("kept", Value::Int(judged.kept as i64)),
                        ("processes", Value::Int(total as i64)),
                        ("filesRead", Value::Int(l.source.files_read as i64)),
                        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                    ]);
                }
            }
        }
        for o in owners.iter_mut() {
            if done % o.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                let asked = (o.pass)();
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("owners")),
                    ("reader", Value::Str(o.name)),
                    ("asked", Value::Int(asked as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
            }
        }
        if let Some(s) = spell.as_mut() {
            if let Some(c) = spells.update((s.level)(), now_ms(), &mut carried) {
                log_spell(log, &c);
            }
        }
        std::thread::sleep(wait);
        done += 1;
        report.turns = done;
        if let Some(file) = report_file {
            report.write(file, now_ms());
        }
    }
    if let Some(s) = spell.as_ref() {
        let now = now_ms();
        // A spell still carried (no reading came) is kept as it was; an open one was hot up to the stop.
        let text = spells
            .stop_text(now)
            .or_else(|| carried.as_ref().map(|c| open_text(c, c.last_hot)));
        if let Some(text) = text {
            let _ = spellfile::save(&s.dir, &text);
        }
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("stop")),
        ("turns", Value::Int(done as i64)),
    ]);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_job_logs_the_candidates_every_its_turns() {
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default(); 2];
        let procs = ProcessJob {
            every_turns: 2,
            read: &mut read,
            look: None,
            owners: None,
        };
        run_jobs(
            &mut log,
            Some(4),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"event\":\"processes\"").count(), 2);
        assert!(text.contains("\"candidates\":2"));
    }

    #[test]
    fn the_look_job_puts_the_candidates_to_the_judge_and_reads_no_file() {
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default(); 2];
        let mut all = || vec![crate::types::Process::default(); 5];
        let procs = ProcessJob {
            every_turns: 1,
            read: &mut read,
            look: Some(LookJob {
                source: crate::lookloop::LookSource::new(None, 501),
                all: &mut all,
            }),
            owners: None,
        };
        run_jobs(
            &mut log,
            Some(2),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        let looks: Vec<&str> = text.lines().filter(|l| l.contains("\"look\"")).collect();
        assert_eq!(looks.len(), 2, "{text}");
        assert!(looks[0].contains("\"asked\":2") && looks[0].contains("\"kept\":2"));
        assert!(looks[0].contains("\"processes\":5") && looks[0].contains("\"filesRead\":0"));
    }

    #[test]
    fn run_all_runs_the_owner_readers_it_is_given() {
        let mut log = Log::new(Vec::new());
        let mut pass = || 4usize;
        let owners = vec![OwnerJob {
            name: "process",
            every_turns: 1,
            pass: &mut pass,
        }];
        run_all(
            &mut log,
            Some(2),
            Duration::ZERO,
            None,
            None,
            None,
            owners,
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"reader\":\"process\"").count(), 2, "{text}");
    }

    #[test]
    fn each_owner_reader_runs_at_its_own_pass() {
        let mut log = Log::new(Vec::new());
        let (mut fast, mut slow) = (|| 3usize, || 1usize);
        let owners = vec![
            OwnerJob {
                name: "desktop",
                every_turns: 2,
                pass: &mut fast,
            },
            OwnerJob {
                name: "headless",
                every_turns: 5,
                pass: &mut slow,
            },
        ];
        run_inner(
            &mut log,
            Some(5),
            Duration::ZERO,
            None,
            None,
            None,
            owners,
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"reader\":\"desktop\"").count(), 3);
        assert_eq!(text.matches("\"reader\":\"headless\"").count(), 1);
        assert!(text.contains("\"asked\":3"));
    }

    #[test]
    fn the_transcript_job_reads_on_the_first_turn_and_when_the_stream_names_something() {
        let mut turn = 0;
        let mut events = move || {
            turn += 1;
            if turn == 3 {
                Dirty {
                    folders: vec!["/h/a".into()],
                    rescan: false,
                    ..Dirty::default()
                }
            } else {
                Dirty::default()
            }
        };
        let mut calls = 0;
        let mut refresh = || {
            calls += 1;
            7
        };
        let job = TranscriptJob {
            events: &mut events,
            refresh: &mut refresh,
        };
        let mut log = Log::new(Vec::new());
        run_all(
            &mut log,
            Some(5),
            Duration::ZERO,
            None,
            None,
            None,
            Vec::new(),
            Some(job),
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"transcripts\""))
            .collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"named\":0") && lines[1].contains("\"named\":1"));
        assert!(lines[1].contains("\"opened\":7"));
        assert_eq!(calls, 2);
    }

    #[test]
    fn the_process_turn_loads_the_session_readers_and_says_how_many() {
        let dir = std::env::temp_dir().join(format!("sj-run-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (sessions, history) = (dir.join("sessions"), dir.join("history"));
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&history).unwrap();
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default()];
        let procs = ProcessJob {
            every_turns: 1,
            read: &mut read,
            look: None,
            owners: Some(crate::owners::set::OwnerPaths {
                headless_sessions: sessions.to_str().map(str::to_string),
                history: history.to_str().map(str::to_string),
                ..Default::default()
            }),
        };
        run_jobs(
            &mut log,
            Some(1),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        // The headless reader and the process reader load.
        assert!(text.contains("\"readers\":2"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_empty_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(run(&mut log, Some(3), Duration::ZERO), 3);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\"turns\":3"));
    }

    #[test]
    fn a_turn_with_the_report_costs_under_one_ms_of_cpu_and_starts_no_program() {
        // One turn a second at 1 ms of CPU is 0.1 percent of a core, a tenth of the 1 percent bar.
        // The source scan allows no folder removal, so the file sits in the temp folder under a fixed name.
        let file = std::env::temp_dir().join(format!("sj-turn-cpu-{}.json", std::process::id()));
        let mut log = Log::new(Vec::new());
        let turns = 300;
        let before = crate::thread_cpu_ms();
        run_jobs(
            &mut log,
            Some(turns),
            Duration::ZERO,
            None,
            None,
            None,
            Some(&file),
            None,
        );
        let spent = crate::thread_cpu_ms() - before;
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(spent < turns as f64, "{spent} ms of CPU for {turns} turns");
        assert!(text.contains("\"programsStarted\":0"), "{text}");
    }

    #[test]
    fn turns_between_walks_feed_apply_from_the_event_stream() {
        let root = std::env::temp_dir().join(format!("sj-run-ev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut turn = 0;
        let (a, rr) = (root.join("a"), r.clone());
        let mut events = move || {
            turn += 1;
            match turn {
                // Turn 2: a folder appears and the stream names its parent. Turn 3: lost events.
                1 => {
                    std::fs::create_dir(a.join("n")).unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                        ..Dirty::default()
                    }
                }
                2 => Dirty {
                    folders: vec![],
                    rescan: true,
                    ..Dirty::default()
                },
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(4), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| l.contains("\"events\"")).collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"named\":1") && lines[0].contains("\"rescan\":false"));
        assert!(lines[0].contains("\"folders\":3") && lines[0].contains("\"opened\":2"));
        assert!(lines[1].contains("\"rescan\":true"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_walk_asks_about_the_scratch_folders_and_the_plain_copies_too() {
        let root = std::env::temp_dir().join(format!("sj-run-cands-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            "code/copy",
            "code/repo/.git",
            "scratch/-w/s1",
            "scratch/s/7",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("code/copy/a.txt"), "").unwrap();
        let code = root.join("code").to_string_lossy().into_owned();
        let (mut hot, mut rest) = (|| false, || ());
        let mut level = || None;
        let mut top = |_: &str| Some(vec!["a.txt".to_string()]);
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(root.join("scratch").to_string_lossy().into_owned()),
            top_names: Some(&mut top),
            every_turns: 100,
            cache_file: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        // One plain copy and two scratch folders; the repository's own checkout is never a candidate.
        assert!(text.contains("\"candidates\":3"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loop_turn_asks_the_transcript_reader_and_trusts_the_folders_the_stream_did_not_name() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["a", "b"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("s1.jsonl"), "{}\n").unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let mut t = Transcripts::new(&r, None);
        t.attach_events();
        let _ = t.short_scratches_of("s1", &[]);
        t.end_look();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let rr = r.clone();
        let mut turn = 0;
        let mut events = move || {
            turn += 1;
            if turn == 1 {
                std::thread::sleep(Duration::from_millis(30));
                std::fs::write(std::path::Path::new(&rr).join("a/s2.jsonl"), "{}\n").unwrap();
            }
            Dirty {
                folders: vec![format!("{rr}/a")],
                rescan: false,
                files: vec![],
                files_lost: false,
                records: vec![],
            }
        };
        let mut ask = |t: &mut Transcripts| t.short_scratches_of("s1", &[]).1.len() + 5;
        let job = WalkJob {
            roots: vec![r],
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"event\":\"transcripts\"") && l.contains("\"answers\""))
            .collect();
        assert_eq!(lines.len(), 3, "{text}");
        // Turn 0: no folder changed, so both folders are trusted with no look.
        assert!(
            lines[0].contains("\"answers\":5") && lines[0].contains("\"trusted\":2"),
            "{}",
            lines[0]
        );
        // Turn 1: the stream named `a`, which got a file: it is opened, `b` is trusted.
        assert!(
            lines[1].contains("\"opened\":1") && lines[1].contains("\"trusted\":1"),
            "{}",
            lines[1]
        );
        // Turn 2: `a` is named again but did not change: nothing is opened.
        assert!(lines[2].contains("\"opened\":0"), "{}", lines[2]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeat_look_that_says_what_the_last_line_said_writes_no_line() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-quiet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let t = Transcripts::new(root.to_str().unwrap(), None);
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut answers = 5;
        let mut ask = |_: &mut Transcripts| {
            answers += usize::from(answers == 5);
            answers
        };
        let job = WalkJob {
            roots: vec![],
            top_names: None,
            every_turns: u64::MAX,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            level: &mut level,
            rest: &mut rest,
            events: None,
            judge: None,
            transcripts: Some(t),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(5), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"event\":\"transcripts\"") && l.contains("\"answers\""))
            .collect();
        // Turn 0 says 6 answers; the four repeats say the same and write nothing.
        assert_eq!(lines.len(), 1, "{text}");
        assert!(lines[0].contains("\"answers\":6"), "{}", lines[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeat_turn_with_no_change_does_not_ask_the_reader_again() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-noask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut t = Transcripts::for_loop(root.to_str().unwrap(), None);
        t.attach_file_events();
        t.keep_answers();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut asked = 0;
        let mut ask = |t: &mut Transcripts| {
            asked += 1;
            t.short_scratches_shared("s1", &[]).1.len()
        };
        let job = WalkJob {
            roots: vec![],
            top_names: None,
            every_turns: u64::MAX,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            level: &mut level,
            rest: &mut rest,
            events: None,
            judge: None,
            transcripts: Some(t),
            ask: Some(TranscriptAsk {
                every_turns: 1,
                ask: &mut ask,
            }),
            look_rules: None,
            scratch_root: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(6), Duration::ZERO, Some(job));
        assert_eq!(asked, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_event_stream_also_feeds_the_transcript_reader() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/s1.jsonl"), "{}\n").unwrap();
        let r = root.to_str().unwrap().to_string();
        let mut t = Transcripts::new(&r, None);
        t.attach_events();
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        assert!(t.borrow_mut().short_scratches_of("s1", &[]).1.is_empty());
        let first = t.borrow().folders_read;
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut turn = 0;
        let rr = r.clone();
        let mut events = move || {
            turn += 1;
            match turn {
                1 => {
                    std::thread::sleep(Duration::from_millis(30));
                    std::fs::write(std::path::Path::new(&rr).join("a/s2.jsonl"), "{}\n").unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                        ..Dirty::default()
                    }
                }
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: None,
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        t.borrow_mut().end_look();
        let _ = t.borrow_mut().short_scratches_of("s2", &[]);
        assert_eq!(
            t.borrow().folders_read,
            first + 1,
            "only the folder the stream named is read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_loop_takes_a_transcript_look_and_logs_the_folders_it_opened() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/s1.jsonl"), "{}\n").unwrap();
        let r = root.to_str().unwrap().to_string();
        let t = std::rc::Rc::new(std::cell::RefCell::new(Transcripts::new(&r, None)));
        t.borrow_mut().attach_events();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut events = Dirty::default;
        let job = WalkJob {
            roots: vec![r],
            top_names: None,
            every_turns: 100,
            cache_file: None,
            owns_cache: false,
            look: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            judge: None,
            transcripts: Some(t.clone()),
            ask: None,
            look_rules: None,
            scratch_root: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.contains("\"event\":\"transcripts\""), "{text}");
        assert!(t.borrow().folders_read > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_made_up_pressure_event_logs_one_line_with_time_and_level() {
        let mut log = Log::new(Vec::new());
        let mut last = 1;
        for level in [Some(1), Some(2), Some(2), None, Some(4), Some(1)] {
            last = pressure_event(&mut log, last, level);
        }
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("{\"at\":\"20"));
        assert!(lines[0].contains("\"event\":\"pressure\",\"level\":\"warn\""));
        assert!(lines[1].contains("\"level\":\"critical\""));
        assert!(lines[2].contains("\"level\":\"normal\""));
    }

    struct NoAsk;
    impl Judge for NoAsk {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
    }

    /// One walk over a root with one repository whose cache entry is a look keep made under `kept_under`; the rules
    /// print of the walk is `[[],0]`. Gives the `walk` line.
    fn walk_with_look_keep(tag: &str, kept_under: &str) -> String {
        let root = std::env::temp_dir().join(format!("sj-run-lk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git/worktrees/w1")).unwrap();
        std::fs::create_dir_all(root.join("w1")).unwrap();
        let r = root.to_str().unwrap().to_string();
        std::fs::write(
            root.join("r1/.git/worktrees/w1/gitdir"),
            format!("{r}/w1/.git\n"),
        )
        .unwrap();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{kept_under}\",\"rule\":\"worktrees\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"w1\":0}}}}",
                crate::json::Json::Str(r.clone()).render()
            ),
        )
        .unwrap();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![r],
            scratch_root: None,
            top_names: None,
            every_turns: 100,
            cache_file: Some(cache),
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default()
            .to_string()
    }

    /// One walk over a root with one repository (no worktree) and a scratch folder `s/7`, whose cache entry is a look
    /// keep recorded under `rule`; the rules print of the walk is `[[],0]`. Gives the `walk` line.
    fn walk_with_scratch_keep(tag: &str, rule: &str) -> String {
        let root = std::env::temp_dir().join(format!("sj-run-sk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("code/r1/.git")).unwrap();
        std::fs::create_dir_all(root.join("scratch/s/7")).unwrap();
        let code = root.join("code").to_string_lossy().into_owned();
        let scratch = root.join("scratch");
        let real = std::fs::canonicalize(&scratch).unwrap();
        let cache = root.join("cache.json");
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{own}\",\"rule\":\"{rule}\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"s/7\":0}}}}",
                crate::json::Json::Str(real.to_string_lossy().into_owned()).render()
            ),
        )
        .unwrap();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![code],
            scratch_root: Some(scratch.to_string_lossy().into_owned()),
            top_names: None,
            every_turns: 100,
            cache_file: Some(cache),
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn a_look_keep_answers_only_under_the_rule_that_found_the_folder() {
        let same = walk_with_scratch_keep("same", "session-scratch");
        assert!(
            same.contains("\"cached\":1") && same.contains("\"checked\":0"),
            "{same}"
        );
        let other = walk_with_scratch_keep("other", "worktrees");
        assert!(
            other.contains("\"cached\":0") && other.contains("\"checked\":1"),
            "{other}"
        );
    }

    struct PrintJudge(String);
    impl Judge for PrintJudge {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
        fn look_print(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn the_loop_that_owns_the_file_uses_the_print_of_the_look_the_judge_took() {
        let root = std::env::temp_dir().join(format!("sj-run-judgeprint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git/worktrees/w1")).unwrap();
        std::fs::create_dir_all(root.join("w1")).unwrap();
        let r = root.to_str().unwrap().to_string();
        std::fs::write(
            root.join("r1/.git/worktrees/w1/gitdir"),
            format!("{r}/w1/.git\n"),
        )
        .unwrap();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"judge-print\",\"rule\":\"worktrees\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"w1\":0}}}}",
                crate::json::Json::Str(r.clone()).render()
            ),
        )
        .unwrap();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut judge = PrintJudge("judge-print".into());
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: Some(cache),
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: Some(LookSpec {
                print: "spec-made-without-a-look".into(),
                low: false,
            }),
            owns_cache: true,
            judge: Some(&mut judge),
            transcripts: None,
            look_rules: None,
            ask: None,
            scratch_root: None,
            top_names: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let walk = text
            .lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default();
        assert!(
            walk.contains("\"cached\":1") && walk.contains("\"checked\":0"),
            "{walk}"
        );
    }

    #[test]
    fn the_walk_passes_its_rules_look_to_the_slow_pass() {
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        let same = walk_with_look_keep("same", &own);
        assert!(
            same.contains("\"cached\":1") && same.contains("\"checked\":0"),
            "{same}"
        );
        let other = walk_with_look_keep("other", "not-this-look");
        assert!(
            other.contains("\"cached\":0") && other.contains("\"checked\":1"),
            "{other}"
        );
    }
}
