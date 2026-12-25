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
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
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

/// One folder while it is read, changed or written: the tree of a chunk lives only for that moment.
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

fn mtime_ms(m: &fs::Metadata) -> f64 {
    m.mtime() as f64 * 1000.0 + m.mtime_nsec() as f64 / 1e6
}

// What is kept between looks is one packed chunk for each folder directly below the history folder: the folder, the
// folders below it (to `DEPTH`) and the transcript names in them, as bytes. A name `<uuid>.jsonl` takes 16 bytes. A
// chunk is read back to a `Node` tree only when a folder in it changed (or the list is written), so the kept list
// holds a few megabytes and no tree of boxes.
//
//   folder := name_len u16, name, ms u64, ino u64, kids u32, folder*, files u32, file*
//   file   := 0, 16 bytes (a lower case uuid + ".jsonl")  |  1, len u16, name

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn uuid_of(name: &str) -> Option<[u8; 16]> {
    let b = name.strip_suffix(".jsonl")?.as_bytes();
    if b.len() != 36 {
        return None;
    }
    let mut out = [0u8; 16];
    let (mut i, mut n) = (0, 0);
    while i < 36 {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b[i] != b'-' {
                return None;
            }
            i += 1;
            continue;
        }
        out[n] = hex(b[i])? << 4 | hex(b[i + 1])?;
        n += 1;
        i += 2;
    }
    Some(out)
}

fn push_uuid(out: &mut String, u: &[u8]) {
    const H: &[u8; 16] = b"0123456789abcdef";
    for (i, b) in u.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push(H[(b >> 4) as usize] as char);
        out.push(H[(b & 15) as usize] as char);
    }
    out.push_str(".jsonl");
}

fn encode(name: &str, n: &Node, out: &mut Vec<u8>) {
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&n.ms.to_le_bytes());
    out.extend_from_slice(&n.ino.to_le_bytes());
    let kids: Vec<(&String, &Node)> = n
        .subs
        .iter()
        .zip(&n.kids)
        .filter_map(|(s, k)| k.as_ref().map(|k| (s, k)))
        .collect();
    out.extend_from_slice(&(kids.len() as u32).to_le_bytes());
    for (s, k) in kids {
        encode(s, k, out);
    }
    out.extend_from_slice(&(n.files.len() as u32).to_le_bytes());
    for f in &n.files {
        push_file(out, f);
    }
}

fn push_file(out: &mut Vec<u8>, f: &str) {
    match uuid_of(f) {
        Some(u) => {
            out.push(0);
            out.extend_from_slice(&u);
        }
        None => {
            out.push(1);
            out.extend_from_slice(&(f.len() as u16).to_le_bytes());
            out.extend_from_slice(f.as_bytes());
        }
    }
}

/// `encode` of a folder with no folders below it, from the names alone; returns how many there are.
fn encode_head<'a>(
    name: &str,
    print: (u64, u64),
    files: impl Iterator<Item = &'a str>,
    out: &mut Vec<u8>,
) -> u32 {
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&print.0.to_le_bytes());
    out.extend_from_slice(&print.1.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let count_at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut n = 0u32;
    for f in files {
        push_file(out, f);
        n += 1;
    }
    out[count_at..count_at + 4].copy_from_slice(&n.to_le_bytes());
    n
}

struct Rd<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Rd<'a> {
        Rd { b, at: 0 }
    }
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        s
    }
    fn u16(&mut self) -> usize {
        u16::from_le_bytes(self.take(2).try_into().unwrap_or_default()) as usize
    }
    fn u32(&mut self) -> usize {
        u32::from_le_bytes(self.take(4).try_into().unwrap_or_default()) as usize
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap_or_default())
    }
    fn name(&mut self) -> &'a [u8] {
        let n = self.u16();
        self.take(n)
    }
}

fn decode(r: &mut Rd) -> (String, Node) {
    let name = String::from_utf8_lossy(r.name()).into_owned();
    let (ms, ino) = (r.u64(), r.u64());
    let (mut subs, mut kids) = (Vec::new(), Vec::new());
    for _ in 0..r.u32() {
        let (n, k) = decode(r);
        subs.push(n);
        kids.push(Some(k));
    }
    let mut files = Vec::new();
    for _ in 0..r.u32() {
        let mut s = String::new();
        if r.take(1)[0] == 0 {
            push_uuid(&mut s, r.take(16));
        } else {
            s.push_str(&String::from_utf8_lossy(r.name()));
        }
        files.push(s);
    }
    (
        name,
        Node {
            ms,
            ino,
            subs,
            kids,
            files,
        },
    )
}

/// True when the folder at `path` (the top folder of a chunk, then each folder below it) still has the print the chunk
/// holds. Reads the chunk in place and builds nothing but the path.
fn same(r: &mut Rd, path: &mut String, top: bool) -> bool {
    let name = r.name();
    let (ms, ino) = (r.u64(), r.u64());
    let keep = path.len();
    if !top {
        path.push('/');
        path.push_str(&String::from_utf8_lossy(name));
    }
    let ok = fs::metadata(path.as_str())
        .ok()
        .is_some_and(|m| m.is_dir() && print_of(&m) == (ms, ino));
    if !ok {
        return false;
    }
    for _ in 0..r.u32() {
        if !same(r, path, false) {
            return false;
        }
    }
    for _ in 0..r.u32() {
        if r.take(1)[0] == 0 {
            r.take(16);
        } else {
            r.name();
        }
    }
    path.truncate(keep);
    true
}

/// Calls `f(ordinal, path, name start)` for each transcript of the chunk, folders below first, then its own files;
/// stops, and returns true, when `f` does.
fn visit(
    r: &mut Rd,
    path: &mut String,
    ord: &mut usize,
    f: &mut dyn FnMut(usize, &str, usize) -> bool,
) -> bool {
    let name = r.name();
    r.take(16);
    let keep = path.len();
    path.push_str(&String::from_utf8_lossy(name));
    path.push('/');
    for _ in 0..r.u32() {
        if visit(r, path, ord, f) {
            return true;
        }
    }
    for _ in 0..r.u32() {
        let start = path.len();
        if r.take(1)[0] == 0 {
            push_uuid(path, r.take(16));
        } else {
            path.push_str(&String::from_utf8_lossy(r.name()));
        }
        let i = *ord;
        *ord += 1;
        if f(i, path, start) {
            return true;
        }
        path.truncate(start);
    }
    path.truncate(keep);
    false
}

fn count_files(n: &Node) -> u32 {
    n.files.len() as u32 + n.kids.iter().flatten().map(count_files).sum::<u32>()
}

/// Where one chunk lies in `Kept::data`, and how many transcripts it holds.
#[derive(Clone, Copy)]
struct Chunk {
    at: u32,
    len: u32,
    files: u32,
}

fn chunk_name(data: &[u8]) -> &str {
    let n = u16::from_le_bytes([data[0], data[1]]) as usize;
    std::str::from_utf8(&data[2..2 + n]).unwrap_or("")
}

/// The chunks, one after the other in one buffer: a buffer of its own for each chunk would sit between short lived
/// strings in memory the system cannot take back.
#[derive(Default)]
struct Kept {
    root: Option<(u64, u64)>,
    root_files: Vec<String>,
    chunks: Vec<Chunk>,
    data: Vec<u8>,
}

impl Kept {
    fn total(&self) -> usize {
        self.root_files.len() + self.chunks.iter().map(|c| c.files as usize).sum::<usize>()
    }

    fn bytes(&self, i: usize) -> &[u8] {
        let c = self.chunks[i];
        &self.data[c.at as usize..(c.at + c.len) as usize]
    }

    fn name(&self, i: usize) -> &str {
        chunk_name(self.bytes(i))
    }

    /// The folder below the history folder that chunk `i` belongs to.
    fn project_of(&self, i: usize) -> &str {
        self.name(i).split('/').next().unwrap_or("")
    }

    /// True for the chunk that holds only a folder and its own transcripts (no folders below it).
    fn is_head(&self, i: usize) -> bool {
        !self.name(i).contains('/')
    }

    fn shift(&mut self, from: usize, by: i64) {
        for c in &mut self.chunks[from..] {
            c.at = (c.at as i64 + by) as u32;
        }
    }

    /// Puts `new` in place of chunk `i` (`replace`), or in front of it.
    fn put(&mut self, i: usize, replace: bool, new: &[u8], files: u32) {
        let at = self
            .chunks
            .get(i)
            .map_or(self.data.len(), |c| c.at as usize);
        let old = if replace {
            self.chunks[i].len as usize
        } else {
            0
        };
        self.data.splice(at..at + old, new.iter().copied());
        self.shift(i + usize::from(replace), new.len() as i64 - old as i64);
        let rec = Chunk {
            at: at as u32,
            len: new.len() as u32,
            files,
        };
        if replace {
            self.chunks[i] = rec;
        } else {
            self.chunks.insert(i, rec);
        }
    }

    fn remove(&mut self, i: usize) {
        let c = self.chunks.remove(i);
        self.data.drain(c.at as usize..(c.at + c.len) as usize);
        self.shift(i, -(c.len as i64));
    }

    /// Calls `f(ordinal, path, name start)` for each transcript, the same order every time.
    fn each_file(&self, base: &str, f: &mut dyn FnMut(usize, &str, usize) -> bool) -> bool {
        let mut path = base.to_string();
        let mut ord = 0;
        for i in 0..self.chunks.len() {
            if visit(&mut Rd::new(self.bytes(i)), &mut path, &mut ord, f) {
                return true;
            }
        }
        for name in &self.root_files {
            let start = path.len();
            path.push_str(name);
            let i = ord;
            ord += 1;
            if f(i, &path, start) {
                return true;
            }
            path.truncate(start);
        }
        false
    }
}

/// The chunk a row belongs to: a folder below the history folder alone (its transcripts, no folders below it), or
/// a folder two levels down with everything below it. A folder below the history folder can hold thousands of
/// folders, and a chunk is read back to a tree whole.
fn chunk_key(rel: &str) -> String {
    rel.splitn(3, '/').take(2).collect::<Vec<_>>().join("/")
}

/// Turns the rows of one chunk (its folder first, its folders after it) into a chunk.
fn flush(kept: &mut Kept, group: &mut Vec<(String, Node)>) {
    let Some(key) = group.first().map(|(r, _)| chunk_key(r)) else {
        return;
    };
    let mut nodes: HashMap<String, Node> = group.drain(..).collect();
    let mut rels: Vec<String> = nodes.keys().cloned().collect();
    rels.sort_by_key(|r| std::cmp::Reverse(r.split('/').count()));
    let mut top = None;
    for rel in rels {
        let Some(mut kid) = nodes.remove(&rel) else {
            continue;
        };
        if rel == key {
            if !key.contains('/') {
                // The folder alone: the folders below it are chunks of their own.
                kid.kids.iter_mut().for_each(|k| *k = None);
            }
            top = Some((rel, kid));
        } else if let Some(i) = rel.rfind('/') {
            if let Some(p) = nodes.get_mut(&rel[..i]) {
                if let Some(k) = p.subs.iter().position(|s| *s == rel[i + 1..]) {
                    p.kids[k] = Some(kid);
                }
            }
        }
    }
    if let Some((name, node)) = top {
        let at = kept.data.len();
        encode(&name, &node, &mut kept.data);
        kept.chunks.push(Chunk {
            at: at as u32,
            len: (kept.data.len() - at) as u32,
            files: count_files(&node),
        });
    }
}

/// What the kept chunk of a folder is after a look.
enum Fresh {
    Same,
    New(Vec<u8>, u32),
    Gone,
}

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
    kept: Kept,
    loaded: bool,
    kept_at: Option<i64>,
    /// True once this look has walked the history.
    listed: bool,
    /// `(mtime in ms, size)` of each transcript of this look by its ordinal: NaN until read, minus infinity when gone.
    stats: Vec<(f64, u64)>,
    short: HashMap<String, ShortHit>,
    mentions: HashMap<String, MentionHit>,
    /// The folders opened to be listed, in all.
    pub folders_read: u64,
}

impl Transcripts {
    pub fn new(history_dir: &str, store: Option<&str>) -> Transcripts {
        Transcripts {
            history_dir: history_dir.to_string(),
            store: store.map(str::to_string),
            kept: Kept::default(),
            loaded: false,
            kept_at: None,
            listed: false,
            stats: Vec::new(),
            short: HashMap::new(),
            mentions: HashMap::new(),
            folders_read: 0,
        }
    }

    /// Lets go of what a look holds, so the next look walks again (and reads only the folders that changed).
    pub fn end_look(&mut self) {
        self.listed = false;
        self.stats = Vec::new();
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
        // One line at a time, and one chunk at a time: the list is megabytes, and one line of it can be one megabyte.
        // The packed list is under half the size of the file. Reserving it at once keeps a growing buffer from holding
        // its old and its new copy together; pages never written are not charged to the process.
        let reserve = file.metadata().map_or(0, |m| m.len() as usize / 2);
        let mut reader = BufReader::with_capacity(16 * 1024, file);
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let head: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
        if head.len() != 3 || head[0] != HEADER || head[1] != self.history_dir {
            return;
        }
        let Ok(at) = head[2].parse::<i64>() else {
            return;
        };
        let mut kept = Kept::default();
        kept.data.reserve_exact(reserve);
        let mut group: Vec<(String, Node)> = Vec::new();
        let mut complete = false;
        let names = |s: &str| {
            s.split(SEP)
                .filter(|n| !n.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(n) if n > 0 => {}
                _ => break,
            }
            let row = line.trim_end_matches('\n');
            if row == "end" {
                complete = true;
                break;
            }
            let mut f = row.splitn(4, '\t');
            let (Some(rel), Some(print), Some(subs), Some(files)) =
                (f.next(), f.next(), f.next(), f.next())
            else {
                return;
            };
            let print: Vec<&str> = print.split(':').collect();
            let (Ok(ms), Ok(ino), 2, false) = (
                print[0].parse(),
                print.get(1).unwrap_or(&"").parse(),
                print.len(),
                files.contains('\t'),
            ) else {
                return;
            };
            if rel.is_empty() {
                kept.root = Some((ms, ino));
                kept.root_files = names(files);
                continue;
            }
            if kept.root.is_none() {
                return;
            }
            if !rel.contains('/') {
                // A folder below the history folder is kept alone: its folders are chunks of their own. Its
                // names go straight into the chunk (one such folder holds twenty thousand transcripts).
                flush(&mut kept, &mut group);
                let at = kept.data.len();
                let n = encode_head(
                    rel,
                    (ms, ino),
                    files.split(SEP).filter(|n| !n.is_empty()),
                    &mut kept.data,
                );
                kept.chunks.push(Chunk {
                    at: at as u32,
                    len: (kept.data.len() - at) as u32,
                    files: n,
                });
                continue;
            }
            let depth = rel.split('/').count();
            // A folder at the lowest level listed has no folders below it in the tree.
            let subs = if depth < DEPTH {
                names(subs)
            } else {
                Vec::new()
            };
            let kids = subs.iter().map(|_| None).collect();
            let node = Node {
                ms,
                ino,
                subs,
                kids,
                files: names(files),
            };
            let key = chunk_key(rel);
            if group.first().is_some_and(|(r, _)| chunk_key(r) != key) {
                flush(&mut kept, &mut group);
            }
            group.push((rel.to_string(), node));
        }
        drop(line);
        if !complete || kept.root.is_none() {
            return;
        }
        flush(&mut kept, &mut group);
        self.kept = kept;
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
        if self.kept.root.is_none() {
            return;
        }
        // The list is this engine's own cache: written whole, and a list without its last line is not used.
        let Ok(f) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&store)
        else {
            return;
        };
        let mut out = BufWriter::new(f);
        if self.write_rows(&mut out, now).is_none() {
            drop(out);
            let _ = fs::remove_file(&store);
        }
    }

    fn write_rows(&self, out: &mut dyn Write, now: i64) -> Option<()> {
        fn rows(rel: &str, node: &Node, out: &mut dyn Write) -> Option<()> {
            let bad = |s: &str| s.contains(['\t', '\n', SEP]);
            if node.subs.iter().any(|s| bad(s)) || node.files.iter().any(|s| bad(s)) {
                return None;
            }
            let sep = SEP.to_string();
            writeln!(
                out,
                "{rel}\t{}:{}\t{}\t{}",
                node.ms,
                node.ino,
                node.subs.join(&sep),
                node.files.join(&sep)
            )
            .ok()?;
            for (k, sub) in node.subs.iter().enumerate() {
                if let Some(kid) = &node.kids[k] {
                    rows(&format!("{rel}/{sub}"), kid, out)?;
                }
            }
            Some(())
        }
        let (ms, ino) = self.kept.root?;
        writeln!(out, "{HEADER}\t{}\t{now}", self.history_dir).ok()?;
        let names: Vec<&str> = (0..self.kept.chunks.len())
            .map(|i| self.kept.name(i))
            .collect();
        if names.iter().any(|s| s.contains(['\t', '\n', SEP]))
            || self
                .kept
                .root_files
                .iter()
                .any(|s| s.contains(['\t', '\n', SEP]))
        {
            return None;
        }
        let sep = SEP.to_string();
        writeln!(
            out,
            "\t{ms}:{ino}\t{}\t{}",
            names.join(&sep),
            self.kept.root_files.join(&sep)
        )
        .ok()?;
        for i in 0..self.kept.chunks.len() {
            let (name, node) = decode(&mut Rd::new(self.kept.bytes(i)));
            rows(&name, &node, out)?;
        }
        writeln!(out, "end").ok()?;
        out.flush().ok()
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
        let (subs, files) = entries(ents, depth > 0);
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
        known: Option<Node>,
        depth: usize,
        changed: &mut bool,
    ) -> Option<Node> {
        let mut node = self.read_folder(dir, known, depth, changed)?;
        for k in 0..node.subs.len() {
            let sub = dir.join(&node.subs[k]);
            let kid = node.kids[k].take();
            node.kids[k] = self.walk(&sub, kid, depth - 1, changed);
        }
        Some(node)
    }

    /// The chunk of the folder `rel` (two levels below the history folder), after a look at it.
    fn refresh_unit(
        &mut self,
        root: &Path,
        rel: &str,
        known: Option<&[u8]>,
        changed: &mut bool,
    ) -> Fresh {
        let path = root.join(rel);
        let node = match known {
            Some(d) => {
                if same(
                    &mut Rd::new(d),
                    &mut path.to_string_lossy().into_owned(),
                    true,
                ) {
                    return Fresh::Same;
                }
                Some(decode(&mut Rd::new(d)).1)
            }
            None => None,
        };
        match self.walk(&path, node, DEPTH - 2, changed) {
            None => Fresh::Gone,
            Some(n) => {
                let mut data = Vec::new();
                encode(rel, &n, &mut data);
                Fresh::New(data, count_files(&n))
            }
        }
    }

    /// Looks at the folder `p` below the history folder and at the chunks kept for it, which start at `kept.chunks[i]`;
    /// `i` is left after them.
    fn project(
        &mut self,
        root: &Path,
        p: &str,
        kept: &mut Kept,
        i: &mut usize,
        changed: &mut bool,
    ) {
        let dir = root.join(p);
        let head_known = *i < kept.chunks.len() && kept.name(*i) == p;
        let gone = |kept: &mut Kept, i: usize| {
            while i < kept.chunks.len() && kept.project_of(i) == p {
                kept.remove(i);
            }
        };
        let Some(md) = fs::metadata(&dir).ok().filter(|m| m.is_dir()) else {
            gone(kept, *i);
            return;
        };
        let head_same = head_known
            && same(
                &mut Rd::new(kept.bytes(*i)),
                &mut dir.to_string_lossy().into_owned(),
                true,
            );
        let mut subs = None;
        if !head_same {
            let Ok(ents) = fs::read_dir(&dir) else {
                gone(kept, *i);
                return;
            };
            self.folders_read += 1;
            *changed = true;
            let (names, files) = entries(ents, true);
            let (ms, ino) = print_of(&md);
            let node = Node {
                ms,
                ino,
                subs: Vec::new(),
                kids: Vec::new(),
                files,
            };
            let mut data = Vec::new();
            encode(p, &node, &mut data);
            kept.put(*i, head_known, &data, count_files(&node));
            subs = Some(names);
        }
        *i += 1;
        let units = |kept: &mut Kept, i: &mut usize, rel: Option<&str>| -> bool {
            // The units kept for `p` before `rel` are gone; `true` when the next one is `rel`.
            while *i < kept.chunks.len() && kept.project_of(*i) == p && !kept.is_head(*i) {
                match rel {
                    Some(r) if kept.name(*i) >= r => return kept.name(*i) == r,
                    _ => kept.remove(*i),
                }
            }
            false
        };
        match subs {
            None => {
                while *i < kept.chunks.len() && kept.project_of(*i) == p && !kept.is_head(*i) {
                    let rel = kept.name(*i).to_string();
                    let r = self.refresh_unit(root, &rel, Some(kept.bytes(*i)), changed);
                    match r {
                        Fresh::Same => *i += 1,
                        Fresh::New(b, files) => {
                            kept.put(*i, true, &b, files);
                            *i += 1;
                        }
                        Fresh::Gone => kept.remove(*i),
                    }
                }
            }
            Some(names) => {
                for s in names {
                    let rel = format!("{p}/{s}");
                    let known = units(kept, i, Some(&rel));
                    let was = known.then(|| kept.bytes(*i));
                    let r = self.refresh_unit(root, &rel, was, changed);
                    match r {
                        Fresh::Same => *i += 1,
                        Fresh::New(b, files) => {
                            kept.put(*i, known, &b, files);
                            *i += 1;
                        }
                        Fresh::Gone => {
                            if known {
                                kept.remove(*i);
                            }
                        }
                    }
                }
                units(kept, i, None);
            }
        }
    }

    /// The walk of this look, made once per look.
    fn list(&mut self, now: i64) {
        if self.listed {
            return;
        }
        self.load_kept();
        self.listed = true;
        let dir = self.history_dir.clone();
        let root = Path::new(&dir);
        let mut changed = false;
        let Some(md) = fs::metadata(root).ok().filter(|m| m.is_dir()) else {
            self.kept = Kept::default();
            return;
        };
        let print = print_of(&md);
        let mut kept = std::mem::take(&mut self.kept);
        if kept.root == Some(print) {
            let mut i = 0;
            while i < kept.chunks.len() {
                let p = kept.project_of(i).to_string();
                self.project(root, &p, &mut kept, &mut i, &mut changed);
            }
        } else if let Ok(ents) = fs::read_dir(root) {
            self.folders_read += 1;
            changed = true;
            let (subs, files) = entries(ents, true);
            let mut i = 0;
            for p in subs {
                while i < kept.chunks.len() && kept.project_of(i) < p.as_str() {
                    kept.remove(i);
                }
                self.project(root, &p, &mut kept, &mut i, &mut changed);
            }
            while i < kept.chunks.len() {
                kept.remove(i);
            }
            kept.root = Some(print);
            kept.root_files = files;
        } else {
            kept = Kept::default();
        }
        self.kept = kept;
        self.keep(changed, now);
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
        let target = format!("{id}.jsonl");
        self.list(now_ms());
        let mut found = Vec::new();
        self.kept
            .each_file(&under(&self.history_dir), &mut |_, path, start| {
                if path[start..] == target {
                    found.push(path.to_string());
                }
                false
            });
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
                .remove(&file)
                .filter(|h| h.at <= size)
                .unwrap_or(ShortHit {
                    at: 0,
                    all: Vec::new(),
                    own: None,
                });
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
            }
            for n in &hit.all {
                if !all.contains(n) {
                    all.push(n.clone());
                }
            }
            if hit.own.is_some() {
                last_own = hit.own.clone();
            }
            if hit.at > 0 {
                self.short.insert(file, hit);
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
            let base = under(&self.history_dir);
            let Transcripts {
                kept,
                stats,
                mentions,
                ..
            } = self;
            if stats.is_empty() {
                *stats = vec![(f64::NAN, 0); kept.total()];
            }
            let mut found = false;
            kept.each_file(&base, &mut |i, file, _| {
                if stats[i].0.is_nan() {
                    stats[i] = match fs::metadata(file) {
                        Ok(m) => (mtime_ms(&m), m.len()),
                        Err(_) => (f64::NEG_INFINITY, 0),
                    };
                }
                let (mtime, size) = stats[i];
                if mtime == f64::NEG_INFINITY || mtime < since || skip(file) {
                    return false;
                }
                found = match names_of(mentions, file, size, &key, roots) {
                    None => true,
                    Some(names) => names.contains(&want),
                };
                found
            });
            return found;
        }
        // Not under a listed folder: nothing was read for it, so it cannot be told.
        true
    }
}

/// The names of the folders and of the `.jsonl` files in a folder, sorted; no folders when `with_subs` is false.
fn entries(ents: fs::ReadDir, with_subs: bool) -> (Vec<String>, Vec<String>) {
    let (mut subs, mut files) = (Vec::new(), Vec::new());
    for e in ents.flatten() {
        let (Ok(ft), Ok(name)) = (e.file_type(), e.file_name().into_string()) else {
            continue;
        };
        if ft.is_dir() {
            if with_subs {
                subs.push(name);
            }
        } else if ft.is_file() && name.ends_with(".jsonl") {
            files.push(name);
        }
    }
    subs.sort();
    files.sort();
    (subs, files)
}

/// The names transcript `file`, of size `size`, holds under `roots`; `None` when it cannot be read.
fn names_of<'a>(
    mentions: &'a mut HashMap<String, MentionHit>,
    file: &str,
    size: u64,
    key: &str,
    roots: &[(String, usize)],
) -> Option<&'a HashSet<String>> {
    let mut hit = mentions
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
    mentions.insert(file.to_string(), hit);
    mentions.get(file).map(|h| &h.names)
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

/// The most bytes of one line held at once. A transcript line can hold a whole tool answer (megabytes), and a buffer
/// that grew to its length stayed that size for the rest of the run.
const LINE_CAP: u64 = 256 * 1024;
/// A longer line is read in windows of `LINE_CAP` bytes that share this many bytes, so a name or a number that
/// crosses the edge of a window is whole in the next one.
const LINE_OVERLAP: usize = 4096;

/// Calls `on_line` with each whole line of `file` from offset `from`; returns the offset after the last whole line,
/// or `None` when the file could not be read. A line longer than `LINE_CAP` is given in overlapping windows.
fn read_lines(file: &str, from: u64, on_line: &mut dyn FnMut(&[u8])) -> Option<u64> {
    let mut f = fs::File::open(file).ok()?;
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut r = BufReader::with_capacity(64 * 1024, Read::by_ref(&mut f));
    let mut at = from;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.by_ref().take(LINE_CAP).read_until(b'\n', &mut buf).ok()?;
        if n == 0 {
            return Some(at);
        }
        if buf.last() == Some(&b'\n') {
            at += n as u64;
            on_line(&buf);
            continue;
        }
        if (n as u64) < LINE_CAP {
            return Some(at);
        }
        let mut length = n as u64;
        on_line(&buf);
        loop {
            let keep = buf.len() - LINE_OVERLAP;
            buf.drain(..keep);
            let m = r.by_ref().take(LINE_CAP).read_until(b'\n', &mut buf).ok()?;
            if m == 0 {
                return Some(at);
            }
            length += m as u64;
            on_line(&buf);
            if buf.last() == Some(&b'\n') {
                at += length;
                break;
            }
            if (m as u64) < LINE_CAP {
                return Some(at);
            }
        }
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
