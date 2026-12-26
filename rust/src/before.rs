//! `swarmjanitor report --before` in the Rust build: the old tools' numbers for one window, read from their logs,
//! the same numbers and the same text as `src/before.mjs`. A number a log does not hold is unknown, never zero.
//! It only reads files; nothing is written or ended.

use crate::cli::parse_iso;
use crate::jsonv::{self, Value};
use crate::log::{iso, json_string};
use std::path::Path;

pub const DAY_MS: f64 = 86_400_000.0;
const HOUR_MS: f64 = 3_600_000.0;
const WINDOW_DAYS: f64 = 7.0;
const SLACK_MS: f64 = 3_600_000.0;
const GIB: f64 = 1_073_741_824.0;
const UNKNOWN: &str = "unknown";

/// JavaScript `Math.round`.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A JavaScript-style number: whole numbers with no point.
pub fn num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// The JSON lines of a log and its one rotated copy, oldest first; only an object is a log line.
pub fn read_log(path: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let mut rotated = path.as_os_str().to_owned();
    rotated.push(".1");
    for p in [Path::new(&rotated), path] {
        let Ok(text) = std::fs::read_to_string(p) else {
            continue;
        };
        for line in text.split('\n') {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(v @ Value::Obj(_)) = jsonv::parse(line) {
                out.push(v);
            }
        }
    }
    out
}

/// The four old logs under a home folder: the copies `retire` kept, else the tool's own folder.
pub struct OldLogs {
    pub virama: Vec<Value>,
    pub runs: Vec<Value>,
    pub removals: Vec<Value>,
    pub events: Vec<Value>,
}

pub fn read_old_logs(home: &Path) -> OldLogs {
    let log = |tool: &str, name: &str| {
        let kept = home.join(".swarmjanitor/old").join(tool).join(name);
        read_log(&if kept.exists() {
            kept
        } else {
            home.join(format!(".{tool}")).join(name)
        })
    };
    OldLogs {
        virama: log("virama", "log.jsonl"),
        runs: log("trash-panda", "history.jsonl"),
        removals: log("trash-panda", "removals.jsonl"),
        events: log("trash-panda", "events.jsonl"),
    }
}

/// `Date.parse` for the shapes the report takes: a date alone (midnight UTC) and a date-time with `Z` or an offset.
/// NaN for any other text.
pub fn date_parse(s: &str) -> f64 {
    let s = s.trim();
    if s.len() == 10 {
        return parse_iso(&format!("{s}T00:00:00Z")).map_or(f64::NAN, |t| t as f64);
    }
    if s.len() > 6 && s.is_char_boundary(s.len() - 6) {
        let (head, off) = s.split_at(s.len() - 6);
        let ob = off.as_bytes();
        if (ob[0] == b'+' || ob[0] == b'-') && ob[3] == b':' {
            let (h, m) = (off[1..3].parse::<i64>(), off[4..6].parse::<i64>());
            if let (Ok(h), Ok(m)) = (h, m) {
                let head = if head.len() == 16 {
                    format!("{head}:00")
                } else {
                    head.to_string()
                };
                let head = format!("{head}Z");
                if let Some(t) = parse_iso(&head) {
                    let delta = (h * 60 + m) * 60_000;
                    return (if ob[0] == b'+' { t - delta } else { t + delta }) as f64;
                }
            }
        }
    }
    let z = if s.len() == 17 && s.ends_with('Z') {
        format!("{}:00Z", &s[..16])
    } else {
        s.to_string()
    };
    parse_iso(&z).map_or(f64::NAN, |t| t as f64)
}

fn time_of_line(l: &Value) -> f64 {
    for k in ["at", "finishedAt", "startedAt"] {
        match l.get(k) {
            None | Some(Value::Null) => continue,
            Some(Value::Str(s)) => return date_parse(s),
            Some(_) => return f64::NAN,
        }
    }
    f64::NAN
}

fn finite(l: &Value, k: &str) -> Option<f64> {
    l.get(k).and_then(Value::num).filter(|n| n.is_finite())
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::Str(s)) => !s.is_empty(),
        Some(Value::Arr(_)) | Some(Value::Obj(_)) => true,
        _ => false,
    }
}

#[derive(Clone)]
struct Spell {
    cause: Option<String>,
    start: f64,
    end: f64,
}

fn hot_spells(lines: &[Value]) -> Vec<Spell> {
    let mut spells = Vec::new();
    let mut cur: Option<Spell> = None;
    let mut last_at = f64::NAN;
    let action = |l: &Value| l.get("action").and_then(Value::str).map(str::to_string);
    for l in lines {
        let t = time_of_line(l);
        if !t.is_finite() {
            continue;
        }
        let a = action(l);
        if let (Some(c), Some("start")) = (cur.as_mut(), a.as_deref()) {
            c.end = last_at;
            spells.push(c.clone());
            cur = None;
        }
        if a.as_deref() == Some("verdict") {
            let verdict = l.get("verdict").and_then(Value::str);
            let initial = truthy(l.get("initial"));
            if let Some(c) = cur.as_mut() {
                if initial || verdict != Some("hot") {
                    c.end = if initial { last_at } else { t };
                    spells.push(c.clone());
                    cur = None;
                }
            }
            if verdict == Some("hot") && cur.is_none() {
                cur = Some(Spell {
                    cause: l.get("cause").and_then(Value::str).map(str::to_string),
                    start: t,
                    end: f64::NAN,
                });
            }
        }
        last_at = t;
    }
    if let Some(mut c) = cur {
        c.end = last_at;
        spells.push(c);
    }
    spells
}

fn process_counts(lines: &[&Value]) -> (f64, f64) {
    let (mut ended, mut paused) = (0.0, 0.0);
    for l in lines {
        let result = l.get("result").and_then(Value::str).unwrap_or("");
        let action = l.get("action").and_then(Value::str).unwrap_or("");
        let procs = finite(l, "processes");
        if action == "end-dead-work"
            && (result.contains("ended orphan") || result.contains("force-ended"))
        {
            ended += procs.unwrap_or(0.0);
        }
        if (action == "end-leftover-tests" || action == "end-idle-tool-servers")
            && result != "dry-run"
            && procs.is_some_and(|p| p > 0.0)
        {
            ended += procs.unwrap_or(0.0);
        }
        if (action == "pause-bulk" || action == "cap-pause") && result.starts_with("paused") {
            paused += procs.unwrap_or(0.0);
        }
    }
    (ended, paused)
}

fn covered_hours(lines: &[Value], from: f64, to: f64, spells: &[Spell]) -> usize {
    let mut hours = std::collections::BTreeSet::new();
    for l in lines {
        let t = time_of_line(l);
        if t >= from && t < to {
            hours.insert(((t - from) / HOUR_MS).floor() as i64);
        }
    }
    for s in spells {
        let last = ((s.end.min(to - 1.0) - from) / HOUR_MS).floor() as i64;
        let mut h = ((s.start.max(from) - from) / HOUR_MS).floor() as i64;
        while h <= last {
            hours.insert(h);
            h += 1;
        }
    }
    hours.len()
}

fn span(lines: &[Value]) -> Option<(f64, f64)> {
    let ts: Vec<f64> = lines
        .iter()
        .map(time_of_line)
        .filter(|t| t.is_finite())
        .collect();
    if ts.is_empty() {
        return None;
    }
    Some((
        ts.iter().cloned().fold(f64::INFINITY, f64::min),
        ts.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    ))
}

pub struct Of {
    pub count: usize,
    pub longest_sec: Option<f64>,
}

pub struct LogCover {
    pub log: &'static str,
    pub covered_days: f64,
    pub covered_hours: usize,
    pub missing: bool,
}

pub struct Numbers {
    pub from: f64,
    pub to: f64,
    pub covered: bool,
    pub first_at: Option<f64>,
    pub memory: Option<Of>,
    pub cpu: Option<Of>,
    pub lowest_free: Option<f64>,
    pub freed: Option<f64>,
    pub unsized_items: Option<usize>,
    pub ended: Option<f64>,
    pub paused: Option<f64>,
    pub removed: Option<(usize, Vec<(String, usize)>)>,
    pub alerts_virama: Option<usize>,
    pub alerts_tp: Option<usize>,
    pub partial: Vec<(&'static str, f64)>,
    pub logs: Vec<LogCover>,
}

pub fn before_numbers(l: &OldLogs, from: f64, to: f64) -> Numbers {
    let inside = |x: &Value| {
        let t = time_of_line(x);
        t >= from && t < to
    };
    let old: [(&'static str, &Vec<Value>, bool); 4] = [
        ("Virama's log", &l.virama, true),
        ("Trash Panda's removal log", &l.removals, false),
        ("Trash Panda's run history", &l.runs, false),
        ("Trash Panda's event log", &l.events, false),
    ];
    let spell_spans: Vec<Spell> = hot_spells(&l.virama)
        .into_iter()
        .filter(|s| s.start < to && s.end >= from)
        .collect();
    let clip = |s: &Spell| js_round((s.end.min(to) - s.start.max(from)) / 1000.0);
    let logs: Vec<LogCover> = old
        .iter()
        .map(|(name, lines, is_virama)| {
            let hours = covered_hours(lines, from, to, if *is_virama { &spell_spans } else { &[] });
            LogCover {
                log: name,
                covered_days: js_round(hours as f64 / 24.0 * 10.0) / 10.0,
                covered_hours: hours,
                missing: lines.is_empty(),
            }
        })
        .collect();
    let covers = |lines: &[Value]| covered_hours(lines, from, to, &[]) > 0;
    let mut partial = Vec::new();
    for (name, lines, is_virama) in &old {
        let hours = covered_hours(lines, from, to, &[]);
        let _ = is_virama;
        if hours > 0 {
            let first = span(lines).map_or(f64::NAN, |s| s.0);
            if first > from + SLACK_MS {
                partial.push((*name, first));
            }
        }
    }
    let firsts: Vec<f64> = [&l.virama, &l.runs, &l.removals, &l.events]
        .iter()
        .filter_map(|x| span(x).map(|s| s.0))
        .collect();
    let (mut memory, mut cpu, mut ended, mut paused, mut alerts_virama) =
        (None, None, None, None, None);
    let virama_covers = covers(&l.virama);
    if virama_covers || !spell_spans.is_empty() {
        let of = |cause: &str| {
            let mut longest: Option<f64> = None;
            let mut count = 0;
            for s in spell_spans
                .iter()
                .filter(|s| s.cause.as_deref() == Some(cause))
            {
                count += 1;
                let sec = clip(s);
                if longest.is_none_or(|b| sec > b) {
                    longest = Some(sec);
                }
            }
            Of {
                count,
                longest_sec: longest,
            }
        };
        memory = Some(of("memory"));
        cpu = Some(of("cpu"));
    }
    if virama_covers {
        let ins: Vec<&Value> = l.virama.iter().filter(|x| inside(x)).collect();
        let (e, p) = process_counts(&ins);
        ended = Some(e);
        paused = Some(p);
        alerts_virama = Some(
            ins.iter()
                .filter(|x| {
                    x.get("action").and_then(Value::str) == Some("safety-check")
                        && x.get("alert").and_then(Value::bool) == Some(true)
                })
                .count(),
        );
    }
    let mut free: Vec<f64> = Vec::new();
    for r in l.runs.iter().filter(|x| inside(x)) {
        free.extend(finite(r, "freeBefore"));
        free.extend(finite(r, "freeAfter"));
    }
    for e in l.events.iter().filter(|x| inside(x)) {
        free.extend(finite(e, "freeBytes"));
    }
    let lowest_free = free.iter().cloned().fold(None, |a: Option<f64>, b| {
        Some(a.map_or(b, |a| if b < a { b } else { a }))
    });
    let (mut freed, mut unsized_items, mut removed) = (None, None, None);
    if covers(&l.removals) {
        let items: Vec<&Value> = l.removals.iter().filter(|x| inside(x)).collect();
        freed = Some(items.iter().filter_map(|r| finite(r, "bytes")).sum());
        unsized_items = Some(
            items
                .iter()
                .filter(|r| finite(r, "bytes").is_none())
                .count(),
        );
        let mut by: Vec<(String, usize)> = Vec::new();
        for r in &items {
            let k = r
                .get("kind")
                .and_then(Value::str)
                .unwrap_or("undefined")
                .to_string();
            match by.iter_mut().find(|(n, _)| *n == k) {
                Some(e) => e.1 += 1,
                None => by.push((k, 1)),
            }
        }
        removed = Some((items.len(), by));
    }
    let alerts_tp = covers(&l.runs).then(|| {
        l.runs
            .iter()
            .filter(|r| {
                inside(r) && matches!(r.get("warnings"), Some(Value::Arr(a)) if !a.is_empty())
            })
            .count()
    });
    let covered = !spell_spans.is_empty() || logs.iter().any(|x| x.covered_hours > 0);
    Numbers {
        from,
        to,
        covered,
        first_at: firsts.iter().cloned().fold(None, |a: Option<f64>, b| {
            Some(a.map_or(b, |a| if b < a { b } else { a }))
        }),
        memory,
        cpu,
        lowest_free,
        freed,
        unsized_items,
        ended,
        paused,
        removed,
        alerts_virama,
        alerts_tp,
        partial,
        logs,
    }
}

pub fn stamp(ms: f64) -> String {
    format!("{} UTC", iso(ms as i64)[..16].replace('T', " "))
}

fn gb(b: f64) -> String {
    format!("{:.1} GB", b / GIB)
}

fn duration(sec: f64) -> String {
    let s = sec as i64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

fn spells_line(s: &Option<Of>) -> String {
    match s {
        None => UNKNOWN.into(),
        Some(o) if o.count == 0 => "0".into(),
        Some(o) => format!(
            "{}, longest {}",
            o.count,
            duration(o.longest_sec.unwrap_or(0.0))
        ),
    }
}

fn known<T>(v: &Option<T>, show: impl Fn(&T) -> String) -> String {
    v.as_ref().map_or(UNKNOWN.into(), show)
}

fn no_history(what: &str, first_at: Option<f64>, to: f64, verb: &str) -> String {
    let mut cap = what.chars();
    let cap: String = cap
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default()
        + cap.as_str();
    match first_at {
        Some(f) if f < to => format!(
            "{cap} {verb} no entries in this window; {} began {}.",
            if verb == "has" { "it" } else { "they" },
            stamp(f)
        ),
        Some(f) => format!("No history exists yet: {what} began {}.", stamp(f)),
        None => format!("No history exists yet: {what} {verb} no entries."),
    }
}

fn coverage_text(days: f64, hours: usize, window_days: f64) -> String {
    if days > 0.0 || hours == 0 {
        format!("{} of {} days", num(days), num(window_days))
    } else {
        format!(
            "{hours} {} of {} days",
            if hours == 1 { "hour" } else { "hours" },
            num(window_days)
        )
    }
}

pub fn format_before(n: &Numbers) -> String {
    let days = js_round((n.to - n.from) / DAY_MS * 10.0) / 10.0;
    let mut kinds: Vec<(String, usize)> = n.removed.as_ref().map_or(vec![], |r| r.1.clone());
    kinds.sort_by_key(|a| std::cmp::Reverse(a.1));
    let alerts = if n.alerts_virama.is_none() && n.alerts_tp.is_none() {
        UNKNOWN.to_string()
    } else {
        let total = match (n.alerts_virama, n.alerts_tp) {
            (Some(v), Some(t)) => (v + t).to_string(),
            _ => UNKNOWN.to_string(),
        };
        format!(
            "{total} (Trash Panda run warnings {}, Virama {}; Trash Panda's low-disk alerts are not logged)",
            known(&n.alerts_tp, |x| x.to_string()),
            known(&n.alerts_virama, |x| x.to_string())
        )
    };
    let mut lines = vec![
        "Before Swarm Janitor: Virama and Trash Panda, from their logs".to_string(),
        format!(
            "Window: {} to {} ({} days)",
            stamp(n.from),
            stamp(n.to),
            num(days)
        ),
    ];
    let cover_lines: Vec<String> = n
        .logs
        .iter()
        .map(|l| {
            format!(
                "{} covers: {}{}",
                l.log,
                coverage_text(l.covered_days, l.covered_hours, days),
                if l.missing { " (no log)" } else { "" }
            )
        })
        .collect();
    if !n.covered {
        lines.push(no_history("the old tools' logs", n.first_at, n.to, "have"));
        lines.extend(cover_lines);
        return lines.join("\n") + "\n";
    }
    lines.push(format!("Memory-hot spells: {}", spells_line(&n.memory)));
    lines.push(format!("CPU-hot spells: {}", spells_line(&n.cpu)));
    lines.push(format!(
        "Lowest free disk: {}",
        known(&n.lowest_free, |b| gb(*b))
    ));
    lines.push(format!(
        "Space freed: {}{}",
        known(&n.freed, |b| gb(*b)),
        match n.unsized_items {
            Some(u) if u > 0 => format!(" and {u} items of unknown size"),
            _ => String::new(),
        }
    ));
    lines.push(format!("Processes ended: {}", known(&n.ended, |x| num(*x))));
    lines.push(format!(
        "Processes paused: {}",
        known(&n.paused, |x| num(*x))
    ));
    lines.push(format!(
        "Items removed: {}",
        match &n.removed {
            None => UNKNOWN.to_string(),
            Some((total, _)) if kinds.is_empty() => total.to_string(),
            Some((total, _)) => format!(
                "{total} ({})",
                kinds
                    .iter()
                    .map(|(k, c)| format!("{k} {c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    ));
    lines.push(format!("Alerts sent: {alerts}"));
    lines.extend(cover_lines);
    for (log, from) in &n.partial {
        lines.push(format!(
            "Note: {log} starts {}, so its numbers cover only that part of the window.",
            stamp(*from)
        ));
    }
    lines.join("\n") + "\n"
}

fn json_opt(o: Option<String>) -> String {
    o.unwrap_or_else(|| "null".into())
}

fn of_json(o: &Option<Of>) -> String {
    json_opt(o.as_ref().map(|o| {
        format!(
            "{{\"count\":{},\"longestSec\":{}}}",
            o.count,
            o.longest_sec.map_or("null".into(), num)
        )
    }))
}

/// `JSON.stringify` of the numbers, in the same key order as Node.
pub fn to_json(n: &Numbers) -> String {
    let opt_n = |v: Option<f64>| v.map_or("null".to_string(), num);
    let opt_u = |v: Option<usize>| v.map_or("null".to_string(), |x| x.to_string());
    let removed = json_opt(n.removed.as_ref().map(|(total, by)| {
        let mut o = String::new();
        for (i, (k, c)) in by.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            json_string(k, &mut o);
            o.push_str(&format!(":{c}"));
        }
        format!("{{\"total\":{total},\"byKind\":{{{o}}}}}")
    }));
    let mut partial = Vec::new();
    for (log, from) in &n.partial {
        let mut s = String::new();
        json_string(log, &mut s);
        partial.push(format!("{{\"log\":{s},\"from\":{}}}", num(*from)));
    }
    let mut logs = Vec::new();
    for l in &n.logs {
        let mut s = String::new();
        json_string(l.log, &mut s);
        logs.push(format!(
            "{{\"log\":{s},\"coveredDays\":{},\"coveredHours\":{},\"missing\":{}}}",
            num(l.covered_days),
            l.covered_hours,
            l.missing
        ));
    }
    format!(
        "{{\"from\":{},\"to\":{},\"covered\":{},\"firstAt\":{},\"memory\":{},\"cpu\":{},\"lowestFreeBytes\":{},\"freedBytes\":{},\"unsized\":{},\"ended\":{},\"paused\":{},\"removed\":{removed},\"alerts\":{{\"virama\":{},\"trashPanda\":{}}},\"partial\":[{}],\"logs\":[{}]}}\n",
        num(n.from),
        num(n.to),
        n.covered,
        opt_n(n.first_at),
        of_json(&n.memory),
        of_json(&n.cpu),
        opt_n(n.lowest_free),
        opt_n(n.freed),
        opt_u(n.unsized_items),
        opt_n(n.ended),
        opt_n(n.paused),
        opt_u(n.alerts_virama),
        opt_u(n.alerts_tp),
        partial.join(","),
        logs.join(",")
    )
}

/// The window from `--from` and `--to`: neither gives the 7 days up to now, one gives 7 days after or before it.
pub fn window_of(args: &[String], now: f64) -> Result<(f64, f64), &'static str> {
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .map(|v| date_parse(v))
    };
    let (from, to) = (value("--from"), value("--to"));
    if from.is_some_and(f64::is_nan) || to.is_some_and(f64::is_nan) {
        return Err("--from and --to need a date, such as 2026-12-21 or 2026-12-21T09:00:00-05:00");
    }
    let to = if from.is_none() && to.is_none() {
        Some(now)
    } else {
        to
    };
    let from = from.unwrap_or_else(|| to.unwrap_or(now) - WINDOW_DAYS * DAY_MS);
    let to = to.unwrap_or(from + WINDOW_DAYS * DAY_MS);
    if from >= to {
        return Err("--from must be before --to");
    }
    Ok((from, to))
}
