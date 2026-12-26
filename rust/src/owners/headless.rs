//! The reader for Claude's per-process session files, `~/.claude/sessions/<pid>.json`. Port of
//! `src/owners/headless.mjs`.
//!
//!   no        a running process's session names the item
//!   yes       the item is the session's own scratch folder (named by its id) or exactly its working directory, the
//!             session is headless (started by a program), its process is gone, and no other transcript names the
//!             item (a helper that ran inside a folder does not end its parent's)
//!   not mine  anything else: a session a person started can be resumed, and the desktop app's own records say when
//!             its sessions are over
//!
//! A file that cannot be read is an error, which keeps every item.

use super::transcripts::Transcripts;
use super::{path_keys, within, Answer, Item, OwnerError};
use crate::json::{parse, Json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::rc::Rc;

#[derive(Debug, Clone)]
struct Session {
    id: String,
    cwd: Option<String>,
}

pub struct HeadlessOwner {
    paths: Vec<String>,
    ids: HashSet<String>,
    running: Vec<Session>,
    over_ids: HashSet<String>,
    over_cwds: HashSet<String>,
    over_raw: Vec<String>,
    short: Option<HashSet<String>>,
    own: HashMap<String, bool>,
    transcripts: Rc<RefCell<Transcripts>>,
}

impl HeadlessOwner {
    /// `seen` is what the cache keeps of headless sessions from past looks, by id: their working directory.
    pub fn new(
        headless_dir: &str,
        seen: &mut HashMap<String, Option<String>>,
        alive: &dyn Fn(i32) -> bool,
        transcripts: Rc<RefCell<Transcripts>>,
    ) -> Result<HeadlessOwner, OwnerError> {
        let mut running: Vec<Session> = Vec::new();
        let mut over: Vec<Session> = Vec::new();
        let mut present: HashSet<String> = HashSet::new();
        let mut names: Vec<String> = Vec::new();
        if Path::new(headless_dir).exists() {
            let ents = fs::read_dir(headless_dir)
                .map_err(|_| OwnerError::new("the session files cannot be listed"))?;
            names = ents
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.ends_with(".json"))
                .collect();
            names.sort();
        }
        for name in names {
            let text = match fs::read_to_string(format!(
                "{}/{name}",
                headless_dir.trim_end_matches('/')
            )) {
                Ok(t) => t,
                // removed since the listing: its session ended
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(OwnerError::new("a session file cannot be read")),
            };
            let r = parse(&text).ok_or_else(|| OwnerError::new("a session file is not JSON"))?;
            let (Some(pid), Some(id)) = (
                r.get("pid").and_then(Json::as_int),
                r.get("sessionId").and_then(Json::as_str),
            ) else {
                continue;
            };
            let cwd = r.get("cwd").and_then(Json::as_str).map(str::to_string);
            let headless = r
                .get("entrypoint")
                .and_then(Json::as_str)
                .is_some_and(|e| e.starts_with("sdk"));
            present.insert(id.to_string());
            let s = Session {
                id: id.to_string(),
                cwd,
            };
            if headless {
                seen.insert(s.id.clone(), s.cwd.clone());
            }
            if alive(pid as i32) {
                running.push(s);
            } else if headless {
                over.retain(|o| o.id != s.id);
                over.push(s);
            }
        }
        for (id, cwd) in seen.iter() {
            if !present.contains(id) {
                over.retain(|o| o.id != *id);
                over.push(Session {
                    id: id.clone(),
                    cwd: cwd.clone(),
                });
            }
        }
        let paths = running
            .iter()
            .filter_map(|s| s.cwd.as_deref())
            .flat_map(path_keys)
            .collect();
        let ids = running.iter().map(|s| s.id.clone()).collect();
        let over_ids = over.iter().map(|s| s.id.clone()).collect();
        let over_cwds = over
            .iter()
            .filter_map(|s| s.cwd.as_deref())
            .flat_map(path_keys)
            .collect();
        let over_raw = over.iter().filter_map(|s| s.cwd.clone()).collect();
        Ok(HeadlessOwner {
            paths,
            ids,
            running,
            over_ids,
            over_cwds,
            over_raw,
            short: None,
            own: HashMap::new(),
            transcripts,
        })
    }

    /// A number for the running sessions and their folders: a kept result is good only for the same ones.
    fn running_sig(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for s in &self.running {
            s.id.hash(&mut h);
            s.cwd.hash(&mut h);
        }
        h.finish()
    }

    fn running_names(&mut self, item: &Item, keys: &[String]) -> bool {
        if item.id.as_ref().is_some_and(|id| self.ids.contains(id))
            || self.paths.iter().any(|p| keys.iter().any(|k| within(p, k)))
        {
            return true;
        }
        let Some(n) = &item.short_scratch else {
            return false;
        };
        if self.short.is_none() {
            // Sessions the stream named nothing for give the set of the last look back, with no question asked.
            let sig = self.running_sig();
            if let Some(kept) = self.transcripts.borrow().headless_memo(sig) {
                self.short = Some(kept.clone());
            }
        }
        if self.short.is_none() {
            let sig = self.running_sig();
            let mut set = HashSet::new();
            for s in &self.running {
                if let Some(cwd) = &s.cwd {
                    set.extend(
                        self.transcripts
                            .borrow_mut()
                            .short_scratches_of(&s.id, std::slice::from_ref(cwd))
                            .1,
                    );
                }
            }
            self.transcripts
                .borrow_mut()
                .keep_headless_memo(sig, set.clone());
            self.short = Some(set);
        }
        self.short.as_ref().is_some_and(|s| s.contains(n))
    }

    /// Any transcript but the over sessions' own that changed after the item was made names it.
    fn named_by_other(&mut self, item: &Item) -> bool {
        let mut dirs: Vec<String> = Vec::new();
        for raw in self.over_raw.iter().filter(|p| Path::new(p).exists()) {
            if let Some(parent) = Path::new(raw).parent().and_then(Path::to_str) {
                if !dirs.iter().any(|d| d == parent) {
                    dirs.push(parent.to_string());
                }
            }
        }
        let roots: Vec<(String, usize)> = dirs.into_iter().map(|d| (d, 1)).collect();
        let Ok(md) = fs::symlink_metadata(&item.path) else {
            return true;
        };
        let since = md
            .created()
            .ok()
            .or_else(|| md.modified().ok())
            .map_or(0.0, |t| {
                t.duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
            });
        // Whether a transcript is an over session's own, worked out once for each file: thousands of items ask about the same files.
        let own = RefCell::new(std::mem::take(&mut self.own));
        let over_ids = &self.over_ids;
        let skip = |file: &str| {
            *own.borrow_mut().entry(file.to_string()).or_insert_with(|| {
                let stem = Path::new(file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map_or("", |n| n.trim_end_matches(".jsonl"));
                over_ids.contains(stem)
                    || over_ids.iter().any(|id| file.contains(&format!("/{id}/")))
            })
        };
        let named = self
            .transcripts
            .borrow_mut()
            .mentioned(&roots, &skip, &item.path, since);
        self.own = own.into_inner();
        named
    }

    pub fn ask(&mut self, item: &Item) -> Answer {
        let keys = path_keys(&item.path);
        if self.running_names(item, &keys) {
            return Answer::no("its session's process is running");
        }
        if item
            .id
            .as_ref()
            .is_some_and(|id| self.over_ids.contains(id))
        {
            return Answer::yes();
        }
        if keys.iter().any(|k| self.over_cwds.contains(k)) && !self.named_by_other(item) {
            Answer::yes()
        } else {
            Answer::NotMine
        }
    }
}
