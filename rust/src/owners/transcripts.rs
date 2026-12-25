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

#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// The change print: modified time (ns) and inode.
    ms: u64,
    ino: u64,
    /// The folders below, when there are any (most folders have none, so a folder with none holds no more than this).
    below: Option<Box<Below>>,
    /// The transcript names, joined with a NUL, which no file name holds.
    files: Box<str>,
}

#[derive(Debug, Clone, PartialEq)]
struct Below {
    subs: Packed,
    kids: Vec<Option<Node>>,
}

/// Folder names end to end in one text with the end of each, so a name costs its bytes and four, not a heap block.
#[derive(Debug, Clone, PartialEq, Default)]
struct Packed {
    text: Box<str>,
    ends: Box<[u32]>,
}

impl Packed {
    fn from(names: &[String]) -> Packed {
        let mut text = String::with_capacity(names.iter().map(String::len).sum());
        let mut ends = Vec::with_capacity(names.len());
        for n in names {
            text.push_str(n);
            ends.push(text.len() as u32);
        }
        Packed {
            text: text.into_boxed_str(),
            ends: ends.into_boxed_slice(),
        }
    }

    fn len(&self) -> usize {
        self.ends.len()
    }

    fn get(&self, i: usize) -> &str {
        let from = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.text[from..self.ends[i] as usize]
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).map(|i| self.get(i))
    }
}

impl Node {
    fn new(ms: u64, ino: u64, subs: Packed, kids: Vec<Option<Node>>, files: Box<str>) -> Node {
        let below = (subs.len() > 0).then(|| {
            let mut kids = kids;
            kids.shrink_to_fit();
            Box::new(Below { subs, kids })
        });
        Node {
            ms,
            ino,
            below,
            files,
        }
    }

    fn subs(&self) -> impl Iterator<Item = &str> {
        self.below.iter().flat_map(|b| b.subs.iter())
    }

    fn sub_count(&self) -> usize {
        self.below.as_ref().map_or(0, |b| b.subs.len())
    }

    fn files(&self) -> impl Iterator<Item = &str> {
        (!self.files.is_empty())
            .then(|| self.files.split('\0'))
            .into_iter()
            .flatten()
    }
}

fn print_of(md: &fs::Metadata) -> (u64, u64) {
    (
        md.mtime() as u64 * 1_000_000_000 + md.mtime_nsec() as u64,
        md.ino(),
    )
}

/// The transcripts of one look, numbered in the order `each_file` meets them. The names and folders are not copied
/// here: they are read from the tree, which holds them already.
#[derive(Default)]
struct Listing {
    /// The history folder with its trailing slash.
    root: String,
    count: u32,
    /// `(hash of the name, number)`, sorted: a name is found by its hash and then checked.
    by_name: Option<Vec<(u64, u32)>>,
    stats: HashMap<u32, Option<(f64, u64)>>,
}

impl Listing {
    /// `(mtime in ms, size)` of file `i` at `file`, read once; `None` when it is gone.
    fn stat(&mut self, i: u32, file: &str) -> Option<(f64, u64)> {
        if let Some(st) = self.stats.get(&i) {
            return *st;
        }
        let st = fs::metadata(file).ok().map(|m| (mtime_ms(&m), m.len()));
        self.stats.insert(i, st);
        st
    }
}

/// Meets each transcript of `node` and below, the folders below first, as `(base, name)`: `base` is the folder under the
/// history folder as `a/b/` (empty for the history folder itself). Stops when `f` says so; `false` then.
fn each_file(node: &Node, base: &mut String, f: &mut dyn FnMut(&str, &str) -> bool) -> bool {
    for (k, sub) in node.subs().enumerate() {
        if let Some(kid) = node.below.as_ref().and_then(|b| b.kids[k].as_ref()) {
            let len = base.len();
            base.push_str(sub);
            base.push('/');
            let go = each_file(kid, base, f);
            base.truncate(len);
            if !go {
                return false;
            }
        }
    }
    node.files().all(|name| f(base, name))
}

fn name_hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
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

    fn load_kept(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(store) = &self.store else { return };
        let Ok(file) = fs::File::open(store) else {
            return;
        };
        if let Some((root, at)) = read_kept(BufReader::with_capacity(8192, file), &self.history_dir)
        {
            if self.tree.is_none() {
                self.tree = Some(root);
            }
            self.kept_at = Some(at);
        }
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
            if node.subs().any(|s| bad(&s.to_string())) || node.files().any(|f| bad(&f.to_string()))
            {
                return false;
            }
            let sep = SEP.to_string();
            out.push_str(&format!(
                "{rel}\t{}:{}\t{}\t{}\n",
                node.ms,
                node.ino,
                node.subs().collect::<Vec<_>>().join(&sep),
                node.files().collect::<Vec<_>>().join(&sep)
            ));
            for (k, sub) in node.subs().enumerate() {
                if let Some(kid) = node.below.as_ref().and_then(|b| b.kids[k].as_ref()) {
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
        if let Some(Some(b)) = known.map(|k| k.below) {
            for (name, kid) in b.subs.iter().zip(b.kids) {
                was.insert(name.to_string(), kid);
            }
        }
        let kids = subs.iter().map(|s| was.remove(s).flatten()).collect();
        Some(Node::new(
            ms,
            ino,
            Packed::from(&subs),
            kids,
            files.join("\0").into_boxed_str(),
        ))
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
        for k in 0..node.sub_count() {
            let name = node
                .below
                .as_ref()
                .map_or(String::new(), |b| b.subs.get(k).to_string());
            let sub = dir.join(&name);
            let sub_base = format!("{base}{name}/");
            let kid = node.below.as_mut().and_then(|b| b.kids[k].take());
            let walked = self.walk(&sub, &sub_base, kid, depth - 1, changed, l);
            if let Some(b) = node.below.as_mut() {
                b.kids[k] = walked;
            }
        }
        l.count += node.files().count() as u32;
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
        self.tree = self.walk(Path::new(&dir), "", known, DEPTH, &mut changed, &mut l);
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
        self.listing();
        let want = format!("{id}.jsonl");
        let h = name_hash(&want);
        let (Some(l), Some(tree)) = (self.listing.as_mut(), self.tree.as_ref()) else {
            return Vec::new();
        };
        let by_name = l.by_name.get_or_insert_with(|| {
            let mut v: Vec<(u64, u32)> = Vec::with_capacity(l.count as usize);
            each_file(tree, &mut String::new(), &mut |_, n| {
                v.push((name_hash(n), v.len() as u32));
                true
            });
            v.sort_unstable();
            v
        });
        let from = by_name.partition_point(|&(k, _)| k < h);
        let found: HashSet<u32> = by_name[from..]
            .iter()
            .take_while(|&&(k, _)| k == h)
            .map(|&(_, i)| i)
            .collect();
        let mut out = Vec::new();
        let mut i = 0u32;
        each_file(tree, &mut String::new(), &mut |base, n| {
            if found.contains(&i) && n == want {
                out.push(format!("{}{base}{n}", l.root));
            }
            i += 1;
            true
        });
        out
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
            self.listing();
            let Some(tree) = self.tree.take() else {
                return false;
            };
            let mut i = 0u32;
            let mut verdict = None;
            each_file(&tree, &mut String::new(), &mut |base, n| {
                let at = i;
                i += 1;
                let Some(l) = self.listing.as_mut() else {
                    return false;
                };
                let file = format!("{}{base}{n}", l.root);
                let Some((mtime, size)) = l.stat(at, &file) else {
                    return true;
                };
                if mtime < since || skip(&file) {
                    return true;
                }
                match self.names_of(&file, size, &key, roots) {
                    None => verdict = Some(true),
                    Some(names) if names.contains(&want) => verdict = Some(true),
                    Some(_) => {}
                }
                verdict.is_none()
            });
            self.tree = Some(tree);
            if let Some(v) = verdict {
                return v;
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

/// One piece of the kept list: the text up to the next tab, unit separator or line end, and which one ended it.
/// `None` at the end of the file. Nothing larger than one name is held, however long a line is.
fn next_piece<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> Option<(String, u8)> {
    buf.clear();
    loop {
        let (used, end) = {
            let chunk = r.fill_buf().ok()?;
            if chunk.is_empty() {
                return None;
            }
            match chunk.iter().position(|b| matches!(b, b'\t' | b'\n' | 0x1f)) {
                Some(i) => {
                    buf.extend_from_slice(&chunk[..i]);
                    (i + 1, Some(chunk[i]))
                }
                None => {
                    buf.extend_from_slice(chunk);
                    (chunk.len(), None)
                }
            }
        };
        r.consume(used);
        if let Some(d) = end {
            return std::str::from_utf8(buf).ok().map(|t| (t.to_string(), d));
        }
    }
}

/// The folder names of one field, up to the tab or line end `last` that closes it, packed as they are read: no
/// string for each name is held, so a folder with many folders below it does not raise the peak.
fn read_names<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, last: u8) -> Option<Packed> {
    let mut text = String::new();
    let mut ends: Vec<u32> = Vec::new();
    loop {
        let (name, d) = next_piece(r, buf)?;
        if !name.is_empty() {
            text.push_str(&name);
            ends.push(text.len() as u32);
        }
        if d == last {
            return Some(Packed {
                text: text.into_boxed_str(),
                ends: ends.into_boxed_slice(),
            });
        }
        if d != 0x1f {
            return None;
        }
    }
}

/// As `read_names`, but the names are kept joined with a NUL in one string, not one string each.
fn read_packed<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, last: u8) -> Option<Box<str>> {
    let mut out = String::new();
    loop {
        let (name, d) = next_piece(r, buf)?;
        if !name.is_empty() {
            if !out.is_empty() {
                out.push('\0');
            }
            out.push_str(&name);
        }
        if d == last {
            return Some(out.into_boxed_str());
        }
        if d != 0x1f {
            return None;
        }
    }
}

/// Reads the kept list a piece at a time and joins each folder to its parent as it goes (a folder is written right
/// after its parent). `None` when the list is cut short, is for another history folder or is out of order.
fn read_kept<R: BufRead>(mut r: R, history_dir: &str) -> Option<(Node, i64)> {
    let mut buf = Vec::new();
    let mut head = Vec::new();
    loop {
        let (t, d) = next_piece(&mut r, &mut buf)?;
        head.push(t);
        if d == b'\n' {
            break;
        }
        if d != b'\t' {
            return None;
        }
    }
    if head.len() != 3 || head[0] != HEADER || head[1] != history_dir {
        return None;
    }
    let at = head[2].parse::<i64>().ok()?;
    // The folders from the root down to the one read last, each with its path.
    let mut path: Vec<(String, Node)> = Vec::new();
    fn close(path: &mut Vec<(String, Node)>) -> Option<()> {
        let (rel, kid) = path.pop()?;
        let parent = &mut path.last_mut()?.1;
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        if let Some(b) = parent.below.as_mut() {
            let k = {
                let (mut lo, mut hi) = (0, b.subs.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    match b.subs.get(mid).cmp(name) {
                        std::cmp::Ordering::Less => lo = mid + 1,
                        std::cmp::Ordering::Greater => hi = mid,
                        std::cmp::Ordering::Equal => {
                            lo = mid;
                            hi = mid;
                        }
                    }
                }
                (lo < b.subs.len() && b.subs.get(lo) == name)
                    .then_some(lo)
                    .or_else(|| b.subs.iter().position(|s| s == name))
            };
            if let Some(k) = k {
                b.kids[k] = Some(kid);
            }
        }
        Some(())
    }
    loop {
        let (rel, d) = next_piece(&mut r, &mut buf)?;
        if d == b'\n' && rel == "end" {
            break;
        }
        let depth = if rel.is_empty() {
            0
        } else {
            rel.split('/').count()
        };
        if d != b'\t' {
            return None;
        }
        let (print, d) = next_piece(&mut r, &mut buf)?;
        let (ms, ino) = print.split_once(':')?;
        let (ms, ino): (u64, u64) = (ms.parse().ok()?, ino.parse().ok()?);
        if d != b'\t' {
            return None;
        }
        let subs = read_names(&mut r, &mut buf, b'\t')?;
        let files = read_packed(&mut r, &mut buf, b'\n')?;
        // A folder at the lowest level listed has no folders below it in the tree.
        let subs = if depth < DEPTH {
            subs
        } else {
            Packed::default()
        };
        let kids = (0..subs.len()).map(|_| None).collect();
        while path.len() > depth && path.len() > 1 {
            close(&mut path)?;
        }
        let parent_ok = match rel.rfind('/') {
            Some(i) => path.last().is_some_and(|(p, _)| *p == rel[..i]),
            None => depth == 0 || path.last().is_some_and(|(p, _)| p.is_empty()),
        };
        if path.len() != depth || (depth > 0 && !parent_ok) {
            return None;
        }
        path.push((rel, Node::new(ms, ino, subs, kids, files)));
    }
    while path.len() > 1 {
        close(&mut path)?;
    }
    path.pop().map(|(_, root)| (root, at))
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
