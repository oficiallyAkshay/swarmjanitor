//! The plan of `src/relief.mjs`, as a preview: which items a run would act on, in which order, which are only named
//! and which rebuildables are left. It acts on nothing and writes nothing (the Rust build is preview only until the
//! engine switch); the state of the lists (`respawning.json`, `denied.json`, `ended-day.json`) is held in memory and is
//! given by the caller. A tie in size keeps the order given, as the Node sort does.

use std::collections::HashMap;

/// `RELIEF` of `relief.mjs`, in milliseconds.
pub const COOL_HOLD_MS: i64 = 60_000;
pub const RESPAWN_HOLD_MS: i64 = 24 * 60 * 60_000;
pub const DENIED_MS: i64 = 24 * 60 * 60_000;
pub const CHANGED_MS: i64 = 60 * 60_000;

/// One item the judge let go: a folder (by path) or a process (by command).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub folder: bool,
    pub bytes: i64,
    /// False for a rebuildable, which goes only under pressure.
    pub waste: bool,
    /// `remove` for a folder unless said, else `end`, `pause`, `slow` or `resume`.
    pub act: String,
}

/// When each key last came back, was refused, was ended or was found changed.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub respawning: HashMap<String, i64>,
    pub denied: HashMap<String, i64>,
    pub ended_day: HashMap<String, i64>,
    pub changing: HashMap<String, i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The keys a run would act on, in order.
    pub acts: Vec<String>,
    /// The keys only named: came back, refused for want of permission, or the same command ended twice in a day.
    pub named: Vec<String>,
    /// The rebuildables left because it is cool.
    pub left: Vec<String>,
}

fn held(map: &HashMap<String, i64>, key: &str, now: i64, hold: i64) -> bool {
    map.get(key).is_some_and(|at| now - at < hold)
}

/// What one run would do over `goes`: all waste largest first, then the rebuildables while `pressed`.
pub fn plan(goes: &[Item], state: &State, now: i64, pressed: bool) -> Plan {
    let mut out = Plan::default();
    let (mut waste, mut rebuildable) = (Vec::new(), Vec::new());
    for item in goes {
        let key = item.key.as_str();
        let ended_again =
            !item.folder && item.act == "end" && held(&state.ended_day, key, now, RESPAWN_HOLD_MS);
        if ended_again
            || held(&state.respawning, key, now, RESPAWN_HOLD_MS)
            || held(&state.denied, key, now, DENIED_MS)
        {
            out.named.push(item.key.clone());
        } else if held(&state.changing, key, now, CHANGED_MS) {
            continue;
        } else if item.waste || item.act == "pause" {
            waste.push(item);
        } else {
            rebuildable.push(item);
        }
    }
    waste.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    rebuildable.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    out.acts.extend(waste.iter().map(|i| i.key.clone()));
    for i in rebuildable {
        if pressed {
            out.acts.push(i.key.clone());
        } else {
            out.left.push(i.key.clone());
        }
    }
    out
}

/// The cool mark: pressed while hot and until the reading has stayed under for `COOL_HOLD_MS`.
#[derive(Debug, Default)]
pub struct CoolMark {
    hot: bool,
    under_since: Option<i64>,
}

impl CoolMark {
    pub fn update(&mut self, hot: bool, now: i64) {
        if hot {
            self.hot = true;
            self.under_since = None;
        } else if self.hot {
            self.hot = false;
            self.under_since = Some(now);
        }
    }

    pub fn pressed(&self, now: i64) -> bool {
        self.hot || self.under_since.is_some_and(|at| now - at < COOL_HOLD_MS)
    }
}
