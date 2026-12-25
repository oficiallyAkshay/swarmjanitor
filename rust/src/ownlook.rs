//! The loop's own look: what one walk reads once and the slow pass reuses keeps under. It holds the folder rule
//! registry (`rulesPrint` of `src/daemon.mjs`), whether the owner list and the process list could be read, the boot
//! minute and whether space is low. Its print (`print`) equals Node's `lookPrint`, so a look keep either engine wrote
//! answers for the other. A list that could not be read is `None`, which keeps every item that needs it.

use crate::json::Json;
use crate::lookprint::look_print;
use crate::types::ProcRef;

/// One folder rule as a look keep reads it: its name, switch, owner kind, judge kind and marks.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleEntry {
    pub name: String,
    pub on: bool,
    pub owner: Option<String>,
    pub judge: Option<String>,
    pub marks: Option<Json>,
}

/// The folder rules in the order the registry holds them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Registry {
    pub rules: Vec<RuleEntry>,
}

impl Registry {
    /// `JSON.stringify` of `rulesPrint(view)`.
    pub fn print_json(&self) -> String {
        let list = self
            .rules
            .iter()
            .map(|r| {
                let text = |o: &Option<String>| o.clone().map_or(Json::Null, Json::Str);
                Json::Arr(vec![
                    Json::Str(r.name.clone()),
                    Json::Bool(r.on),
                    text(&r.owner),
                    text(&r.judge),
                    r.marks.clone().unwrap_or(Json::Null),
                ])
            })
            .collect();
        Json::Arr(list).render()
    }

    pub fn find(&self, name: &str) -> Option<&RuleEntry> {
        self.rules.iter().find(|r| r.name == name)
    }
}

/// `Math.round((now - uptime) / 600000)`: the minute of the last boot, in tens of minutes, so a restart changes it.
pub fn boot_minute(boot_ms: i64) -> i64 {
    (boot_ms as f64 / 600_000.0 + 0.5).floor() as i64
}

/// The look of one walk.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OwnLook {
    pub registry: Registry,
    /// The session records could be read; `None` keeps every item whose rule asks its session.
    pub owners: Option<Vec<String>>,
    /// The process list; `None` when it could not be read.
    pub procs: Option<Vec<ProcRef>>,
    pub boot_ms: i64,
    pub low_space: bool,
}

impl OwnLook {
    /// The walk's print; `low` is the print of the same look while space is low.
    pub fn print(&self, low: bool) -> String {
        let rules = format!(
            "[{},{}]",
            self.registry.print_json(),
            boot_minute(self.boot_ms)
        );
        look_print(
            self.owners.is_some(),
            self.procs.is_some(),
            Some(&rules),
            low,
        )
    }

    /// The name of the rule that asked for the item, as the keep stores it (`None` for no rule).
    pub fn rule_of(
        &self,
        _path: &str,
        rule_for: &dyn Fn(&str) -> Option<String>,
    ) -> Option<String> {
        rule_for(_path).filter(|n| self.registry.find(n).is_some())
    }
}

/// The rule that asks for a folder the walk found in a backstop root, as the keep stores it: Node names a folder of a
/// root that no rule found `no-rule-folder` (`unruled` of `src/rules.mjs`, one level under each root). A folder deeper
/// than that has no rule here, so a keep for it is asked again; that costs time and never removes anything.
pub fn rule_of_root_folder(path: &str, roots: &[String]) -> Option<String> {
    let parent = std::path::Path::new(path).parent()?;
    roots
        .iter()
        .any(|r| std::path::Path::new(r) == parent)
        .then(|| "no-rule-folder".to_string())
}

/// Reads the process list once for a walk: the list the judge asks about (`ProcRef`), and the boot time as the start of
/// process 1, which the system starts at boot (no program is run). `None` list when the kernel table cannot be read.
pub fn read_processes(
    all: impl FnOnce() -> Option<Vec<crate::types::Process>>,
) -> (Option<Vec<ProcRef>>, i64) {
    let Some(list) = all() else {
        return (None, 0);
    };
    let boot = list.iter().find(|p| p.pid == 1).map_or(0, |p| p.started_ms);
    let refs = list
        .into_iter()
        .map(|p| ProcRef {
            pid: p.pid,
            ppid: p.ppid,
            uid: p.uid,
            command: p.command,
        })
        .collect();
    (Some(refs), boot)
}
