//! The memory-spell line (`src/spells.mjs`). A spell starts when the memory pressure level reaches warn or critical
//! and ends when it is back to normal; at its end one line goes to the log with the peak level, the memory freed, the
//! hand steps (an app of the owner's that quit) and what the spell's passes tried.
//!
//! A spell open when the engine stops is not over: `carry_json` gives the text Node keeps in `spell.json`, and
//! `carry_in` takes it back at the next start. The preview writes and removes no file (`tests/no_harm.rs`), so the
//! caller that stores the text is a later step; the carry logic itself is the same as Node's, including the cut line.

use crate::json::{parse, Json};
use crate::log::{iso, Obj};
use crate::readings::Pressure;

/// The marks of a spell: `SPELL` of `src/spells.mjs`, in milliseconds.
pub const PAUSE_AFTER_MS: i64 = 2 * 60_000;
pub const END_WITHIN_MS: i64 = 5 * 60_000;
/// A carried spell older than this at the next start is over (`carryMs`).
pub const CARRY_MS: i64 = 10 * 60_000;

/// One process of a list a pass saw, for the apps that quit: `startKey` is the start time in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub pid: i32,
    pub start_key: String,
    pub rss_kb: u64,
    pub command: String,
}

impl From<&crate::types::Process> for Seen {
    fn from(p: &crate::types::Process) -> Seen {
        Seen {
            pid: p.pid,
            start_key: p.started_ms.to_string(),
            rss_kb: p.footprint_kb,
            command: p.command.clone(),
        }
    }
}

/// What one pass tried: a fast pass gives `processes` and the rest, the memory walk `folders`.
#[derive(Debug, Default, Clone)]
pub struct Tried {
    pub processes: Option<u64>,
    pub candidates: u64,
    pub acted: u64,
    pub named: u64,
    pub kept: Vec<String>,
    pub folders: Option<u64>,
    pub folder_candidates: Option<u64>,
}

#[derive(Debug, Default)]
struct Totals {
    passes: u64,
    processes: u64,
    candidates: u64,
    acted: u64,
    named: u64,
    folders: u64,
    folder_candidates: u64,
    /// Reasons kept, with how many times, in the order first seen.
    kept: Vec<(String, u64)>,
}

#[derive(Debug)]
struct App {
    pid: i32,
    start_key: String,
    name: String,
    mb: u64,
}

#[derive(Debug)]
struct Open {
    start: i64,
    peak: Pressure,
    freed_mb: f64,
    hand_steps: Vec<String>,
    tried: Totals,
    apps: Vec<App>,
    last_hot: i64,
}

/// `\s--headless(?:=|\s|$)`: the flag after white space, then the end, an `=` or white space.
pub fn is_headless(command: &str) -> bool {
    command.match_indices("--headless").any(|(i, flag)| {
        command[..i].ends_with(char::is_whitespace)
            && command[i + flag.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '=' || c.is_whitespace())
    })
}

/// The name of the owner's app whose main program is `command` (not a helper inside it, not started headless).
pub fn app_quit(command: &str, home: &str) -> Option<String> {
    let headless = is_headless(command);
    if headless {
        return None;
    }
    let (found, _) = ["/System", home, ""].into_iter().find_map(|prefix| {
        let rest = command
            .strip_prefix(prefix)?
            .strip_prefix("/Applications/")?;
        match_app(rest).map(|name| (name, ()))
    })?;
    found
}

/// `((?:[^/]+/)*?)([^/]+)\.app/Contents/MacOS/` at the start of `rest`: the outer match, then the nested-app refusal.
fn match_app(rest: &str) -> Option<Option<String>> {
    let parts: Vec<&str> = rest.split('/').collect();
    for i in 0..parts.len() {
        let is_app = parts[i].len() > 4 && parts[i].ends_with(".app");
        if is_app
            && parts.get(i + 1) == Some(&"Contents")
            && parts.get(i + 2) == Some(&"MacOS")
            && parts.len() > i + 3
        {
            let nested = parts[..i].iter().any(|p| p.ends_with(".app"));
            return Some((!nested).then(|| parts[i][..parts[i].len() - 4].to_string()));
        }
    }
    None
}

/// Why a spell that freed nothing found no act that could.
fn why_none(t: &Totals) -> String {
    if t.passes == 0 {
        return "no process list was read in the spell".to_string();
    }
    let mut why = Vec::new();
    if t.candidates == 0 && t.folder_candidates == 0 {
        why.push(format!(
            "no rule matched any of the {} processes or a rebuildable folder",
            t.processes
        ));
    }
    if t.acted + t.folders > 0 {
        why.push(format!(
            "{} acts ran, none ended a process that held memory",
            t.acted + t.folders
        ));
    }
    if t.named > 0 {
        why.push(format!(
            "{} candidates were only named (respawning, or refused for want of permission)",
            t.named
        ));
    }
    let mut kept: Vec<&(String, u64)> = t.kept.iter().collect();
    kept.sort_by_key(|k| std::cmp::Reverse(k.1));
    let kept: Vec<String> = kept
        .into_iter()
        .take(3)
        .map(|(k, n)| format!("{k} ({n})"))
        .collect();
    if !kept.is_empty() {
        why.push(format!("kept: {}", kept.join("; ")));
    }
    if why.is_empty() {
        "the rules matched processes, but none was past its mark".to_string()
    } else {
        why.join("; ")
    }
}

/// The spell tracker.
#[derive(Debug)]
pub struct MemorySpells {
    cur: Option<Open>,
    carried: Option<Open>,
    home: String,
}

impl MemorySpells {
    /// `home` is the home folder, where an owner's own `Applications` folder may be.
    pub fn new(home: &str) -> MemorySpells {
        MemorySpells {
            cur: None,
            carried: None,
            home: home.to_string(),
        }
    }

    fn close(&mut self, end: i64, cut: Option<&str>) -> Option<String> {
        let c = self.cur.take()?;
        let t = &c.tried;
        let freed = c.freed_mb.round();
        let did = Obj::new()
            .int("passes", t.passes as i64)
            .int("processes", t.processes as i64)
            .int("candidates", t.candidates as i64)
            .int("acted", t.acted as i64)
            .int("named", t.named as i64)
            .int("folders", t.folders as i64)
            .int("folderCandidates", t.folder_candidates as i64)
            .build();
        let mut spell = Obj::new()
            .str("start", &iso(c.start))
            .str("end", &iso(end))
            .int("sec", ((end - c.start) as f64 / 1000.0).round() as i64)
            .str("peak", c.peak.name())
            .int("freedMb", freed as i64)
            .strs("handSteps", &c.hand_steps)
            // The Rust engine does not yet look for a heavy command, so a spell line says false (a known gap).
            .raw("heavy", "false")
            .raw("tried", &did);
        if freed == 0.0 {
            spell = spell.str("why", &why_none(t));
        }
        if let Some(cut) = cut {
            spell = spell.str("cut", cut);
        }
        Some(Obj::new().raw("memorySpell", &spell.build()).build())
    }

    /// Each second's reading (`None` when unknown); gives the `memorySpell` line when a spell ends.
    pub fn update(&mut self, t: i64, pressure: Option<Pressure>) -> Option<String> {
        let pressure = pressure?;
        let mut line = None;
        if let Some(c) = self.carried.take() {
            let last_hot = c.last_hot;
            self.cur = Some(c);
            if !pressure.is_hot() || t - last_hot > CARRY_MS {
                line = self.close(last_hot, Some("engine stopped"));
            }
        }
        if pressure.is_hot() {
            let c = self.cur.get_or_insert_with(|| Open {
                start: t,
                peak: pressure,
                freed_mb: 0.0,
                hand_steps: Vec::new(),
                tried: Totals::default(),
                apps: Vec::new(),
                last_hot: t,
            });
            if pressure == Pressure::Critical {
                c.peak = Pressure::Critical;
            }
            c.last_hot = t;
            line
        } else {
            line.or_else(|| self.close(t, None))
        }
    }

    /// Each process list a pass read: an app of the owner's that is gone since the last list is a hand step.
    pub fn saw_processes(&mut self, list: &[Seen]) {
        let Some(c) = &mut self.cur else { return };
        let mut quit = Vec::new();
        c.apps.retain(|app| {
            let alive = list
                .iter()
                .any(|p| p.pid == app.pid && p.start_key == app.start_key);
            if !alive {
                quit.push(format!("quit {} ({} MB)", app.name, app.mb));
            }
            alive
        });
        c.hand_steps.extend(quit);
        for p in list {
            if c.apps.iter().any(|a| a.pid == p.pid) {
                continue;
            }
            if let Some(name) = app_quit(&p.command, &self.home) {
                c.apps.push(App {
                    pid: p.pid,
                    start_key: p.start_key.clone(),
                    name,
                    mb: (p.rss_kb as f64 / 1024.0).round() as u64,
                });
            }
        }
    }

    /// What one pass tried.
    pub fn tried(&mut self, a: &Tried) {
        let Some(c) = &mut self.cur else { return };
        let t = &mut c.tried;
        if a.folders.is_some() || a.folder_candidates.is_some() {
            t.folders += a.folders.unwrap_or(0);
            t.folder_candidates = t.folder_candidates.max(a.folder_candidates.unwrap_or(0));
            return;
        }
        t.passes += 1;
        t.processes = t.processes.max(a.processes.unwrap_or(0));
        t.candidates = t.candidates.max(a.candidates);
        t.acted += a.acted;
        t.named += a.named;
        for k in &a.kept {
            match t.kept.iter_mut().find(|(name, _)| name == k) {
                Some((_, n)) => *n += 1,
                None => t.kept.push((k.clone(), 1)),
            }
        }
    }

    /// Memory the engine freed by ending a process, in MB.
    pub fn freed(&mut self, mb: f64) {
        if let (Some(c), true) = (&mut self.cur, mb.is_finite()) {
            c.freed_mb += mb;
        }
    }

    /// True when a spell has lasted `ms` or longer.
    pub fn longer_than(&self, now: i64, ms: i64) -> bool {
        let open = self.cur.as_ref().or(self
            .carried
            .as_ref()
            .filter(|c| now - c.last_hot <= CARRY_MS));
        open.is_some_and(|c| now - c.start >= ms)
    }

    /// The text of an open spell for the next engine (`spell.json` of Node), or `None` when no spell is open.
    /// It was hot up to `now`.
    pub fn carry_json(&self, now: i64) -> Option<String> {
        let c = self.cur.as_ref()?;
        let t = &c.tried;
        let mut kept = Obj::new();
        for (k, n) in &t.kept {
            kept = kept.int(k, *n as i64);
        }
        let tried = Obj::new()
            .int("passes", t.passes as i64)
            .int("processes", t.processes as i64)
            .int("candidates", t.candidates as i64)
            .int("acted", t.acted as i64)
            .int("named", t.named as i64)
            .int("folders", t.folders as i64)
            .int("folderCandidates", t.folder_candidates as i64)
            .raw("kept", &kept.build())
            .build();
        Some(
            Obj::new()
                .int("start", c.start)
                .str("peak", c.peak.name())
                .opt_num("freedMb", Some(c.freed_mb))
                .strs("handSteps", &c.hand_steps)
                .raw("tried", &tried)
                .int("lastHot", now)
                .build(),
        )
    }

    /// Takes the text a stopped engine left. A text that is not a spell is ignored; the spell ends at its next
    /// reading (`update`), at the last time it was hot when that is cool or too long ago.
    pub fn carry_in(&mut self, text: &str) {
        self.carried = parse(text).and_then(|j| {
            let num = |j: &Json, k: &str| j.get(k).and_then(Json::as_f64);
            let peak = match j.get("peak")?.as_str()? {
                "warn" => Pressure::Warn,
                "critical" => Pressure::Critical,
                _ => return None,
            };
            let t = j.get("tried");
            let n = |k: &str| t.and_then(|t| num(t, k)).unwrap_or(0.0) as u64;
            let kept = match t.and_then(|t| t.get("kept")) {
                Some(Json::Obj(o)) => o
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_f64()? as u64)))
                    .collect(),
                _ => Vec::new(),
            };
            let hand_steps = match j.get("handSteps") {
                Some(Json::Arr(a)) => a
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            Some(Open {
                start: num(&j, "start")? as i64,
                peak,
                freed_mb: num(&j, "freedMb").unwrap_or(0.0),
                hand_steps,
                tried: Totals {
                    passes: n("passes"),
                    processes: n("processes"),
                    candidates: n("candidates"),
                    acted: n("acted"),
                    named: n("named"),
                    folders: n("folders"),
                    folder_candidates: n("folderCandidates"),
                    kept,
                },
                apps: Vec::new(),
                last_hot: num(&j, "lastHot")? as i64,
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_a_main_program_in_an_applications_folder_not_a_helper_or_a_headless_start() {
        let home = "/data/demo";
        assert_eq!(
            app_quit(
                "/Applications/Notes Demo.app/Contents/MacOS/Notes Demo",
                home
            )
            .as_deref(),
            Some("Notes Demo")
        );
        assert_eq!(
            app_quit("/System/Applications/Mail.app/Contents/MacOS/Mail", home).as_deref(),
            Some("Mail")
        );
        assert_eq!(
            app_quit(
                "/data/demo/Applications/Tools/Pad.app/Contents/MacOS/Pad -x",
                home
            )
            .as_deref(),
            Some("Pad")
        );
        assert_eq!(
            app_quit(
                "/Applications/A.app/Contents/Frameworks/B.app/Contents/MacOS/B",
                home
            ),
            None
        );
        assert_eq!(
            app_quit("/Applications/A.app/Contents/MacOS/A --headless", home),
            None
        );
        assert_eq!(
            app_quit("/Applications/A.app/Contents/MacOS/A --headless=new", home),
            None
        );
        assert_eq!(
            app_quit("/Applications/A.app/Contents/MacOS/A --headlessly", home).as_deref(),
            Some("A")
        );
        assert_eq!(app_quit("/usr/bin/tool", home), None);
        assert_eq!(app_quit("/Applications/A.app/Contents/MacOS", home), None);
    }

    #[test]
    fn a_spell_that_freed_nothing_says_why() {
        let mut s = MemorySpells::new("/h");
        assert_eq!(s.update(0, Some(Pressure::Warn)), None);
        assert!(
            s.longer_than(PAUSE_AFTER_MS, PAUSE_AFTER_MS) && !s.longer_than(1000, PAUSE_AFTER_MS)
        );
        let line = s.update(61_000, Some(Pressure::Normal)).unwrap();
        assert!(
            line.contains("\"sec\":61") && line.contains("no process list was read in the spell"),
            "{line}"
        );
        assert_eq!(s.update(62_000, Some(Pressure::Normal)), None);
        assert_eq!(s.update(63_000, None), None);
    }

    #[test]
    fn the_most_kept_reasons_come_first_and_ties_keep_their_order() {
        let mut s = MemorySpells::new("/h");
        s.update(0, Some(Pressure::Critical));
        let kept = |k: &[&str]| Tried {
            processes: Some(10),
            kept: k.iter().map(|x| x.to_string()).collect(),
            ..Tried::default()
        };
        s.tried(&kept(&["a", "b", "c", "d"]));
        s.tried(&kept(&["d", "c"]));
        let line = s.update(1000, Some(Pressure::Normal)).unwrap();
        assert!(line.contains("kept: c (2); d (2); a (1)"), "{line}");
        assert!(line.contains("\"peak\":\"critical\""));
    }

    #[test]
    fn an_open_spell_carries_over_and_goes_on_or_ends_cut_at_its_last_hot_time() {
        let mut a = MemorySpells::new("/h");
        a.update(0, Some(Pressure::Warn));
        a.update(30_000, Some(Pressure::Critical));
        a.tried(&Tried {
            processes: Some(9),
            kept: vec!["x".into()],
            ..Tried::default()
        });
        let text = a.carry_json(60_000).unwrap();
        assert!(MemorySpells::new("/h").carry_json(0).is_none());

        // Still hot soon after: the spell goes on from its first start and ends as one spell.
        let mut b = MemorySpells::new("/h");
        b.carry_in(&text);
        assert!(b.longer_than(70_000, 60_000));
        assert_eq!(b.update(70_000, Some(Pressure::Warn)), None);
        let line = b.update(100_000, Some(Pressure::Normal)).unwrap();
        assert!(
            line.contains("\"sec\":100")
                && line.contains("\"peak\":\"critical\"")
                && line.contains("\"passes\":1")
                && !line.contains("cut"),
            "{line}"
        );

        // Cool at the next start: it ends at the last hot time, cut.
        let mut c = MemorySpells::new("/h");
        c.carry_in(&text);
        let line = c.update(500_000, Some(Pressure::Normal)).unwrap();
        assert!(
            line.contains("\"end\":\"1970-01-01T00:01:00.000Z\"")
                && line.contains("\"sec\":60")
                && line.ends_with("\"cut\":\"engine stopped\"}}"),
            "{line}"
        );

        // Hot, but more than ten minutes after the last hot time: cut, then a new spell opens.
        let mut d = MemorySpells::new("/h");
        d.carry_in(&text);
        assert!(!d.longer_than(60_000 + CARRY_MS + 1, 1));
        let line = d.update(700_000, Some(Pressure::Warn)).unwrap();
        assert!(line.contains("engine stopped"), "{line}");
        assert!(d.longer_than(701_000, 1000) && !d.longer_than(701_000, 5000));

        // Text that is no spell is ignored.
        let mut e = MemorySpells::new("/h");
        e.carry_in("{\"start\":1}");
        assert_eq!(e.update(5, Some(Pressure::Normal)), None);
    }
}
