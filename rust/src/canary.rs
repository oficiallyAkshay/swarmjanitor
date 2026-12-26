//! The plan of `src/canary.mjs`, as a preview: when the hourly self-test would plant, and what a finished run says.
//! It plants nothing and writes no halt file; it reads the halt file the Node engine writes. A lost canary stops
//! removals: `removals_allowed` is false while that file is there, and `gate` leaves every act undone.

use crate::relief::Plan;
use std::path::Path;

pub const CANARY_EVERY_MS: i64 = 60 * 60_000;
pub const HALT_FILE: &str = "halt";

/// True when the halt file is there: a canary was lost and no person has looked yet.
pub fn halted(dir: &Path) -> bool {
    dir.join(HALT_FILE).exists()
}

/// Removals may run only while nothing is halted.
pub fn removals_allowed(dir: &Path) -> bool {
    !halted(dir)
}

/// A halted engine acts on nothing: every act moves to `left`.
pub fn gate(mut plan: Plan, allowed: bool) -> Plan {
    if !allowed {
        let mut acts = std::mem::take(&mut plan.acts);
        acts.append(&mut plan.left);
        plan.left = acts;
    }
    plan
}

/// The hour clock: true when `t` is at or past `phase_ms` of its hour (a phase of 0 always is).
pub fn in_phase(t: i64, phase_ms: i64) -> bool {
    phase_ms <= 0 || t.rem_euclid(60 * 60_000) >= phase_ms
}

/// When the self-test plants. `last` is the time of the last plant (`None` when unknown), `held` whether one waits
/// for its run, `again` whether the engine runs new code (a retest plants at once, halted or not).
pub fn should_plant(
    now: i64,
    last: Option<i64>,
    held: bool,
    again: bool,
    is_halted: bool,
    every_ms: i64,
    phase_ms: i64,
) -> bool {
    if held {
        return false;
    }
    if again {
        return true;
    }
    if is_halted || last.is_some_and(|l| now - l < every_ms) {
        return false;
    }
    last.is_none() || in_phase(now, phase_ms)
}

/// One planted canary after the run: a folder (its path and whether it is still there) or the process (alive).
#[derive(Clone, Debug)]
pub struct Planted {
    pub name: String,
    pub path: Option<String>,
    pub present: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub planted: usize,
    pub lost: Vec<String>,
    /// The halt text a clean retest lifts.
    pub cleared: Option<String>,
    /// Set when a canary was lost: the halt file the Node engine would write, and the notice it would show.
    pub halt: bool,
}

/// What a finished run says. A folder is lost when it is among the items that go or is gone; the process when it ended.
pub fn after_run(
    list: &[Planted],
    goes: &[String],
    retest: bool,
    halt_text: Option<&str>,
) -> Outcome {
    let lost: Vec<String> = list
        .iter()
        .filter(|c| match &c.path {
            Some(p) => goes.contains(p) || !c.present,
            None => !c.present,
        })
        .map(|c| c.name.clone())
        .collect();
    let cleared = if lost.is_empty() && retest {
        halt_text.map(|t| t.trim().to_string())
    } else {
        None
    };
    Outcome {
        planted: list.len(),
        halt: !lost.is_empty(),
        lost,
        cleared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, path: Option<&str>, present: bool) -> Planted {
        Planted {
            name: name.into(),
            path: path.map(Into::into),
            present,
        }
    }

    #[test]
    fn a_folder_that_goes_or_a_process_that_ended_is_lost() {
        let list = [
            p("unsaved", Some("/c/u"), true),
            p("in-use", Some("/c/i"), true),
            p("process", None, false),
        ];
        let got = after_run(&list, &["/c/u".to_string()], false, None);
        assert_eq!(got.lost, ["unsaved", "process"]);
        assert!(got.halt);
    }

    #[test]
    fn the_phase_holds_a_plant_until_its_minute() {
        let h = 60 * 60_000;
        assert!(!should_plant(
            h + 14 * 60_000,
            Some(0),
            false,
            false,
            false,
            h,
            15 * 60_000
        ));
        assert!(should_plant(
            h + 15 * 60_000,
            Some(0),
            false,
            false,
            false,
            h,
            15 * 60_000
        ));
        assert!(should_plant(5, None, false, false, false, h, 15 * 60_000));
    }
}
