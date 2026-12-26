//! The plan of `src/services.mjs`, as a preview: when the guard would switch the unused Apple services off, pause or
//! slow the busy ones, and restore them; and the acts of each switch, in order. It runs no program, sends no signal
//! and writes no record: the record is the Node engine's, read by the caller and given here.

use std::collections::{HashMap, HashSet};

use crate::jsonv::{self, Value};

/// `SERVICE_MARKS` of `services.mjs`.
#[derive(Clone, Debug)]
pub struct Marks {
    pub act_cpu_pct: f64,
    pub act_cpu_ms: i64,
    pub cool_ms: i64,
    pub min_gap_ms: i64,
    pub reapply_every_ms: i64,
    pub busy_cpu_pct: f64,
}

impl Default for Marks {
    fn default() -> Self {
        Marks {
            act_cpu_pct: 65.0,
            act_cpu_ms: 30_000,
            cool_ms: 5 * 60_000,
            min_gap_ms: 5 * 60_000,
            reapply_every_ms: 30_000,
            busy_cpu_pct: 5.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Off,
    Pause,
    Slow,
}

#[derive(Clone, Debug)]
pub struct Svc {
    pub label: &'static str,
    pub how: How,
    pub system: bool,
    pub contacts: bool,
}

const fn s(label: &'static str, how: How) -> Svc {
    Svc {
        label,
        how,
        system: false,
        contacts: false,
    }
}
const fn contacts(label: &'static str, how: How) -> Svc {
    Svc {
        label,
        how,
        system: false,
        contacts: true,
    }
}
const fn daemon(label: &'static str, how: How) -> Svc {
    Svc {
        label,
        how,
        system: true,
        contacts: false,
    }
}

use How::{Off, Pause, Slow};

/// The services, as `SERVICES` of `services.mjs` lists them, in the same order.
pub const SERVICES: &[Svc] = &[
    s("com.apple.Siri.agent", Off),
    s("com.apple.assistant_service", Off),
    s("com.apple.siriappintentsd", Off),
    s("com.apple.SiriTTSTrainingAgent", Off),
    s("com.apple.assistant_cdmd", Slow),
    s("com.apple.siriinferenced", Slow),
    s("com.apple.siriknowledged", Pause),
    s("com.apple.knowledge-agent", Pause),
    s("com.apple.intelligencecontextd", Off),
    s("com.apple.intelligencetasksd", Off),
    s("com.apple.mlruntimed", Off),
    s("com.apple.textunderstandingd", Off),
    s("com.apple.visualintelligenced", Off),
    s("com.apple.callintelligenced", Off),
    s("com.apple.intelligenceplatformd", Slow),
    s("com.apple.mlhostd", Pause),
    s("com.apple.photoanalysisd", Pause),
    s("com.apple.mediaanalysisd", Pause),
    s("com.apple.spotlightknowledged.updater", Pause),
    s("com.apple.parsecd", Slow),
    s("com.apple.suggestd", Slow),
    s("com.apple.duetexpertd", Slow),
    contacts("com.apple.contactsd", Off),
    contacts("com.apple.contacts.postersyncd", Off),
    contacts("com.apple.contacts.donation-agent", Pause),
    s("com.apple.gamed", Off),
    s("com.apple.newsd", Off),
    s("com.apple.navd", Off),
    s("com.apple.ndoagent", Off),
    s("com.apple.weatherd", Pause),
    s("com.apple.tipsd", Pause),
    s("com.apple.helpd", Pause),
    s("com.apple.familycircled", Pause),
    s("com.apple.followupd", Pause),
    s("com.apple.ap.adprivacyd", Pause),
    s("com.apple.ap.promotedcontentd", Pause),
    s("com.apple.geoanalyticsd", Pause),
    daemon("com.apple.SubmitDiagInfo", Off),
    daemon("com.apple.analyticsd", Pause),
    daemon("com.apple.contextstored", Pause),
];

#[derive(Clone, Debug)]
pub struct Settings {
    pub on: bool,
    pub contacts_off: bool,
    pub keep: Vec<String>,
    pub marks: Marks,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: true,
            contacts_off: false,
            keep: Vec::new(),
            marks: Marks::default(),
        }
    }
}

/// `serviceSettings`: the text of `services.json`, or the defaults. `env_off` is `SWARMJANITOR_SERVICES=off`.
pub fn settings(text: Option<&str>, env_off: bool) -> Settings {
    let mut out = Settings::default();
    let parsed = text.and_then(jsonv::parse);
    let v = parsed.as_ref();
    out.on = !env_off && v.and_then(|v| v.get("on")).and_then(Value::bool) != Some(false);
    out.contacts_off = v.and_then(|v| v.get("contactsOff")).and_then(Value::bool) == Some(true);
    if let Some(Value::Arr(keep)) = v.and_then(|v| v.get("keep")) {
        out.keep = keep
            .iter()
            .filter_map(|k| k.str().map(String::from))
            .collect();
    }
    let mark = |name: &str| {
        v.and_then(|v| v.get("marks"))
            .and_then(|m| m.get(name))
            .and_then(Value::num)
            .filter(|n| *n >= 0.0)
    };
    let m = &mut out.marks;
    m.act_cpu_pct = mark("actCpuPct").unwrap_or(m.act_cpu_pct);
    m.act_cpu_ms = mark("actCpuMs").map_or(m.act_cpu_ms, |n| n as i64);
    m.cool_ms = mark("coolMs").map_or(m.cool_ms, |n| n as i64);
    m.min_gap_ms = mark("minGapMs").map_or(m.min_gap_ms, |n| n as i64);
    m.reapply_every_ms = mark("reapplyEveryMs").map_or(m.reapply_every_ms, |n| n as i64);
    m.busy_cpu_pct = mark("busyCpuPct").unwrap_or(m.busy_cpu_pct);
    out
}

/// The services this Mac switches: the list less contacts (unless `contacts_off`) and less every label in `keep`.
pub fn service_list(settings: &Settings) -> Vec<&'static Svc> {
    SERVICES
        .iter()
        .filter(|x| {
            (settings.contacts_off || !x.contacts) && !settings.keep.iter().any(|k| k == x.label)
        })
        .collect()
}

/// The running pids by label in `launchctl list` output (`parseJobs` of `launchd.mjs`).
pub fn parse_jobs(text: &str) -> HashMap<String, i32> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let mut w = line.split('\t');
        if let (Some(pid), Some(_), Some(label)) = (w.next(), w.next(), w.next()) {
            if let Ok(pid) = pid.trim().parse::<i32>() {
                if pid > 0 {
                    out.insert(label.trim().to_string(), pid);
                }
            }
        }
    }
    out
}

/// What the one judge lets the guard do to a service: only a service of the list, never one it keeps.
pub type Allowed<'a> = &'a dyn Fn(&Svc, Option<i32>) -> bool;

fn hold(
    acts: &mut Vec<String>,
    s: &Svc,
    how: How,
    pid: i32,
    allowed: Allowed,
    held: &mut HashSet<(String, i32)>,
) {
    if held.contains(&(s.label.to_string(), pid)) || !allowed(s, Some(pid)) {
        return;
    }
    held.insert((s.label.to_string(), pid));
    acts.push(format!(
        "{}:{}",
        if how == Slow { "slow" } else { "pause" },
        s.label
    ));
}

/// The acts of `switchOff`, in order: `off:` (switch off for good), `end:`, `pause:`, `slow:` and `helper-off:N`.
/// `disable_ok` says whether macOS lets a service stay off; `app` whether the Mac app is installed.
pub fn plan_off(
    list: &[&Svc],
    pids: &HashMap<String, i32>,
    busy: &HashSet<i32>,
    allowed: Allowed,
    disable_ok: &dyn Fn(&str) -> bool,
    app: bool,
) -> Vec<String> {
    let mut acts = Vec::new();
    let mut held = HashSet::new();
    for sv in list.iter().filter(|x| !x.system) {
        let pid = pids.get(sv.label).copied();
        if sv.how == Off {
            if !allowed(sv, pid) {
                continue;
            }
            // The switch-off is tried; where macOS refuses to keep it off, a busy one is paused instead.
            acts.push(format!("off:{}", sv.label));
            if !disable_ok(sv.label) {
                if let Some(p) = pid.filter(|p| busy.contains(p)) {
                    hold(&mut acts, sv, Pause, p, allowed, &mut held);
                }
                continue;
            }
            if let Some(p) = pid {
                if allowed(sv, Some(p)) {
                    acts.push(format!("end:{}", sv.label));
                }
            }
        } else if let Some(p) = pid.filter(|p| busy.contains(p)) {
            hold(&mut acts, sv, sv.how, p, allowed, &mut held);
        }
    }
    let n = list.iter().filter(|x| x.system).count();
    if n > 0 && app {
        acts.push(format!("helper-off:{n}"));
    }
    acts
}

/// The acts of `reapply`: a busy service is paused or slowed too; `held` is what the record names already.
pub fn plan_reapply(
    list: &[&Svc],
    pids: &HashMap<String, i32>,
    busy: &HashSet<i32>,
    allowed: Allowed,
    held: &[(String, i32)],
) -> Vec<String> {
    let mut acts = Vec::new();
    let mut held: HashSet<(String, i32)> = held.iter().cloned().collect();
    for sv in list.iter().filter(|x| !x.system) {
        let Some(p) = pids.get(sv.label).copied().filter(|p| busy.contains(p)) else {
            continue;
        };
        let how = if sv.how == Off { Pause } else { sv.how };
        hold(&mut acts, sv, how, p, allowed, &mut held);
    }
    acts
}

/// What the record of a switch names.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub off: Vec<(String, bool)>,
    pub paused: Vec<(String, i32)>,
    pub slowed: Vec<(String, i32)>,
    pub system: Vec<String>,
}

/// The record of `services-acted.json` (the Node engine's), or `None` when there is none.
pub fn read_record(text: &str) -> Option<Record> {
    let v = jsonv::parse(text)?;
    let labels = |name: &str| -> Vec<(String, i32)> {
        v.get(name)
            .map(Value::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|e| {
                Some((
                    e.get("label")?.str()?.to_string(),
                    e.get("pid")?.num()? as i32,
                ))
            })
            .collect()
    };
    Some(Record {
        off: v
            .get("off")
            .map(Value::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|e| {
                Some((
                    e.get("label")?.str()?.to_string(),
                    e.get("ran").and_then(Value::bool) == Some(true),
                ))
            })
            .collect(),
        paused: labels("paused"),
        slowed: labels("slowed"),
        system: v
            .get("system")
            .map(Value::arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|e| e.str().map(String::from))
            .collect(),
    })
}

/// The acts of `restoreAll`: `on:` and `start:` for what was switched off, `resume:` and `normal:` only for a pid
/// launchd still runs under its label, and `helper-on:N`.
pub fn plan_restore(rec: &Record, pids: &HashMap<String, i32>, app: bool) -> Vec<String> {
    let mut acts = Vec::new();
    for (label, ran) in &rec.off {
        acts.push(format!("on:{label}"));
        if *ran {
            acts.push(format!("start:{label}"));
        }
    }
    for (label, pid) in &rec.paused {
        if pids.get(label) == Some(pid) {
            acts.push(format!("resume:{label}"));
        }
    }
    for (label, pid) in &rec.slowed {
        if pids.get(label) == Some(pid) {
            acts.push(format!("normal:{label}"));
        }
    }
    if !rec.system.is_empty() && app {
        acts.push(format!("helper-on:{}", rec.system.len()));
    }
    acts
}

/// The reading the watch gives each second.
#[derive(Clone, Debug, Default)]
pub struct Reading<'a> {
    pub cpu_pct: Option<f64>,
    pub pressure: &'a str,
}

/// The switch a tick would start.
#[derive(Clone, Debug, PartialEq)]
pub enum Switch {
    Off,
    RestoreStart,
    RestoreCool,
    Reapply,
}

impl Switch {
    pub fn name(&self) -> &'static str {
        match self {
            Switch::Off => "off",
            Switch::RestoreStart => "restore:start",
            Switch::RestoreCool => "restore:cool",
            Switch::Reapply => "reapply",
        }
    }
}

/// The guard's clock: `tick` decides at once and names at most one switch.
#[derive(Debug)]
pub struct Guard {
    leftover: bool,
    acted: bool,
    last_switch_at: i64,
    over_since: Option<i64>,
    cool_since: Option<i64>,
    last_reapply_at: i64,
}

impl Guard {
    /// `record_present`: a record at start is what a crashed engine left.
    pub fn new(record_present: bool) -> Self {
        Guard {
            leftover: record_present,
            acted: record_present,
            last_switch_at: i64::MIN / 2,
            over_since: None,
            cool_since: None,
            last_reapply_at: i64::MIN / 2,
        }
    }

    pub fn acted(&self) -> bool {
        self.acted
    }

    /// `record_present` is whether the record is on disk now (a reapply with none ends the acted stretch).
    pub fn tick(
        &mut self,
        t: i64,
        reading: &Reading,
        st: &Settings,
        record_present: bool,
    ) -> Option<Switch> {
        let m = &st.marks;
        let pressed = reading.pressure == "warn" || reading.pressure == "critical";
        let over = reading.cpu_pct.is_some_and(|c| c > m.act_cpu_pct);
        self.over_since = if over {
            Some(self.over_since.unwrap_or(t))
        } else {
            None
        };
        self.cool_since = if !over && !pressed {
            Some(self.cool_since.unwrap_or(t))
        } else {
            None
        };
        let warm = pressed || self.over_since.is_some_and(|o| t - o >= m.act_cpu_ms);
        if self.leftover {
            self.leftover = false;
            self.acted = false;
            self.last_switch_at = t;
            return Some(Switch::RestoreStart);
        }
        if !self.acted && warm && st.on && t - self.last_switch_at >= m.min_gap_ms {
            self.acted = true;
            self.last_switch_at = t;
            self.last_reapply_at = t;
            Some(Switch::Off)
        } else if self.acted
            && self.cool_since.is_some_and(|c| t - c >= m.cool_ms)
            && t - self.last_switch_at >= m.min_gap_ms
        {
            self.acted = false;
            self.last_switch_at = t;
            Some(Switch::RestoreCool)
        } else if self.acted && t - self.last_reapply_at >= m.reapply_every_ms {
            self.last_reapply_at = t;
            if !record_present {
                self.acted = false;
                self.last_switch_at = t;
            }
            Some(Switch::Reapply)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_the_node_services_and_contacts_stay_on() {
        assert_eq!(SERVICES.len(), 40);
        let st = Settings::default();
        assert_eq!(service_list(&st).len(), 37);
        assert!(
            service_list(&Settings {
                contacts_off: true,
                ..Settings::default()
            })
            .len()
                == 40
        );
    }

    #[test]
    fn launchctl_list_gives_running_pids_by_label() {
        let m = parse_jobs("PID\tStatus\tLabel\n101\t0\ta.b\n-\t0\tc.d\n");
        assert_eq!(m.get("a.b"), Some(&101));
        assert_eq!(m.len(), 1);
    }
}
