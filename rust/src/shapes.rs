//! The shape of a command line, and the finding code of the process rules that go by shape. Ported from
//! `src/shapes.mjs` and `src/rules/` (orphan-test-run, gone-session-leftover, unconnected-tool-server,
//! orphan-headless-browser). No regex crate: each pattern of the Node files is written out by hand, and each is tested
//! against the same command lines.

use std::path::Path;

use crate::types::Process;

/// `split(/\s+/)` of a trimmed command, with a program path that holds a space put back together (`ps` prints the
/// command unquoted): for an absolute path the shortest space-separated prefix that exists is the program.
pub fn split_exe(command: &str) -> Vec<String> {
    let cmd = command.trim();
    let plain = || {
        cmd.split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    if !cmd.starts_with('/') {
        return plain();
    }
    for (i, _) in cmd.match_indices(' ') {
        if i > 0 && Path::new(&cmd[..i]).exists() {
            let mut out = vec![cmd[..i].to_string()];
            out.extend(cmd[i + 1..].split_whitespace().map(str::to_string));
            return out;
        }
    }
    plain()
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The program's own name: the last path part of the command's first word.
pub fn program_of(command: &str) -> String {
    split_exe(command)
        .first()
        .map(|t| base(t).to_string())
        .unwrap_or_default()
}

/// A program that runs a script it is handed: node, bun, deno, ruby, python, python3, python3.12.
pub fn is_script_host(command: &str) -> bool {
    let p = program_of(command);
    matches!(p.as_str(), "node" | "bun" | "deno" | "ruby")
        || p.strip_prefix("python")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// The processes of `found` whose parent is not also in `found`: the root of each matched tree.
pub fn roots(found: &[Process]) -> Vec<Process> {
    found
        .iter()
        .filter(|p| !found.iter().any(|q| q.pid == p.ppid))
        .cloned()
        .collect()
}

fn is_ws(c: char) -> bool {
    c.is_whitespace()
}

/// True when `needle` occurs in `s` at a place where the text after it is whitespace or the end.
fn word_end(rest: &str) -> bool {
    rest.chars().next().is_none_or(is_ws)
}

// ── orphan-test-run ─────────────────────────────────────────────────────────

/// The test regex of `src/rules/orphan-test-run.mjs`, one alternative at a time.
fn test_words(c: &str) -> bool {
    // (?:^|\s)--test(?:\s|=|$)
    for (i, _) in c.match_indices("--test") {
        let before = c[..i].chars().next_back();
        let after = c[i + 6..].chars().next();
        if before.is_none_or(is_ws) && after.is_none_or(|a| is_ws(a) || a == '=') {
            return true;
        }
    }
    // [^\s/]\.(?:test|spec)\.[cm]?[jt]sx?(?:\s|$)
    for marker in [".test.", ".spec."] {
        for (i, _) in c.match_indices(marker) {
            if !c[..i]
                .chars()
                .next_back()
                .is_some_and(|b| !is_ws(b) && b != '/')
            {
                continue;
            }
            let mut r = &c[i + marker.len()..];
            if r.starts_with('c') || r.starts_with('m') {
                r = &r[1..];
            }
            let Some(r) = r.strip_prefix('j').or_else(|| r.strip_prefix('t')) else {
                continue;
            };
            let Some(r) = r.strip_prefix('s') else {
                continue;
            };
            let r = r.strip_prefix('x').unwrap_or(r);
            if word_end(r) {
                return true;
            }
        }
    }
    // (?:^|\/)test_[^\s/]+\.py(?:\s|$)  and  [^\s/]_test\.(?:py|go)(?:\s|$)
    for (i, _) in c.match_indices("test_") {
        if i == 0 || c[..i].ends_with('/') {
            let tok: &str = c[i + 5..]
                .split(|ch: char| is_ws(ch) || ch == '/')
                .next()
                .unwrap_or("");
            let end = i + 5 + tok.len();
            if tok.len() > 3 && tok.ends_with(".py") && word_end(&c[end..]) {
                return true;
            }
        }
    }
    for ext in ["py", "go"] {
        let marker = format!("_test.{ext}");
        for (i, _) in c.match_indices(&marker) {
            if c[..i]
                .chars()
                .next_back()
                .is_some_and(|b| !is_ws(b) && b != '/')
                && word_end(&c[i + marker.len()..])
            {
                return true;
            }
        }
    }
    // \s(?:test|tests)(?:\s|$)
    for w in ["test", "tests"] {
        for (i, _) in c.match_indices(w) {
            if c[..i].chars().next_back().is_some_and(is_ws) && word_end(&c[i + w.len()..]) {
                return true;
            }
        }
    }
    // \/node_modules\/\S*\/(?:workers?|forks?|child)[^\s/]*\.[cm]?js(?:\s|$)
    for (i, _) in c.match_indices("/node_modules/") {
        let tail = &c[i + 14..];
        let tok = tail.split(is_ws).next().unwrap_or("");
        if let Some(slash) = tok.rfind('/') {
            let name = &tok[slash + 1..];
            let suffix = [".js", ".cjs", ".mjs"].iter().find(|s| name.ends_with(*s));
            let prefix = ["worker", "fork", "child"]
                .iter()
                .find(|p| name.starts_with(*p));
            if let (Some(s), Some(p)) = (suffix, prefix) {
                if name.len() >= s.len() + p.len() {
                    return true;
                }
            }
        }
    }
    // \.xctest(?:\/|\s|$)
    xctest(c)
}

fn xctest(c: &str) -> bool {
    c.match_indices(".xctest").any(|(i, m)| {
        c[i + m.len()..]
            .chars()
            .next()
            .is_none_or(|a| a == '/' || is_ws(a))
    })
}

/// True when `command` is a test process: a script host, a package's own program or a test bundle, running a test.
pub fn test_shaped(command: &str) -> bool {
    if !test_words(command) {
        return false;
    }
    is_script_host(command)
        || command.contains("/node_modules/")
        || xctest(command)
        || command.contains("/.build/")
}

// ── gone-session-leftover ───────────────────────────────────────────────────

/// True when `command` was started by an agent session's shell or runs from its scratch folder under `scratch_root`.
pub fn session_shaped(command: &str, scratch_root: Option<&str>) -> bool {
    if command.contains("/.claude/shell-snapshots/") {
        return true;
    }
    // /claude-[0-9a-f]{4,}-cwd(?:\s|$)
    for (i, m) in command.match_indices("/claude-") {
        let rest = &command[i + m.len()..];
        let hex = rest
            .chars()
            .take_while(|c| matches!(c, '0'..='9' | 'a'..='f'))
            .count();
        if hex >= 4 {
            if let Some(after) = rest[hex..].strip_prefix("-cwd") {
                if word_end(after) {
                    return true;
                }
            }
        }
    }
    scratch_root.is_some_and(|r| !r.is_empty() && command.contains(&format!("{r}/")))
}

// ── unconnected-tool-server ─────────────────────────────────────────────────

fn runner_cache(s: &str) -> bool {
    ["/_npx/", "/uv/tools/", "/.cache/uv/", "/bunx-"]
        .iter()
        .any(|m| s.contains(m))
        || s.match_indices("/uv/archive-v").any(|(i, m)| {
            s[i + m.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        })
}

/// True when `command` is a tool server started by a package runner, or that runner itself.
pub fn tool_server_shaped(command: &str) -> bool {
    let program = program_of(command);
    if matches!(program.as_str(), "npx" | "uvx" | "bunx" | "pnpx") {
        return true;
    }
    for name in ["/npx", "/uvx"] {
        for (i, m) in command.match_indices(name) {
            let rest = &command[i + m.len()..];
            if word_end(rest) || rest.strip_prefix("-cli.js").is_some_and(word_end) {
                return true;
            }
        }
    }
    let toks: Vec<&str> = command.split_whitespace().collect();
    let first = toks.first().map(|t| base(t)).unwrap_or("");
    // The words need a whitespace after the last one, so a command that ends there does not match.
    let spaced = command.trim_end() != command;
    let n = toks.len();
    let words = (matches!(first, "npm" | "pnpm" | "yarn")
        && toks.get(1).is_some_and(|w| matches!(*w, "exec" | "dlx"))
        && (n > 2 || spaced)
        && command.starts_with(toks[0]))
        || (first == "uv"
            && toks.get(1) == Some(&"tool")
            && toks.get(2) == Some(&"run")
            && (n > 3 || spaced));
    if words {
        return true;
    }
    (is_script_host(command) || runner_cache(command.split(' ').next().unwrap_or("")))
        && runner_cache(command)
}

// ── orphan-headless-browser ─────────────────────────────────────────────────

fn driven(c: &str) -> bool {
    [
        "headless",
        "enable-automation",
        "remote-debugging-pipe",
        "remote-debugging-port",
    ]
    .iter()
    .any(|f| {
        let marker = format!("--{f}");
        c.match_indices(&marker).any(|(i, m)| {
            c[..i].chars().next_back().is_some_and(is_ws)
                && c[i + m.len()..]
                    .chars()
                    .next()
                    .is_none_or(|a| a == '=' || is_ws(a))
        })
    })
}

/// The temporary profile folder of a headless or test browser's main process, or None.
pub fn headless_profile(command: &str, roots: &[String]) -> Option<String> {
    let exe = command.split(" --").next().unwrap_or("").trim_end();
    let last = base(exe).to_lowercase();
    if !(last.contains("chrome") || last.contains("chromium"))
        || !driven(command)
        || command
            .match_indices("--type=")
            .any(|(i, _)| command[..i].chars().next_back().is_some_and(is_ws))
    {
        return None;
    }
    let at = command.find("--user-data-dir=")? + 16;
    let rest = &command[at..];
    let dir = match rest
        .strip_prefix('"')
        .and_then(|q| q.find('"').filter(|n| *n > 0).map(|n| &q[..n]))
    {
        Some(d) => d,
        None => rest.split(is_ws).next().filter(|d| !d.is_empty())?,
    };
    roots
        .iter()
        .any(|r| dir.starts_with(&format!("{r}/")))
        .then(|| dir.to_string())
}

// ── find ────────────────────────────────────────────────────────────────────

// ── idle-simulator ──────────────────────────────────────────────────────────

fn is_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The device id (upper case) a booted simulator's command names in `/Devices/<id>/`, or None.
pub fn device_of(command: &str) -> Option<String> {
    let mut rest = command;
    while let Some(i) = rest.find("/Devices/") {
        let after = &rest[i + 9..];
        if let Some(id) = after.get(..36) {
            let parts: Vec<&str> = id.split('-').collect();
            let ok = parts.len() == 5
                && [8, 4, 4, 4, 12]
                    .iter()
                    .zip(&parts)
                    .all(|(n, p)| is_hex(p, *n));
            if ok && after[36..].starts_with('/') {
                return Some(id.to_uppercase());
            }
        }
        rest = after;
    }
    None
}

/// True when a process outside the device's own tree names its id: a build, an install, a screenshot.
pub fn simulator_used(procs: &[Process], root: &Process) -> bool {
    let Some(device) = device_of(&root.command) else {
        return false;
    };
    let mut own = vec![root.pid];
    let mut i = 0;
    while i < own.len() {
        let at = own[i];
        let kids: Vec<i32> = procs
            .iter()
            .filter(|q| q.ppid == at && !own.contains(&q.pid))
            .map(|q| q.pid)
            .collect();
        own.extend(kids);
        i += 1;
    }
    procs
        .iter()
        .any(|o| !own.contains(&o.pid) && o.command.to_uppercase().contains(&device))
}

/// What a rule's `find` reads besides the process list.
#[derive(Debug, Clone, Default)]
pub struct FindCtx {
    pub scratch_root: Option<String>,
    pub temp_roots: Vec<String>,
    /// The boards the setting names; none keeps every job app.
    pub boards: Vec<crate::owners::board::Board>,
    /// The process ids of the headless agent jobs the session files name.
    pub headless_pids: Vec<i32>,
    /// The Mac is hot on memory or CPU.
    pub hot: bool,
    pub now_ms: i64,
    /// The idle mark of `idle-tool-servers`, in minutes.
    pub idle_minutes: f64,
    /// The open files of each process; `None` when they could not be read, and then nothing is found.
    pub open_files: Option<std::collections::HashMap<i32, Vec<OpenFile>>>,
    /// True when the user's never-touch list holds patterns; this part cannot match them, so it finds nothing.
    pub never_touch_set: bool,
    /// Memory is hot (not CPU): `dead-test-runs` goes only then.
    pub mem_hot: bool,
    /// The session marks of each process; `None` when they could not be read.
    pub marks: Option<std::collections::HashMap<i32, crate::owners::SessionMarks>>,
    /// The pids of launchd's jobs; `None` when they could not be read.
    pub launchd_pids: Option<std::collections::HashSet<i32>>,
}

/// One open file of a process, as `lsof -F pftdn` names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenFile {
    pub kind: String,
    pub dev: String,
    pub name: String,
}

/// The file a process runs from: its program, or the script a script host runs. `None` when it is not an absolute path.
pub fn runs_from(command: &str) -> Option<String> {
    if command.trim().is_empty() {
        return None;
    }
    let parts = split_exe(command);
    let file = if is_script_host(command) {
        parts.get(1)
    } else {
        parts.first()
    }?;
    file.starts_with('/').then(|| file.clone())
}

/// True when `file` sits strictly inside the run worktrees of one of `boards`.
fn in_job_folder(file: &str, boards: &[crate::owners::board::Board]) -> bool {
    let keys = crate::owners::path_keys(file);
    boards.iter().any(|b| {
        crate::owners::path_keys(&b.worktrees)
            .iter()
            .any(|root| keys.iter().any(|k| crate::owners::is_inside(k, root)))
    })
}

/// The rules whose finding code is ported. A rule not here finds nothing and is named by `rulejudge::not_ported`.
pub const PORTED: [&str; 13] = [
    "lower-bulk-work",
    "pause-bulk-work",
    "resume-bulk-work",
    "dead-test-runs",
    "idle-tool-servers",
    "gone-job-app",
    "idle-simulator",
    "idle-dev-server",
    "orphan-test-run",
    "gone-session-leftover",
    "unconnected-tool-server",
    "orphan-headless-browser",
    "quiet-headless-job",
];

/// A development server by its shape: a serve word, started by a script host, a package runner or a local `.bin`.
pub fn dev_server_shaped(command: &str) -> bool {
    const WORDS: [&str; 6] = [
        "dev",
        "serve",
        "start",
        "preview",
        "runserver",
        "http.server",
    ];
    if !command.split(is_ws).any(|w| WORDS.contains(&w)) {
        return false;
    }
    is_script_host(command)
        || matches!(
            program_of(command).as_str(),
            "npm" | "pnpm" | "yarn" | "bun" | "deno" | "npx" | "uv" | "uvx"
        )
        || command.contains("/node_modules/.bin/")
}

/// The processes `rule` finds in the list, as the Node rule's `find` does; empty for a rule not ported.
pub fn find(rule: &str, procs: &[Process], ctx: &FindCtx) -> Vec<Process> {
    match rule {
        "orphan-test-run" => roots(
            &procs
                .iter()
                .filter(|p| test_shaped(&p.command))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        "gone-session-leftover" => roots(
            &procs
                .iter()
                .filter(|p| session_shaped(&p.command, ctx.scratch_root.as_deref()))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        "unconnected-tool-server" => roots(
            &procs
                .iter()
                .filter(|p| tool_server_shaped(&p.command))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        "gone-job-app" => {
            if ctx.boards.is_empty() {
                return Vec::new();
            }
            roots(
                &procs
                    .iter()
                    .filter(|p| {
                        runs_from(&p.command).is_some_and(|f| in_job_folder(&f, &ctx.boards))
                    })
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        }
        "idle-simulator" => roots(
            &procs
                .iter()
                .filter(|p| device_of(&p.command).is_some())
                .cloned()
                .collect::<Vec<_>>(),
        ),
        "idle-dev-server" => procs
            .iter()
            .filter(|p| dev_server_shaped(&p.command))
            .cloned()
            .collect(),
        "orphan-headless-browser" => procs
            .iter()
            .filter(|p| headless_profile(&p.command, &ctx.temp_roots).is_some())
            .cloned()
            .collect(),
        "idle-tool-servers" => idle_tool_servers(procs, ctx),
        "dead-test-runs" => crate::deadruns::find(
            procs,
            ctx.mem_hot,
            ctx.marks.as_ref(),
            ctx.launchd_pids.as_ref(),
            ctx.never_touch_set,
        ),
        "quiet-headless-job" => procs
            .iter()
            .filter(|p| ctx.headless_pids.contains(&p.pid))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

// ── idle-tool-servers ───────────────────────────────────────────────────────

/// `label` of `src/names.mjs`: the program, with its script when a script host runs one.
fn label(command: &str) -> String {
    let t = split_exe(command);
    let head = t.first().map(|x| base(x)).unwrap_or("?");
    let host = matches!(head, "node" | "bash" | "sh" | "zsh" | "bun" | "deno")
        || head
            .strip_prefix("python")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()));
    match t.get(1) {
        Some(a) if host && !a.starts_with('-') => format!("{head} {}", base(a)),
        _ => head.to_string(),
    }
}

fn is_agent(command: &str) -> bool {
    let l = label(command);
    ["claude", "codex"]
        .iter()
        .any(|n| l == *n || l.ends_with(&format!(" {n}")))
}

fn is_npx(command: &str) -> bool {
    matches!(
        label(command).as_str(),
        "npx" | "node npx" | "node npx-cli.js"
    ) || command
        .strip_prefix("npm exec")
        .is_some_and(|r| r.is_empty() || r.starts_with(' '))
}

fn is_shell(command: &str) -> bool {
    let first = split_exe(command).first().map(|x| base(x).to_string());
    matches!(
        first.as_deref().map(|f| f.strip_prefix('-').unwrap_or(f)),
        Some("sh" | "bash" | "zsh" | "dash")
    )
}

/// `(^|/)name( |$)` somewhere in `c`.
fn word_at(c: &str, name: &str) -> bool {
    c.match_indices(name).any(|(i, m)| {
        (i == 0 || c.as_bytes()[i - 1] == b'/')
            && c[i + m.len()..].chars().next().is_none_or(|a| a == ' ')
    })
}

/// Why a process is never ended (`neverEndReason` of `src/virama.mjs`), or None. A user never-touch list is a pattern
/// list this part cannot match: when one is set, nothing counts as free to end.
pub fn never_end_reason(command: &str, never_touch_set: bool) -> Option<&'static str> {
    if is_agent(command) {
        return Some("an agent session");
    }
    let app = ["claude", "codex"].iter().any(|n| {
        command.contains(&format!(".app/Contents/MacOS/{n}")) && {
            let at = command
                .find(&format!(".app/Contents/MacOS/{n}"))
                .unwrap_or(0);
            command[at + format!(".app/Contents/MacOS/{n}").len()..]
                .chars()
                .next()
                .is_none_or(|a| a == ' ')
        }
    });
    if app {
        return Some("an agent session");
    }
    let home_apps = command
        .strip_prefix("/Users/")
        .and_then(|r| r.split_once('/'))
        .is_some_and(|(u, rest)| !u.is_empty() && rest.starts_with("Applications/"));
    if command.starts_with("/Applications/") || home_apps {
        return Some("an app");
    }
    if command.contains("/Outcome Factory/engine/") || word_at(command, "outcome-factory") {
        return Some("the Outcome Factory engine");
    }
    let built_in = command.starts_with("/System/")
        || command.starts_with("/usr/libexec/")
        || command.starts_with("/sbin/")
        || [
            "launchd",
            "WindowServer",
            "kernel_task",
            "qemu",
            "limactl",
            "colima",
        ]
        .iter()
        .any(|n| word_at(command, n))
        || command.contains("com.apple.Virtualization")
        || command.contains("swarmjanitor");
    (built_in || never_touch_set).then_some("never touched")
}

fn subtree(root: &Process, procs: &[Process]) -> Vec<Process> {
    let mut out = vec![root.clone()];
    let mut i = 0;
    while i < out.len() {
        let at = out[i].pid;
        for q in procs {
            if q.ppid == at && !out.iter().any(|o| o.pid == q.pid) {
                out.push(q.clone());
            }
        }
        i += 1;
    }
    out
}

/// A copy has connected when it holds a network connection, or a pipe or local socket whose other end is neither its
/// own nor held by the session that started it (and the npx and shell between them).
fn connected(
    proc: &Process,
    chain: &[&Process],
    files: &std::collections::HashMap<i32, Vec<OpenFile>>,
) -> bool {
    let mut ends = std::collections::HashSet::new();
    for q in std::iter::once(proc).chain(chain.iter().copied()) {
        for f in files.get(&q.pid).into_iter().flatten() {
            if !f.dev.is_empty() {
                ends.insert(f.dev.as_str());
            }
        }
    }
    files.get(&proc.pid).into_iter().flatten().any(|f| {
        if f.kind == "IPv4" || f.kind == "IPv6" {
            return f.name.contains("->");
        }
        (f.kind == "PIPE" || f.kind == "unix")
            && f.name.starts_with("->0x")
            && !ends.contains(&f.name[2..])
    })
}

/// A tool server: not a session, npx or shell, whose parent is a session, or npx under one (through one shell).
fn tool_servers(procs: &[Process]) -> Vec<(Process, Vec<Process>)> {
    let by = |pid: i32| procs.iter().find(|q| q.pid == pid);
    let mut out = Vec::new();
    for p in procs {
        if is_agent(&p.command) || is_npx(&p.command) || is_shell(&p.command) {
            continue;
        }
        let mut chain: Vec<Process> = Vec::new();
        let mut cur = by(p.ppid);
        if let Some(c) = cur.filter(|c| is_shell(&c.command)) {
            chain.push(c.clone());
            cur = by(c.ppid).filter(|n| is_npx(&n.command));
            if cur.is_none() {
                continue;
            }
        }
        if let Some(c) = cur.filter(|c| is_npx(&c.command)) {
            chain.push(c.clone());
            cur = by(c.ppid);
        }
        match cur.filter(|c| is_agent(&c.command)) {
            Some(c) => {
                chain.push(c.clone());
                out.push((p.clone(), chain));
            }
            None => continue,
        }
    }
    out
}

/// A tool server copy: the process, the processes above it up to its session, and its tree.
type Copy = (Process, Vec<Process>, Vec<Process>);

fn idle_tool_servers(procs: &[Process], ctx: &FindCtx) -> Vec<Process> {
    // An unreadable state is no proof: no heat, no open files, or a list of patterns to match, and nothing is found.
    let Some(files) = ctx.open_files.as_ref().filter(|_| ctx.hot) else {
        return Vec::new();
    };
    let mut groups: Vec<(String, Vec<Copy>)> = Vec::new();
    for (p, chain) in tool_servers(procs) {
        let tree = subtree(&p, procs);
        match groups.iter_mut().find(|(c, _)| *c == p.command) {
            Some((_, g)) => g.push((p, chain, tree)),
            None => groups.push((p.command.clone(), vec![(p, chain, tree)])),
        }
    }
    let old = |p: &Process| ctx.now_ms - p.started_ms >= (ctx.idle_minutes * 60_000.0) as i64;
    let used = |s: &Copy| {
        let all: Vec<&Process> = s.2.iter().chain(s.1.iter()).collect();
        s.2.iter().any(|p| connected(p, &all, files))
    };
    let kept = |s: &Copy| {
        let n = s.1.len().saturating_sub(1);
        s.2.iter()
            .chain(s.1[..n].iter())
            .any(|p| never_end_reason(&p.command, ctx.never_touch_set).is_some())
    };
    let mut out = Vec::new();
    for (_, copies) in groups
        .iter()
        .filter(|(_, c)| c.len() > 1 && c.iter().any(|s| old(&s.0)))
    {
        if !copies.iter().any(used) {
            continue;
        }
        for s in copies {
            if old(&s.0) && s.2.iter().all(|p| files.contains_key(&p.pid)) && !used(s) && !kept(s) {
                out.extend(s.2.iter().cloned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shapes_match_the_node_regex() {
        assert!(test_shaped("/usr/local/bin/node --test test/a.test.mjs"));
        assert!(test_shaped(
            "node /code/a/node_modules/vitest/dist/workers/forks.js"
        ));
        assert!(test_shaped("python3 -m pytest tests/test_api.py"));
        assert!(test_shaped("/x/node_modules/.bin/jest test"));
        assert!(!test_shaped("node server.js"));
        assert!(!test_shaped("node --test-reporter=tap run.js"));
        assert!(!test_shaped("bash -c test a.test.mjs"));
    }

    #[test]
    fn session_and_runner_shapes() {
        assert!(session_shaped(
            "/bin/zsh -c pwd -P >| /var/f/T/claude-ab1c-cwd",
            None
        ));
        assert!(!session_shaped("x /claude-abc-cwd", None));
        assert!(session_shaped(
            "node /var/s/claude-501/a/poll.js",
            Some("/var/s/claude-501")
        ));
        assert!(tool_server_shaped("npm exec @a/b"));
        assert!(tool_server_shaped("uvx acme"));
        assert!(!tool_server_shaped("npm exec"));
        assert!(tool_server_shaped(
            "node /h/.npm/_npx/1a/node_modules/.bin/x"
        ));
        assert!(!tool_server_shaped("node server.js"));
    }

    #[test]
    fn headless_browser_needs_automation_and_a_temp_profile() {
        let roots = vec!["/tmp".to_string()];
        let c = "/opt/Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing --enable-automation --user-data-dir=/tmp/pw-1";
        assert_eq!(headless_profile(c, &roots).as_deref(), Some("/tmp/pw-1"));
        assert!(headless_profile(&c.replace("/tmp/pw-1", "/home/x"), &roots).is_none());
        assert!(headless_profile(&format!("{c} --type=renderer"), &roots).is_none());
        assert!(headless_profile(&c.replace("--enable-automation", ""), &roots).is_none());
    }

    #[test]
    fn simulator_device_id_is_read_from_its_folder() {
        let id = "aaaaaaaa-1111-2222-3333-444444444444";
        assert_eq!(
            device_of(&format!("/opt/Sim/Devices/{id}/data/launchd_sim")).as_deref(),
            Some("AAAAAAAA-1111-2222-3333-444444444444")
        );
        assert!(device_of(&format!("/opt/Sim/Devices/{id}")).is_none());
        assert!(device_of("/opt/Sim/Devices/not-an-id/x").is_none());
    }
}
