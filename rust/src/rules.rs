//! The rule registry's own data, as `src/rules.mjs` holds it: each rule's name, subject, owner, judge kind, default
//! switch and default marks, and the user's `rules.json` (a rule's switch and marks) applied on top. The folder rules
//! give the rules part of the look print (`lookprint::look_print_rules`), so a look keep one engine wrote is reused by
//! the other. The rules' `find` and `idle` functions are not here: the judge ports hold what the loop asks.
//!
//! `rules-registry.json` is printed from the Node registry (`test/rust-rules-registry.test.mjs` fails when a rule file
//! changes and this file does not, and `tests/rules_registry.rs` fails when this module reads it wrong).

use crate::json::{parse, Json};
use crate::lookprint::RuleEntry;

const REGISTRY: &str = include_str!("rules-registry.json");

/// One rule of the registry with its defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub name: String,
    pub folder: bool,
    pub owner: Option<String>,
    pub judge: Option<String>,
    pub on: bool,
    pub marks: Vec<(String, Json)>,
}

/// Every rule, in the order Node loads them (the file names, sorted).
pub fn registry() -> Vec<Rule> {
    let Some(Json::Arr(list)) = parse(REGISTRY) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|r| {
            let s = |k: &str| r.get(k).and_then(Json::as_str).map(str::to_string);
            let Some(Json::Obj(marks)) = r.get("marks") else {
                return None;
            };
            Some(Rule {
                name: s("name")?,
                folder: r.get("subject")?.as_str()? == "folder",
                owner: s("owner"),
                judge: s("judge"),
                on: r.get("on")?.as_bool()?,
                marks: marks.clone(),
            })
        })
        .collect()
}

/// The last value of `key` (a repeated key in a file is read as `JSON.parse` reads it).
fn last<'a>(o: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    o.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn type_name(a: &Json) -> &'static str {
    match a {
        Json::Num(_) => "number",
        Json::Bool(_) => "boolean",
        _ => "string",
    }
}

fn same_type(a: &Json, b: &Json) -> bool {
    matches!(
        (a, b),
        (Json::Num(_), Json::Num(_))
            | (Json::Bool(_), Json::Bool(_))
            | (Json::Str(_), Json::Str(_))
    )
}

/// The folder rules with the user's switches and marks applied, as `rulesPrint` of `src/daemon.mjs` lists them, and
/// what `rules.json` said that fits no rule (named, as Node names it, and left out). `user` is the parsed file, or
/// `None` when there is none (or it cannot be read: the last good settings hold in Node, none here). A rule asked
/// by name that is not in the registry is refused.
pub fn folder_entries(user: Option<&Json>) -> (Vec<RuleEntry>, Vec<String>) {
    let rules = registry();
    let mut refused = Vec::new();
    let empty = Vec::new();
    let user = match user {
        Some(Json::Obj(o)) => o,
        _ => &empty,
    };
    let mut seen: Vec<&str> = Vec::new();
    for (name, _) in user {
        if name != "protected"
            && !rules.iter().any(|r| &r.name == name)
            && !seen.contains(&name.as_str())
        {
            seen.push(name);
            refused.push(format!("no rule named {name}"));
        }
    }
    let mut out = Vec::new();
    for r in rules {
        let mut on = r.on;
        let mut marks = r.marks.clone();
        if let Some(set) = last(user, &r.name) {
            match set {
                Json::Obj(o) => {
                    if let Some(v) = last(o, "on") {
                        match v.as_bool() {
                            Some(b) => on = b,
                            None => refused.push(format!("{}.on is not true or false", r.name)),
                        }
                    }
                    let given = match last(o, "marks") {
                        Some(Json::Obj(m)) => Some(m),
                        Some(_) => {
                            refused.push(format!("{}.marks is not an object", r.name));
                            None
                        }
                        None => None,
                    };
                    for (k, v) in given.into_iter().flatten() {
                        // A key repeated in the file: only its last value counts.
                        if last(given.unwrap_or(&empty), k) != Some(v) {
                            continue;
                        }
                        match marks.iter_mut().find(|(mk, _)| mk == k) {
                            None => refused.push(format!("{} has no mark {k}", r.name)),
                            Some((_, d)) if !same_type(d, v) => refused.push(format!(
                                "{}.marks.{k} is not a {}",
                                r.name,
                                type_name(d)
                            )),
                            Some((_, d)) => *d = v.clone(),
                        }
                    }
                }
                _ => refused.push(format!("{} is not an object", r.name)),
            }
        }
        if r.folder {
            out.push(RuleEntry {
                name: r.name,
                on,
                owner: r.owner,
                judge: r.judge,
                marks: Some(Json::Obj(marks)),
            });
        }
    }
    (out, refused)
}
