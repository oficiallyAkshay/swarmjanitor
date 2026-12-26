//! The plan of `src/fseventsd.mjs`, as a preview: what the guard would do with one reading of fseventsd's memory. It
//! saves no log line and restarts nothing: it names each act, and the loop logs the name.

/// The marks of the guard (`GUARD_MARKS` of `guards.mjs`).
#[derive(Clone, Debug)]
pub struct Cfg {
    pub restart: bool,
    pub restart_mb: f64,
    pub log_mb: f64,
    pub min_gap_sec: i64,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            restart: true,
            restart_mb: 200.0,
            log_mb: 100.0,
            min_gap_sec: 3600,
        }
    }
}

/// What the one judge says about ending fseventsd: a restart goes only on `Remove`.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Remove,
    Keep,
    /// The judge could not answer: the restart is stopped.
    Unanswered,
}

#[derive(Debug)]
pub struct Fseventsd {
    cfg: Cfg,
    saved: bool,
    last_restart_at: Option<i64>,
    mb: Option<f64>,
}

impl Fseventsd {
    pub fn new(cfg: Cfg, last_restart_at: Option<i64>) -> Self {
        Fseventsd {
            cfg,
            saved: false,
            last_restart_at,
            mb: None,
        }
    }

    /// fseventsd's memory in MB from the last reading, or `None`.
    pub fn mb(&self) -> Option<f64> {
        self.mb
    }

    /// One reading (`None` when fseventsd is not listed or the reading failed). The acts it would take, in order:
    /// `save-log` first, then `restart-app` (the Mac app's helper), `restart-legacy` (no app) or `kept`.
    pub fn sample(
        &mut self,
        v: Option<f64>,
        now: i64,
        app: bool,
        verdict: &Verdict,
    ) -> Vec<String> {
        self.mb = v;
        let Some(v) = v else {
            return Vec::new();
        };
        let save = v >= self.cfg.log_mb && !self.saved;
        if v < self.cfg.log_mb {
            self.saved = false;
        }
        let due = self.cfg.restart
            && v >= self.cfg.restart_mb
            && self
                .last_restart_at
                .is_none_or(|at| now - at >= self.cfg.min_gap_sec * 1000);
        if due {
            self.last_restart_at = Some(now);
        }
        let mut acts = Vec::new();
        if save {
            self.saved = true;
            acts.push("save-log".to_string());
        }
        if due {
            acts.push(
                match (verdict, app) {
                    (Verdict::Remove, true) => "restart-app",
                    (Verdict::Remove, false) => "restart-legacy",
                    _ => "kept",
                }
                .to_string(),
            );
        }
        acts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_over_the_mark_saves_then_restarts_once_inside_the_gap() {
        let mut f = Fseventsd::new(Cfg::default(), None);
        assert_eq!(
            f.sample(Some(250.0), 1_000, true, &Verdict::Remove),
            ["save-log", "restart-app"]
        );
        assert!(f
            .sample(Some(250.0), 2_000, true, &Verdict::Remove)
            .is_empty());
        assert_eq!(
            f.sample(Some(250.0), 3_700_000, false, &Verdict::Remove),
            ["restart-legacy"]
        );
        assert!(f.sample(None, 3_800_000, true, &Verdict::Remove).is_empty());
        assert_eq!(f.mb(), None);
    }
}
