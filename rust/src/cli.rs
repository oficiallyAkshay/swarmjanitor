//! The commands of `bin/swarmjanitor.mjs` in the Rust build. `COMMANDS` is the same table as the Node one (a test
//! compares the two, so a command added there and missing here fails the build). A command not ported yet prints
//! that and exits 69. The commands that only read take the settings folder and a clock and return text. The few
//! that write (`metrics on|off`, `session-end`, `resume`) go through `clifiles.rs`.
//! Metrics are off until a person turns them on, and this build has no code that sends them: a switch that says
//! `on` still sends nothing (the send is not ported), so with metrics off nothing can leave.

use crate::clifiles;
use crate::consts::VERSION;
use crate::jsonv::{self, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// Width of the usage column in `help`, as in the Node table.
pub const HELP_USAGE_WIDTH: usize = 24;
const DOC_URL: &str = "https://github.com/outcome-factory/swarmjanitor/blob/main/docs/telemetry.md";
const DAY_MS: f64 = 86_400_000.0;

/// One command: its name, usage and what it does.
pub struct Command {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
}

const fn c(name: &'static str, usage: &'static str, description: &'static str) -> Command {
    Command {
        name,
        usage,
        description,
    }
}

/// The one table of commands, row for row as `COMMANDS` in `bin/swarmjanitor.mjs`.
pub const COMMANDS: &[Command] = &[
    c("run", "run", "run the background engine (launchd starts it)"),
    c("load-check", "load-check", "load the engine modules and start nothing (update tries a copy)"),
    c("session-end", "session-end --pid <pid>", "tell the engine a session is ending"),
    c("metrics", "metrics [on|off]", "show or set the anonymous metrics"),
    c("report", "report --before|--since <date> [--from|--to <date>] [--json]", "print the numbers for a window (a date alone is midnight UTC, a date-time alone is local time)"),
    c("stats", "stats [--days <n>]", "print what each rule found in the last days"),
    c("explain", "explain <pid or folder>", "print the rule, owner and verdict for one thing"),
    c("preview", "preview", "list what a run would do, and do nothing"),
    c("services", "services [restore] [--json]", "show or restore what the services guard switched off"),
    c("api-standin", "api-standin [<socket>]", "serve the engine API examples on a socket, with no engine"),
    c("setup", "setup", "move the old tools' settings in and install the jobs"),
    c("retire", "retire", "remove the old tools, keeping their logs"),
    c("update", "update [--auto]", "update the installed copy"),
    c("engine", "engine [node|rust]", "show or set which engine cleans (the `engine` setting)"),
    c("resume", "resume", "lift the stop a lost canary put on removals"),
    c("help", "help", "print this list"),
];

/// What a command reads from its surroundings, so a test gives them.
pub struct Ctx<'a> {
    pub dir: &'a Path,
    pub now_ms: i64,
    /// `SWARMJANITOR_METRICS=off`.
    pub metrics_env_off: bool,
    /// The parent process id, the default of `session-end`.
    pub ppid: i64,
}

/// The text of `help`.
pub fn help() -> String {
    let rows: Vec<String> = COMMANDS
        .iter()
        .map(|c| {
            if c.usage.chars().count() > HELP_USAGE_WIDTH {
                format!(
                    "  {}\n  {} {}",
                    c.usage,
                    " ".repeat(HELP_USAGE_WIDTH),
                    c.description
                )
            } else {
                format!("  {:<w$} {}", c.usage, c.description, w = HELP_USAGE_WIDTH)
            }
        })
        .collect();
    format!("swarmjanitor {VERSION}\n\n{}\n", rows.join("\n"))
}

/// Runs one command. Returns the exit code; `out` and `err` take what it prints. `args` are the words after the
/// program name. `run` is the engine itself and is never answered here.
pub fn dispatch(args: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    let first = args.first().map(String::as_str);
    let command = match first {
        Some("--help") | Some("-h") => Some("help"),
        other => other,
    };
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    match command {
        None => {
            out.push_str(&format!(
                "swarmjanitor {VERSION}\nRun \"swarmjanitor help\" to list the commands.\n"
            ));
            0
        }
        Some("--version") => {
            out.push_str(&format!("swarmjanitor {VERSION}\n"));
            0
        }
        Some("help") => {
            out.push_str(&help());
            0
        }
        Some("report") if !rest.iter().any(|a| a == "--since") => {
            report_before(rest, ctx, out, err)
        }
        Some("session-end") => session_end(rest, ctx, err),
        Some("metrics") => metrics(rest, ctx, out, err),
        Some("stats") => stats(rest, ctx, out, err),
        Some("services") => services(rest, ctx, out, err),
        Some("engine") => engine(rest, ctx, out, err),
        Some("resume") => {
            let was = clifiles::resume(ctx.dir);
            out.push_str(if was {
                "Removals are no longer stopped.\n"
            } else {
                "Removals were not stopped, so there was nothing to resume.\n"
            });
            0
        }
        Some(name) if COMMANDS.iter().any(|c| c.name == name) => {
            err.push_str(&format!(
                "swarmjanitor: {name} is not in the Rust build yet; the Node build answers it\n"
            ));
            69
        }
        Some(name) => {
            err.push_str(&format!(
                "swarmjanitor: unknown command {name}. Run \"swarmjanitor help\" to list the commands.\n"
            ));
            64
        }
    }
}

fn session_end(rest: &[String], ctx: &Ctx, err: &mut String) -> i32 {
    let pid = match rest.iter().position(|a| a == "--pid") {
        Some(at) => rest.get(at + 1).and_then(|v| v.parse::<i64>().ok()),
        None => Some(ctx.ppid),
    };
    match pid {
        Some(p) if p > 0 => {
            clifiles::note_session_end(ctx.dir, p);
            0
        }
        _ => {
            err.push_str("swarmjanitor: session-end needs --pid <a process id>\n");
            64
        }
    }
}

/// True only when the setting file says `on` and the environment does not say `off`.
pub fn metrics_on(dir: &Path, env_off: bool) -> bool {
    !env_off && std::fs::read_to_string(dir.join("metrics")).is_ok_and(|t| t.trim() == "on")
}

fn metrics(rest: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    match rest.first().map(String::as_str) {
        Some("on") => clifiles::set_metrics(ctx.dir, true),
        Some("off") => clifiles::set_metrics(ctx.dir, false),
        Some(_) => {
            err.push_str("swarmjanitor: metrics takes on, off or nothing\n");
            return 64;
        }
        None => {}
    }
    out.push_str(&if metrics_on(ctx.dir, ctx.metrics_env_off) {
        format!("Metrics are on. Turn them off with: swarmjanitor metrics off\nEvery field: {DOC_URL}\n")
    } else {
        format!("Metrics are off. Turn them on with: swarmjanitor metrics on\nEvery field: {DOC_URL}\n")
    });
    0
}

/// Milliseconds since the epoch of `YYYY-MM-DDTHH:MM:SS[.fff]Z`; `None` for any other shape.
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z)?.parse().ok() };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut milli = 0;
    let mut end = 19;
    if b[19] == b'.' {
        let digits = s[20..].bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let frac = &s[20..20 + digits.min(3)];
        milli = frac.parse::<i64>().ok()? * 10_i64.pow(3 - frac.len() as u32);
        end = 20 + digits;
    }
    if &s[end..] != "Z"
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || h > 23
        || mi > 59
        || sec > 59
    {
        return None;
    }
    let y2 = y - i64::from(m <= 2);
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + milli)
}

/// A JavaScript-style number: whole numbers with no point.
fn num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[derive(Default)]
struct RuleStat {
    passes: i64,
    most: i64,
    goes: i64,
    last: Option<String>,
}

fn count(r: &Value, key: &str) -> i64 {
    r.get(key)
        .and_then(Value::num)
        .filter(|n| !n.is_nan())
        .unwrap_or(0.0) as i64
}

fn stats(rest: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    let days = match rest.iter().position(|a| a == "--days") {
        Some(at) => rest
            .get(at + 1)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(f64::NAN),
        None => 7.0,
    };
    if days.is_nan() || days <= 0.0 {
        err.push_str("swarmjanitor: --days needs a number of days\n");
        return 64;
    }
    let from = ctx.now_ms as f64 - days * DAY_MS;
    let mut lines = Vec::new();
    for name in ["history.jsonl.1", "history.jsonl"] {
        let Ok(text) = std::fs::read_to_string(ctx.dir.join(name)) else {
            continue;
        };
        lines.extend(text.split('\n').filter_map(jsonv::parse).filter(|l| {
            l.get("at").and_then(Value::str).is_some()
                && matches!(l.get("rules"), Some(Value::Obj(_)) | Some(Value::Arr(_)))
        }));
    }
    let (mut fast, mut slow) = (0, 0);
    let mut first: Option<String> = None;
    let mut rules: BTreeMap<String, RuleStat> = BTreeMap::new();
    let mut kinds: BTreeMap<String, &str> = BTreeMap::new();
    for l in &lines {
        let at = l.get("at").and_then(Value::str).unwrap_or("");
        let Some(t) = parse_iso(at).map(|t| t as f64) else {
            continue;
        };
        if !(t >= from && t <= ctx.now_ms as f64) {
            continue;
        }
        first.get_or_insert_with(|| at.to_string());
        let loop_name = l.get("loop").and_then(Value::str).unwrap_or("");
        match loop_name {
            "fast" => fast += 1,
            "slow" => slow += 1,
            _ => {}
        }
        if let Some(Value::Obj(map)) = l.get("rules") {
            for (name, r) in map {
                let s = rules.entry(name.clone()).or_default();
                let (cand, goes) = (count(r, "candidates"), count(r, "goes"));
                if cand != 0 || goes != 0 {
                    kinds.insert(
                        name.clone(),
                        if loop_name == "fast" {
                            "processes"
                        } else {
                            "folders"
                        },
                    );
                }
                if cand != 0 {
                    s.passes += 1;
                }
                s.most = s.most.max(cand);
                s.goes += goes;
                if goes != 0 {
                    s.last = Some(at.to_string());
                }
            }
        }
    }
    let head = format!(
        "Swarm Janitor, the last {} days: {slow} slow loop passes, {fast} fast loop passes with something to act on.",
        num(days)
    );
    let Some(first) = first else {
        out.push_str(&format!("{head}\nNo history yet.\n"));
        return 0;
    };
    let mut o = vec![head, format!("History from {first}.")];
    if rules.is_empty() {
        o.push("No rule had candidates.".into());
    }
    for (name, r) in &rules {
        let what = if kinds.get(name) == Some(&"processes") {
            "processes it would act on"
        } else {
            "folders that would go"
        };
        let last = r
            .last
            .as_ref()
            .map(|l| format!(", last at {l}"))
            .unwrap_or_default();
        o.push(format!(
            "{name}: candidates found in {} passes (at most {} at once); {what}, a separate total: {}{last}",
            r.passes, r.most, r.goes
        ));
    }
    out.push_str(&o.join("\n"));
    out.push('\n');
    0
}

fn plural(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

fn services(rest: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    let json = rest.iter().any(|a| a == "--json");
    let word = rest.iter().find(|a| *a != "--json").map(String::as_str);
    match word {
        None => {
            let text = std::fs::read_to_string(ctx.dir.join("services-acted.json")).ok();
            let Some(rec) = text.as_deref().and_then(jsonv::parse) else {
                out.push_str(if json {
                    "{\"acted\":false}\n"
                } else {
                    "The services guard has switched nothing off.\n"
                });
                return 0;
            };
            if json {
                out.push_str(text.as_deref().unwrap_or("").trim());
                out.push('\n');
                return 0;
            }
            let n = |k: &str| rec.get(k).map_or(0, |v| v.arr().len());
            let at = rec.get("at").and_then(Value::str).unwrap_or("undefined");
            let sys = if n("system") > 0 {
                format!(
                    ", {} switched off through the helper",
                    plural(n("system"), "system service")
                )
            } else {
                String::new()
            };
            out.push_str(&format!(
                "The services guard has acted since {at}: {} switched off, {} paused, {} slowed{sys}.\n",
                n("off"),
                n("paused"),
                n("slowed")
            ));
            0
        }
        Some("restore") => {
            err.push_str("swarmjanitor: services restore is not in the Rust build yet; the Node build answers it\n");
            69
        }
        Some(_) => {
            err.push_str("swarmjanitor: services takes restore or nothing\n");
            64
        }
    }
}

/// `report --before`: the old tools' numbers. The home folder is the parent of the settings folder.
fn report_before(rest: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    let window = if rest.iter().any(|a| a == "--before") {
        crate::before::window_of(rest, ctx.now_ms as f64)
    } else {
        Err("report needs --since <date> (this Mac since the swap) or --before (the old tools' numbers)")
    };
    let (from, to) = match window {
        Ok(w) => w,
        Err(why) => {
            err.push_str(&format!("swarmjanitor: {why}\n"));
            return 64;
        }
    };
    let home = ctx.dir.parent().unwrap_or(ctx.dir);
    let numbers = crate::before::before_numbers(&crate::before::read_old_logs(home), from, to);
    out.push_str(&if rest.iter().any(|a| a == "--json") {
        crate::before::to_json(&numbers)
    } else {
        crate::before::format_before(&numbers)
    });
    0
}

/// `engine [node|rust]`: shows the `engine` setting, or sets it under the act lease (`engineswitch.rs`).
fn engine(rest: &[String], ctx: &Ctx, out: &mut String, err: &mut String) -> i32 {
    use crate::engineswitch::{read_engine, set_engine, Engine, LEASE_WAIT};
    match rest.first().map(String::as_str) {
        None => {}
        Some(name) => {
            let Some(to) = Engine::parse(name) else {
                err.push_str("swarmjanitor: engine takes node, rust or nothing\n");
                return 64;
            };
            let _ = std::fs::create_dir_all(ctx.dir);
            if let Err(why) = set_engine(ctx.dir, to, LEASE_WAIT) {
                err.push_str(&format!("swarmjanitor: {why}\n"));
                return 1;
            }
        }
    }
    out.push_str(&format!("{}\n", read_engine(ctx.dir).name()));
    0
}
