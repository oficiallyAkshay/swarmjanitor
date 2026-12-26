//! The plan of `src/guards.mjs`, as a preview: the standing guards beside the loops, ticked by the one-second watch.
//! Each tick names the acts the Node guards would take (`fseventsd:save-log`, `services:off`, `spotlight:check`, ...)
//! and takes none: it changes no service and no Spotlight setting, ends no process and writes no file.

use crate::fseventsd::{Cfg, Fseventsd, Verdict};
use crate::services::{self, Reading, Settings};

/// `GUARD_MARKS` of `guards.mjs`.
#[derive(Clone, Debug)]
pub struct Marks {
    pub read_every_ms: i64,
    pub calm_every_ms: i64,
    pub fseventsd_calm_mb: f64,
    pub spotlight_every_ms: i64,
    pub spotlight_first_ms: i64,
    pub fseventsd_restart_mb: f64,
    pub fseventsd_log_mb: f64,
    pub fseventsd_restart_min_gap_sec: i64,
    pub fseventsd_pause_max_ms: i64,
}

impl Default for Marks {
    fn default() -> Self {
        Marks {
            read_every_ms: 60_000,
            calm_every_ms: 5 * 60_000,
            fseventsd_calm_mb: 50.0,
            spotlight_every_ms: 6 * 60 * 60_000,
            spotlight_first_ms: 60_000,
            fseventsd_restart_mb: 200.0,
            fseventsd_log_mb: 100.0,
            fseventsd_restart_min_gap_sec: 3600,
            fseventsd_pause_max_ms: 30 * 60_000,
        }
    }
}

/// What the Node engine's files and the Mac hold at this tick: read by the caller, never changed here.
pub struct World<'a> {
    pub reading: Reading<'a>,
    pub settings: &'a Settings,
    pub record_present: bool,
    pub app: bool,
    pub verdict: Verdict,
}

pub struct Guards {
    marks: Marks,
    fseventsd: Fseventsd,
    services: services::Guard,
    last_fseventsd: Option<i64>,
    last_spotlight: i64,
    ran: bool,
    over_since: Option<i64>,
    gave_up: bool,
    phase_ms: i64,
}

impl Guards {
    /// `spotlight_at` is when the last engine's check began (`None` when unknown); `record_present` whether a
    /// services record is on disk at the start.
    pub fn new(
        now: i64,
        marks: Marks,
        spotlight_at: Option<i64>,
        record_present: bool,
        phase_ms: i64,
    ) -> Self {
        let first = now - marks.spotlight_every_ms + marks.spotlight_first_ms;
        let last_spotlight = match spotlight_at {
            Some(at) if at <= now => first.max(at),
            _ => first,
        };
        let cfg = Cfg {
            restart: true,
            restart_mb: marks.fseventsd_restart_mb,
            log_mb: marks.fseventsd_log_mb,
            min_gap_sec: marks.fseventsd_restart_min_gap_sec,
        };
        Guards {
            marks,
            fseventsd: Fseventsd::new(cfg, None),
            services: services::Guard::new(record_present),
            last_fseventsd: None,
            last_spotlight,
            ran: false,
            over_since: None,
            gave_up: false,
            phase_ms,
        }
    }

    fn read_gap(&self) -> i64 {
        match self.fseventsd.mb() {
            Some(mb) if mb < self.marks.fseventsd_calm_mb => self.marks.calm_every_ms,
            _ => self.marks.read_every_ms,
        }
    }

    /// One tick. `mb` gives fseventsd's memory and is asked only when a reading is due. The acts, in order.
    pub fn tick(
        &mut self,
        t: i64,
        world: &World,
        mb: &mut dyn FnMut() -> Option<f64>,
    ) -> Vec<String> {
        let mut acts = Vec::new();
        if let Some(sw) =
            self.services
                .tick(t, &world.reading, world.settings, world.record_present)
        {
            acts.push(format!("services:{}", sw.name()));
        }
        if self.last_fseventsd.is_none_or(|l| t - l >= self.read_gap()) {
            self.last_fseventsd = Some(t);
            let v = mb();
            acts.extend(
                self.fseventsd
                    .sample(v, t, world.app, &world.verdict)
                    .into_iter()
                    .map(|a| format!("fseventsd:{a}")),
            );
        }
        if t - self.last_spotlight >= self.marks.spotlight_every_ms
            && (!self.ran || crate::canary::in_phase(t, self.phase_ms))
        {
            self.ran = true;
            self.last_spotlight = t;
            acts.push("spotlight:check".to_string());
        }
        acts
    }

    /// True while fseventsd stays over its mark, for at most `fseventsd_pause_max_ms` in a row: the slow loop's
    /// deletes pause.
    pub fn deletes_paused(&mut self, now: i64) -> bool {
        match self.fseventsd.mb() {
            Some(mb) if mb > self.marks.fseventsd_restart_mb => {
                let since = *self.over_since.get_or_insert(now);
                if now - since < self.marks.fseventsd_pause_max_ms {
                    return true;
                }
                self.gave_up = true;
                false
            }
            _ => {
                self.over_since = None;
                self.gave_up = false;
                false
            }
        }
    }

    /// Whether the guard gave up waiting for fseventsd to settle (Node logs it once).
    pub fn gave_up(&self) -> bool {
        self.gave_up
    }
}

/// The log line for one act the guards would take in preview: it says what would be done, and nothing is done.
pub fn preview_line(act: &str) -> String {
    let (guard, what) = act.split_once(':').unwrap_or(("guard", act));
    let mut out = String::from("{\"guard\":");
    crate::log::json_string(guard, &mut out);
    out.push_str(",\"preview\":true,\"would\":");
    crate::log::json_string(what, &mut out);
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_line_names_the_guard_and_the_act_it_would_take() {
        assert_eq!(
            preview_line("services:off"),
            "{\"guard\":\"services\",\"preview\":true,\"would\":\"off\"}"
        );
    }
}
