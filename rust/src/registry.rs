//! The rule registry read (port of `createRegistry` and `applySettings` of `src/rules.mjs`, the part that needs no
//! rule code). The rule files are code and stay in Node; what the registry holds of each rule is its name, subject,
//! owner, judge, switch and marks. Those arrive as a manifest (a JSON array of `{name, subject, owner, judge, on,
//! marks}` in the order of the rule files), and the user's `rules.json` is applied over it: a switch and the marks
//! that fit the rule's own type. A part that fits no rule, mark or type is named in `refused` and left out.
//! `rules_print` gives the text the walk's look takes (`daemon.mjs` `rulesPrint`), so `lookprint::look_print` can
//! match Node's print.

use crate::json::{parse, Json};

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub name: String,
    pub subject: String,
    pub owner: String,
    pub judge: Option<String>,
    pub on: bool,
    pub marks: Vec<(String, Json)>,
}

#[derive(Debug, Default)]
pub struct Registry {
    pub rules: Vec<Rule>,
    pub refused: Vec<String>,
}

const PROTECTED_KEY: &str = "protected";

fn is_mark(v: &Json) -> bool {
    matches!(v, Json::Num(_) | Json::Bool(_) | Json::Str(_))
}

fn same_type(a: &Json, b: &Json) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

impl Registry {
    /// `manifest`: the rules as the rule files define them. `user`: the text of `rules.json`, or `None` when absent.
    pub fn read(manifest: &str, user: Option<&str>) -> Registry {
        let mut reg = Registry::default();
        let Some(Json::Arr(list)) = parse(manifest) else {
            reg.refused.push("manifest is not a list".into());
            return reg;
        };
        for e in &list {
            let text = |k: &str| e.get(k).and_then(Json::as_str).map(String::from);
            let (Some(name), Some(subject), Some(owner)) =
                (text("name"), text("subject"), text("owner"))
            else {
                reg.refused
                    .push("a rule has no name, subject or owner".into());
                continue;
            };
            let marks = match e.get("marks") {
                Some(Json::Obj(m)) => m.clone(),
                _ => Vec::new(),
            };
            reg.rules.push(Rule {
                name,
                subject,
                owner,
                judge: text("judge"),
                on: e.get("on").and_then(Json::as_bool).unwrap_or(false),
                marks,
            });
        }
        if let Some(text) = user {
            match parse(text) {
                Some(Json::Obj(set)) => reg.apply(&set),
                _ => reg
                    .refused
                    .push("rules.json not read, the defaults hold".into()),
            }
        }
        reg
    }

    fn apply(&mut self, user: &[(String, Json)]) {
        for (name, _) in user {
            if name != PROTECTED_KEY && !self.rules.iter().any(|r| &r.name == name) {
                self.refused.push(format!("no rule named {name}"));
            }
        }
        for rule in &mut self.rules {
            let Some((_, set)) = user.iter().find(|(k, _)| *k == rule.name) else {
                continue;
            };
            if !set.is_object() {
                self.refused.push(format!("{} is not an object", rule.name));
                continue;
            }
            if let Some(on) = set.get("on") {
                match on.as_bool() {
                    Some(b) => rule.on = b,
                    None => self
                        .refused
                        .push(format!("{}.on is not true or false", rule.name)),
                }
            }
            match set.get("marks") {
                Some(Json::Obj(marks)) => {
                    for (key, value) in marks {
                        match rule.marks.iter_mut().find(|(k, _)| k == key) {
                            None => self
                                .refused
                                .push(format!("{} has no mark {key}", rule.name)),
                            Some((_, old)) if !same_type(old, value) || !is_mark(value) => self
                                .refused
                                .push(format!("{}.marks.{key} has the wrong type", rule.name)),
                            Some((_, old)) => *old = value.clone(),
                        }
                    }
                }
                Some(_) => self
                    .refused
                    .push(format!("{}.marks is not an object", rule.name)),
                None => {}
            }
        }
    }

    /// The JSON text of `rulesPrint`: for each folder rule `[name, on, owner, judge or null, marks]`.
    pub fn rules_print(&self) -> String {
        let rows = self
            .rules
            .iter()
            .filter(|r| r.subject == "folder")
            .map(|r| {
                Json::Arr(vec![
                    Json::Str(r.name.clone()),
                    Json::Bool(r.on),
                    Json::Str(r.owner.clone()),
                    r.judge.clone().map_or(Json::Null, Json::Str),
                    Json::Obj(r.marks.clone()),
                ])
            })
            .collect();
        Json::Arr(rows).render()
    }
}
