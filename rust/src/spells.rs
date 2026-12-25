//! The memory-spell line (`src/spells.mjs`). A spell starts when the memory pressure level reaches warn or critical
//! and ends when it is back to normal; at its end one line goes to the log with the peak level, the memory freed, the
//! hand steps (an app of the owner's that quit) and what the spell's passes tried.
//!
//! Preview difference: Node keeps an open spell in `spell.json` across an engine restart. This build writes no file,
//! so a spell open at a stop is lost; nothing else differs.

use crate::log::{iso, Obj};
use crate::readings::Pressure;

/// The marks of a spell: `SPELL` of `src/spells.mjs`, in milliseconds.
pub const PAUSE_AFTER_MS: i64 = 2 * 60_000;
pub const END_WITHIN_MS: i64 = 5 * 60_000;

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
}

/// The name of the owner's app whose main program is `command` (not a helper inside it, not started headless).
pub fn app_quit(command: &str, home: &str) -> Option<String> {
    // `\s--headless(?:=|\s|$)`: the flag after white space, then the end, an `=` or white space.
    let headless = command.match_indices("--headless").any(|(i, flag)| {
        command[..i].ends_with(char::is_whitespace)
            && command[i + flag.len()..]
                .chars()
                .next()
                .is_none_or(|c| c == '=' || c.is_whitespace())
    });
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
    home: String,
}

impl MemorySpells {
    /// `home` is the home folder, where an owner's own `Applications` folder may be.
    pub fn new(home: &str) -> MemorySpells {
        MemorySpells {
            cur: None,
            home: home.to_string(),
        }
    }

    fn close(&mut self, end: i64) -> Option<String> {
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
            .raw("tried", &did);
        if freed == 0.0 {
            spell = spell.str("why", &why_none(t));
        }
        Some(Obj::new().raw("memorySpell", &spell.build()).build())
    }

    /// Each second's reading (`None` when unknown); gives the `memorySpell` line when a spell ends.
    pub fn update(&mut self, t: i64, pressure: Option<Pressure>) -> Option<String> {
        let pressure = pressure?;
        if pressure.is_hot() {
            let c = self.cur.get_or_insert_with(|| Open {
                start: t,
                peak: pressure,
                freed_mb: 0.0,
                hand_steps: Vec::new(),
                tried: Totals::default(),
                apps: Vec::new(),
            });
            if pressure == Pressure::Critical {
                c.peak = Pressure::Critical;
            }
            None
        } else {
            self.close(t)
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
        self.cur.as_ref().is_some_and(|c| now - c.start >= ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_a_main_program_in_an_applications_folder_not_a_helper_or_a_headless_start() {
        let home = "/home/demo";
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
                "/home/demo/Applications/Tools/Pad.app/Contents/MacOS/Pad -x",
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
}
