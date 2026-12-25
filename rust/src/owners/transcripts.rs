//! What Claude's transcripts (`<history>/<folder>/<id>.jsonl`, subagents below them) say about a path. Port of
//! `src/owners/transcripts.mjs`. Two questions, both answered by reading each file once and, after that, only what was
//! added to it (the cache keeps the offset, never anything a session said):
//!
//!   - `short_scratches_of`: the short scratch numbers (`s/<number>`) a session's own lines name.
//!   - `mentioned`: whether a transcript changed since a time names a path under a given folder.
//!
//! The history holds about 20,000 folders, so the list of them is kept on disk: a folder whose change print (time and
//! inode) still holds has the same entries and is not read again, and a new engine loads the list instead of reading
//! every folder. A look that finds nothing changed reads no folder (`folders_read` counts the folders opened).

use super::under;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// How many levels of folders below the history folder are listed.
const DEPTH: usize = 3;
/// The list is written again at most this often once it exists, and only when a folder changed.
const KEEP_EVERY_MS: i64 = 60 * 60_000;
const HEADER: &str = "swarmjanitor-transcripts 1";
const SEP: char = '\u{1f}';

/// The folder name Claude derives from a working directory.
pub fn claude_scratch_name(p: &str) -> String {
    p.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// One row of the kept list: folder, print (time, inode), folders below, transcripts.
type KeptRow = (String, u64, u64, Vec<String>, Vec<String>);

#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// The change print: modified time (ns) and inode.
    ms: u64,
    ino: u64,
    subs: Vec<String>,
    kids: Vec<Option<Node>>,
    files: Vec<String>,
}

fn print_of(md: &fs::Metadata) -> (u64, u64) {
    (
        md.mtime() as u64 * 1_000_000_000 + md.mtime_nsec() as u64,
        md.ino(),
    )
}

/// The transcripts of one look: `names[i]` is the file's name and `bases[dir_of[i]]` its folder.
#[derive(Default)]
struct Listing {
    bases: Vec<String>,
    names: Vec<String>,
    dir_of: Vec<u32>,
    by_name: Option<HashMap<String, Vec<u32>>>,
    stats: HashMap<u32, Option<(f64, u64)>>,
    /// Stats of the look before, by file, for a listing made again: a file the stream did not name is not measured again.
    carry: HashMap<String, (f64, u64)>,
    /// The folders this listing holds.
    folders: u64,
    /// The files measured with `metadata`.
    statted: u64,
}

impl Listing {
    fn file(&self, i: u32) -> String {
        format!(
            "{}{}",
            self.bases[self.dir_of[i as usize] as usize], self.names[i as usize]
        )
    }

    /// `(mtime in ms, size)` of file `i`, read once; `None` when it is gone.
    fn stat(&mut self, i: u32) -> Option<(f64, u64)> {
        if let Some(st) = self.stats.get(&i) {
            return *st;
        }
        let file = self.file(i);
        let st = match self.carry.remove(&file) {
            Some(kept) => Some(kept),
            None => {
                self.statted += 1;
                fs::metadata(&file).ok().map(|m| (mtime_ms(&m), m.len()))
            }
        };
        self.stats.insert(i, st);
        st
    }

    fn index(&mut self) -> &HashMap<String, Vec<u32>> {
        if self.by_name.is_none() {
            let mut m: HashMap<String, Vec<u32>> = HashMap::new();
            for (i, n) in self.names.iter().enumerate() {
                m.entry(n.clone()).or_default().push(i as u32);
            }
            self.by_name = Some(m);
        }
        self.by_name.get_or_insert_with(HashMap::new)
    }

    /// Lets go of what was measured of `file` (a path), so the next question measures it again.
    fn forget(&mut self, file: &str) {
        let name = file.rsplit('/').next().unwrap_or(file).to_string();
        let found: Vec<u32> = self.index().get(&name).cloned().unwrap_or_default();
        for i in found {
            if self.file(i) == file {
                self.stats.remove(&i);
            }
        }
    }

    /// What was measured, by file.
    fn measured(&self) -> HashMap<String, (f64, u64)> {
        self.stats
            .iter()
            .filter_map(|(i, st)| st.map(|st| (self.file(*i), st)))
            .collect()
    }
}

fn mtime_ms(m: &fs::Metadata) -> f64 {
    m.mtime() as f64 * 1000.0 + m.mtime_nsec() as f64 / 1e6
}

/// What a past look read of one transcript for short scratch numbers.
#[derive(Default, Clone)]
struct ShortHit {
    at: u64,
    all: Vec<String>,
    own: Option<String>,
}

struct MentionHit {
    key: String,
    at: u64,
    names: HashSet<String>,
}

/// The transcripts under one history folder, with what is kept between looks.
pub struct Transcripts {
    history_dir: String,
    /// The file the list of folders is kept in, or `None` to keep it in memory only.
    store: Option<String>,
    tree: Option<Node>,
    loaded: bool,
    kept_at: Option<i64>,
    listing: Option<Listing>,
    short: HashMap<String, ShortHit>,
    mentions: HashMap<String, MentionHit>,
    /// The folders opened to be listed, in all.
    pub folders_read: u64,
    /// Event mode: the file event stream names the folders that changed, so a look trusts every other folder.
    events: bool,
    /// True once one full look ran in event mode and no event has been lost since.
    synced: bool,
    /// Folders the stream named since the last look (paths as the stream gives them, no trailing slash).
    dirty: HashSet<String>,
    /// The folders a look trusted with no `lstat`, in all.
    pub folders_trusted: u64,
    /// Transcripts the stream named as changed in place since the last look.
    dirty_files: HashSet<String>,
    /// The listing of the last look is kept: the next look uses it when the stream named no folder.
    stale: bool,
    /// Files measured by listings already let go.
    statted_before: u64,
}

impl Transcripts {
    pub fn new(history_dir: &str, store: Option<&str>) -> Transcripts {
        Transcripts {
            history_dir: history_dir.to_string(),
            store: store.map(str::to_string),
            tree: None,
            loaded: false,
            kept_at: None,
            listing: None,
            short: HashMap::new(),
            mentions: HashMap::new(),
            folders_read: 0,
            events: false,
            synced: false,
            dirty: HashSet::new(),
            folders_trusted: 0,
            dirty_files: HashSet::new(),
            stale: false,
            statted_before: 0,
        }
    }

    /// Feeds this reader from the file event stream: after one full look, a look reads only the folders named by
    /// `note_dirty` and trusts the rest with no `lstat`. `history_dir` must be given as the stream names paths (every
    /// symlink resolved).
    pub fn attach_events(&mut self) {
        self.events = true;
        self.synced = false;
    }

    /// The stream named these folders as changed since the last call.
    pub fn note_dirty(&mut self, folders: &[String]) {
        if self.events {
            self.dirty
                .extend(folders.iter().map(|f| f.trim_end_matches('/').to_string()));
        }
    }

    /// The stream named these transcripts as changed in place since the last call (the file level stream). Only
    /// these are measured again by the next look; a file made or removed is named by its folder through `note_dirty`.
    pub fn note_dirty_files(&mut self, files: &[String]) {
        if self.events {
            self.dirty_files.extend(files.iter().cloned());
        }
    }

    /// The transcripts measured with `metadata`, in all.
    pub fn files_statted(&self) -> u64 {
        self.statted_before + self.listing.as_ref().map_or(0, |l| l.statted)
    }

    /// The stream lost events: the next look checks every folder and every file again, then goes back to trusting the stream.
    pub fn events_lost(&mut self) {
        self.synced = false;
        self.dirty.clear();
        self.dirty_files.clear();
    }

    /// Ends the look. In event mode the listing is kept (and the files it measured): the next look uses it as it is
    /// when the stream named no folder, else lists again, reading only the folders that changed.
    pub fn end_look(&mut self) {
        if self.events && self.synced && self.listing.is_some() {
            self.stale = true;
        } else if let Some(old) = self.listing.take() {
            self.statted_before += old.statted;
        }
    }

    fn load_kept(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(store) = &self.store else { return };
        let Ok(text) = fs::read_to_string(store) else {
            return;
        };
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
        if head.len() != 3 || head[0] != HEADER || head[1] != self.history_dir {
            return;
        }
        let Ok(at) = head[2].parse::<i64>() else {
            return;
        };
        let mut rows: Vec<KeptRow> = Vec::new();
        let mut complete = false;
        for line in lines {
            if line == "end" {
                complete = true;
                break;
            }
            let f: Vec<&str> = line.split('\t').collect();
            let print: Vec<&str> = f.get(1).copied().unwrap_or("").split(':').collect();
            let (Some(rel), 4, 2) = (f.first(), f.len(), print.len()) else {
                return;
            };
            let (Ok(ms), Ok(ino)) = (print[0].parse(), print[1].parse()) else {
                return;
            };
            let split = |s: &str| -> Vec<String> {
                s.split(SEP)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .collect()
            };
            rows.push((rel.to_string(), ms, ino, split(f[2]), split(f[3])));
        }
        if !complete {
            return;
        }
        let depth_of = |rel: &str| {
            if rel.is_empty() {
                0
            } else {
                rel.split('/').count()
            }
        };
        let mut nodes: HashMap<String, Node> = rows
            .into_iter()
            .map(|(rel, ms, ino, subs, files)| {
                // A folder at the lowest level listed has no folders below it in the tree.
                let subs = if depth_of(&rel) < DEPTH {
                    subs
                } else {
                    Vec::new()
                };
                let kids = subs.iter().map(|_| None).collect();
                (
                    rel,
                    Node {
                        ms,
                        ino,
                        subs,
                        kids,
                        files,
                    },
                )
            })
            .collect();
        // Join each folder to its parent, deepest first.
        let mut rels: Vec<String> = nodes.keys().cloned().collect();
        rels.sort_by_key(|r| std::cmp::Reverse(depth_of(r)));
        for rel in rels {
            if rel.is_empty() {
                continue;
            }
            let (parent, name) = match rel.rfind('/') {
                Some(i) => (rel[..i].to_string(), rel[i + 1..].to_string()),
                None => (String::new(), rel.clone()),
            };
            if let Some(kid) = nodes.remove(&rel) {
                if let Some(p) = nodes.get_mut(&parent) {
                    if let Some(k) = p.subs.iter().position(|s| *s == name) {
                        p.kids[k] = Some(kid);
                    }
                }
            }
        }
        if let Some(root) = nodes.remove("") {
            if self.tree.is_none() {
                self.tree = Some(root);
            }
        }
        self.kept_at = Some(at);
    }

    /// Writes the folders to the list: the first listing with no list, then at most once in `KEEP_EVERY_MS`, when one changed.
    fn keep(&mut self, changed: bool, now: i64) {
        let Some(store) = self.store.clone() else {
            return;
        };
        if let Some(at) = self.kept_at {
            if !(changed && now - at >= KEEP_EVERY_MS) {
                return;
            }
        }
        self.kept_at = Some(now);
        let mut out = format!("{HEADER}\t{}\t{now}\n", self.history_dir);
        fn rows(rel: &str, node: &Node, out: &mut String) -> bool {
            let bad = |s: &String| s.contains(['\t', '\n', SEP]);
            if node.subs.iter().chain(node.files.iter()).any(bad) {
                return false;
            }
            let join = |v: &Vec<String>| v.join(&SEP.to_string());
            out.push_str(&format!(
                "{rel}\t{}:{}\t{}\t{}\n",
                node.ms,
                node.ino,
                join(&node.subs),
                join(&node.files)
            ));
            for (k, sub) in node.subs.iter().enumerate() {
                if let Some(kid) = &node.kids[k] {
                    let at = if rel.is_empty() {
                        sub.clone()
                    } else {
                        format!("{rel}/{sub}")
                    };
                    if !rows(&at, kid, out) {
                        return false;
                    }
                }
            }
            true
        }
        let ok = self.tree.as_ref().is_some_and(|t| rows("", t, &mut out));
        if !ok {
            return;
        }
        out.push_str("end\n");
        // The list is this engine's own cache: written whole, and a list without its last line is not used.
        if let Ok(mut f) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(store)
        {
            let _ = std::io::Write::write_all(&mut f, out.as_bytes());
        }
    }

    /// The folder `dir` as it is now: `known` when its print still holds, else read again, keeping the folders below
    /// that are still there. `None` when it is no folder or cannot be read.
    fn read_folder(
        &mut self,
        dir: &Path,
        known: Option<Node>,
        depth: usize,
        changed: &mut bool,
    ) -> Option<Node> {
        if self.events && self.synced && known.is_some() {
            let named = dir
                .to_str()
                .is_some_and(|d| self.dirty.contains(d.trim_end_matches('/')));
            if !named {
                self.folders_trusted += 1;
                return known;
            }
        }
        let md = fs::metadata(dir).ok()?;
        if !md.is_dir() {
            return None;
        }
        let (ms, ino) = print_of(&md);
        if let Some(k) = &known {
            if k.ms == ms && k.ino == ino {
                return known;
            }
        }
        let ents = fs::read_dir(dir).ok()?;
        self.folders_read += 1;
        *changed = true;
        let mut subs = Vec::new();
        let mut files = Vec::new();
        for e in ents.flatten() {
            let (Ok(ft), Ok(name)) = (e.file_type(), e.file_name().into_string()) else {
                continue;
            };
            if ft.is_dir() {
                if depth > 0 {
                    subs.push(name);
                }
            } else if ft.is_file() && name.ends_with(".jsonl") {
                files.push(name);
            }
        }
        subs.sort();
        files.sort();
        let mut was: HashMap<String, Option<Node>> = HashMap::new();
        if let Some(k) = known {
            for (name, kid) in k.subs.into_iter().zip(k.kids) {
                was.insert(name, kid);
            }
        }
        let kids = subs.iter().map(|s| was.remove(s).flatten()).collect();
        Some(Node {
            ms,
            ino,
            subs,
            kids,
            files,
        })
    }

    fn walk(
        &mut self,
        dir: &Path,
        base: &str,
        known: Option<Node>,
        depth: usize,
        changed: &mut bool,
        l: &mut Listing,
    ) -> Option<Node> {
        let mut node = self.read_folder(dir, known, depth, changed)?;
        l.folders += 1;
        for k in 0..node.subs.len() {
            let sub = dir.join(&node.subs[k]);
            let sub_base = format!("{base}{}/", node.subs[k]);
            let kid = node.kids[k].take();
            node.kids[k] = self.walk(&sub, &sub_base, kid, depth - 1, changed, l);
        }
        if !node.files.is_empty() {
            l.bases.push(base.to_string());
            let at = (l.bases.len() - 1) as u32;
            for name in &node.files {
                l.names.push(name.clone());
                l.dir_of.push(at);
            }
        }
        Some(node)
    }

    /// The listing of this look, made once per look.
    fn list(&mut self, now: i64) {
        let mut carry = HashMap::new();
        if let Some(l) = self.listing.as_mut() {
            if !self.stale {
                return;
            }
            self.stale = false;
            if self.events && self.synced && self.dirty.is_empty() {
                // The stream named no folder: the same folders, the same files, and only the named files measured again.
                self.folders_trusted += l.folders;
                for f in self.dirty_files.drain() {
                    l.forget(&f);
                }
                return;
            }
            if let Some(old) = self.listing.take() {
                self.statted_before += old.statted;
                if self.events && self.synced {
                    carry = old.measured();
                    for f in self.dirty_files.iter() {
                        carry.remove(f);
                    }
                }
            }
        }
        self.dirty_files.clear();
        self.load_kept();
        let dir = self.history_dir.clone();
        let mut l = Listing {
            carry,
            ..Listing::default()
        };
        let mut changed = false;
        let known = self.tree.take();
        self.tree = self.walk(
            Path::new(&dir),
            &under(&dir),
            known,
            DEPTH,
            &mut changed,
            &mut l,
        );
        self.keep(changed, now);
        if self.events {
            // The stream has said everything since this look began, or it has not started: either way this look is whole.
            self.synced = true;
            self.dirty.clear();
        }
        self.listing = Some(l);
    }

    fn listing(&mut self) -> &mut Listing {
        self.list(now_ms());
        self.listing.get_or_insert_with(Listing::default)
    }

    /// The transcripts of session `id`: in the folders of its working directories, or anywhere with its name.
    fn transcripts_of(&mut self, id: &str, cwds: &[String]) -> Vec<String> {
        let mut direct: Vec<String> = Vec::new();
        for c in cwds.iter().filter(|c| !c.is_empty()) {
            let f = format!(
                "{}/{}/{id}.jsonl",
                self.history_dir.trim_end_matches('/'),
                claude_scratch_name(c)
            );
            if Path::new(&f).exists() && !direct.contains(&f) {
                direct.push(f);
            }
        }
        if !direct.is_empty() {
            return direct;
        }
        let l = self.listing();
        let found = l
            .index()
            .get(&format!("{id}.jsonl"))
            .cloned()
            .unwrap_or_default();
        found.into_iter().map(|i| l.file(i)).collect()
    }

    /// The short scratch numbers session `id` names, as `(own, all)`: `own` is the last number on a line that carries
    /// the session's own id, `all` every number any line of its transcripts names. Only what a file gained is read.
    pub fn short_scratches_of(
        &mut self,
        id: &str,
        cwds: &[String],
    ) -> (Option<String>, Vec<String>) {
        let mut all: Vec<String> = Vec::new();
        let mut last_own = None;
        for file in self.transcripts_of(id, cwds) {
            let Ok(md) = fs::metadata(&file) else {
                continue;
            };
            let size = md.len();
            let mut hit = self
                .short
                .get(&file)
                .cloned()
                .filter(|h| h.at <= size)
                .unwrap_or_default();
            if hit.at < size {
                let mut found: Vec<String> = hit.all.clone();
                let mut last = hit.own.clone();
                let marker = format!("\"sessionId\":\"{id}\"");
                let at = read_lines(&file, hit.at, &mut |line| {
                    for n in scratch_numbers(line) {
                        if !found.contains(&n) {
                            found.push(n.clone());
                        }
                        if contains(line, marker.as_bytes()) {
                            last = Some(n);
                        }
                    }
                });
                // A file that could not be read says nothing, and is looked at again.
                hit = ShortHit {
                    at: at.unwrap_or(0),
                    all: found,
                    own: last,
                };
                if at.is_some() {
                    self.short.insert(file.clone(), hit.clone());
                }
            }
            for n in &hit.all {
                if !all.contains(n) {
                    all.push(n.clone());
                }
            }
            if hit.own.is_some() {
                last_own = hit.own.clone();
            }
        }
        (last_own, all)
    }

    /// True when a transcript changed at or after `since` (ms) names `path` by its full name, or a path inside it.
    /// `roots` are the `(dir, depth)` folders whose children are asked about; `skip` says which files to leave out.
    pub fn mentioned(
        &mut self,
        roots: &[(String, usize)],
        skip: &dyn Fn(&str) -> bool,
        path: &str,
        since: f64,
    ) -> bool {
        let key = roots
            .iter()
            .map(|(d, n)| format!("{}:{n}", short_root(d)))
            .collect::<Vec<_>>()
            .join("|");
        for (dir, depth) in roots {
            let root = short_root(dir);
            let p = short_root(path);
            if !p.starts_with(&format!("{root}/")) {
                continue;
            }
            let want = p[root.len() + 1..]
                .split('/')
                .take(*depth)
                .map(|s| s.split(is_name_end).next().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("/");
            let count = self.listing().names.len() as u32;
            for i in 0..count {
                // The listing is made once, above; a transcript older than `since` is passed over with no path built.
                let Some(l) = self.listing.as_mut() else {
                    break;
                };
                let Some((mtime, size)) = l.stat(i) else {
                    continue;
                };
                if mtime < since {
                    continue;
                }
                let file = l.file(i);
                if skip(&file) {
                    continue;
                }
                match self.names_of(&file, size, &key, roots) {
                    None => return true,
                    Some(names) if names.contains(&want) => return true,
                    Some(_) => {}
                }
            }
            return false;
        }
        // Not under a listed folder: nothing was read for it, so it cannot be told.
        true
    }

    /// The names transcript `file`, of size `size`, holds under `roots`; `None` when it cannot be read.
    fn names_of(
        &mut self,
        file: &str,
        size: u64,
        key: &str,
        roots: &[(String, usize)],
    ) -> Option<&HashSet<String>> {
        let mut hit = self
            .mentions
            .remove(file)
            .filter(|h| h.key == key && h.at <= size);
        if hit.as_ref().is_none_or(|h| h.at < size) {
            let (from, mut found) = hit.map(|h| (h.at, h.names)).unwrap_or((0, HashSet::new()));
            let at = read_lines(file, from, &mut |line| {
                for (dir, depth) in roots {
                    names_in(line, &short_root(dir), *depth, &mut found);
                }
            });
            // Unreadable: unknown, so every name counts as taken.
            hit = at.map(|at| MentionHit {
                key: key.to_string(),
                at,
                names: found,
            });
        }
        let hit = hit?;
        self.mentions.insert(file.to_string(), hit);
        self.mentions.get(file).map(|h| &h.names)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    find(hay, needle, 0).is_some()
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() || from > hay.len() - needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| hay[i..].starts_with(needle))
}

/// Calls `on_line` with each whole line of `file` from offset `from`; returns the offset after the last whole line,
/// or `None` when the file could not be read.
fn read_lines(file: &str, from: u64, on_line: &mut dyn FnMut(&[u8])) -> Option<u64> {
    let mut f = fs::File::open(file).ok()?;
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut r = BufReader::with_capacity(64 * 1024, f.by_ref());
    let mut at = from;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf).ok()?;
        if n == 0 || buf.last() != Some(&b'\n') {
            return Some(at);
        }
        at += n as u64;
        on_line(&buf);
    }
}

/// Where a name in a path ends inside JSON, a prompt or a command line.
fn is_name_end(c: char) -> bool {
    matches!(
        c,
        '/' | '"'
            | '\''
            | '\\'
            | '`'
            | ':'
            | ';'
            | ','
            | '('
            | ')'
            | '<'
            | '>'
            | '|'
            | '*'
            | '?'
            | '{'
            | '}'
            | '['
            | ']'
    ) || c.is_whitespace()
}

/// `root` without the `/private` macOS puts before `/var` and `/tmp`, and without a trailing slash.
fn short_root(root: &str) -> String {
    let r = ["/var/", "/tmp/"]
        .iter()
        .find(|p| {
            root.strip_prefix("/private")
                .is_some_and(|s| s.starts_with(**p))
        })
        .map_or(root, |_| &root["/private".len()..]);
    r.trim_end_matches('/').to_string()
}

/// The names (`depth` levels) the bytes name directly under `root`.
fn names_in(bytes: &[u8], root: &str, depth: usize, into: &mut HashSet<String>) {
    let prefix = format!("{root}/");
    let mut from = 0;
    while let Some(i) = find(bytes, prefix.as_bytes(), from) {
        from = i + prefix.len();
        let mut stop = from;
        while stop < bytes.len()
            && !(bytes[stop] < 128 && bytes[stop] != b'/' && is_name_end(bytes[stop] as char))
        {
            stop += 1;
        }
        let text = String::from_utf8_lossy(&bytes[from..stop]).into_owned();
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let mut parts: Vec<String> = Vec::new();
        for _ in 0..depth {
            let mut end = at;
            while end < chars.len() && !is_name_end(chars[end]) {
                end += 1;
            }
            if end == at {
                break;
            }
            parts.push(chars[at..end].iter().collect());
            if chars.get(end) != Some(&'/') {
                break;
            }
            at = end + 1;
        }
        if !parts.is_empty() {
            into.insert(parts.join("/"));
        }
    }
}

/// Each number of a `"scratchpadDirectory":"…<sep>s<sep>NUMBER<sep>scratchpad"` the line names.
fn scratch_numbers(line: &[u8]) -> Vec<String> {
    const KEY: &[u8] = b"\"scratchpadDirectory\":\"";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = find(line, KEY, from) {
        from = i + KEY.len();
        let Some(len) = line[from..].iter().position(|&c| c == b'"') else {
            break;
        };
        let value = &line[from..from + len];
        let is_sep = |c: &u8| *c == b'/' || *c == b'\\';
        let Some(rest) = value.strip_suffix(b"scratchpad") else {
            continue;
        };
        let seps = rest.iter().rev().take_while(|c| is_sep(c)).count();
        let rest = &rest[..rest.len() - seps];
        let digits = rest.iter().rev().take_while(|c| c.is_ascii_digit()).count();
        let rest = &rest[..rest.len() - digits];
        let seps2 = rest.iter().rev().take_while(|c| is_sep(c)).count();
        let rest = &rest[..rest.len() - seps2];
        if seps > 0
            && digits > 0
            && seps2 > 0
            && rest.last() == Some(&b's')
            && rest.len() >= 2
            && is_sep(&rest[rest.len() - 2])
        {
            out.push(
                String::from_utf8_lossy(
                    &line[from + len - 10 - seps - digits..from + len - 10 - seps],
                )
                .into_owned(),
            );
        }
    }
    out
}
