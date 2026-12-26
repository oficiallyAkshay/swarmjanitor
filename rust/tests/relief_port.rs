//! `src/relief.rs` on the recorded cases of `test/relief-cases/` (the Node engine passes the same file: it gives the
//! same acts in the same order, the same names and the same rebuildables left), and the cool mark.

use std::fs;

use swarmjanitor::jsonv::{self, Value};
use swarmjanitor::relief::{plan, CoolMark, Item, State};

const NOW: i64 = 1_800_000_000_000;

fn strings(v: Option<&Value>) -> Vec<String> {
    v.map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|s| s.str().unwrap().to_string())
        .collect()
}

fn pairs(c: &Value, name: &str) -> std::collections::HashMap<String, i64> {
    c.get("state")
        .and_then(|s| s.get(name))
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|e| {
            let e = e.arr();
            (
                e[0].str().unwrap().to_string(),
                NOW - e[1].num().unwrap() as i64,
            )
        })
        .collect()
}

fn item(g: &Value) -> Item {
    let path = g.get("path").and_then(Value::str);
    let folder = path.is_some();
    let key = path.or(g.get("command").and_then(Value::str)).unwrap();
    let bytes = if folder {
        g.get("bytes").and_then(Value::num).unwrap_or(0.0) as i64
    } else {
        (g.get("memMb").and_then(Value::num).unwrap_or(0.0) * 1024.0 * 1024.0) as i64
    };
    Item {
        key: key.to_string(),
        folder,
        bytes,
        waste: g.get("waste").and_then(Value::bool).unwrap_or(true),
        act: g
            .get("act")
            .and_then(Value::str)
            .unwrap_or(if folder { "remove" } else { "end" })
            .to_string(),
    }
}

#[test]
fn every_relief_case_gives_the_acts_names_and_leftovers_of_node() {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../test/relief-cases/relief.json"
    );
    let cases = jsonv::parse(&fs::read_to_string(file).unwrap()).unwrap();
    assert!(cases.arr().len() >= 4);
    for c in cases.arr() {
        let id = c.get("id").and_then(Value::str).unwrap();
        let state = State {
            respawning: pairs(c, "respawning"),
            denied: pairs(c, "denied"),
            ended_day: pairs(c, "endedDay"),
            ..State::default()
        };
        let goes: Vec<Item> = c.get("goes").unwrap().arr().iter().map(item).collect();
        let pressed = c.get("pressed").and_then(Value::bool).unwrap();
        let got = plan(&goes, &state, NOW, pressed);
        let want = c.get("expect").unwrap();
        assert_eq!(got.acts, strings(want.get("acts")), "{id}: acts");
        assert_eq!(got.named, strings(want.get("named")), "{id}: named");
        assert_eq!(got.left, strings(want.get("left")), "{id}: left");
    }
}

#[test]
fn an_item_found_changed_in_the_last_hour_is_skipped_and_not_named() {
    let mut state = State::default();
    state.changing.insert("/w/a".into(), NOW - 60_000);
    state.changing.insert("/w/b".into(), NOW - 3_700_000);
    let mk = |k: &str| Item {
        key: k.into(),
        folder: true,
        bytes: 1,
        waste: true,
        act: "remove".into(),
    };
    let got = plan(&[mk("/w/a"), mk("/w/b")], &state, NOW, false);
    assert_eq!((got.acts, got.named), (vec!["/w/b".to_string()], vec![]));
}

#[test]
fn the_cool_mark_holds_for_a_minute_after_the_heat() {
    let mut m = CoolMark::default();
    assert!(!m.pressed(NOW));
    m.update(true, NOW);
    assert!(m.pressed(NOW + 10 * 60_000));
    m.update(false, NOW + 1000);
    assert!(m.pressed(NOW + 1000 + 59_999));
    assert!(!m.pressed(NOW + 1000 + 60_000));
    m.update(true, NOW + 70_000);
    m.update(false, NOW + 80_000);
    m.update(false, NOW + 90_000);
    assert!(
        m.pressed(NOW + 80_000 + 59_999),
        "a second cool reading does not restart the hold"
    );
}
