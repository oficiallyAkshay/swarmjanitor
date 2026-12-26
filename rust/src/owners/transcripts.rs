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
use crate::sys::mmap::Mapped;

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;

/// How many levels of folders below the history folder are listed.
const DEPTH: usize = 3;
/// The list is written again at most this often once it exists, and only when a folder changed.
const KEEP_EVERY_MS: i64 = 60 * 60_000;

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

/// A folder with no folders below it: the same bytes `encode` makes for a `Node` with those files and no kids.
fn encode_head(name: &str, ms: u64, ino: u64, files: &Files, out: &mut Vec<u8>) {
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&ms.to_le_bytes());
    out.extend_from_slice(&ino.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    files.each(|uuid, other| match uuid {
        Some(u) => {
            out.push(0);
            out.extend_from_slice(u);
        }
        None => push_file(out, other),
    });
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

/// Where one chunk lies in the mapped list, or the bytes of it when it changed after the list was mapped, and how
/// many transcripts it holds.
struct Chunk {
    at: u32,
    len: u32,
    files: u32,
    /// Index into `Kept::owned`, or `NOT_OWN`: 4 bytes, not the 16 of an optional box, for 24,000 chunks.
    own: u32,
}

const NOT_OWN: u32 = u32::MAX;

fn chunk_name(data: &[u8]) -> &str {
    let n = u16::from_le_bytes([data[0], data[1]]) as usize;
    std::str::from_utf8(&data[2..2 + n]).unwrap_or("")
}

/// The chunks. After a look that loaded the list they lie in the mapped file (clean file pages, not charged to the
/// footprint); a chunk that was read again lives in memory of its own until the list is written and mapped again.
#[derive(Default)]
struct Kept {
    root: Option<(u64, u64)>,
    root_files: Vec<String>,
    chunks: Vec<Chunk>,
    /// The bytes of the chunks that were read again after the list was mapped, by `Chunk::own`.
    owned: Vec<Box<[u8]>>,
    map: Option<Mapped>,
    spill: Option<Spill>,
    /// True when a chunk could not be spilled: the spilled chunks are lost and the walk is made again in memory.
    spill_failed: bool,
    /// `(hash of a transcript name, chunk)` sorted, built by the first question that names a session only by its id;
    /// dropped when a chunk changes. 8 bytes for each transcript.
    index: Option<Vec<(u32, u32)>>,
}

/// FNV-1a folded to 32 bits; a collision only makes a look scan one more chunk.
fn name_hash(name: &str) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    (h ^ (h >> 32)) as u32
}

/// The first listing (no list kept) writes each chunk to a file of its own as it is made and keeps only where it lies,
/// so the 3 MB of packed chunks are never held in memory beside the walk; the list is written from that file. Only the
/// length and transcript count of each chunk are kept, 8 bytes a chunk in a second file `<path>.rows` (not the 32 of a
/// `Chunk` in memory).
struct Spill {
    out: BufWriter<fs::File>,
    rows: BufWriter<fs::File>,
    path: String,
    at: u64,
    count: usize,
}

impl Drop for Spill {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(format!("{}.rows", self.path));
    }
}

impl Kept {
    fn total(&self) -> usize {
        self.root_files.len() + self.chunks.iter().map(|c| c.files as usize).sum::<usize>()
    }

    fn bytes(&self, i: usize) -> &[u8] {
        let c = &self.chunks[i];
        if c.own != NOT_OWN {
            return &self.owned[c.own as usize];
        }
        let map = self.map.as_ref().map_or(&[][..], Mapped::bytes);
        &map[c.at as usize..(c.at + c.len) as usize]
    }

    fn name(&self, i: usize) -> &str {
        chunk_name(self.bytes(i))
    }

    /// The folder below the history folder that chunk `i` belongs to.
    fn project_of(&self, i: usize) -> &str {
        self.name(i).split('/').next().unwrap_or("")
    }

    /// The first chunk of the folder `p` below the history folder, or where one would go (the chunks lie sorted).
    fn first_of(&self, p: &str) -> usize {
        let (mut lo, mut hi) = (0, self.chunks.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.project_of(mid) < p {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// True for the chunk that holds only a folder and its own transcripts (no folders below it).
    fn is_head(&self, i: usize) -> bool {
        !self.name(i).contains('/')
    }

    /// Puts `new` in place of chunk `i` (`replace`), or in front of it.
    fn put(&mut self, i: usize, replace: bool, new: &[u8], files: u32) {
        self.index = None;
        if self.spill.is_some() {
            let next = self.spill.as_ref().map_or(0, |s| s.count);
            if !replace && i == next && self.spill_chunk(new, files) {
                return;
            }
            self.spill = None;
            self.spill_failed = true;
        }
        let old = if replace { self.chunks[i].own } else { NOT_OWN };
        let own = if old == NOT_OWN {
            self.owned.push(new.into());
            (self.owned.len() - 1) as u32
        } else {
            self.owned[old as usize] = new.into();
            old
        };
        let rec = Chunk {
            at: 0,
            len: new.len() as u32,
            files,
            own,
        };
        if replace {
            self.chunks[i] = rec;
        } else {
            self.chunks.insert(i, rec);
        }
    }

    /// Appends `new` to the spill file as the next chunk; `false` when it cannot be written.
    fn spill_chunk(&mut self, new: &[u8], files: u32) -> bool {
        self.index = None;
        let Some(s) = self.spill.as_mut() else {
            return false;
        };
        let (Ok(_), Ok(len)) = (u32::try_from(s.at), u32::try_from(new.len())) else {
            return false;
        };
        if s.out.write_all(new).is_err() {
            return false;
        }
        s.at += u64::from(len);
        let mut row = [0u8; 8];
        row[..4].copy_from_slice(&len.to_le_bytes());
        row[4..].copy_from_slice(&files.to_le_bytes());
        if s.rows.write_all(&row).is_err() {
            return false;
        }
        s.count += 1;
        true
    }

    /// Starts spilling to `path`; nothing is spilled when the file cannot be made.
    fn start_spill(&mut self, path: String) {
        if let (Ok(f), Ok(rows)) = (
            fs::File::create(&path),
            fs::File::create(format!("{path}.rows")),
        ) {
            self.spill = Some(Spill {
                out: BufWriter::new(f),
                rows: BufWriter::new(rows),
                path,
                at: 0,
                count: 0,
            });
        }
    }

    /// Writes what is spilled to the file; `false` (and the chunks are lost) when it cannot.
    fn finish_spill(&mut self) -> bool {
        if self
            .spill
            .as_mut()
            .is_some_and(|s| s.out.flush().is_err() || s.rows.flush().is_err())
        {
            self.spill = None;
            self.spill_failed = true;
        }
        !self.spill_failed
    }

    /// Reads the spilled chunks back into memory (the list could not be written from them).
    fn unspill(&mut self) {
        self.index = None;
        let Some(s) = self.spill.take() else { return };
        let Ok(all) = fs::read(&s.path) else {
            self.chunks.clear();
            self.root = None;
            return;
        };
        let Ok(rows) = fs::read(format!("{}.rows", s.path)) else {
            self.chunks.clear();
            self.root = None;
            return;
        };
        let mut from = 0usize;
        for row in rows.as_chunks::<8>().0 {
            let len = u32::from_le_bytes([row[0], row[1], row[2], row[3]]);
            let files = u32::from_le_bytes([row[4], row[5], row[6], row[7]]);
            match all.get(from..from + len as usize) {
                Some(b) => {
                    self.owned.push(b.into());
                    self.chunks.push(Chunk {
                        at: 0,
                        len,
                        files,
                        own: (self.owned.len() - 1) as u32,
                    });
                }
                None => {
                    self.chunks.clear();
                    self.root = None;
                    return;
                }
            }
            from += len as usize;
        }
    }

    fn remove(&mut self, i: usize) {
        self.index = None;
        let own = self.chunks.remove(i).own;
        if own != NOT_OWN {
            self.owned[own as usize] = Box::default();
        }
    }

    /// The paths of every transcript called `target` (`<id>.jsonl`): one binary search and a walk of the chunks that
    /// may hold it, not of every name.
    fn find_named(&mut self, base: &str, target: &str, walked: &mut u64) -> Vec<String> {
        if self.index.is_none() {
            let mut idx: Vec<(u32, u32)> = Vec::new();
            for i in 0..self.chunks.len() {
                let mut path = base.to_string();
                let mut ord = 0;
                visit(
                    &mut Rd::new(self.bytes(i)),
                    &mut path,
                    &mut ord,
                    &mut |_, p, start| {
                        idx.push((name_hash(&p[start..]), i as u32));
                        false
                    },
                );
            }
            idx.sort_unstable();
            idx.dedup();
            self.index = Some(idx);
        }
        let h = name_hash(target);
        let idx = self.index.as_deref().unwrap_or(&[]);
        let from = idx.partition_point(|e| e.0 < h);
        let mut found = Vec::new();
        for e in idx[from..].iter().take_while(|e| e.0 == h) {
            *walked += 1;
            let mut path = base.to_string();
            let mut ord = 0;
            visit(
                &mut Rd::new(self.bytes(e.1 as usize)),
                &mut path,
                &mut ord,
                &mut |_, p, start| {
                    if p[start..] == *target {
                        found.push(p.to_string());
                    }
                    false
                },
            );
        }
        for name in &self.root_files {
            if name == target {
                found.push(format!("{base}{name}"));
            }
        }
        found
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

const LIST_MAGIC: &[u8; 8] = b"SJTLIST2";
const LIST_END: &[u8; 4] = b"end\n";

/// The kept list a mapped file holds, and the time it was written; `None` when the file is not a whole list for
/// `history_dir`. The chunks stay in the mapping: nothing of them is copied.
fn parse_list(map: Mapped, history_dir: &str) -> Option<(Kept, i64)> {
    let b = map.bytes();
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at.checked_add(n)?)?;
        at += n;
        Some(s)
    };
    if take(8)? != LIST_MAGIC {
        return None;
    }
    let written = i64::from_le_bytes(take(8)?.try_into().ok()?);
    let n = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
    if take(n)? != history_dir.as_bytes() {
        return None;
    }
    let ms = u64::from_le_bytes(take(8)?.try_into().ok()?);
    let ino = u64::from_le_bytes(take(8)?.try_into().ok()?);
    let mut root_files = Vec::new();
    for _ in 0..u32::from_le_bytes(take(4)?.try_into().ok()?) {
        let n = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
        root_files.push(String::from_utf8(take(n)?.to_vec()).ok()?);
    }
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let table = take(count.checked_mul(8)?)?;
    let mut chunks = Vec::with_capacity(count);
    let mut start = 0u64;
    for e in table.as_chunks::<8>().0 {
        let len = u32::from_le_bytes(e[..4].try_into().ok()?);
        let files = u32::from_le_bytes(e[4..].try_into().ok()?);
        chunks.push(Chunk {
            at: u32::try_from(start).ok()?,
            len,
            files,
            own: NOT_OWN,
        });
        start += u64::from(len);
    }
    let data_at = at;
    if data_at as u64 + start + LIST_END.len() as u64 != b.len() as u64
        || &b[b.len() - LIST_END.len()..] != LIST_END
    {
        return None;
    }
    // The chunk offsets are relative to the start of the data.
    for c in &mut chunks {
        c.at += u32::try_from(data_at).ok()?;
    }
    Some((
        Kept {
            root: Some((ms, ino)),
            root_files,
            chunks,
            map: Some(map),
            ..Kept::default()
        },
        written,
    ))
}

/// What the kept chunk of a folder is after a look.
enum Fresh {
    Same,
    New(Vec<u8>, u32),
    Gone,
}

/// What a past look read of one transcript for short scratch numbers. `all` is the numbers joined by commas (one
/// allocation, digits only), and `own` is the place of the session's own number in it (it is always one of them), so no
/// number is kept twice.
struct ShortHit {
    at: u64,
    own: Option<u32>,
    all: Box<str>,
}

/// A 64-bit FNV-1a hash of `s`: the kept answers are keyed by the hash of a transcript's path, so the path is not kept
/// as text (about 60 bytes for each of 20,000 transcripts).
fn hash_of(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The hash of a list of strings, each cut off from the next.
fn hash_of_all(list: &[String]) -> u64 {
    list.iter().fold(0, |h, s| {
        (h ^ hash_of(s))
            .wrapping_mul(0x0100_0000_01b3)
            .rotate_left(5)
            ^ s.len() as u64
    })
}

struct MentionHit {
    key: String,
    at: u64,
    names: HashSet<String>,
}

/// What past looks read of transcripts, with the bytes it holds counted so a look over a large history stays inside its
/// share of memory: the answers of files written lately come first, and the rest only fill half of the share.
#[derive(Default)]
struct Mentions {
    map: HashMap<String, MentionHit>,
    bytes: usize,
}

/// The most bytes `Mentions` holds (names, keys and paths, with a rough cost of each entry).
const MENTIONS_MAX_BYTES: usize = 256 * 1024;

impl Mentions {
    fn cost(file: &str, h: &MentionHit) -> usize {
        file.len() + h.key.len() + 96 + h.names.iter().map(|n| n.len() + 48).sum::<usize>()
    }
    fn take(&mut self, file: &str) -> Option<MentionHit> {
        let h = self.map.remove(file)?;
        self.bytes -= Self::cost(file, &h);
        Some(h)
    }
    /// Keeps `hit` when it fits; `recent` ones may use the whole share, the others half of it.
    fn put(&mut self, file: &str, hit: MentionHit, recent: bool) {
        let cost = Self::cost(file, &hit);
        let room = if recent {
            MENTIONS_MAX_BYTES
        } else {
            MENTIONS_MAX_BYTES / 2
        };
        if self.bytes + cost > room || (hit.names.is_empty() && self.map.len() >= KEPT_EMPTY_MAX) {
            return;
        }
        self.bytes += cost;
        self.map.insert(file.to_string(), hit);
    }
}

/// The most files the stream's names are kept for; past it every path gets a full look again.
const MAX_NAMED: usize = 100_000;

/// A full look that found no transcript naming a path.
struct Miss {
    at: std::time::Instant,
    epoch: u64,
    since: f64,
    key: String,
}

/// A session's answer: the owner, if known, and the files that back it.
type Answer = (Option<String>, Vec<String>);

/// The most sessions the stream names that are followed for a reader's grown result.
const MAX_NAMED_LOG: usize = 4096;

/// What a reader derived: the answer epoch and session list signature it holds for, the value, and the position in
/// the named log when it was kept.
type Derived = (u64, u64, Rc<dyn Any>, u64);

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
    /// `(mtime in whole seconds rounded up, size)` of each transcript of one look, 8 bytes each; `(0, 0)` is not read yet
    /// and a size over 4 GB is read again each time.
    stats: Vec<(u32, u32)>,
    short: HashMap<u64, ShortHit>,
    mentions: Mentions,
    /// The least time between two full looks that find nothing for one path; `None` asks every time.
    miss_gap: Option<std::time::Duration>,
    /// When each path last had a full look that found no transcript naming it.
    missed: HashMap<String, Miss>,
    /// File event mode: a counter that grows each time the stream names files, and the count at which each file was
    /// last named. A question that missed earlier looks only at the files named after its own count.
    epoch: u64,
    named_at: HashMap<String, u64>,
    /// The full looks that read only the files named since the last miss for their path, in all.
    pub named_looks: u64,
    /// The folders opened to be listed, in all.
    pub folders_read: u64,
    /// The full looks over every transcript that `mentioned` has made.
    pub full_looks: u64,
    /// The transcripts `mentioned` read (from the start or from where an earlier read stopped), in all.
    pub name_reads: u64,
    /// The bytes of transcripts `mentioned` read for those reads, in all.
    pub name_bytes: u64,
    /// Event mode: the file event stream names the folders that changed, so a look trusts every other folder.
    events: bool,
    /// True once one full look ran in event mode and no event has been lost since.
    synced: bool,
    /// Folders the stream named since the last look (paths as the stream gives them, no trailing slash).
    dirty: HashSet<String>,
    /// The folders a look trusted with no `lstat`, in all.
    pub folders_trusted: u64,
    /// What the last logged look of the loop said (answers, folders trusted, folders opened), so a repeat that says
    /// the same writes no line.
    pub last_turn: Option<(usize, u64, u64)>,
    /// The answer count of the loop's fixed question and the answer epoch it was given at.
    asked: Option<(u64, usize)>,
    /// The looks that went over the chunks of the kept list one by one.
    pub kept_walks: u64,
    /// The chunks of the kept list a look went to (looked up by folder name, or walked), in all.
    pub chunks_visited: u64,
    /// The chunks walked to find a session's transcripts by its id, in all.
    pub chunks_walked: u64,
    /// The chunks of a first listing that went to the spill file as they were made, in all.
    pub chunks_spilled: u64,
    /// File event mode: the stream names each transcript that was written, so a look trusts the kept time and size of
    /// every other file with no `stat`.
    file_level: bool,
    /// The `(mtime in ms, size)` last read for each transcript, keyed by the hash of its path (see `hash_of`).
    fstats: StatTable,
    dirty_files: HashSet<String>,
    /// The session ids whose transcript the file stream named since the session was last answered.
    named_ids: HashSet<String>,
    /// True once `keep_answers` asked for the last answer of each session to be kept.
    keep_answers: bool,
    /// The last answer for each session, by id, with the working folders it was asked with.
    /// Keyed by the hash of the id and holding the hash of the working folders, so neither is kept as text.
    answers: HashMap<u64, (u64, Rc<Answer>)>,
    /// The files a look trusted with no `stat`, in all.
    pub files_trusted: u64,
    /// The questions answered from the kept answer, with no read of any file, in all.
    pub answers_kept: u64,
    /// Grows each time a kept answer may have changed: a session named, a read, lost events.
    answer_epoch: u64,
    /// What a reader worked out from the kept answers, by its key: the epoch and the list signature it holds for.
    derived: HashMap<&'static str, Derived>,
    /// The ids of the sessions the file stream named, in order, so a reader can ask again only those named since it
    /// built its derived result. `log_base` is the position of its first entry in all.
    named_log: Vec<String>,
    log_base: u64,
    /// The looks a reader answered from its derived result, one lookup for all its sessions, in all.
    pub derived_kept: u64,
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
            mentions: Mentions::default(),
            miss_gap: None,
            missed: HashMap::new(),
            epoch: 0,
            named_at: HashMap::new(),
            named_looks: 0,
            folders_read: 0,
            full_looks: 0,
            name_reads: 0,
            name_bytes: 0,
            events: false,
            synced: false,
            dirty: HashSet::new(),
            folders_trusted: 0,
            last_turn: None,
            asked: None,
            kept_walks: 0,
            chunks_visited: 0,
            chunks_walked: 0,
            chunks_spilled: 0,
            file_level: false,
            fstats: StatTable::default(),
            dirty_files: HashSet::new(),
            named_ids: HashSet::new(),
            keep_answers: false,
            answers: HashMap::new(),
            files_trusted: 0,
            answers_kept: 0,
            answer_epoch: 0,
            derived: HashMap::new(),
            named_log: Vec::new(),
            log_base: 0,
            derived_kept: 0,
        }
    }

    /// The reader the engine loop builds: fed by the file event stream, and limited to one full look for a path that
    /// no transcript names in each `FULL_MISS_GAP_S` (docs/rust.md, "Full-miss question").
    pub fn for_loop(history_dir: &str, store: Option<&str>) -> Transcripts {
        let mut t = Transcripts::new(history_dir, store);
        t.attach_events();
        t.limit_misses(std::time::Duration::from_secs(
            crate::consts::FULL_MISS_GAP_S,
        ));
        t
    }

    /// Limits how often `mentioned` makes a full look for one path that no transcript names: inside `gap` after
    /// such a look it answers "named" (the item is kept) and reads nothing. Never a removal on a stale answer.
    pub fn limit_misses(&mut self, gap: std::time::Duration) {
        self.miss_gap = Some(gap);
    }

    /// Feeds this reader from the file event stream: after one full look, a look reads only the folders named by
    /// `note_dirty` and trusts the rest with no `lstat`. `history_dir` must be given as the stream names paths (every
    /// symlink resolved).
    pub fn attach_events(&mut self) {
        self.events = true;
        self.synced = false;
    }

    /// As `attach_events`, for a stream that also names each transcript written (`Dirty::files`, fed to
    /// `note_dirty_files`): a look then `stat`s only the files named, because a file that only grew does not change
    /// its folder. Use it only with a file level stream: a folder level stream never names a grown file.
    pub fn attach_file_events(&mut self) {
        self.attach_events();
        self.file_level = true;
    }

    /// Sizes the kept per-transcript answers once for `n` sessions. A table that grows by doubling holds the old and the
    /// new table at once, which was the peak of a look at 21,000 sessions (about 1.3 MB over).
    pub fn expect_sessions(&mut self, n: usize) {
        self.short.reserve(n.saturating_sub(self.short.len()));
        if self.keep_answers {
            self.answers.reserve(n.saturating_sub(self.answers.len()));
        }
        if self.file_level {
            // One transcript for each session: the kept time and size of each is keyed by the hash of its path.
            self.fstats.reserve(n);
        }
    }

    /// Keeps the last answer of each session: a look then answers only the sessions the file stream named and gives
    /// the kept answer for the rest, with no read. Needs a file level stream (`attach_file_events`), the only one that
    /// names a transcript that only grew; a reader with no such stream keeps nothing.
    pub fn keep_answers(&mut self) {
        self.keep_answers = self.file_level;
    }

    /// The loop asks one fixed question every turn. When answers are kept and neither a read nor a name from the file
    /// stream has changed any answer since the question was last asked, the count is the same: no ask is needed.
    pub fn repeat_answers(&self) -> Option<usize> {
        self.asked
            .filter(|(epoch, _)| self.keep_answers && *epoch == self.answer_epoch)
            .map(|(_, n)| n)
    }

    /// Records the count the fixed question gave, at the answer epoch it was given at.
    pub fn remember_answers(&mut self, answers: usize) {
        self.asked = Some((self.answer_epoch, answers));
    }

    /// What a reader derived from the kept answers (under `key`, for the session list `sig`), when no session was named
    /// and no read ran since: a repeat look is then one lookup for all sessions. `None` when it must be worked out.
    pub fn derived<T: 'static>(&mut self, key: &'static str, sig: u64) -> Option<Rc<T>> {
        if !self.keep_answers {
            return None;
        }
        let (epoch, held, value, _) = self.derived.get(key)?;
        if *epoch != self.answer_epoch || *held != sig {
            return None;
        }
        let value = Rc::clone(value).downcast::<T>().ok()?;
        self.derived_kept += 1;
        Some(value)
    }

    /// Keeps what a reader derived under `key` for the session list `sig`, as of the answers now kept.
    pub fn keep_derived<T: 'static>(&mut self, key: &'static str, sig: u64, value: Rc<T>) {
        if self.keep_answers {
            let pos = self.log_base + self.named_log.len() as u64;
            self.derived
                .insert(key, (self.answer_epoch, sig, value, pos));
        }
    }

    /// The result a reader kept under `key` for the session list `sig` even though sessions were named since, with the
    /// ids named since it was kept. The reader asks again only those sessions and keeps the result grown (a
    /// transcript only gains lines, so a removed one leaves a number behind, which keeps an item: the safe side).
    /// The entry is taken out, so the reader holds the only copy and grows it in place. `None` when it must be
    /// worked out: no entry, another session list, lost events or too many sessions named since.
    pub fn take_derived<T: 'static>(
        &mut self,
        key: &'static str,
        sig: u64,
    ) -> Option<(Rc<T>, HashSet<String>)> {
        if !self.keep_answers {
            return None;
        }
        let (_, held, _, pos) = self.derived.get(key)?;
        if *held != sig || *pos < self.log_base {
            return None;
        }
        let from = (*pos - self.log_base) as usize;
        let ids: HashSet<String> = self.named_log[from..].iter().cloned().collect();
        let (_, _, value, _) = self.derived.remove(key)?;
        Some((value.downcast::<T>().ok()?, ids))
    }

    /// The session ids whose transcript the file stream named since each was last answered, when answers are kept. A
    /// look that holds the answers of the other sessions asks only these; `None` when answers are not kept.
    pub fn named_sessions(&self) -> Option<Vec<String>> {
        self.keep_answers
            .then(|| self.named_ids.iter().cloned().collect())
    }

    /// The file level stream named these files as written, made, removed or renamed since the last call.
    pub fn note_dirty_files(&mut self, files: &[String]) {
        if self.file_level && !files.is_empty() {
            self.epoch += 1;
            for f in files {
                self.named_at.insert(f.clone(), self.epoch);
            }
            if self.named_at.len() > MAX_NAMED {
                // Too many to keep: the next question for each path looks at every transcript again.
                self.named_at.clear();
                self.missed.clear();
            }
            self.dirty_files.extend(files.iter().cloned());
            self.answer_epoch += 1;
            for f in files {
                let name = f.rsplit('/').next().unwrap_or(f);
                if let Some(id) = name.strip_suffix(".jsonl") {
                    self.named_ids.insert(id.to_string());
                    self.named_log.push(id.to_string());
                }
            }
            if self.named_log.len() > MAX_NAMED_LOG {
                // Too many to follow: a reader worked out before this works its result out again.
                self.log_base += self.named_log.len() as u64;
                self.named_log.clear();
            }
        }
    }

    /// `(mtime in ms, size)` of `file`. In file event mode, a file the stream did not name keeps the time and size read
    /// last, with no `stat`.
    fn stat_path(&mut self, file: &str) -> Option<(f64, u64)> {
        let Transcripts {
            file_level,
            fstats,
            dirty_files,
            files_trusted,
            ..
        } = self;
        stat_kept(*file_level, fstats, dirty_files, files_trusted, file)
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
        self.fstats = StatTable::default();
        self.dirty_files.clear();
        self.named_at.clear();
        self.missed.clear();
        self.named_ids.clear();
        self.answers.clear();
        self.answer_epoch += 1;
        self.derived.clear();
        self.log_base += self.named_log.len() as u64;
        self.named_log.clear();
    }

    /// One look for the engine turn: walks the history (only the folders the stream named, once it is in step), lets go
    /// of what the look holds and gives the folders opened by this look.
    pub fn look(&mut self) -> u64 {
        let before = self.folders_read;
        self.list(now_ms());
        self.end_look();
        self.folders_read - before
    }

    /// Lets go of what a look holds, so the next look walks again (and reads only the folders that changed).
    pub fn end_look(&mut self) {
        self.listed = false;
        self.stats = Vec::new();
        crate::give_back_memory();
    }

    /// One turn of the engine loop after the history stream named something: lists again, which opens only the
    /// folders whose print changed, and lets go of the listing. Gives the folders opened.
    pub fn refresh(&mut self) -> u64 {
        let before = self.folders_read;
        self.end_look();
        self.list(now_ms());
        self.end_look();
        self.folders_read - before
    }

    fn load_kept(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(store) = &self.store else { return };
        let Some(map) = Mapped::open(store) else {
            return;
        };
        let Some((kept, at)) = parse_list(map, &self.history_dir) else {
            return;
        };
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
        // The list is this engine's own cache. It is written to a file of its own and renamed over the list, never
        // into the list itself: the list is mapped, and a mapped file that is cut short ends the process.
        let temp = format!("{store}.new");
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .ok()
            .and_then(|f| {
                let mut out = BufWriter::new(f);
                self.write_list(&mut out, now)?;
                out.flush().ok()
            })
            .is_some()
            && fs::rename(&temp, &store).is_ok();
        if !written {
            let _ = fs::remove_file(&temp);
            self.kept.unspill();
            return;
        }
        // Map what was written and let go of the chunks held in memory.
        if let Some((kept, at)) =
            Mapped::open(&store).and_then(|m| parse_list(m, &self.history_dir))
        {
            self.kept = kept;
            self.kept_at = Some(at);
        } else if self.kept.spill.is_some() {
            // The spilled chunks were only in the file just removed with the spill: nothing is kept.
            self.kept = Kept::default();
            self.kept_at = None;
        }
    }

    /// The list file: `LIST_MAGIC`, the time it was written, the history folder, the print of the history folder, the
    /// transcripts directly in it, then one entry (length, transcripts) for each chunk and the bytes of the chunks.
    fn write_list(&self, out: &mut dyn Write, now: i64) -> Option<()> {
        let (ms, ino) = self.kept.root?;
        let w16 = |out: &mut dyn Write, n: usize| {
            out.write_all(&u16::try_from(n).ok()?.to_le_bytes()).ok()
        };
        out.write_all(LIST_MAGIC).ok()?;
        out.write_all(&now.to_le_bytes()).ok()?;
        w16(out, self.history_dir.len())?;
        out.write_all(self.history_dir.as_bytes()).ok()?;
        out.write_all(&ms.to_le_bytes()).ok()?;
        out.write_all(&ino.to_le_bytes()).ok()?;
        out.write_all(
            &u32::try_from(self.kept.root_files.len())
                .ok()?
                .to_le_bytes(),
        )
        .ok()?;
        for f in &self.kept.root_files {
            w16(out, f.len())?;
            out.write_all(f.as_bytes()).ok()?;
        }
        if let Some(s) = &self.kept.spill {
            out.write_all(&u32::try_from(s.count).ok()?.to_le_bytes())
                .ok()?;
            std::io::copy(&mut fs::File::open(format!("{}.rows", s.path)).ok()?, out).ok()?;
        } else {
            out.write_all(&u32::try_from(self.kept.chunks.len()).ok()?.to_le_bytes())
                .ok()?;
            for c in &self.kept.chunks {
                out.write_all(&c.len.to_le_bytes()).ok()?;
                out.write_all(&c.files.to_le_bytes()).ok()?;
            }
        }
        if let Some(s) = &self.kept.spill {
            std::io::copy(&mut fs::File::open(&s.path).ok()?, out).ok()?;
        } else {
            for i in 0..self.kept.chunks.len() {
                out.write_all(self.kept.bytes(i)).ok()?;
            }
        }
        out.write_all(LIST_END).ok()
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
            let (names, files) = packed_entries(ents);
            let (ms, ino) = print_of(&md);
            let mut data = Vec::new();
            encode_head(p, ms, ino, &files, &mut data);
            kept.put(*i, head_known, &data, files.len() as u32);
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
                for s in names.iter() {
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

    /// The folders below the history folder that the stream named, as their first path part, and whether it named the
    /// history folder itself (a folder may have come or gone).
    fn named_projects(&self) -> (HashSet<String>, bool) {
        let root = self.history_dir.trim_end_matches('/');
        let mut out = HashSet::new();
        let mut root_named = false;
        for d in &self.dirty {
            let Some(rest) = d.strip_prefix(root) else {
                continue;
            };
            if !rest.is_empty() && !rest.starts_with('/') {
                continue;
            }
            let rest = rest.trim_start_matches('/');
            if rest.is_empty() {
                root_named = true;
                continue;
            }
            out.insert(rest.split('/').next().unwrap_or("").to_string());
        }
        (out, root_named)
    }

    /// Lists the history folder from `kept` (empty, or stale after a folder came or went). With `spill` and nothing
    /// kept, each chunk goes to a file as it is made. `false` when the history folder cannot be read.
    fn rebuild(
        &mut self,
        root: &Path,
        kept: &mut Kept,
        changed: &mut bool,
        print: (u64, u64),
        (spill, trust): (bool, Option<&HashSet<String>>),
    ) -> bool {
        let Ok(ents) = fs::read_dir(root) else {
            return false;
        };
        self.folders_read += 1;
        *changed = true;
        let (subs, files) = packed_entries(ents);
        if spill && kept.chunks.is_empty() {
            if let Some(store) = &self.store {
                kept.start_spill(format!("{store}.body"));
            }
        }
        let mut i = 0;
        for p in subs.iter() {
            while i < kept.chunks.len() && kept.project_of(i) < p {
                kept.remove(i);
            }
            if trust.is_some_and(|n| !n.contains(p))
                && i < kept.chunks.len()
                && kept.project_of(i) == p
            {
                // The stream did not name this folder, and the list holds it: it is as it was, with no `stat`.
                self.folders_trusted += 1;
                while i < kept.chunks.len() && kept.project_of(i) == p {
                    i += 1;
                }
                continue;
            }
            self.project(root, p, kept, &mut i, changed);
        }
        while i < kept.chunks.len() {
            kept.remove(i);
        }
        kept.root = Some(print);
        kept.root_files = files.names();
        true
    }

    /// The walk of this look, made once per look.
    fn list(&mut self, now: i64) {
        if self.listed {
            return;
        }
        self.load_kept();
        self.listed = true;
        let folders_before = self.folders_read;
        let dir = self.history_dir.clone();
        let root = Path::new(&dir);
        let mut changed = false;
        let Some(md) = fs::metadata(root).ok().filter(|m| m.is_dir()) else {
            self.kept = Kept::default();
            return;
        };
        let print = print_of(&md);
        let mut kept = std::mem::take(&mut self.kept);
        // The list is whole as of the last look and the stream has been heard since: a folder it did not name is as it was.
        let heard = self.events && self.synced && kept.root.is_some();
        let trusted = heard && kept.root == Some(print);
        let (named_set, root_named) = if heard {
            self.named_projects()
        } else {
            (HashSet::new(), false)
        };
        let named = (trusted && !root_named).then_some(named_set.clone());
        if trusted && named.as_ref().is_some_and(|n| n.is_empty()) {
            // The stream named no folder and the history folder itself is as it was: nothing to walk.
            self.folders_trusted += kept.chunks.len() as u64;
        } else if kept.root == Some(print) && !(trusted && named.is_none()) {
            self.kept_walks += 1;
            match &named {
                Some(n) => {
                    // Look up the chunks of each named folder (the chunks lie sorted by folder); the rest are trusted
                    // with no `lstat` and are never visited.
                    let mut names: Vec<&String> = n.iter().collect();
                    names.sort();
                    let mut visited = 0usize;
                    for p in names {
                        let mut i = kept.first_of(p);
                        let from = i;
                        self.project(root, p, &mut kept, &mut i, &mut changed);
                        visited += i.saturating_sub(from);
                    }
                    self.chunks_visited += visited as u64;
                    self.folders_trusted += kept.chunks.len().saturating_sub(visited) as u64;
                }
                None => {
                    let mut i = 0;
                    while i < kept.chunks.len() {
                        let p = kept.project_of(i).to_string();
                        self.project(root, &p, &mut kept, &mut i, &mut changed);
                    }
                    self.chunks_visited += kept.chunks.len() as u64;
                }
            }
        } else if self.rebuild(
            root,
            &mut kept,
            &mut changed,
            print,
            (true, heard.then_some(&named_set)),
        ) {
            if !kept.finish_spill() {
                kept = Kept::default();
                self.rebuild(root, &mut kept, &mut changed, print, (false, None));
            } else if kept.spill.is_some() {
                self.chunks_spilled += kept.spill.as_ref().map_or(0, |s| s.count) as u64;
            }
        } else {
            kept = Kept::default();
        }
        kept.chunks.shrink_to_fit();
        self.kept = kept;
        self.keep(changed, now);
        if self.events {
            // The stream has said everything since this look began, or it has not started: either way this look is whole.
            self.synced = true;
            self.dirty.clear();
        }
        if self.folders_read - folders_before >= GIVE_BACK_AFTER {
            // A look that opened many folders leaves megabytes of free blocks; they would stay in the footprint.
            crate::give_back_memory();
        }
    }

    /// The transcripts of session `id`: in the folders of its working directories, or anywhere with its name.
    fn transcripts_of(&mut self, id: &str, cwds: &[String]) -> Vec<Found> {
        let mut direct: Vec<Found> = Vec::new();
        for c in cwds.iter().filter(|c| !c.is_empty()) {
            let f = format!(
                "{}/{}/{id}.jsonl",
                self.history_dir.trim_end_matches('/'),
                claude_scratch_name(c)
            );
            // The stat of a direct hit is kept for the caller: one call for each session, not two.
            if let Some(st) = self.stat_path(&f) {
                if !direct.iter().any(|(d, _)| *d == f) {
                    direct.push((f, Some(st)));
                }
            }
        }
        if !direct.is_empty() {
            return direct;
        }
        let target = format!("{id}.jsonl");
        self.list(now_ms());
        let base = under(&self.history_dir);
        self.kept
            .find_named(&base, &target, &mut self.chunks_walked)
            .into_iter()
            .map(|f| (f, None))
            .collect()
    }

    /// The short scratch numbers session `id` names, as `(own, all)`: `own` is the last number on a line that carries
    /// the session's own id, `all` every number any line of its transcripts names. Only what a file gained is read.
    ///
    /// In file event mode, a session whose transcript the stream did not name
    /// since its last answer gets that answer back with no read (`answers_kept`): the look answers only the sessions
    /// the stream named.
    pub fn short_scratches_of(&mut self, id: &str, cwds: &[String]) -> Answer {
        (*self.short_scratches_shared(id, cwds)).clone()
    }

    /// `short_scratches_of` with the answer shared: a kept answer is one lookup by the borrowed id and no copy.
    pub fn short_scratches_shared(&mut self, id: &str, cwds: &[String]) -> Rc<Answer> {
        if self.keep_answers && !self.named_ids.contains(id) {
            if let Some((asked, answer)) = self.answers.get(&hash_of(id)) {
                if *asked == hash_of_all(cwds) {
                    self.answers_kept += 1;
                    return answer.clone();
                }
            }
        }
        let answer = Rc::new(self.short_scratches_read(id, cwds));
        if self.keep_answers {
            self.answer_epoch += 1;
            self.named_ids.remove(id);
            self.answers
                .insert(hash_of(id), (hash_of_all(cwds), answer.clone()));
        }
        answer
    }

    fn short_scratches_read(&mut self, id: &str, cwds: &[String]) -> (Option<String>, Vec<String>) {
        let mut all: Vec<String> = Vec::new();
        let mut last_own = None;
        for (file, known) in self.transcripts_of(id, cwds) {
            let Some((_, size)) = known.or_else(|| self.stat_path(&file)) else {
                continue;
            };
            let key = hash_of(&file);
            // Read the kept answer, never take it out: a take-out and put-back for each ask leaves a dead slot in the
            // table, and enough dead slots make it grow to twice the size.
            let mut hit = self.short.get(&key).filter(|h| h.at <= size).map_or(
                ShortHit {
                    at: 0,
                    all: "".into(),
                    own: None,
                },
                |h| ShortHit {
                    at: h.at,
                    all: h.all.clone(),
                    own: h.own,
                },
            );
            let changed = hit.at < size;
            if changed {
                let mut found: Vec<String> = hit
                    .all
                    .split(',')
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .collect();
                let mut last = hit.own;
                let marker = format!("\"sessionId\":\"{id}\"");
                let at = read_lines(&file, hit.at, &mut |line| {
                    for n in scratch_numbers(line) {
                        let place = match found.iter().position(|f| *f == n) {
                            Some(p) => p,
                            None => {
                                found.push(n);
                                found.len() - 1
                            }
                        };
                        if contains(line, marker.as_bytes()) {
                            last = Some(place as u32);
                        }
                    }
                });
                // A file that could not be read says nothing, and is looked at again.
                hit = ShortHit {
                    at: at.unwrap_or(0),
                    all: found.join(",").into(),
                    own: last,
                };
            }
            let numbers: Vec<&str> = hit.all.split(',').filter(|n| !n.is_empty()).collect();
            for n in &numbers {
                if !all.iter().any(|a| a == n) {
                    all.push((*n).to_string());
                }
            }
            if let Some(p) = hit.own {
                last_own = numbers.get(p as usize).map(|n| (*n).to_string());
            }
            let keep = hit.at > 0;
            drop(numbers);
            if changed {
                if keep {
                    self.short.insert(key, hit);
                } else {
                    self.short.remove(&key);
                }
            }
        }
        (last_own, all)
    }

    /// The look that follows an earlier miss for `path`: every transcript the stream did not name since then still
    /// holds what it held, so only the files named after the miss are read. `None` when that cannot be said (no file
    /// level stream, no earlier miss for this path and these roots, or an earlier cut-off that was later), and the
    /// caller makes a full look. The set of skipped files only grows between two looks (sessions that are over stay over).
    fn look_at_named(
        &mut self,
        path: &str,
        key: &str,
        roots: &[(String, usize)],
        skip: &dyn Fn(&str) -> bool,
        want: &str,
        since: f64,
    ) -> Option<bool> {
        let epoch = {
            let miss = self.missed.get(path)?;
            if !self.file_level || !self.synced || miss.key != key || since < miss.since {
                return None;
            }
            miss.epoch
        };
        let prefix = under(&self.history_dir);
        let files: Vec<String> = self
            .named_at
            .iter()
            .filter(|(f, at)| **at > epoch && f.starts_with(&prefix))
            .map(|(f, _)| f.clone())
            .collect();
        self.named_looks += 1;
        let Transcripts {
            mentions,
            file_level,
            fstats,
            dirty_files,
            files_trusted,
            name_reads,
            name_bytes,
            ..
        } = &mut *self;
        let mut found = false;
        for file in files {
            let (mtime, size) = stat_kept(*file_level, fstats, dirty_files, files_trusted, &file)
                .unwrap_or((f64::NEG_INFINITY, 0));
            if mtime == f64::NEG_INFINITY || mtime < since || skip(&file) {
                continue;
            }
            found = names_of(
                mentions,
                (name_reads, name_bytes),
                true,
                (&file, size),
                key,
                roots,
                want,
            );
            if found {
                break;
            }
        }
        let now_epoch = self.epoch;
        if found {
            self.missed.remove(path);
        } else if let Some(miss) = self.missed.get_mut(path) {
            miss.at = std::time::Instant::now();
            miss.epoch = now_epoch;
        }
        Some(found)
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
        if let (Some(gap), Some(miss)) = (self.miss_gap, self.missed.get(path)) {
            if miss.at.elapsed() < gap {
                return true;
            }
        }
        // Sorted: the caller may build its roots in any order, and another order is the same question.
        let mut parts = roots
            .iter()
            .map(|(d, n)| format!("{}:{n}", short_root(d)))
            .collect::<Vec<_>>();
        parts.sort();
        let key = parts.join("|");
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
            self.full_looks += 1;
            if let Some(found) = self.look_at_named(path, &key, roots, skip, &want, since) {
                return found;
            }
            let epoch = self.epoch;
            let base = under(&self.history_dir);
            let Transcripts {
                kept,
                stats,
                mentions,
                file_level,
                fstats,
                dirty_files,
                files_trusted,
                name_reads,
                name_bytes,
                ..
            } = &mut *self;
            if *file_level {
                // The kept times and sizes are the table of the file stream: no second copy for this look, and one
                // sizing so it never grows by a move of the whole table.
                fstats.reserve(kept.total());
            } else if stats.is_empty() {
                *stats = vec![(0, 0); kept.total()];
            }
            let recent = now_ms() as f64 - RECENT_EMPTY_MS;
            let reads_before = *name_reads;
            let mut found = false;
            kept.each_file(&base, &mut |i, file, _| {
                let (mtime, size) = if *file_level {
                    stat_kept(*file_level, fstats, dirty_files, files_trusted, file)
                        .unwrap_or((f64::NEG_INFINITY, 0))
                } else {
                    if stats[i] == (0, 0) {
                        let st = stat_kept(*file_level, fstats, dirty_files, files_trusted, file)
                            .unwrap_or((f64::NEG_INFINITY, 0));
                        stats[i] = squeeze(st);
                        if stats[i] == (0, 0) || st.1 >= u64::from(u32::MAX) {
                            stats[i] = (0, 0);
                            st
                        } else {
                            unsqueeze(stats[i])
                        }
                    } else {
                        unsqueeze(stats[i])
                    }
                };
                if mtime == f64::NEG_INFINITY || mtime < since || skip(file) {
                    return false;
                }
                // A transcript written lately is the likely next one to be named: keep its empty answer and where the
                // read stopped, so the repeat look after the gap reads only what was appended.
                found = names_of(
                    mentions,
                    (name_reads, name_bytes),
                    mtime >= recent,
                    (file, size),
                    &key,
                    roots,
                    &want,
                );
                found
            });
            if self.name_reads - reads_before >= GIVE_BACK_AFTER {
                crate::give_back_memory();
            }
            if !found && self.miss_gap.is_some() {
                self.missed.insert(
                    path.to_string(),
                    Miss {
                        at: std::time::Instant::now(),
                        epoch,
                        since,
                        key,
                    },
                );
            }
            return found;
        }
        // Not under a listed folder: nothing was read for it, so it cannot be told.
        true
    }
}

/// The `(mtime in ms, size)` last read of each transcript, keyed by the hash of its path: open addressing in one flat
/// table of 24 bytes a slot, filled to nine tenths, so 64,000 transcripts hold 1.8 MB (a `HashMap` held 3.3 MB for them,
/// and grew by doubling, which held the old and the new table at once). Key 0 marks a free slot.
#[derive(Default)]
struct StatTable {
    /// `(key, time in whole seconds, size)`: 16 bytes a slot, the time and size as `squeeze` makes them.
    slots: Vec<(u64, u32, u32)>,
    len: usize,
}

impl StatTable {
    fn at(&self, key: u64) -> usize {
        ((u128::from(key) * self.slots.len() as u128) >> 64) as usize
    }

    fn get(&self, key: u64) -> Option<(f64, u64)> {
        let key = key.max(1);
        if self.slots.is_empty() {
            return None;
        }
        let mut i = self.at(key);
        loop {
            let s = &self.slots[i];
            if s.0 == key {
                return Some(unsqueeze((s.1, s.2)));
            }
            if s.0 == 0 {
                return None;
            }
            i = (i + 1) % self.slots.len();
        }
    }

    /// Makes room for `n` entries in all, once, so no insert after it moves the table.
    fn reserve(&mut self, n: usize) {
        let want = n.max(self.len) * 10 / 9 + 2;
        if want > self.slots.len() {
            let old = std::mem::replace(&mut self.slots, vec![(0, 0, 0); want]);
            self.len = 0;
            for s in old.into_iter().filter(|s| s.0 != 0) {
                self.put(s.0, (s.1, s.2));
            }
        }
    }

    /// Keeps `v`. A size a `u32` cannot hold is not kept: the file is read with a `stat` again at each look.
    fn insert(&mut self, key: u64, v: (f64, u64)) {
        if v.0 != f64::NEG_INFINITY && v.1 >= u64::from(u32::MAX) {
            return;
        }
        self.put(key, squeeze(v));
    }

    fn put(&mut self, key: u64, v: (u32, u32)) {
        let key = key.max(1);
        if (self.len + 1) * 10 > self.slots.len() * 9 {
            self.reserve((self.len + 1) * 3 / 2);
        }
        let mut i = self.at(key);
        while self.slots[i].0 != 0 && self.slots[i].0 != key {
            i = (i + 1) % self.slots.len();
        }
        if self.slots[i].0 == 0 {
            self.len += 1;
        }
        self.slots[i] = (key, v.0, v.1);
    }
}

/// A transcript path and the `(mtime in ms, size)` already read for it, when one was.
type Found = (String, Option<(f64, u64)>);

/// The 8 byte form of a stat: the time in whole seconds rounded up (a look then counts a transcript as written a
/// moment later than it was, so it reads one more, never one less), a gone file as `u32::MAX`.
fn squeeze((mtime, size): (f64, u64)) -> (u32, u32) {
    if mtime == f64::NEG_INFINITY {
        return (u32::MAX, 0);
    }
    let secs = (mtime / 1000.0).ceil().clamp(1.0, f64::from(u32::MAX - 1)) as u32;
    (secs, u32::try_from(size).unwrap_or(0))
}

fn unsqueeze((secs, size): (u32, u32)) -> (f64, u64) {
    if secs == u32::MAX {
        return (f64::NEG_INFINITY, 0);
    }
    (f64::from(secs) * 1000.0, u64::from(size))
}

/// `(mtime in ms, size)` of `file`; with a file level stream, a file the stream did not name keeps what was read last.
fn stat_kept(
    file_level: bool,
    fstats: &mut StatTable,
    dirty_files: &mut HashSet<String>,
    trusted: &mut u64,
    file: &str,
) -> Option<(f64, u64)> {
    if !file_level {
        return fs::metadata(file).ok().map(|m| (mtime_ms(&m), m.len()));
    }
    if !dirty_files.contains(file) {
        if let Some(st) = fstats.get(hash_of(file)) {
            *trusted += 1;
            // A file that was gone is kept as minus infinity, so the table holds 16 bytes a value, not 24.
            return (st.0 != f64::NEG_INFINITY).then_some(st);
        }
    }
    dirty_files.remove(file);
    let st = fs::metadata(file).ok().map(|m| (mtime_ms(&m), m.len()));
    fstats.insert(hash_of(file), st.unwrap_or((f64::NEG_INFINITY, 0)));
    st
}

/// Folder names held packed in one buffer (a history folder can hold tens of thousands of them); `order` lists them
/// sorted, so sorting copies no name.
struct Packed {
    bytes: Vec<u8>,
    ends: Vec<u32>,
    order: Vec<u32>,
}

impl Packed {
    fn raw(&self, i: usize) -> &str {
        let from = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        // Only whole `String`s are pushed, so every slice is valid UTF-8.
        std::str::from_utf8(&self.bytes[from..self.ends[i] as usize]).unwrap_or("")
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        self.order.iter().map(|i| self.raw(*i as usize))
    }

    fn sort(&mut self) {
        let mut order: Vec<u32> = (0..self.ends.len() as u32).collect();
        order.sort_unstable_by(|a, b| self.raw(*a as usize).cmp(self.raw(*b as usize)));
        self.order = order;
    }
}

/// The `.jsonl` names in a folder (tens of thousands in a large one): a name `<uuid>.jsonl` is held as its 16 bytes and
/// any other name as a string. Both lists are sorted, and `each` and `names` give the names in string order.
#[derive(Default)]
struct Files {
    uuids: Vec<[u8; 16]>,
    others: Vec<String>,
}

impl Files {
    fn len(&self) -> usize {
        self.uuids.len() + self.others.len()
    }

    /// Calls `f(Some(uuid), "")` for a uuid name and `f(None, name)` for another, in the order of the names. A canonical
    /// lower case uuid sorts as its name does, so the two lists merge by comparing the name of the next uuid.
    fn each(&self, mut f: impl FnMut(Option<&[u8; 16]>, &str)) {
        let (mut u, mut o) = (0, 0);
        let mut text = String::new();
        while u < self.uuids.len() || o < self.others.len() {
            let take_uuid = u < self.uuids.len() && {
                text.clear();
                push_uuid(&mut text, &self.uuids[u]);
                o == self.others.len() || text < self.others[o]
            };
            if take_uuid {
                f(Some(&self.uuids[u]), "");
                u += 1;
            } else {
                f(None, &self.others[o]);
                o += 1;
            }
        }
    }

    fn names(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.len());
        let mut text = String::new();
        self.each(|u, other| match u {
            Some(u) => {
                text.clear();
                push_uuid(&mut text, u);
                out.push(text.clone());
            }
            None => out.push(other.to_string()),
        });
        out
    }
}

/// Like `entries` with folders, but the folder names are packed and the transcript names are `Files`.
fn packed_entries(ents: fs::ReadDir) -> (Packed, Files) {
    let mut subs = Packed {
        bytes: Vec::new(),
        ends: Vec::new(),
        order: Vec::new(),
    };
    let mut files = Files::default();
    for e in ents.flatten() {
        let (Ok(ft), Ok(name)) = (e.file_type(), e.file_name().into_string()) else {
            continue;
        };
        if ft.is_dir() {
            subs.bytes.extend_from_slice(name.as_bytes());
            subs.ends.push(subs.bytes.len() as u32);
        } else if ft.is_file() && name.ends_with(".jsonl") {
            match uuid_of(&name) {
                Some(u) => files.uuids.push(u),
                None => files.others.push(name),
            }
        }
    }
    files.uuids.sort_unstable();
    files.others.sort();
    subs.bytes.shrink_to_fit();
    subs.ends.shrink_to_fit();
    subs.sort();
    (subs, files)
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

/// Whether transcript `file`, of size `size`, names `want` under `roots`; true when it cannot be read (unknown, so the
/// name counts as taken). Only a transcript that named something is kept in `mentions`: one that named nothing is
/// read again from its start when asked again, so the cache holds no entry for the thousands that name nothing.
fn names_of(
    mentions: &mut Mentions,
    (reads, bytes): (&mut u64, &mut u64),
    keep_empty: bool,
    (file, size): (&str, u64),
    key: &str,
    roots: &[(String, usize)],
    want: &str,
) -> bool {
    let mut hit = mentions.take(file).filter(|h| h.key == key && h.at <= size);
    if hit.as_ref().is_none_or(|h| h.at < size) {
        let (from, mut found) = hit.map(|h| (h.at, h.names)).unwrap_or((0, HashSet::new()));
        *reads += 1;
        let shorts: Vec<(String, usize)> = roots.iter().map(|(d, n)| (short_root(d), *n)).collect();
        let at = read_lines(file, from, &mut |line| {
            for (dir, depth) in &shorts {
                names_in(line, dir, *depth, &mut found);
            }
        });
        let Some(at) = at else { return true };
        *bytes += at.saturating_sub(from);
        hit = Some(MentionHit {
            key: key.to_string(),
            at,
            names: found,
        });
    }
    let Some(hit) = hit else { return true };
    let named = hit.names.contains(want);
    if !hit.names.is_empty() || keep_empty {
        mentions.put(file, hit, keep_empty);
    }
    named
}

/// A full look keeps the empty answer of a transcript written within this many ms (half an hour): the ones being
/// written are the ones the stream names next, and few enough to fit `KEPT_EMPTY_MAX`.
const RECENT_EMPTY_MS: f64 = 1_800_000.0;

/// Most entries `mentions` holds when a look of the files the stream named keeps one that names nothing.
const KEPT_EMPTY_MAX: usize = 1024;

/// A look that opened or read this many folders or transcripts gives the allocator's free pages back to the system.
const GIVE_BACK_AFTER: u64 = 256;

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
    let mut r = Reader::new(f);
    let mut at = from;
    let mut buf = std::mem::take(&mut r.line);
    let out = read_lines_in(&mut r, &mut at, &mut buf, on_line);
    buf.clear();
    buf.shrink_to(READ_BUF);
    r.line = buf;
    out
}

fn read_lines_in(
    r: &mut Reader,
    at: &mut u64,
    buf: &mut Vec<u8>,
    on_line: &mut dyn FnMut(&[u8]),
) -> Option<u64> {
    loop {
        buf.clear();
        let n = r.by_ref().take(LINE_CAP).read_until(b'\n', buf).ok()?;
        if n == 0 {
            return Some(*at);
        }
        if buf.last() == Some(&b'\n') {
            *at += n as u64;
            on_line(buf);
            continue;
        }
        if (n as u64) < LINE_CAP {
            return Some(*at);
        }
        let mut length = n as u64;
        on_line(buf);
        loop {
            let keep = buf.len() - LINE_OVERLAP;
            buf.drain(..keep);
            let m = r.by_ref().take(LINE_CAP).read_until(b'\n', buf).ok()?;
            if m == 0 {
                return Some(*at);
            }
            length += m as u64;
            on_line(buf);
            if buf.last() == Some(&b'\n') {
                *at += length;
                break;
            }
            if (m as u64) < LINE_CAP {
                return Some(*at);
            }
        }
    }
}

const READ_BUF: usize = 64 * 1024;

thread_local! {
    /// The read buffer and the line buffer of `read_lines`, kept for the next transcript: a buffer made and dropped for
    /// each of tens of thousands of transcripts leaves holes between the blocks the reader keeps.
    static SCRATCH: std::cell::RefCell<(Vec<u8>, Vec<u8>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// A buffered reader over one transcript whose buffers come from `SCRATCH` and go back to it.
struct Reader {
    f: fs::File,
    block: Vec<u8>,
    pos: usize,
    end: usize,
    line: Vec<u8>,
}

impl Reader {
    fn new(f: fs::File) -> Reader {
        let (mut block, line) = SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut()));
        block.resize(READ_BUF, 0);
        Reader {
            f,
            block,
            pos: 0,
            end: 0,
            line,
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let (block, line) = (
            std::mem::take(&mut self.block),
            std::mem::take(&mut self.line),
        );
        SCRATCH.with(|s| *s.borrow_mut() = (block, line));
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = {
            let avail = self.fill_buf()?;
            let n = avail.len().min(out.len());
            out[..n].copy_from_slice(&avail[..n]);
            n
        };
        self.consume(n);
        Ok(n)
    }
}

impl BufRead for Reader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.pos >= self.end {
            self.end = self.f.read(&mut self.block)?;
            self.pos = 0;
        }
        Ok(&self.block[self.pos..self.end])
    }

    fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.end);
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
    let mut name = String::new();
    while let Some(i) = find(bytes, prefix.as_bytes(), from) {
        from = i + prefix.len();
        let mut stop = from;
        while stop < bytes.len()
            && !(bytes[stop] < 128 && bytes[stop] != b'/' && is_name_end(bytes[stop] as char))
        {
            stop += 1;
        }
        name.clear();
        if bytes[from..stop].is_ascii() {
            // The common case: every name is plain text, so no copy of the text or of its characters is made, and a
            // name already held is looked up, never allocated.
            let text = &bytes[from..stop];
            let mut at = 0;
            for level in 0..depth {
                let mut end = at;
                while end < text.len() && !is_name_end(text[end] as char) {
                    end += 1;
                }
                if end == at {
                    break;
                }
                if level > 0 {
                    name.push('/');
                }
                name.extend(text[at..end].iter().map(|b| *b as char));
                if text.get(end) != Some(&b'/') {
                    break;
                }
                at = end + 1;
            }
        } else {
            let text = String::from_utf8_lossy(&bytes[from..stop]);
            let chars: Vec<char> = text.chars().collect();
            let mut at = 0;
            for level in 0..depth {
                let mut end = at;
                while end < chars.len() && !is_name_end(chars[end]) {
                    end += 1;
                }
                if end == at {
                    break;
                }
                if level > 0 {
                    name.push('/');
                }
                name.extend(chars[at..end].iter());
                if chars.get(end) != Some(&'/') {
                    break;
                }
                at = end + 1;
            }
        }
        if !name.is_empty() && !into.contains(name.as_str()) {
            into.insert(name.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_folder_encodes_as_the_node_of_the_same_names_does() {
        let uuids = [
            "ffffffff-0000-4000-8000-000000000001.jsonl",
            "00000000-0000-4000-8000-000000000002.jsonl",
            "7b2c0e51-9a4d-4f10-b3aa-5d6e7f809102.jsonl",
        ];
        let others = [
            "agent-x.jsonl",
            "7b2c0e51-9a4d-4f10-b3aa-5d6e7f809102.JSONL.jsonl",
            "zz.jsonl",
        ];
        let mut files = Files::default();
        let mut want: Vec<String> = Vec::new();
        for n in uuids.iter().chain(&others) {
            match uuid_of(n) {
                Some(u) => files.uuids.push(u),
                None => files.others.push(n.to_string()),
            }
            want.push(n.to_string());
        }
        files.uuids.sort_unstable();
        files.others.sort();
        want.sort();
        assert_eq!(files.names(), want);
        let node = Node {
            ms: 7,
            ino: 9,
            subs: Vec::new(),
            kids: Vec::new(),
            files: want,
        };
        let (mut a, mut b) = (Vec::new(), Vec::new());
        encode("p", &node, &mut a);
        encode_head("p", 7, 9, &files, &mut b);
        assert_eq!(a, b);
        assert_eq!(files.len(), 6);
    }

    #[test]
    fn the_stat_table_keeps_each_value_and_is_sized_once() {
        let mut t = StatTable::default();
        t.reserve(1000);
        let slots = t.slots.len();
        assert!(slots <= 1000 * 10 / 9 + 2, "nine tenths full");
        for k in 0..1000u64 {
            t.insert(
                k.wrapping_mul(0x9e37_79b9_7f4a_7c15),
                ((k + 1) as f64 * 1000.0, k * 2),
            );
        }
        assert_eq!(t.slots.len(), slots, "no insert moved the table");
        for k in 0..1000u64 {
            assert_eq!(
                t.get(k.wrapping_mul(0x9e37_79b9_7f4a_7c15)),
                Some(((k + 1) as f64 * 1000.0, k * 2))
            );
        }
        // Key 0 marks a free slot, so it is stored as key 1: a path hashing to 0 shares the entry of one hashing to 1.
        t.insert(0, (7000.0, 8));
        assert_eq!(t.get(0), Some((7000.0, 8)));
        assert_eq!(t.get(1), Some((7000.0, 8)));
        assert_eq!(t.len, 1000, "an insert of a key held replaces it");
        assert_eq!(t.get(12345), None);
        // Growing past the size given works too.
        let mut g = StatTable::default();
        for k in 1..500u64 {
            g.insert(k * 7919, (1000.0, k));
        }
        assert_eq!(g.get(499 * 7919), Some((1000.0, 499)));
        assert_eq!(StatTable::default().get(1), None);
    }

    #[test]
    fn the_kept_name_answers_stay_inside_their_share() {
        let mut m = Mentions::default();
        let hit = |n: usize| MentionHit {
            key: "k".to_string(),
            at: 1,
            names: (0..n).map(|i| format!("project-{i:05}")).collect(),
        };
        for f in 0..10_000 {
            m.put(&format!("/h/{f}.jsonl"), hit(40), f % 2 == 0);
        }
        assert!(m.bytes <= MENTIONS_MAX_BYTES, "held {}", m.bytes);
        let held = m.map.len();
        assert!(held > 0 && held < 10_000);
        let any = m.map.keys().next().unwrap().clone();
        let taken = m.take(&any).unwrap();
        assert_eq!(taken.names.len(), 40);
        assert_eq!(m.map.len(), held - 1);
        // An older transcript's answer only fills half of the share; a recent one may use all of it.
        let mut half = Mentions::default();
        for f in 0..10_000 {
            half.put(&format!("/h/{f}.jsonl"), hit(40), false);
        }
        assert!(half.bytes <= MENTIONS_MAX_BYTES / 2);
        let before = half.map.len();
        half.put("/h/recent.jsonl", hit(40), true);
        assert_eq!(half.map.len(), before + 1);
    }

    #[test]
    fn names_are_read_the_same_from_plain_and_from_non_ascii_text() {
        let mut a = HashSet::new();
        names_in(
            b"x /h/proj-a/sub y \"/h/proj-b\" /h/proj-a/sub z",
            "/h",
            2,
            &mut a,
        );
        let mut want: Vec<_> = a.iter().cloned().collect();
        want.sort();
        assert_eq!(want, ["proj-a/sub", "proj-b"]);
        let mut b = HashSet::new();
        names_in(
            "see /h/pr\u{e9}-c/d\u{a0}tail e".as_bytes(),
            "/h",
            2,
            &mut b,
        );
        assert_eq!(b.into_iter().collect::<Vec<_>>(), ["pr\u{e9}-c/d"]);
    }
}

#[cfg(test)]
mod squeeze_tests {
    use super::{squeeze, unsqueeze, StatTable};

    #[test]
    fn a_squeezed_stat_is_never_older_and_keeps_a_gone_file() {
        let (m, s) = unsqueeze(squeeze((1_700_000_000_400.0, 1234)));
        assert!((1_700_000_000_400.0..1_700_000_001_400.0).contains(&m));
        assert_eq!(s, 1234);
        assert_eq!(
            unsqueeze(squeeze((f64::NEG_INFINITY, 0))).0,
            f64::NEG_INFINITY
        );
        // A size past 4 GB is not held (size 0), so the caller reads it again each time.
        assert_eq!(squeeze((5_000.0, 1 << 33)).1, 0);
    }

    #[test]
    fn stat_table_slot_is_16_bytes_and_keeps_what_fits() {
        assert_eq!(std::mem::size_of::<(u64, u32, u32)>(), 16);
        let mut t = StatTable::default();
        t.reserve(10);
        t.insert(7, (5_000.0, 42));
        t.insert(8, (f64::NEG_INFINITY, 0));
        t.insert(9, (6_000.0, 1 << 33));
        assert_eq!(t.get(7), Some((5_000.0, 42)));
        assert_eq!(t.get(8), Some((f64::NEG_INFINITY, 0)));
        // A size past 4 GB is not kept, so the file is read again at each look.
        assert_eq!(t.get(9), None);
    }
}
