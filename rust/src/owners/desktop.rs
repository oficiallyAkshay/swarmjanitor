//! The reader for the Claude desktop app: its session records and its worktree registry, from every app folder
//! (`Claude` and each `Claude-*`). Port of `src/owners/desktop.mjs`.
//!
//!   no        an unarchived record names the item (a session with no process is paused, not over), or only the
//!             app's registry names it
//!   yes       the item is exactly what an archived record names, and no unarchived one names it (an archived side
//!             chat names nothing: it is archived while it runs, in its parent's folder)
//!   not mine  nothing names it, or a record that named it has vanished
//!
//! A record that vanished is never taken for archived. If several vanish between two looks, the reader refuses to
//! answer for that run. Each record is cut to its paths, ids and archived flag as it is read, kept in the cache and
//! read again only when its time or size changes. A record or registry that cannot be read is an error.

use super::transcripts::Transcripts;
use super::{path_keys, under, Answer, Item, OwnerError};
use crate::json::{parse, Json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;

/// One session record, cut to what the reader needs.
#[derive(Debug, Clone, Default)]
pub struct Record {
    paths: Vec<String>,
    ids: Vec<String>,
    cli: Option<String>,
    cwds: Vec<String>,
    archived: bool,
    side: bool,
}

/// What the reader keeps between looks.
#[derive(Default)]
pub struct DesktopCache {
    records: HashMap<String, (String, Record)>,
    pub vanished: bool,
}

fn is_app_folder(n: &str) -> bool {
    n == "Claude" || n.strip_prefix("Claude-").is_some_and(|r| !r.is_empty())
}

/// `path`, and the same file in each sibling app folder when it sits in the one named `Claude`.
pub fn app_folder_copies(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let Some(at) = parts.iter().rposition(|p| *p == "Claude") else {
        return vec![path.to_string()];
    };
    if at < 1 || at >= parts.len() - 1 {
        return vec![path.to_string()];
    }
    let base = parts[..at].join("/");
    let rest = parts[at + 1..].join("/");
    let Ok(ents) = fs::read_dir(&base) else {
        return vec![path.to_string()];
    };
    let mut names: Vec<String> = ents
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_app_folder(n))
        .collect();
    names.sort();
    let mut out = vec![path.to_string()];
    for n in names {
        let copy = format!("{base}/{n}/{rest}");
        if !out.contains(&copy) {
            out.push(copy);
        }
    }
    out
}

/// The registry entries' paths, or `Err(missing)`: `missing` is true when no copy of the file exists.
fn read_registry(path: &str) -> Result<Vec<String>, (&'static str, bool)> {
    let mut entries = Vec::new();
    let mut readable = 0;
    let mut missing = true;
    for file in app_folder_copies(path) {
        let text = match fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(("no readable app worktree registry", false)),
        };
        let Some(parsed) = parse(&text) else {
            return Err(("no readable app worktree registry", false));
        };
        missing = false;
        let worktrees = parsed.get("worktrees");
        if parsed.get("schemaVersion").and_then(Json::as_int) != Some(2)
            || !worktrees.is_some_and(Json::is_object)
        {
            return Err(("unknown app worktree registry schema", false));
        }
        readable += 1;
        for e in worktrees.map(Json::values).unwrap_or_default() {
            if let Some(p) = e.get("path").and_then(Json::as_str) {
                entries.push(p.to_string());
            }
        }
    }
    if readable == 0 {
        return Err(("no readable app worktree registry", missing));
    }
    Ok(entries)
}

/// The keys of a record the reader needs. Every other value (a record holds up to a megabyte of settings and
/// snapshots) is skipped over without being built.
const WANTED: [&str; 8] = [
    "cwd",
    "worktreePath",
    "originCwd",
    "sessionId",
    "cliSessionId",
    "isArchived",
    "spawnedFrom",
    "btwLoweredFrom",
];

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
        i += 1;
    }
    i
}

/// The end of the string whose opening quote is at `i`.
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    let mut at = i + 1;
    while let Some(&c) = b.get(at) {
        match c {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
    None
}

/// The end of the value that starts at `i`.
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => string_end(b, i),
        b'{' | b'[' => {
            let (mut depth, mut at) = (0usize, i);
            while let Some(&c) = b.get(at) {
                match c {
                    b'"' => {
                        at = string_end(b, at)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            None
        }
        _ => {
            let n = b[i..]
                .iter()
                .take_while(|c| !matches!(c, b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t'))
                .count();
            (n > 0).then_some(i + n)
        }
    }
}

/// The wanted top-level values of the object in `b`, as `(key, value)`; `None` when it is not one JSON object.
fn top_level(b: &[u8]) -> Option<Vec<(String, Json)>> {
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        // Not an object: it names nothing, but it must still be JSON.
        return parse(std::str::from_utf8(b).ok()?).map(|_| Vec::new());
    }
    i = skip_ws(b, i + 1);
    let mut out: Vec<(String, Json)> = Vec::new();
    if b.get(i) == Some(&b'}') {
        return (skip_ws(b, i + 1) == b.len()).then_some(out);
    }
    loop {
        if b.get(i) != Some(&b'"') {
            return None;
        }
        let key_end = string_end(b, i)?;
        let key = &b[i + 1..key_end - 1];
        i = skip_ws(b, key_end);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        let end = value_end(b, i)?;
        let wanted = std::str::from_utf8(key)
            .ok()
            .filter(|k| WANTED.contains(k) && !out.iter().any(|(o, _)| o == k));
        // A key with an escape in it is no wanted key; the value is still checked to end properly.
        if let Some(k) = wanted {
            let v = parse(std::str::from_utf8(&b[i..end]).ok()?)?;
            out.push((k.to_string(), v));
        }
        i = skip_ws(b, end);
        match b.get(i)? {
            b',' => i = skip_ws(b, i + 1),
            b'}' => return (skip_ws(b, i + 1) == b.len()).then_some(out),
            _ => return None,
        }
    }
}

fn cut_record(file: &str) -> Result<Record, OwnerError> {
    let bytes = fs::read(file).map_err(|_| OwnerError::new("a session record cannot be read"))?;
    let r = top_level(&bytes)
        .map(Json::Obj)
        .ok_or_else(|| OwnerError::new("a session record is not JSON"))?;
    drop(bytes);
    let text_of = |k: &str| {
        r.get(k)
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let spawned = r.get("spawnedFrom");
    Ok(Record {
        paths: ["cwd", "worktreePath", "originCwd"]
            .iter()
            .filter_map(|k| text_of(k))
            .collect(),
        ids: ["sessionId", "cliSessionId"]
            .iter()
            .filter_map(|k| text_of(k))
            .collect(),
        cli: text_of("cliSessionId"),
        cwds: ["cwd", "originCwd"]
            .iter()
            .filter_map(|k| text_of(k))
            .collect(),
        archived: r.get("isArchived").is_some_and(Json::is_true),
        side: spawned.is_some_and(|s| {
            s.get("sideSession").is_some_and(Json::is_true)
                || s.get("btw").is_some_and(Json::is_true)
        }) || r.get("btwLoweredFrom").is_some(),
    })
}

/// Every record under each of `dirs`, through the cache. A record that vanished is dropped, and counted.
fn read_records(dirs: &[String], cache: &mut DesktopCache) -> Result<Vec<Record>, OwnerError> {
    let mut seen: HashSet<String> = HashSet::new();
    fn walk(
        d: &str,
        depth: u32,
        cache: &mut DesktopCache,
        seen: &mut HashSet<String>,
    ) -> Result<(), OwnerError> {
        let base = under(d);
        let ents =
            fs::read_dir(d).map_err(|_| OwnerError::new("a session folder cannot be read"))?;
        for e in ents.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let p = format!("{base}{name}");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && depth > 0 {
                walk(&p, depth - 1, cache, seen)?;
            } else if ft.is_file() && name.ends_with(".json") {
                let md = fs::metadata(&p)
                    .map_err(|_| OwnerError::new("a session record cannot be read"))?;
                let key = format!("{}.{}:{}", md.mtime(), md.mtime_nsec(), md.len());
                if cache.records.get(&p).map(|r| &r.0) != Some(&key) {
                    cache.records.insert(p.clone(), (key, cut_record(&p)?));
                }
                seen.insert(p);
            }
        }
        Ok(())
    }
    // No folder: the app holds no session here, and nothing is taken as vanished.
    for dir in dirs {
        if Path::new(dir).exists() {
            walk(dir, 4, cache, &mut seen)?;
        }
    }
    let mut vanished = 0;
    for file in cache.records.keys().cloned().collect::<Vec<_>>() {
        if seen.contains(&file) || !dirs.iter().any(|d| file.starts_with(d.as_str())) {
            continue;
        }
        // A whole account folder that went (a sign-out) is not a vanished record.
        if !seen.is_empty() && Path::new(&file).parent().is_some_and(Path::exists) {
            vanished += 1;
        }
        cache.records.remove(&file);
    }
    // Several at once look like the app's trouble, not the person's: nothing is answered for.
    if vanished > 1 {
        cache.vanished = true;
    }
    if cache.vanished {
        return Err(OwnerError::new("several session records vanished at once"));
    }
    let mut files: Vec<&String> = seen.iter().collect();
    files.sort();
    Ok(files
        .into_iter()
        .map(|f| cache.records[f].1.clone())
        .collect())
}

/// `path` and each folder above it.
fn with_parents(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    let mut p = path;
    while let Some(i) = p.rfind('/') {
        p = &p[..i];
        out.push(if p.is_empty() {
            "/".to_string()
        } else {
            p.to_string()
        });
        if p.is_empty() {
            break;
        }
    }
    out
}

pub struct DesktopOwner {
    all: Vec<Record>,
    listed: HashSet<String>,
    by_id: HashMap<String, bool>,
    by_path: HashMap<String, bool>,
    above: HashSet<String>,
    short: Option<HashMap<String, bool>>,
    transcripts: Rc<RefCell<Transcripts>>,
}

fn note(map: &mut HashMap<String, bool>, key: String, open: bool) {
    let was = map.get(&key) == Some(&true);
    map.insert(key, open || was);
}

impl DesktopOwner {
    /// `registry_path` is `None` when the app's data folder is not there.
    pub fn new(
        sessions_dir: &str,
        registry_path: Option<&str>,
        cache: &mut DesktopCache,
        transcripts: Rc<RefCell<Transcripts>>,
    ) -> Result<DesktopOwner, OwnerError> {
        let all = read_records(&app_folder_copies(sessions_dir), cache)?;
        let mut listed = HashSet::new();
        if let Some(path) = registry_path {
            match read_registry(path) {
                Ok(paths) => listed = paths.iter().flat_map(|p| path_keys(p)).collect(),
                Err((_, true)) => {}
                Err((why, false)) => return Err(OwnerError::new(why)),
            }
        }
        let (mut by_id, mut by_path, mut above) = (HashMap::new(), HashMap::new(), HashSet::new());
        for r in &all {
            if r.archived && r.side {
                continue;
            }
            for id in &r.ids {
                note(&mut by_id, id.clone(), !r.archived);
            }
            for path in &r.paths {
                for key in path_keys(path) {
                    note(&mut by_path, key.clone(), !r.archived);
                    if !r.archived {
                        above.extend(with_parents(&key));
                    }
                }
            }
        }
        Ok(DesktopOwner {
            all,
            listed,
            by_id,
            by_path,
            above,
            short: None,
            transcripts,
        })
    }

    /// A number for the records that give the questions: a kept map is good only for the same ones.
    fn records_sig(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for r in &self.all {
            r.cli.hash(&mut h);
            r.cwds.hash(&mut h);
            r.archived.hash(&mut h);
            r.side.hash(&mut h);
        }
        h.finish()
    }

    fn by_short(&mut self, n: &str) -> Option<bool> {
        if self.short.is_none() {
            // Sessions the stream named nothing for give the map of the last look back, with no question asked.
            let sig = self.records_sig();
            if let Some(kept) = self.transcripts.borrow().desktop_memo(sig) {
                self.short = Some(kept.clone());
            }
        }
        if self.short.is_none() {
            let sig = self.records_sig();
            let mut short = HashMap::new();
            for r in &self.all {
                let Some(cli) = &r.cli else { continue };
                if r.archived && r.side {
                    continue;
                }
                let (own, every) = self
                    .transcripts
                    .borrow_mut()
                    .short_scratches_of(cli, &r.cwds);
                // Every number a session names keeps; only its own, last one can say it is over.
                if !r.archived {
                    for number in every {
                        note(&mut short, number, true);
                    }
                } else if let Some(own) = own {
                    note(&mut short, own, false);
                }
            }
            self.transcripts
                .borrow_mut()
                .keep_desktop_memo(sig, short.clone());
            self.short = Some(short);
        }
        self.short.as_ref().and_then(|m| m.get(n).copied())
    }

    pub fn ask(&mut self, item: &Item) -> Answer {
        let keys = path_keys(&item.path);
        let mut found: Vec<Option<bool>> =
            vec![item.id.as_ref().and_then(|id| self.by_id.get(id).copied())];
        found.extend(keys.iter().map(|k| self.by_path.get(k).copied()));
        if let Some(n) = &item.short_scratch {
            found.push(self.by_short(n));
        }
        if found.contains(&Some(true)) || keys.iter().any(|k| self.above.contains(k)) {
            return Answer::no("an unarchived app session names it");
        }
        if found.contains(&Some(false)) {
            return Answer::yes();
        }
        if keys.iter().any(|k| self.listed.contains(k)) {
            Answer::no("the app's registry names it")
        } else {
            Answer::NotMine
        }
    }
}
