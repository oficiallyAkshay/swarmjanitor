//! The watch: the one-second step of the fast loop (`tick` of `createEngine` in `src/engine.mjs`) and the cpu spell
//! line (`cpuSpells` in `src/heat.mjs`). From each reading it decides whether the Mac is hot or cool, which fast pass
//! to start and which lines to log, the same as Node does for the same readings (`test/cases/heat/readings.json`).
//!
//! It only decides and describes. The preview logs the verdict lines; it never writes the verdict or status file,
//! and it acts on no process.

use crate::log::Obj;
use crate::readings::Pressure;

/// The marks of the watch: `MARKS` of `src/engine.mjs`.
#[derive(Debug, Clone, Copy)]
pub struct Marks {
    pub cpu_hot_pct: f64,
    pub cpu_hot_ms: i64,
    pub procs_every_ms: i64,
    pub mem_procs_every_ms: i64,
    pub verdict_every_ms: i64,
    pub cool_log_hold_ms: i64,
}

impl Default for Marks {
    fn default() -> Self {
        Marks {
            cpu_hot_pct: 80.0,
            cpu_hot_ms: 60_000,
            procs_every_ms: 30_000,
            mem_procs_every_ms: 5_000,
            verdict_every_ms: 10_000,
            cool_log_hold_ms: 60_000,
        }
    }
}

/// One second's reading; `None` where unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub pressure: Option<Pressure>,
    pub cpu_pct: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heat {
    Hot,
    Cool,
}

impl Heat {
    pub fn name(self) -> &'static str {
        match self {
            Heat::Hot => "hot",
            Heat::Cool => "cool",
        }
    }
}

/// What one tick decides.
#[derive(Debug, Default, PartialEq)]
pub struct Tick {
    /// The reason of the fast pass to start now: "memory", "cpu", "memory-hot" or "every-30s".
    pub fast: Option<&'static str>,
    /// Log lines, as JSON objects without the time.
    pub lines: Vec<String>,
    /// The verdict to hand to a reader: at the first tick, at each change and every `verdict_every_ms`.
    pub report: Option<Heat>,
}

/// The watch's state between ticks.
#[derive(Debug)]
pub struct Watch {
    marks: Marks,
    mem_hot: bool,
    cpu_hot: bool,
    cpu_over_since: Option<i64>,
    last_procs_at: Option<i64>,
    verdict: Option<Heat>,
    last_verdict_at: Option<i64>,
    /// The cool line, held until the Mac has stayed cool for `cool_log_hold_ms`: when it was set and the line.
    cool_line: Option<(i64, String)>,
}

fn verdict_line(verdict: Heat, was: Option<Heat>, r: &Reading) -> String {
    Obj::new()
        .str("verdict", verdict.name())
        .opt_str("was", was.map(Heat::name))
        .opt_str("memory", r.pressure.map(Pressure::name))
        .opt_num("cpuPct", r.cpu_pct)
        .build()
}

impl Watch {
    pub fn new(marks: Marks) -> Watch {
        Watch {
            marks,
            mem_hot: false,
            cpu_hot: false,
            cpu_over_since: None,
            last_procs_at: None,
            verdict: None,
            last_verdict_at: None,
            cool_line: None,
        }
    }

    /// Memory has been at warn or critical in the last tick.
    pub fn mem_hot(&self) -> bool {
        self.mem_hot
    }

    /// CPU has stayed over the mark for a minute in the last tick.
    pub fn cpu_hot(&self) -> bool {
        self.cpu_hot
    }

    /// When CPU went over the mark, while it is over.
    pub fn cpu_over_since(&self) -> Option<i64> {
        self.cpu_over_since
    }

    /// The step of one second at `t` (milliseconds). A fast pass is taken as finished before the next tick.
    pub fn tick(&mut self, t: i64, r: &Reading) -> Tick {
        let m = self.marks;
        let mut out = Tick::default();
        let mem_hot = r.pressure.is_some_and(Pressure::is_hot);
        let cpu_over = r.cpu_pct.is_some_and(|c| c > m.cpu_hot_pct);
        self.cpu_over_since = if cpu_over {
            Some(self.cpu_over_since.unwrap_or(t))
        } else {
            None
        };
        let cpu_hot = self
            .cpu_over_since
            .is_some_and(|since| t - since >= m.cpu_hot_ms);
        let since_procs = self.last_procs_at.map_or(i64::MAX, |at| t - at);

        out.fast = if mem_hot && !self.mem_hot {
            Some("memory")
        } else if cpu_hot && !self.cpu_hot {
            Some("cpu")
        } else if mem_hot && since_procs >= m.mem_procs_every_ms {
            Some("memory-hot")
        } else if since_procs >= m.procs_every_ms {
            Some("every-30s")
        } else {
            None
        };
        if out.fast.is_some() {
            self.last_procs_at = Some(t);
        }
        self.mem_hot = mem_hot;
        self.cpu_hot = cpu_hot;

        let verdict = if mem_hot || cpu_hot {
            Heat::Hot
        } else {
            Heat::Cool
        };
        if verdict == Heat::Cool
            && self
                .cool_line
                .as_ref()
                .is_some_and(|(at, _)| t - at >= m.cool_log_hold_ms)
        {
            out.lines
                .extend(self.cool_line.take().map(|(_, line)| line));
        }
        let due = self
            .last_verdict_at
            .is_none_or(|at| t - at >= m.verdict_every_ms);
        if Some(verdict) != self.verdict || due {
            if verdict == Heat::Cool && self.verdict == Some(Heat::Hot) {
                self.cool_line = Some((t, verdict_line(verdict, Some(Heat::Hot), r)));
            } else if verdict == Heat::Hot && self.cool_line.is_some() {
                self.cool_line = None;
            } else if Some(verdict) != self.verdict {
                out.lines.push(verdict_line(verdict, self.verdict, r));
            }
            self.verdict = Some(verdict);
            self.last_verdict_at = Some(t);
            out.report = Some(verdict);
        }
        out
    }
}

/// The cpu spell line: a spell starts when CPU has stayed over the mark for a minute and ends at the first reading
/// back under; the line says when CPU went over, the names slowed and paused in it and the hand step asked.
#[derive(Debug, Default)]
pub struct CpuSpells {
    spell: Option<CpuSpell>,
}

#[derive(Debug)]
struct CpuSpell {
    start: i64,
    slowed: Vec<String>,
    paused: Vec<String>,
    hand_step: Option<String>,
}

impl CpuSpells {
    /// Once a second with the watch's CPU state; gives the `cpuSpell` line when a spell ends.
    pub fn tick(&mut self, now: i64, hot: bool, since: Option<i64>) -> Option<String> {
        if hot && self.spell.is_none() {
            self.spell = Some(CpuSpell {
                start: since.unwrap_or(now),
                slowed: Vec::new(),
                paused: Vec::new(),
                hand_step: None,
            });
            None
        } else if !hot {
            let s = self.spell.take()?;
            let inner = Obj::new()
                .str("start", &crate::log::iso(s.start))
                .str("end", &crate::log::iso(now))
                .int("lengthMs", now - s.start)
                .strs("slowed", &s.slowed)
                .strs("paused", &s.paused)
                .opt_str("handStep", s.hand_step.as_deref())
                .build();
            Some(Obj::new().raw("cpuSpell", &inner).build())
        } else {
            None
        }
    }

    /// A process was slowed (`pause` false) or paused (`pause` true) in the spell; `name` is `label (pid)`.
    pub fn acted(&mut self, pause: bool, name: &str) {
        if let Some(s) = &mut self.spell {
            let list = if pause { &mut s.paused } else { &mut s.slowed };
            if !list.iter().any(|n| n == name) {
                list.push(name.to_string());
            }
        }
    }

    /// A person is asked to act; the first one in the spell is kept.
    pub fn hand_step(&mut self, what: &str) {
        if let Some(s) = &mut self.spell {
            s.hand_step.get_or_insert_with(|| what.to_string());
        }
    }

    /// When the spell in progress started.
    pub fn since(&self) -> Option<i64> {
        self.spell.as_ref().map(|s| s.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(w: &mut Watch, t_s: i64, p: Option<Pressure>, c: Option<f64>) -> Tick {
        w.tick(
            t_s * 1000,
            &Reading {
                pressure: p,
                cpu_pct: c,
            },
        )
    }

    #[test]
    fn a_reading_over_the_mark_is_hot_after_a_full_minute_and_not_before() {
        let mut w = Watch::new(Marks::default());
        for s in 0..59 {
            at(&mut w, s, None, Some(90.0));
            assert!(!w.cpu_hot(), "second {s}");
        }
        at(&mut w, 60, None, Some(90.0));
        assert!(w.cpu_hot());
        assert_eq!(w.cpu_over_since(), Some(0));
        at(&mut w, 61, None, Some(80.0));
        assert!(!w.cpu_hot() && w.cpu_over_since().is_none());
    }

    #[test]
    fn memory_at_warn_is_hot_at_once_and_starts_the_memory_pass() {
        let mut w = Watch::new(Marks::default());
        assert_eq!(
            at(&mut w, 0, Some(Pressure::Normal), None).fast,
            Some("every-30s")
        );
        let t = at(&mut w, 1, Some(Pressure::Warn), None);
        assert_eq!(t.fast, Some("memory"));
        assert_eq!(t.report, Some(Heat::Hot));
        assert_eq!(at(&mut w, 2, Some(Pressure::Warn), None).fast, None);
        assert_eq!(
            at(&mut w, 6, Some(Pressure::Critical), None).fast,
            Some("memory-hot")
        );
    }

    #[test]
    fn a_hot_time_that_cools_for_under_a_minute_has_no_cool_line() {
        let mut w = Watch::new(Marks::default());
        let first = at(&mut w, 0, Some(Pressure::Warn), None);
        assert_eq!(first.lines.len(), 1);
        assert_eq!(at(&mut w, 1, Some(Pressure::Normal), None).lines.len(), 0);
        at(&mut w, 30, Some(Pressure::Warn), None);
        assert!(at(&mut w, 31, Some(Pressure::Normal), None)
            .lines
            .is_empty());
        let cool = at(&mut w, 92, Some(Pressure::Normal), None);
        assert_eq!(cool.lines.len(), 1);
        assert!(cool.lines[0].contains("\"verdict\":\"cool\""));
    }

    #[test]
    fn a_cpu_spell_ends_at_the_first_reading_under_and_names_who_was_slowed() {
        let mut s = CpuSpells::default();
        assert_eq!(s.tick(1000, false, None), None);
        assert_eq!(s.tick(61_000, true, Some(1000)), None);
        s.acted(false, "build (7)");
        s.acted(false, "build (7)");
        s.acted(true, "test (8)");
        s.hand_step("alert: hot");
        s.hand_step("second");
        assert_eq!(s.since(), Some(1000));
        assert_eq!(s.tick(62_000, true, Some(1000)), None);
        let line = s.tick(70_000, false, None).unwrap();
        assert!(
            line.contains("\"lengthMs\":69000")
                && line.contains("\"slowed\":[\"build (7)\"]")
                && line.contains("\"handStep\":\"alert: hot\""),
            "{line}"
        );
        assert_eq!(s.since(), None);
    }
}
