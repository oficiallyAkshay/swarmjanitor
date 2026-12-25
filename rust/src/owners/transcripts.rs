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

/// The folder name Claude derives from a working directory.
pub fn claude_scratch_name(p: &str) -> String {
    p.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The folders of a tree are held as small as the list kept on disk: the names of a folder are two strings joined by
/// `SEP` (no string for each name), and a folder below another is one box. About 20,000 folders must fit the 5 MB bar.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// The change print: modified time (ns) and inode.
    ms: u64,
    ino: u64,
    /// The names of the folders below, then of the transcripts, each joined by `SEP`.
    subs: Box<str>,
    files: Box<str>,
    /// `kids[k]` is the folder named by the k-th name of `subs`, when it has been listed.
    kids: Box<[Option<Box<Node>>]>,
}

/// The names in a string joined by `SEP`.
fn names(joined: &str) -> impl Iterator<Item = &str> {
    joined.split(SEP).filter(|n| !n.is_empty())
}

fn print_of(md: &fs::Metadata) -> (u64, u64) {
    (
        md.mtime() as u64 * 1_000_000_000 + md.mtime_nsec() as u64,
        md.ino(),
    )
}

/// The transcripts of one look: file `i` is `names[name_end[i-1]..name_end[i]]` inside the folder `dir_of[i]`. A folder
/// is held as its parent and its own name (`folder_names`), so a path is made when it is asked for, never kept.
#[derive(Default)]
struct Listing {
    root: String,
    parent: Vec<u32>,
    folder_names: String,
    folder_end: Vec<u32>,
    names: String,
    name_end: Vec<u32>,
    dir_of: Vec<u32>,
    stats: HashMap<u32, Option<(f64, u64)>>,
}

const NO_FOLDER: u32 = u32::MAX;

impl Listing {
    fn count(&self) -> u32 {
        self.name_end.len() as u32
    }

    fn name(&self, i: u32) -> &str {
        let i = i as usize;
        let from = if i == 0 { 0 } else { self.name_end[i - 1] };
        &self.names[from as usize..self.name_end[i] as usize]
    }

    fn folder_name(&self, d: u32) -> &str {
        let d = d as usize;
        let from = if d == 0 { 0 } else { self.folder_end[d - 1] };
        &self.folder_names[from as usize..self.folder_end[d] as usize]
    }

    /// Makes room for what a tree already holds, so growing does not leave a second copy of each list for a moment.
    fn reserve_for(&mut self, node: &Node) {
        fn count(node: &Node, folders: &mut usize, files: &mut usize, bytes: &mut usize) {
            *folders += 1;
            *files += names(&node.files).count();
            *bytes += node.files.len();
            for k in node.kids.iter().flatten() {
                count(k, folders, files, bytes);
            }
        }
        let (mut folders, mut files, mut bytes) = (0, 0, 0);
        count(node, &mut folders, &mut files, &mut bytes);
        self.parent.reserve_exact(folders);
        self.folder_end.reserve_exact(folders);
        self.name_end.reserve_exact(files);
        self.dir_of.reserve_exact(files);
        self.names.reserve_exact(bytes);
    }

    fn add_folder(&mut self, parent: u32, name: &str) -> u32 {
        self.folder_names.push_str(name);
        self.folder_end.push(self.folder_names.len() as u32);
        self.parent.push(parent);
        (self.parent.len() - 1) as u32
    }

    fn add_name(&mut self, name: &str, dir: u32) {
        self.names.push_str(name);
        self.name_end.push(self.names.len() as u32);
        self.dir_of.push(dir);
    }

    /// Lets go of what growing the lists left over.
    fn trim(&mut self) {
        self.folder_names.shrink_to_fit();
        self.folder_end.shrink_to_fit();
        self.parent.shrink_to_fit();
        self.names.shrink_to_fit();
        self.name_end.shrink_to_fit();
        self.dir_of.shrink_to_fit();
    }

    fn file(&self, i: u32) -> String {
        let mut chain: Vec<&str> = Vec::new();
        let mut d = self.dir_of[i as usize];
        // The history folder (folder 0) is `root`; every other folder adds its name.
        while d != 0 && d != NO_FOLDER {
            chain.push(self.folder_name(d));
            d = self.parent[d as usize];
        }
        let mut out = self.root.clone();
        for part in chain.iter().rev() {
            out.push_str(part);
            out.push('/');
        }
        out.push_str(self.name(i));
        out
    }

    /// `(mtime in ms, size)` of file `i`, read once; `None` when it is gone.
    fn stat(&mut self, i: u32) -> Option<(f64, u64)> {
        if let Some(st) = self.stats.get(&i) {
            return *st;
        }
        let st = fs::metadata(self.file(i))
            .ok()
            .map(|m| (mtime_ms(&m), m.len()));
        self.stats.insert(i, st);
        st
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

    /// Reads the list kept on disk a line at a time. The rows are in the order they were written (a folder, then
    /// each folder below it), so each folder joins its parent as soon as its rows end, and no second copy is held.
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
        let head_line = lines.next().unwrap_or_default();
        let head: Vec<&str> = head_line.split('\t').collect();
        if head.len() != 3 || head[0] != HEADER || head[1] != self.history_dir {
            return;
        }
        let Ok(at) = head[2].parse::<i64>() else {
            return;
        };
        /// A folder whose rows are still being read: its name, its level and its folder.
        struct Open {
            depth: usize,
            name: String,
            node: Node,
        }
        fn close(open: Open, stack: &mut [Open], root: &mut Option<Node>) -> bool {
            match stack.last_mut() {
                None => {
                    if root.is_some() {
                        return false;
                    }
                    *root = Some(open.node);
                    true
                }
                Some(parent) => {
                    let Some(k) = names(&parent.node.subs).position(|s| s == open.name) else {
                        return false;
                    };
                    parent.node.kids[k] = Some(Box::new(open.node));
                    true
                }
            }
        }
        let mut stack: Vec<Open> = Vec::new();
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
            while stack.last().is_some_and(|o| o.depth >= depth) {
                let Some(top) = stack.pop() else { return };
                if !close(top, &mut stack, &mut root) {
                    return;
                }
            }
            // A folder joins the folder just above it; the first row is the history folder itself.
            if stack.last().map_or(depth != 0, |o| o.depth + 1 != depth) {
                return;
            }
            // A folder at the lowest level listed has no folders below it in the tree.
            let subs: Box<str> = if depth < DEPTH {
                f[2].into()
            } else {
                "".into()
            };
            let kids = names(&subs).map(|_| None).collect();
            stack.push(Open {
                depth,
                name: rel.rsplit('/').next().unwrap_or("").to_string(),
                node: Node {
                    ms,
                    ino,
                    subs,
                    files: f[3].into(),
                    kids,
                },
            });
        }
        if !complete {
            return;
        }
        while let Some(top) = stack.pop() {
            if !close(top, &mut stack, &mut root) {
                return;
            }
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
        // The list is this engine's own cache, written a line at a time and whole: a list without its last line is not
        // used. It is not built in memory first.
        let Ok(file) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(store)
        else {
            return;
        };
        let mut out = std::io::BufWriter::new(file);
        fn rows(rel: &str, node: &Node, out: &mut dyn Write) -> bool {
            if node.subs.contains(['\t', '\n']) || node.files.contains(['\t', '\n']) {
                return false;
            }
            if writeln!(
                out,
                "{rel}\t{}:{}\t{}\t{}",
                node.ms, node.ino, node.subs, node.files
            )
            .is_err()
            {
                return false;
            }
            for (k, sub) in names(&node.subs).enumerate() {
                if let Some(kid) = &node.kids[k] {
                    let at = if rel.is_empty() {
                        sub.to_string()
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
        let ok = writeln!(out, "{HEADER}\t{}\t{now}", self.history_dir).is_ok()
            && self.tree.as_ref().is_some_and(|t| rows("", t, &mut out));
        if ok {
            let _ = writeln!(out, "end");
            let _ = out.flush();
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
            // A name with the separator in it cannot be kept in the list: it is left out, as a name that is not text is.
            if name.contains(SEP) {
                continue;
            }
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
        let mut was: HashMap<String, Option<Box<Node>>> = HashMap::new();
        if let Some(k) = known {
            for (name, kid) in names(&k.subs).zip(Vec::from(k.kids)) {
                was.insert(name.to_string(), kid);
            }
        }
        let kids = subs.iter().map(|s| was.remove(s).flatten()).collect();
        let sep = SEP.to_string();
        Some(Node {
            ms,
            ino,
            subs: subs.join(&sep).into(),
            files: files.join(&sep).into(),
            kids,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        dir: &Path,
        name: &str,
        parent: u32,
        known: Option<Node>,
        depth: usize,
        changed: &mut bool,
        l: &mut Listing,
    ) -> Option<Node> {
        let mut node = self.read_folder(dir, known, depth, changed)?;
        let me = l.add_folder(parent, name);
        let subs: Vec<String> = names(&node.subs).map(str::to_string).collect();
        for (k, sub) in subs.iter().enumerate() {
            let kid = node.kids[k].take().map(|b| *b);
            node.kids[k] = self
                .walk(&dir.join(sub), sub, me, kid, depth - 1, changed, l)
                .map(Box::new);
        }
        for file in names(&node.files) {
            l.add_name(file, me);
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
        let mut l = Listing {
            root: under(&dir),
            ..Listing::default()
        };
        let mut changed = false;
        let known = self.tree.take();
        if let Some(k) = &known {
            l.reserve_for(k);
        }
        self.tree = self.walk(
            Path::new(&dir),
            "",
            NO_FOLDER,
            known,
            DEPTH,
            &mut changed,
            &mut l,
        );
        l.trim();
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
        let want = format!("{id}.jsonl");
        let l = self.listing();
        (0..l.count())
            .filter(|&i| l.name(i) == want)
            .map(|i| l.file(i))
            .collect()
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
            let count = self.listing().count();
            for i in 0..count {
                let l = self.listing();
                let Some((mtime, size)) = l.stat(i) else {
                    continue;
                };
                let file = l.file(i);
                if mtime < since || skip(&file) {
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
