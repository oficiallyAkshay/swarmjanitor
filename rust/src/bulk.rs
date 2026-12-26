//! The bulk-work rules (`lower-bulk-work`, `pause-bulk-work`, `resume-bulk-work`), ported from `src/rules/*-bulk-work.mjs`
//! and the run finder of `src/virama.mjs`. The crate has no regex, so this file holds a small pattern matcher for the
//! subset the lists use: literals, `.`, escapes, classes, groups with `|`, `* + ?`, `^` and `$`. A pattern that uses
//! anything else does not parse, and a list that does not parse keeps every item (a state that cannot be read keeps).
//! It finds and answers; it never signals a process.

use std::collections::{HashMap, HashSet};

use crate::jsonv::{self, Value};
use crate::rulejudge::Look;
use crate::shapes::split_exe;
use crate::types::Process;

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Start,
    End,
    Group(Vec<Vec<Node>>),
    Rep(Box<Node>, usize, bool),
}

/// One parsed pattern.
#[derive(Debug, Clone)]
pub struct Pattern {
    alts: Vec<Vec<Node>>,
    program_only: bool,
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

fn escape_class(c: char) -> Option<(Vec<(char, char)>, bool)> {
    match c {
        'd' => Some((vec![('0', '9')], false)),
        'D' => Some((vec![('0', '9')], true)),
        'w' => Some((vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false)),
        'W' => Some((vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], true)),
        's' => Some((vec![(' ', ' '), ('\t', '\r')], false)),
        'S' => Some((vec![(' ', ' '), ('\t', '\r')], true)),
        _ => None,
    }
}

impl Parser {
    fn alts(&mut self, top: bool) -> Option<Vec<Vec<Node>>> {
        let mut out = vec![Vec::new()];
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            let node = match c {
                ')' if !top => {
                    self.i -= 1;
                    return Some(out);
                }
                ')' => return None,
                '|' => {
                    out.push(Vec::new());
                    continue;
                }
                '^' => Node::Start,
                '$' => Node::End,
                '.' => Node::Any,
                '(' => {
                    if self.s.get(self.i) == Some(&'?') {
                        if self.s.get(self.i + 1) != Some(&':') {
                            return None;
                        }
                        self.i += 2;
                    }
                    let inner = self.alts(false)?;
                    if self.s.get(self.i) != Some(&')') {
                        return None;
                    }
                    self.i += 1;
                    Node::Group(inner)
                }
                '[' => self.class()?,
                '\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match escape_class(e) {
                        Some((r, n)) => Node::Class(r, n),
                        None if e.is_ascii_alphanumeric() => return None,
                        None => Node::Char(e),
                    }
                }
                '*' | '+' | '?' => {
                    let last = out.last_mut()?.pop()?;
                    if matches!(last, Node::Start | Node::End | Node::Rep(..)) {
                        return None;
                    }
                    let (min, many) = match c {
                        '*' => (0, true),
                        '+' => (1, true),
                        _ => (0, false),
                    };
                    Node::Rep(Box::new(last), min, many)
                }
                '{' | '}' | ']' => return None,
                c => Node::Char(c),
            };
            out.last_mut()?.push(node);
        }
        Some(out)
    }

    fn class(&mut self) -> Option<Node> {
        let neg = self.s.get(self.i) == Some(&'^');
        if neg {
            self.i += 1;
        }
        let mut ranges = Vec::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            if c == ']' {
                return Some(Node::Class(ranges, neg));
            }
            let lo = if c == '\\' {
                let e = *self.s.get(self.i)?;
                self.i += 1;
                if let Some((r, false)) = escape_class(e) {
                    ranges.extend(r);
                    continue;
                }
                if escape_class(e).is_some() || e.is_ascii_alphanumeric() {
                    return None;
                }
                e
            } else {
                c
            };
            if self.s.get(self.i) == Some(&'-') && self.s.get(self.i + 1).is_some_and(|c| *c != ']')
            {
                let hi = self.s[self.i + 1];
                if hi == '\\' {
                    return None;
                }
                self.i += 2;
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
    }
}

impl Pattern {
    /// `None` when the pattern uses syntax this matcher does not have. A `program:` prefix matches the program and its
    /// first argument only.
    pub fn parse(src: &str) -> Option<Pattern> {
        let (program_only, body) = match src.strip_prefix("program:") {
            Some(b) => (true, b),
            None => (false, src),
        };
        if body.is_empty() {
            return None;
        }
        let mut p = Parser {
            s: body.chars().collect(),
            i: 0,
        };
        let alts = p.alts(true)?;
        Some(Pattern { alts, program_only })
    }

    pub fn matches(&self, command: &str) -> bool {
        let text: Vec<char> = if self.program_only {
            split_exe(command)
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .collect()
        } else {
            command.chars().collect()
        };
        (0..=text.len()).any(|start| {
            self.alts
                .iter()
                .any(|alt| seq(alt, &text, start, &|_| true))
        })
    }
}

fn one(n: &Node, text: &[char], pos: usize, k: &dyn Fn(usize) -> bool) -> bool {
    match n {
        Node::Char(c) => text.get(pos) == Some(c) && k(pos + 1),
        Node::Any => text.get(pos).is_some_and(|c| *c != '\n') && k(pos + 1),
        Node::Class(r, neg) => {
            text.get(pos)
                .is_some_and(|c| r.iter().any(|(lo, hi)| lo <= c && c <= hi) != *neg)
                && k(pos + 1)
        }
        Node::Start => pos == 0 && k(pos),
        Node::End => pos == text.len() && k(pos),
        Node::Group(alts) => alts.iter().any(|a| seq(a, text, pos, k)),
        Node::Rep(inner, min, many) => rep(inner, *min, *many, text, pos, k),
    }
}

fn rep(
    n: &Node,
    min: usize,
    many: bool,
    text: &[char],
    pos: usize,
    k: &dyn Fn(usize) -> bool,
) -> bool {
    // Greedy: one more first, then the rest. A step that consumes nothing stops the loop.
    if min > 0 {
        return one(n, text, pos, &|p| rep(n, min - 1, many, text, p, k));
    }
    if many {
        return one(n, text, pos, &|p| p > pos && rep(n, 0, true, text, p, k)) || k(pos);
    }
    one(n, text, pos, k) || k(pos)
}

fn seq(nodes: &[Node], text: &[char], pos: usize, k: &dyn Fn(usize) -> bool) -> bool {
    match nodes.split_first() {
        None => k(pos),
        Some((first, rest)) => one(first, text, pos, &|p| seq(rest, text, p, k)),
    }
}

/// What the three rules read from a rule's marks.
const BUILT_IN_NEVER_TOUCH: [&str; 9] = [
    "^/System/",
    "^/usr/libexec/",
    "^/sbin/",
    "(^|/)launchd( |$)",
    "(^|/)WindowServer( |$)",
    "(^|/)kernel_task( |$)",
    "com\\.apple\\.Virtualization",
    "(^|/)(qemu|limactl|colima)( |$)",
    "swarmjanitor",
];

/// The shipped list of a run holding a match, which is lowered and never paused.
pub const LOWER_ONLY: &str = "(^|/)git( |$)";

/// The list marks of a bulk rule, as the user wrote them. An empty text is an empty list.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    pub bulk: String,
    pub never_touch: String,
    pub lower_only: Option<String>,
    pub lower_only_under: String,
    pub pause_foreground: bool,
}

fn list_of(text: &str) -> Option<Vec<String>> {
    let t = text.trim();
    if t.is_empty() {
        return Some(Vec::new());
    }
    if t.starts_with('[') {
        let v = jsonv::parse(t)?;
        let items = v.arr();
        if items.is_empty() && !matches!(v, Value::Arr(_)) {
            return None;
        }
        return items.iter().map(|x| x.str().map(str::to_string)).collect();
    }
    Some(
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

fn patterns(text: &str) -> Option<Vec<Pattern>> {
    list_of(text)?.iter().map(|s| Pattern::parse(s)).collect()
}

/// The lists of one rule's marks as patterns; `None` when a list cannot be read.
pub struct Lists {
    bulk: Vec<Pattern>,
    never: Vec<Pattern>,
    lower_only: Vec<Pattern>,
    under: Vec<Pattern>,
    pause_foreground: bool,
}

impl Lists {
    pub fn read(m: &Marks) -> Option<Lists> {
        let mut never = patterns(&m.never_touch)?;
        for s in BUILT_IN_NEVER_TOUCH {
            never.push(Pattern::parse(s)?);
        }
        Some(Lists {
            bulk: patterns(&m.bulk)?,
            never,
            lower_only: patterns(m.lower_only.as_deref().unwrap_or(LOWER_ONLY))?,
            under: patterns(&m.lower_only_under)?,
            pause_foreground: m.pause_foreground,
        })
    }
}

fn any(res: &[Pattern], cmd: &str) -> bool {
    res.iter().any(|r| r.matches(cmd))
}

/// One bulk run: its root, its whole tree and the flags that limit what may be done to it.
#[derive(Debug, Clone)]
pub struct Run {
    pub root: i32,
    pub started_ms: i64,
    pub procs: Vec<Process>,
    pub never_touch: bool,
    pub pausable: bool,
}

const TEMP_DIRS: [&str; 4] = [
    "/private/var/folders/",
    "/var/folders/",
    "/private/tmp/",
    "/tmp/",
];

fn above<'a>(p: &Process, by_pid: &HashMap<i32, &'a Process>) -> Vec<&'a Process> {
    let mut out: Vec<&Process> = Vec::new();
    let mut cur = by_pid.get(&p.ppid).copied();
    while let Some(c) = cur {
        if c.pid <= 1 || out.iter().any(|o| o.pid == c.pid) {
            break;
        }
        out.push(c);
        cur = by_pid.get(&c.ppid).copied();
    }
    out
}

fn subtree(root: &Process, procs: &[Process]) -> Vec<Process> {
    let mut out: Vec<Process> = Vec::new();
    let mut stack = vec![root.clone()];
    let mut seen = HashSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p.pid) {
            continue;
        }
        stack.extend(procs.iter().filter(|q| q.ppid == p.pid).cloned());
        out.push(p);
    }
    out
}

/// The runs of a process list: a root is a process whose command matches a bulk pattern while no ancestor does.
pub fn runs(procs: &[Process], l: &Lists, look: &Look) -> Vec<Run> {
    let by_pid: HashMap<i32, &Process> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut out = Vec::new();
    for p in procs {
        let is_bulk = |q: &Process| any(&l.bulk, &q.command);
        if look.self_pid == Some(p.pid)
            || !is_bulk(p)
            || above(p, &by_pid).iter().any(|q| is_bulk(q))
        {
            continue;
        }
        let tree: Vec<Process> = subtree(p, procs)
            .into_iter()
            .filter(|q| look.self_pid != Some(q.pid))
            .collect();
        let never_touch = tree.iter().any(|q| any(&l.never, &q.command));
        let lockers: Vec<&Process> = tree
            .iter()
            .filter(|q| any(&l.lower_only, &q.command))
            .collect();
        // A git command in a temp folder holds no lock anyone needs; an unreadable folder counts as a real lock.
        let lower_only = lockers.iter().any(|q| match look.cwds.get(&q.pid) {
            Some(dir) => !TEMP_DIRS.iter().any(|t| format!("{dir}/").starts_with(t)),
            None => true,
        });
        let under =
            !l.under.is_empty() && above(p, &by_pid).iter().any(|q| any(&l.under, &q.command));
        let watched = tree.iter().any(|q| look.watched.contains(&q.pid));
        out.push(Run {
            root: p.pid,
            started_ms: p.started_ms,
            procs: tree,
            never_touch,
            pausable: !never_touch && !lower_only && !under && (l.pause_foreground || !watched),
        });
    }
    out
}

fn untouchable(look: &Look, p: &Process) -> bool {
    look.skip_pids.contains(&p.pid) || look.listening.as_ref().is_some_and(|s| s.contains(&p.pid))
}

fn stopped(p: &Process) -> bool {
    p.stopped
}

/// The processes a bulk rule finds. Nothing is found when the lists, the process list, the listeners or the heat could
/// not be read, so nothing is acted on.
pub fn find(rule: &str, procs: &[Process], marks: &Marks, look: &Look) -> Vec<Process> {
    let Some(l) = Lists::read(marks) else {
        return Vec::new();
    };
    let Some((mem_hot, cpu_hot)) = look.heat else {
        return Vec::new();
    };
    let hot = mem_hot || cpu_hot;
    let cool = !mem_hot && !cpu_hot;
    if rule != "resume-bulk-work" && (!hot || look.listening.is_none()) {
        return Vec::new();
    }
    if rule == "resume-bulk-work" && !cool {
        return Vec::new();
    }
    if l.bulk.is_empty() {
        return Vec::new();
    }
    let all = runs(procs, &l, look);
    match rule {
        "lower-bulk-work" => all
            .iter()
            .filter(|r| !r.never_touch)
            .flat_map(|r| r.procs.iter().filter(|p| !untouchable(look, p)).cloned())
            .collect(),
        "pause-bulk-work" => all
            .iter()
            .filter(|r| {
                r.pausable
                    && !r.procs.first().is_some_and(stopped)
                    && !r.procs.iter().any(|p| untouchable(look, p))
            })
            .max_by_key(|r| r.started_ms)
            .map(|r| r.procs.clone())
            .unwrap_or_default(),
        "resume-bulk-work" => all
            .iter()
            .filter(|r| !r.never_touch && r.procs.iter().any(stopped))
            .min_by_key(|r| r.started_ms)
            .map(|r| r.procs.iter().filter(|p| stopped(p)).cloned().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The checks of a bulk rule before it acts, on the process list read again. `None` is a pass; `Some` keeps the item.
pub fn check(rule: &str, p: &Process, marks: &Marks, look: &Look) -> Option<String> {
    let Some(procs) = look.procs.as_deref() else {
        return Some("its owner cannot be read: the process list is unknown".into());
    };
    let Some(l) = Lists::read(marks) else {
        return Some("the user's bulk lists cannot be read".into());
    };
    let Some((mem_hot, cpu_hot)) = look.heat else {
        return Some("the heat cannot be read".into());
    };
    if look.listening.is_none() && rule != "resume-bulk-work" {
        return Some("the listening programs are not read yet".into());
    }
    let cool = !mem_hot && !cpu_hot;
    if rule == "resume-bulk-work" && !cool {
        return Some("the Mac is not cool".into());
    }
    if rule != "resume-bulk-work" && cool {
        return Some("the Mac is not hot".into());
    }
    let Some(now) = procs
        .iter()
        .find(|q| q.pid == p.pid && q.started_ms == p.started_ms)
    else {
        return Some("the process is gone".into());
    };
    if rule == "resume-bulk-work" && !stopped(now) {
        return Some("it is running".into());
    }
    let run = runs(procs, &l, look)
        .into_iter()
        .find(|r| r.procs.iter().any(|q| q.pid == p.pid));
    match run {
        None => Some("its run is gone".into()),
        Some(r) if r.never_touch => Some("its run holds a never-touch process".into()),
        Some(r) if rule == "pause-bulk-work" && !r.pausable => {
            Some("its run holds a process the rules protect".into())
        }
        Some(_) if untouchable(look, now) => {
            Some("it serves others, so it is never touched".into())
        }
        Some(_) => None,
    }
}
