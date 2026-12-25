//! Port of the rules print of `src/daemon.mjs` (`rulesPrint`): the folder rules as a look keep reads them, each one's
//! name, switch, owner, judge kind and marks, with the user's `rules.json` applied as `applySettings` of
//! `src/rules.mjs` does, and the boot minute. The table is the defaults of the files of `src/rules/` for the folder
//! rules, in the registry's order (file names sorted); `test/rust-rules-table.test.mjs` checks it against them.

use crate::json::Json;

/// A default mark: a number, true or false, or a string.
pub enum Mark {
    Num(f64),
    Bool(bool),
    Str(&'static str),
}

/// (name, on, owner, judge, marks) of one folder rule.
pub type Row = (
    &'static str,
    bool,
    &'static str,
    Option<&'static str>,
    &'static [(&'static str, Mark)],
);

/// What `lookPrint` gives for the default rules and boot minute 177000 (computed by `src/slow.mjs`).
#[cfg(test)]
const NODE_DEFAULT_PRINT: &str = "8loSqftrOMsJ";

pub const FOLDER_RULES: &[Row] = &[
    ("chrome-copies", true, "none", Some("chrome"), &[]),
    ("claude-vm-images", true, "none", Some("vm"), &[]),
    ("closed-ticket-folders", true, "session", None, &[]),
    ("dev-caches", true, "none", Some("devCache"), &[]),
    ("finished-board-runs", true, "session", None, &[]),
    (
        "idle-node-modules",
        true,
        "none",
        None,
        &[("idleDays", Mark::Num(7.0))],
    ),
    (
        "listed-run-folders",
        true,
        "none",
        None,
        &[("roots", Mark::Str("")), ("idleDays", Mark::Num(14.0))],
    ),
    (
        "module-caches",
        true,
        "none",
        None,
        &[("moduleCacheDirs", Mark::Str(""))],
    ),
    (
        "plain-copies",
        true,
        "session",
        Some("plainCopy"),
        &[("idleDays", Mark::Num(7.0)), ("repoRoots", Mark::Str(""))],
    ),
    ("playwright-browsers", true, "none", None, &[]),
    (
        "private-tmp-folders",
        true,
        "none",
        None,
        &[("idleDays", Mark::Num(7.0))],
    ),
    (
        "rebuildable-folders",
        true,
        "none",
        None,
        &[("idleDays", Mark::Num(7.0))],
    ),
    (
        "session-scratch",
        true,
        "session",
        Some("scratch"),
        &[("idleDays", Mark::Num(7.0))],
    ),
    (
        "temp-entries",
        true,
        "none",
        None,
        &[
            ("prefixes", Mark::Str("")),
            ("unlisted", Mark::Bool(true)),
            ("idleDays", Mark::Num(7.0)),
            ("perPass", Mark::Num(1000.0)),
        ],
    ),
    (
        "test-folders",
        true,
        "none",
        None,
        &[("testDirs", Mark::Str(""))],
    ),
    ("uv-cache-entries", true, "none", None, &[]),
    (
        "worktrees",
        true,
        "session",
        Some("worktree"),
        &[
            ("idleDays", Mark::Num(7.0)),
            ("worktreesAnywhere", Mark::Bool(true)),
            ("repoRoots", Mark::Str("")),
        ],
    ),
];

/// `Math.round(boot / 600000)`: when the Mac started, to 10 minutes.
pub fn boot_minute(boot_ms: i64) -> i64 {
    (boot_ms as f64 / 600_000.0 + 0.5).floor() as i64
}

fn mark_json(m: &Mark) -> Json {
    match m {
        Mark::Num(n) => Json::Num(*n),
        Mark::Bool(b) => Json::Bool(*b),
        Mark::Str(s) => Json::Str((*s).to_string()),
    }
}

/// Whether a user's mark value fits the default's type, as `applySettings` asks (`typeof` equal).
fn same_type(d: &Mark, v: &Json) -> bool {
    matches!(
        (d, v),
        (Mark::Num(_), Json::Num(_))
            | (Mark::Bool(_), Json::Bool(_))
            | (Mark::Str(_), Json::Str(_))
    )
}

/// The JSON text of `[rulesPrint, bootMinute]`, the `rules` of `look_print`. `user` is the parsed `rules.json`
/// (`None` when absent or unreadable: the defaults hold).
pub fn rules_print(user: Option<&Json>, boot_minute: i64) -> String {
    let rows = FOLDER_RULES
        .iter()
        .map(|(name, on, owner, judge, marks)| {
            let set = user.and_then(|u| u.get(name)).filter(|s| s.is_object());
            let on = set
                .and_then(|s| s.get("on"))
                .and_then(Json::as_bool)
                .unwrap_or(*on);
            let marks = marks
                .iter()
                .map(|(k, d)| {
                    let v = set
                        .and_then(|s| s.get("marks"))
                        .and_then(|m| m.get(k))
                        .filter(|v| same_type(d, v))
                        .cloned()
                        .unwrap_or_else(|| mark_json(d));
                    ((*k).to_string(), v)
                })
                .collect();
            Json::Arr(vec![
                Json::Str((*name).to_string()),
                Json::Bool(on),
                Json::Str((*owner).to_string()),
                judge.map_or(Json::Null, |j| Json::Str(j.to_string())),
                Json::Obj(marks),
            ])
        })
        .collect();
    Json::Arr(vec![Json::Arr(rows), Json::Num(boot_minute as f64)]).render()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;
    use crate::lookprint::look_print;

    #[test]
    fn default_print_matches_node() {
        // `lookPrint({ owners: [], procs: [] }, [rulesPrint(defaults), 177000])` of `src/slow.mjs`.
        let r = rules_print(None, 177_000);
        assert!(r.starts_with("[[[\"chrome-copies\",true,\"none\",\"chrome\",{}],"));
        assert!(r.ends_with(",177000]"));
        assert_eq!(look_print(true, true, Some(&r), false), NODE_DEFAULT_PRINT);
    }

    #[test]
    fn user_switch_and_marks_apply_like_apply_settings() {
        let u = parse(
            r#"{"worktrees":{"on":false,"marks":{"idleDays":3,"repoRoots":5,"nope":1}},"temp-entries":"x","ghost":{}}"#,
        )
        .unwrap();
        let r = rules_print(Some(&u), 1);
        assert!(r.contains(r#"["worktrees",false,"session","worktree",{"idleDays":3,"worktreesAnywhere":true,"repoRoots":""}]"#));
        assert!(r.contains(r#"["temp-entries",true,"none",null,{"prefixes":"""#));
    }

    #[test]
    fn boot_minute_rounds_like_math_round() {
        assert_eq!(boot_minute(299_999), 0);
        assert_eq!(boot_minute(300_000), 1);
        assert_eq!(boot_minute(1_798_000_000_000), 2_996_667);
    }
}
