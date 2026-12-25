//! The memory spell, ported from `src/spells.mjs`: a spell starts when the pressure level reaches warn or critical and
//! ends when it is back to normal. Pure: no file and no clock here (`spellfile.rs` holds the file, the caller gives the
//! time). An open spell is kept as `spell.json` text in the Node engine's shape, so either engine goes on with it.
//! This part reads no process list, so `freedMb` is 0 and no hand step is seen.

use crate::json::{parse, Json};
use crate::log::json_string;

/// A spell open when the engine stops is carried this long, in milliseconds (`SPELL.carryMs`).
pub const CARRY_MS: i64 = 10 * 60_000;

/// Pressure levels as the kernel gives them: 2 is warn, 4 is critical.
fn peak_name(level: i32) -> Option<&'static str> {
    match level {
        2 => Some("warn"),
        4 => Some("critical"),
        _ => None,
    }
}

fn rank(peak: &str) -> u8 {
    u8::from(peak == "critical") + 1
}

#[derive(Debug, Clone, PartialEq)]
pub struct Open {
    pub start: i64,
    pub peak: String,
    pub last_hot: i64,
}

/// A spell that ended: `cut` is `Some("engine stopped")` when the engine stopped inside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    pub start: i64,
    pub end: i64,
    pub peak: String,
    pub cut: Option<&'static str>,
}

#[derive(Debug, Default)]
pub struct Spells {
    cur: Option<Open>,
}

impl Spells {
    /// `carried` is what `spell.json` held at start; it is used once, on the first reading.
    pub fn update(
        &mut self,
        level: Option<i32>,
        now: i64,
        carried: &mut Option<Open>,
    ) -> Option<Closed> {
        let level = level?;
        let hot = peak_name(level);
        let mut closed = None;
        if let Some(c) = carried.take() {
            let stale = hot.is_none() || now - c.last_hot > CARRY_MS;
            if stale {
                closed = Some(Closed {
                    start: c.start,
                    end: c.last_hot,
                    peak: c.peak,
                    cut: Some("engine stopped"),
                });
            } else {
                self.cur = Some(c);
            }
        }
        match (hot, self.cur.as_mut()) {
            (Some(p), Some(cur)) => {
                if rank(p) > rank(&cur.peak) {
                    cur.peak = p.to_string();
                }
                cur.last_hot = now;
            }
            (Some(p), None) => {
                self.cur = Some(Open {
                    start: now,
                    peak: p.to_string(),
                    last_hot: now,
                });
            }
            (None, Some(_)) => {
                let c = self.cur.take()?;
                closed = Some(Closed {
                    start: c.start,
                    end: now,
                    peak: c.peak,
                    cut: None,
                });
            }
            (None, None) => {}
        }
        closed
    }

    /// The text to keep in `spell.json` when the engine stops inside a spell (it was hot up to the stop).
    pub fn stop_text(&self, now: i64) -> Option<String> {
        self.cur.as_ref().map(|c| open_text(c, now))
    }
}

/// `spell.json` as `JSON.stringify` writes it in the Node engine, with the counts of the passes at 0.
pub fn open_text(c: &Open, last_hot: i64) -> String {
    let mut s = format!("{{\"start\":{},\"peak\":", c.start);
    json_string(&c.peak, &mut s);
    s.push_str(&format!(
        ",\"freedMb\":0,\"handSteps\":[],\"tried\":{{\"passes\":0,\"processes\":0,\"candidates\":0,\"acted\":0,\"named\":0,\"folders\":0,\"folderCandidates\":0,\"kept\":{{}}}},\"lastHot\":{last_hot}}}"
    ));
    s
}

/// Reads `spell.json` text. `None` when it is not a spell.
pub fn parse_open(text: &str) -> Option<Open> {
    let j = parse(text)?;
    let num = |k: &str| j.get(k).and_then(Json::as_f64).map(|n| n as i64);
    let peak = j.get("peak")?.as_str()?;
    peak_name(if peak == "critical" { 4 } else { 2 })
        .filter(|_| peak == "warn" || peak == "critical")?;
    Some(Open {
        start: num("start")?,
        peak: peak.to_string(),
        last_hot: num("lastHot")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spell_opens_on_warn_raises_to_critical_and_closes_when_normal() {
        let mut s = Spells::default();
        let mut none = None;
        assert_eq!(s.update(Some(1), 0, &mut none), None);
        assert_eq!(s.update(Some(2), 1000, &mut none), None);
        assert_eq!(s.update(Some(4), 2000, &mut none), None);
        let c = s.update(Some(1), 5000, &mut none).unwrap();
        assert_eq!(
            (c.start, c.end, c.peak.as_str(), c.cut),
            (1000, 5000, "critical", None)
        );
        assert!(s.stop_text(6000).is_none());
    }

    #[test]
    fn an_unreadable_level_changes_nothing() {
        let mut s = Spells::default();
        let mut none = None;
        s.update(Some(2), 0, &mut none);
        assert_eq!(s.update(None, 9_999_999, &mut none), None);
        assert!(s.stop_text(1).is_some());
    }

    #[test]
    fn the_kept_text_round_trips_and_matches_the_node_shape() {
        let o = Open {
            start: 5,
            peak: "warn".into(),
            last_hot: 7,
        };
        let text = open_text(&o, 9);
        assert!(text.starts_with("{\"start\":5,\"peak\":\"warn\",\"freedMb\":0,\"handSteps\":[]"));
        assert_eq!(parse_open(&text), Some(Open { last_hot: 9, ..o }));
        assert_eq!(
            parse_open("{\"start\":1,\"peak\":\"x\",\"lastHot\":2}"),
            None
        );
        assert_eq!(parse_open("not json"), None);
    }

    #[test]
    fn a_carried_spell_goes_on_when_hot_and_recent() {
        let mut s = Spells::default();
        let mut carried = Some(Open {
            start: 0,
            peak: "warn".into(),
            last_hot: 1000,
        });
        assert_eq!(s.update(Some(2), 2000, &mut carried), None);
        let c = s.update(Some(1), 3000, &mut carried).unwrap();
        assert_eq!((c.start, c.end, c.cut), (0, 3000, None));
    }

    #[test]
    fn a_carried_spell_ends_at_its_last_hot_time_when_cool_or_old() {
        for (level, now) in [(1, 2000), (2, 1000 + CARRY_MS + 1)] {
            let mut s = Spells::default();
            let mut carried = Some(Open {
                start: 0,
                peak: "critical".into(),
                last_hot: 1000,
            });
            let c = s.update(Some(level), now, &mut carried).unwrap();
            assert_eq!((c.end, c.cut), (1000, Some("engine stopped")));
        }
    }
}
