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
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// How many levels of folders below the history folder are listed.
const DEPTH: usize = 3;
/// The list is written again at most this often once it exists, and only when a folder changed.
const KEEP_EVERY_MS: i64 = 60 * 60_000;
const HEADER: &str = "swarmjanitor-transcripts 1";
const SEP: char = '\u{1f}';
/// Between the names of one folder held in memory: a byte no file name holds.
const NUL: char = '\0';

/// The names in `joined` (names end to end, each followed by `NUL` but the last).
fn names(joined: &str) -> impl Iterator<Item = &str> {
    joined.split(NUL).filter(|n| !n.is_empty())
}

/// The folder name Claude derives from a working directory.
pub fn claude_scratch_name(p: &str) -> String {
    p.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// The change print: modified time (ns) and inode.
    ms: u64,
    ino: u64,
    /// The names of the folders below, sorted, joined by `NUL`.
    subs: Box<str>,
    /// `kids[k]` is the folder named by the `k`th of `subs`.
    kids: Box<[Option<Node>]>,
    /// The names of the transcripts, sorted, joined by `NUL`.
    files: Box<str>,
}

fn print_of(md: &fs::Metadata) -> (u64, u64) {
    (
        md.mtime() as u64 * 1_000_000_000 + md.mtime_nsec() as u64,
        md.ino(),
    )
}

fn hash_of(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// What one look read of each transcript's file (its time and size), by the transcript's place in the tree walk.
/// The tree is the list of names: nothing of it is copied here.
#[derive(Default)]
struct Listing {
    /// How many transcripts the tree holds.
    count: u32,
    /// `mtimes[i]` and `sizes[i]`: the time (ms) and size of file `i`; `NAN` when not read yet, `-1` when it is gone. A
    /// size over four gigabytes is held as four gigabytes less one. Made when asked.
    mtimes: Vec<f64>,
    sizes: Vec<u32>,
}

impl Listing {
    /// `(mtime in ms, size)` of the file `path`, number `i`, read once; `None` when it is gone.
    fn stat(&mut self, i: u32, path: &str) -> Option<(f64, u64)> {
        if self.mtimes.len() < self.count as usize {
            self.mtimes.resize(self.count as usize, f64::NAN);
            self.sizes.resize(self.count as usize, 0);
        }
        let i = i as usize;
        if self.mtimes[i].is_nan() {
            let st = fs::metadata(path).ok();
            self.mtimes[i] = st.as_ref().map_or(-1.0, mtime_ms);
            self.sizes[i] = st.map_or(0, |m| m.len().min(u32::MAX as u64) as u32);
        }
        (self.mtimes[i] >= 0.0).then(|| (self.mtimes[i], self.sizes[i] as u64))
    }
}

/// Calls `on_file(path, number)` for each transcript of `node` (named `base`), folders before the folders below them
/// the way the walk lists them; stops and returns true when it returns true.
fn each_file(
    node: &Node,
    base: &mut String,
    n: &mut u32,
    on_file: &mut dyn FnMut(&str, u32) -> bool,
) -> bool {
    for (k, name) in names(&node.subs).enumerate() {
        let Some(kid) = &node.kids[k] else { continue };
        let keep = base.len();
        base.push_str(name);
        base.push('/');
        let stop = each_file(kid, base, n, on_file);
        base.truncate(keep);
        if stop {
            return true;
        }
    }
    let keep = base.len();
    for name in names(&node.files) {
        base.push_str(name);
        let stop = on_file(base, *n);
        base.truncate(keep);
        *n += 1;
        if stop {
            return true;
        }
    }
    false
}

/// How many transcripts `node` and the folders below it hold.
fn count_files(node: &Node) -> u32 {
    names(&node.files).count() as u32 + node.kids.iter().flatten().map(count_files).sum::<u32>()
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
    at: u64,
    names: Box<[String]>,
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
    /// What `mentions` was read for (the roots and depths of the question); a question with another key starts over.
    mentions_key: String,
    /// By the hash of the transcript's path (a 64-bit hash, so the table holds no path).
    mentions: HashMap<u64, MentionHit>,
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
            mentions_key: String::new(),
            mentions: HashMap::new(),
            folders_read: 0,
            events: false,
            synced: false,
            dirty: HashSet::new(),
            folders_trusted: 0,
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

    /// The stream lost events: the next look checks every folder again, then goes back to trusting the stream.
    pub fn events_lost(&mut self) {
        self.synced = false;
        self.dirty.clear();
    }

    /// Lets go of the listing, so the next look lists again (and reads only the folders that changed).
    pub fn end_look(&mut self) {
        self.listing = None;
    }

    fn load_kept(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(store) = &self.store else { return };
        let Ok(file) = fs::File::open(store) else {
            return;
        };
        let mut lines = BufReader::new(file).lines().map_while(Result::ok);
        let head = lines.next().unwrap_or_default();
        let head: Vec<&str> = head.split('\t').collect();
        if head.len() != 3 || head[0] != HEADER || head[1] != self.history_dir {
            return;
        }
        let Ok(at) = head[2].parse::<i64>() else {
            return;
        };
        // The rows are written folder before the folders below it, so the folders still open are one path.
        struct Open {
            rel: String,
            node: Node,
            /// Where in `node.subs` the last kid was found (its number and the byte after its name).
            next_k: usize,
            next_at: usize,
        }
        fn close(open: &mut Vec<Open>) -> Option<Node> {
            let kid = open.pop()?;
            let Some(parent) = open.last_mut() else {
                return Some(kid.node);
            };
            let name = kid.rel.rsplit('/').next().unwrap_or("");
            // The kids follow in order, so look from after the last one; a list out of order is looked through whole.
            let find = |subs: &str, from_k: usize, from_at: usize| {
                let mut at = from_at;
                for (k, n) in subs[from_at..].split(NUL).enumerate() {
                    if n == name {
                        return Some((from_k + k, at + n.len() + 1));
                    }
                    at += n.len() + 1;
                }
                None
            };
            let found = find(&parent.node.subs, parent.next_k, parent.next_at)
                .or_else(|| find(&parent.node.subs, 0, 0));
            if let Some((k, at)) = found {
                parent.node.kids[k] = Some(kid.node);
                parent.next_k = k + 1;
                parent.next_at = at.min(parent.node.subs.len());
            }
            None
        }
        let mut open: Vec<Open> = Vec::new();
        let mut root: Option<Node> = None;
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
            let depth = if rel.is_empty() {
                0
            } else {
                rel.split('/').count()
            };
            while open.len() > depth {
                if let Some(done) = close(&mut open) {
                    root = Some(done);
                }
            }
            let parent_rel = rel.rsplit_once('/').map_or("", |(p, _)| p);
            if open.len() != depth || (depth > 0 && open[depth - 1].rel != parent_rel) {
                return;
            }
            let joined =
                |s: &str| -> Box<str> { s.replace(SEP, &NUL.to_string()).into_boxed_str() };
            // A folder at the lowest level listed has no folders below it in the tree.
            let subs = if depth < DEPTH {
                joined(f[2])
            } else {
                "".into()
            };
            let kids = names(&subs).map(|_| None).collect();
            open.push(Open {
                rel: rel.to_string(),
                node: Node {
                    ms,
                    ino,
                    subs,
                    kids,
                    files: joined(f[3]),
                },
                next_k: 0,
                next_at: 0,
            });
        }
        while !open.is_empty() {
            if let Some(done) = close(&mut open) {
                root = Some(done);
            }
        }
        if !complete {
            return;
        }
        if let Some(root) = root {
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
        // Written a row at a time to a side file, then moved over the list: the list is never held whole in memory,
        // and a list that was not finished is never used.
        let side = format!("{store}.part");
        let Ok(file) = fs::File::create(&side) else {
            return;
        };
        let mut out = std::io::BufWriter::new(file);
        fn rows(rel: &str, node: &Node, out: &mut impl Write) -> std::io::Result<bool> {
            let bad = |s: &str| s.contains(['\t', '\n', SEP]);
            if bad(&node.subs) || bad(&node.files) {
                return Ok(false);
            }
            let join = |s: &str| s.replace(NUL, &SEP.to_string());
            writeln!(
                out,
                "{rel}\t{}:{}\t{}\t{}",
                node.ms,
                node.ino,
                join(&node.subs),
                join(&node.files)
            )?;
            for (k, sub) in names(&node.subs).enumerate() {
                if let Some(kid) = &node.kids[k] {
                    let at = if rel.is_empty() {
                        sub.to_string()
                    } else {
                        format!("{rel}/{sub}")
                    };
                    if !rows(&at, kid, out)? {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        }
        let written = writeln!(out, "{HEADER}\t{}\t{now}", self.history_dir).is_ok()
            && self
                .tree
                .as_ref()
                .is_some_and(|t| rows("", t, &mut out).unwrap_or(false))
            && writeln!(out, "end").is_ok()
            && out.flush().is_ok();
        drop(out);
        if !written || fs::rename(&side, &store).is_err() {
            let _ = fs::remove_file(&side);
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
        let mut subs: Vec<String> = Vec::new();
        let mut files: Vec<String> = Vec::new();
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
            for (name, kid) in names(&k.subs).zip(k.kids.into_vec()) {
                was.insert(name.to_string(), kid);
            }
        }
        let kids = subs.iter().map(|s| was.remove(s).flatten()).collect();
        Some(Node {
            ms,
            ino,
            subs: subs.join(&NUL.to_string()).into_boxed_str(),
            kids,
            files: files.join(&NUL.to_string()).into_boxed_str(),
        })
    }

    fn walk(
        &mut self,
        dir: &Path,
        known: Option<Node>,
        depth: usize,
        changed: &mut bool,
    ) -> Option<Node> {
        let mut node = self.read_folder(dir, known, depth, changed)?;
        let Node { subs, kids, .. } = &mut node;
        for (k, name) in names(subs).enumerate() {
            let sub = dir.join(name);
            let kid = kids[k].take();
            kids[k] = self.walk(&sub, kid, depth - 1, changed);
        }
        Some(node)
    }

    /// The listing of this look, made once per look.
    fn list(&mut self, now: i64) {
        if self.listing.is_some() {
            return;
        }
        self.load_kept();
        let dir = self.history_dir.clone();
        let mut changed = false;
        let known = self.tree.take();
        self.tree = self.walk(Path::new(&dir), known, DEPTH, &mut changed);
        self.keep(changed, now);
        if self.events {
            // The stream has said everything since this look began, or it has not started: either way this look is whole.
            self.synced = true;
            self.dirty.clear();
        }
        self.listing = Some(Listing {
            count: self.tree.as_ref().map_or(0, count_files),
            ..Listing::default()
        });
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
        self.list(now_ms());
        let want = format!("{id}.jsonl");
        let mut found: Vec<String> = Vec::new();
        if let Some(tree) = &self.tree {
            let mut base = under(&self.history_dir);
            each_file(tree, &mut base, &mut 0, &mut |path, _| {
                if path.ends_with(&want) && path[..path.len() - want.len()].ends_with('/') {
                    found.push(path.to_string());
                }
                false
            });
        }
        found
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
            self.list(now_ms());
            let Some(tree) = self.tree.take() else {
                return false;
            };
            let mut l = self.listing.take().unwrap_or_default();
            let mut base = under(&self.history_dir);
            let found = each_file(&tree, &mut base, &mut 0, &mut |file, i| {
                let Some((mtime, size)) = l.stat(i, file) else {
                    return false;
                };
                if mtime < since || skip(file) {
                    return false;
                }
                self.names_in(file, size, &key, roots, &want)
                    .unwrap_or(true)
            });
            self.tree = Some(tree);
            self.listing = Some(l);
            return found;
        }
        // Not under a listed folder: nothing was read for it, so it cannot be told.
        true
    }

    /// Whether transcript `file`, of size `size`, names `want` under `roots`; `None` when it cannot be read. Only a
    /// transcript that named something is kept: one that named nothing is read again from the start, and the look
    /// reads only the transcripts that changed since its time.
    fn names_in(
        &mut self,
        file: &str,
        size: u64,
        key: &str,
        roots: &[(String, usize)],
        want: &str,
    ) -> Option<bool> {
        if self.mentions_key != key {
            self.mentions.clear();
            self.mentions_key = key.to_string();
        }
        let id = hash_of(file);
        let hit = self.mentions.get(&id).filter(|h| h.at <= size);
        if let Some(h) = hit.filter(|h| h.at == size) {
            return Some(h.names.iter().any(|n| n == want));
        }
        let (from, mut found) = hit.map_or((0, HashSet::new()), |h| {
            (h.at, h.names.iter().cloned().collect())
        });
        let at = read_lines(file, from, &mut |line| {
            for (dir, depth) in roots {
                names_in(line, &short_root(dir), *depth, &mut found);
            }
        })?;
        let named = found.contains(want);
        if found.is_empty() {
            self.mentions.remove(&id);
        } else {
            let names: Box<[String]> = found.into_iter().collect();
            self.mentions.insert(id, MentionHit { at, names });
        }
        Some(named)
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
    let mut r = BufReader::with_capacity(64 * 1024, Read::by_ref(&mut f));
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
