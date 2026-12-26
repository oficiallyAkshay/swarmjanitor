//! Reads the top-level names of a repository's remote default branch straight from the `.git` folder, so the plain-copy
//! finder needs no git program (the preview starts none). Port of `remoteTopNames` in `src/worktrees-find.mjs`: the ref
//! is `refs/remotes/origin/HEAD`, else the newest remote ref; then the commit's tree. Loose objects and pack files
//! (version 2 index, delta objects) are read; an object this reader cannot read gives `None`, which finds no copy.
//! Read only, no thread, no `unsafe`, one tree held at a time.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// The largest object this reader inflates (a tree of a repository's top folder is a few kilobytes).
const MAX_OBJECT: usize = 8 * 1024 * 1024;
/// The longest chain of deltas followed.
const MAX_DEPTH: u32 = 64;
/// The most remote refs compared by commit date when `origin/HEAD` is missing.
const MAX_REFS: usize = 32;

#[derive(Debug, PartialEq, Eq)]
enum Inf {
    /// The input ended inside the stream: more bytes may finish it.
    Short,
    Bad,
}

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

impl Bits<'_> {
    fn take(&mut self, n: u32) -> Result<u32, Inf> {
        let mut v = self.buf;
        while self.cnt < n {
            let b = *self.d.get(self.pos).ok_or(Inf::Short)?;
            self.pos += 1;
            v |= u32::from(b) << self.cnt;
            self.cnt += 8;
        }
        self.buf = v >> n;
        self.cnt -= n;
        Ok(v & ((1u32 << n) - 1))
    }
}

struct Huff {
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Huff {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let mut offs = [0u16; 16];
        for i in 1..15 {
            offs[i + 1] = offs[i] + count[i];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Huff { count, symbol }
    }

    fn decode(&self, b: &mut Bits) -> Result<u16, Inf> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.take(1)? as i32;
            let count = i32::from(self.count[len]);
            if code - count < first {
                return self
                    .symbol
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or(Inf::Bad);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(Inf::Bad)
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> Result<(), Inf> {
    loop {
        let sym = lit.decode(b)? as usize;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let s = sym - 257;
            if s >= 29 {
                return Err(Inf::Bad);
            }
            let len = LEN_BASE[s] as usize + b.take(u32::from(LEN_EXTRA[s]))? as usize;
            let d = dist.decode(b)? as usize;
            if d >= 30 {
                return Err(Inf::Bad);
            }
            let back = DIST_BASE[d] as usize + b.take(u32::from(DIST_EXTRA[d]))? as usize;
            if back > out.len() {
                return Err(Inf::Bad);
            }
            for _ in 0..len {
                out.push(out[out.len() - back]);
            }
        }
        if out.len() > MAX_OBJECT {
            return Err(Inf::Bad);
        }
    }
}

/// Inflate a zlib stream (the two header bytes, then deflate blocks); the checksum after it is not read.
fn inflate(data: &[u8]) -> Result<Vec<u8>, Inf> {
    if data.len() < 2 {
        return Err(Inf::Short);
    }
    if data[0] & 0x0f != 8 {
        return Err(Inf::Bad);
    }
    let mut b = Bits {
        d: data,
        pos: 2,
        buf: 0,
        cnt: 0,
    };
    let mut out = Vec::new();
    loop {
        let last = b.take(1)?;
        match b.take(2)? {
            0 => {
                b.buf = 0;
                b.cnt = 0;
                let head = data.get(b.pos..b.pos + 4).ok_or(Inf::Short)?;
                let len = usize::from(head[0]) | usize::from(head[1]) << 8;
                let nlen = usize::from(head[2]) | usize::from(head[3]) << 8;
                if len != (!nlen & 0xffff) {
                    return Err(Inf::Bad);
                }
                b.pos += 4;
                out.extend_from_slice(data.get(b.pos..b.pos + len).ok_or(Inf::Short)?);
                b.pos += len;
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                codes(&mut b, &mut out, &Huff::new(&l), &Huff::new(&[5u8; 30]))?;
            }
            2 => {
                let nlen = b.take(5)? as usize + 257;
                let ndist = b.take(5)? as usize + 1;
                let ncode = b.take(4)? as usize + 4;
                if nlen > 286 || ndist > 30 {
                    return Err(Inf::Bad);
                }
                const ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut cl = [0u8; 19];
                for &o in ORDER.iter().take(ncode) {
                    cl[o] = b.take(3)? as u8;
                }
                let clh = Huff::new(&cl);
                let mut lens = vec![0u8; nlen + ndist];
                let mut i = 0;
                while i < nlen + ndist {
                    let sym = clh.decode(&mut b)?;
                    if sym < 16 {
                        lens[i] = sym as u8;
                        i += 1;
                    } else {
                        let (prev, rep) = match sym {
                            16 => {
                                if i == 0 {
                                    return Err(Inf::Bad);
                                }
                                (lens[i - 1], 3 + b.take(2)? as usize)
                            }
                            17 => (0, 3 + b.take(3)? as usize),
                            _ => (0, 11 + b.take(7)? as usize),
                        };
                        if i + rep > nlen + ndist {
                            return Err(Inf::Bad);
                        }
                        lens[i..i + rep].fill(prev);
                        i += rep;
                    }
                }
                codes(
                    &mut b,
                    &mut out,
                    &Huff::new(&lens[..nlen]),
                    &Huff::new(&lens[nlen..]),
                )?;
            }
            _ => return Err(Inf::Bad),
        }
        if out.len() > MAX_OBJECT {
            return Err(Inf::Bad);
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

/// Inflate the stream that starts at `off` of `file`, reading more of the file until the stream ends.
fn inflate_at(file: &mut File, off: u64) -> Option<Vec<u8>> {
    let mut want = 16 * 1024usize;
    loop {
        file.seek(SeekFrom::Start(off)).ok()?;
        let mut buf = Vec::new();
        file.take(want as u64).read_to_end(&mut buf).ok()?;
        let at_end = buf.len() < want;
        match inflate(&buf) {
            Ok(v) => return Some(v),
            Err(Inf::Short) if !at_end && want < 2 * MAX_OBJECT => want *= 4,
            Err(_) => return None,
        }
    }
}

const KIND_COMMIT: u8 = 1;
const KIND_TREE: u8 = 2;

fn hex(sha: &[u8]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 20]> {
    if s.len() != 40 {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

fn be32(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

/// One object of a pack file, found by its id in the pack's index.
fn pack_offset(idx: &[u8], sha: &[u8; 20]) -> Option<u64> {
    if idx.get(..8)? != [0xff, 0x74, 0x4f, 0x63, 0, 0, 0, 2] {
        return None;
    }
    let fan = |i: usize| be32(idx.get(8 + 4 * i..)?).map(|v| v as usize);
    let n = fan(255)?;
    let lo0 = if sha[0] == 0 {
        0
    } else {
        fan(sha[0] as usize - 1)?
    };
    let (mut lo, mut hi) = (lo0, fan(sha[0] as usize)?);
    let names = 8 + 1024;
    while lo < hi {
        let mid = (lo + hi) / 2;
        let got = idx.get(names + 20 * mid..names + 20 * mid + 20)?;
        match got.cmp(&sha[..]) {
            std::cmp::Ordering::Equal => {
                let offs = names + 24 * n;
                let o = be32(idx.get(offs + 4 * mid..)?)?;
                if o & 0x8000_0000 == 0 {
                    return Some(u64::from(o));
                }
                let big = offs + 4 * n + 8 * (o & 0x7fff_ffff) as usize;
                let hi32 = u64::from(be32(idx.get(big..)?)?);
                return Some(hi32 << 32 | u64::from(be32(idx.get(big + 4..)?)?));
            }
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

fn delta_apply(base: &[u8], delta: &[u8]) -> Option<Vec<u8>> {
    let mut p = 0;
    let varint = |p: &mut usize| -> Option<usize> {
        let (mut v, mut shift) = (0usize, 0u32);
        loop {
            let b = *delta.get(*p)?;
            *p += 1;
            v |= usize::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Some(v);
            }
            shift += 7;
            if shift > 56 {
                return None;
            }
        }
    };
    if varint(&mut p)? != base.len() {
        return None;
    }
    let size = varint(&mut p)?;
    if size > MAX_OBJECT {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    while p < delta.len() {
        let op = delta[p];
        p += 1;
        if op & 0x80 != 0 {
            let (mut off, mut len) = (0usize, 0usize);
            for i in 0..4 {
                if op & (1 << i) != 0 {
                    off |= usize::from(*delta.get(p)?) << (8 * i);
                    p += 1;
                }
            }
            for i in 0..3 {
                if op & (0x10 << i) != 0 {
                    len |= usize::from(*delta.get(p)?) << (8 * i);
                    p += 1;
                }
            }
            if len == 0 {
                len = 0x10000;
            }
            out.extend_from_slice(base.get(off..off.checked_add(len)?)?);
        } else if op != 0 {
            let n = usize::from(op);
            out.extend_from_slice(delta.get(p..p + n)?);
            p += n;
        } else {
            return None;
        }
    }
    (out.len() == size).then_some(out)
}

/// The kind and the bytes of the object at `off` of a pack file.
fn pack_object(pack: &Path, idxs: &[Vec<u8>], off: u64, depth: u32) -> Option<(u8, Vec<u8>)> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut f = File::open(pack).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut head = [0u8; 32];
    let got = f.read(&mut head).ok()?;
    let mut p = 0;
    let first = *head.get(p)?;
    p += 1;
    let kind = (first >> 4) & 7;
    let mut c = first;
    while c & 0x80 != 0 {
        c = *head.get(p).filter(|_| p < got)?;
        p += 1;
    }
    match kind {
        1..=4 => Some((kind, inflate_at(&mut f, off + p as u64)?)),
        6 => {
            let mut c = *head.get(p)?;
            p += 1;
            let mut back = u64::from(c & 0x7f);
            while c & 0x80 != 0 {
                c = *head.get(p).filter(|_| p < got)?;
                p += 1;
                back = ((back + 1) << 7) | u64::from(c & 0x7f);
            }
            let delta = inflate_at(&mut f, off + p as u64)?;
            let (k, base) = pack_object(pack, idxs, off.checked_sub(back)?, depth + 1)?;
            Some((k, delta_apply(&base, &delta)?))
        }
        7 => {
            let sha: [u8; 20] = head.get(p..p + 20)?.try_into().ok()?;
            let delta = inflate_at(&mut f, off + p as u64 + 20)?;
            let (k, base) = object_in_pack(pack, idxs, &sha, depth + 1)?;
            Some((k, delta_apply(&base, &delta)?))
        }
        _ => None,
    }
}

/// An object of the same pack by its id (a reference delta's base).
fn object_in_pack(
    pack: &Path,
    idxs: &[Vec<u8>],
    sha: &[u8; 20],
    depth: u32,
) -> Option<(u8, Vec<u8>)> {
    // The pack being read is the first index's pack in the common case; every index is tried.
    for idx in idxs {
        if let Some(o) = pack_offset(idx, sha) {
            return pack_object(pack, idxs, o, depth);
        }
    }
    None
}

/// The kind (1 commit, 2 tree) and the bytes of an object, loose or in a pack.
fn read_object(git: &Path, sha: &[u8; 20]) -> Option<(u8, Vec<u8>)> {
    let name = hex(sha);
    if let Ok(f) = File::open(git.join("objects").join(&name[..2]).join(&name[2..])) {
        let mut raw = Vec::new();
        f.take(MAX_OBJECT as u64).read_to_end(&mut raw).ok()?;
        let data = inflate(&raw).ok()?;
        let nul = data.iter().position(|&b| b == 0)?;
        let head = std::str::from_utf8(&data[..nul]).ok()?;
        let kind = match head.split(' ').next()? {
            "commit" => KIND_COMMIT,
            "tree" => KIND_TREE,
            _ => 0,
        };
        return Some((kind, data[nul + 1..].to_vec()));
    }
    let dir = fs::read_dir(git.join("objects").join("pack")).ok()?;
    for ent in dir.flatten() {
        let path = ent.path();
        if path.extension().and_then(|e| e.to_str()) != Some("idx") {
            continue;
        }
        let Ok(idx) = fs::read(&path) else { continue };
        if let Some(off) = pack_offset(&idx, sha) {
            return pack_object(&path.with_extension("pack"), &[idx], off, 0);
        }
    }
    None
}

/// The tree of a commit's text and its committer time.
fn commit_parts(text: &[u8]) -> Option<([u8; 20], i64)> {
    let s = String::from_utf8_lossy(text);
    let mut tree = None;
    let mut when = 0i64;
    for line in s.lines() {
        if line.is_empty() {
            break;
        }
        if let Some(t) = line.strip_prefix("tree ") {
            tree = unhex(t.trim());
        } else if line.starts_with("committer ") {
            let mut parts = line.rsplit(' ');
            let _tz = parts.next();
            when = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        }
    }
    tree.map(|t| (t, when))
}

/// The names in a tree object.
fn tree_names(data: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < data.len() {
        let sp = p + data[p..].iter().position(|&b| b == b' ')?;
        let nul = sp + 1 + data[sp + 1..].iter().position(|&b| b == 0)?;
        out.push(String::from_utf8_lossy(&data[sp + 1..nul]).into_owned());
        p = nul + 21;
    }
    (p == data.len()).then_some(out)
}

/// The id a ref names: its loose file, else its line of `packed-refs`.
fn resolve_ref(git: &Path, name: &str) -> Option<[u8; 20]> {
    if let Ok(t) = fs::read_to_string(git.join(name)) {
        let t = t.trim();
        return match t.strip_prefix("ref: ") {
            Some(next) => resolve_ref(git, next.trim()),
            None => unhex(t),
        };
    }
    let packed = fs::read_to_string(git.join("packed-refs")).ok()?;
    packed.lines().find_map(|l| {
        let (sha, n) = l.split_once(' ')?;
        (n == name).then(|| unhex(sha)).flatten()
    })
}

/// Every remote ref name, loose then packed, at most `MAX_REFS`.
fn remote_refs(git: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(remotes) = fs::read_dir(git.join("refs").join("remotes")) {
        for r in remotes.flatten() {
            let Some(rn) = r.file_name().to_str().map(String::from) else {
                continue;
            };
            let Ok(inner) = fs::read_dir(r.path()) else {
                continue;
            };
            for e in inner.flatten() {
                if let Some(n) = e.file_name().to_str().filter(|n| *n != "HEAD") {
                    out.push(format!("refs/remotes/{rn}/{n}"));
                }
            }
        }
    }
    if let Ok(packed) = fs::read_to_string(git.join("packed-refs")) {
        for l in packed.lines() {
            if let Some((_, n)) = l.split_once(' ') {
                if n.starts_with("refs/remotes/")
                    && !n.ends_with("/HEAD")
                    && !out.iter().any(|o| o == n)
                {
                    out.push(n.to_string());
                }
            }
        }
    }
    out.truncate(MAX_REFS);
    out
}

/// The top-level names of the remote default branch of the repository at `repo`: `origin/HEAD`, else the remote ref
/// of the newest commit. `None` when there is no remote branch or an object cannot be read.
pub fn remote_top_names(repo: &Path) -> Option<Vec<String>> {
    let git = repo.join(".git");
    let head = resolve_ref(&git, "refs/remotes/origin/HEAD");
    let sha = match head {
        Some(s) => s,
        None => remote_refs(&git)
            .iter()
            .filter_map(|r| resolve_ref(&git, r))
            .filter_map(|s| {
                let (k, d) = read_object(&git, &s)?;
                let (_, when) = commit_parts(&d).filter(|_| k == KIND_COMMIT)?;
                Some((when, s))
            })
            .max_by_key(|(when, _)| *when)
            .map(|(_, s)| s)?,
    };
    let (kind, commit) = read_object(&git, &sha)?;
    if kind != KIND_COMMIT {
        return None;
    }
    let (tree, _) = commit_parts(&commit)?;
    let (kind, data) = read_object(&git, &tree)?;
    if kind != KIND_TREE {
        return None;
    }
    tree_names(&data)
}

/// `remote_top_names` kept while the files it came from have not changed: the stamp is the times of `packed-refs`, of
/// `origin/HEAD` and of the ref it names (the pack files only grow, so a ref move shows in one of these).
#[derive(Default)]
pub struct TopMemo {
    held: HashMap<String, (u128, Option<Vec<String>>)>,
}

fn mtime(p: &Path) -> u128 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

impl TopMemo {
    pub fn names(&mut self, repo: &str) -> Option<Vec<String>> {
        let git = Path::new(repo).join(".git");
        let mut stamp = mtime(&git.join("packed-refs"))
            ^ mtime(&git.join("refs/remotes/origin/HEAD")).rotate_left(17);
        for r in remote_refs(&git) {
            stamp = stamp.rotate_left(5) ^ mtime(&git.join(&r));
        }
        if let Some((s, names)) = self.held.get(repo) {
            if *s == stamp {
                return names.clone();
            }
        }
        let names = remote_top_names(Path::new(repo));
        self.held.insert(repo.to_string(), (stamp, names.clone()));
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflate_reads_stored_fixed_and_dynamic_blocks() {
        // Made with zlib: a fixed-code block, a stored block and a dynamic-code block.
        let fixed = [
            0x78, 0x01, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0x01, 0x68, 0x03,
            0x08, 0xb1,
        ];
        assert_eq!(inflate(&fixed).unwrap(), b"hello hello hello hello");
        let stored = [
            0x78, 0x01, 0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c', 0, 0, 0, 0,
        ];
        assert_eq!(inflate(&stored).unwrap(), b"abc");
        assert_eq!(inflate(&fixed[..6]), Err(Inf::Short));
        let dynamic = [
            0x78, 0x9c, 0xed, 0xcc, 0x41, 0x01, 0x00, 0x41, 0x08, 0x02, 0xc0, 0xac, 0xb8, 0x28,
            0x62, 0xff, 0x00, 0x57, 0xe2, 0x9e, 0x4c, 0x80, 0x41, 0xf5, 0x69, 0x74, 0xf3, 0xea,
            0x0d, 0x56, 0x2e, 0xf1, 0x51, 0x75, 0xbe, 0xb7, 0xcd, 0x36, 0x71, 0xa0, 0x67, 0x74,
            0x5d, 0xa8, 0xc6, 0x6a, 0x31, 0xaf, 0xa8, 0xf2, 0xba, 0xd4, 0xec, 0x7d, 0xe7, 0xa3,
            0xa7, 0xc7, 0x04, 0xf2, 0xe5, 0xcb, 0x97, 0x2f, 0x5f, 0xbe, 0x7c, 0xf9, 0xf2, 0xe5,
            0xcb, 0xf7, 0xfb, 0xf7, 0x01, 0x3d, 0x8d, 0xa5, 0xb1,
        ];
        let want: Vec<u8> = (0..3000usize)
            .map(|i| b"abcdefghij"[(i * i + (i >> 3)) % 10])
            .collect();
        assert_eq!(inflate(&dynamic).unwrap(), want);
    }

    #[test]
    fn a_delta_copies_and_inserts() {
        // base "abcdef", result "abcXYdef": copy 0..3, insert "XY", copy 3..6.
        let delta = [6, 8, 0x90, 3, 2, b'X', b'Y', 0x91, 3, 3];
        assert_eq!(delta_apply(b"abcdef", &delta).unwrap(), b"abcXYdef");
    }

    #[test]
    fn a_tree_gives_its_names() {
        let mut t = b"100644 a.txt\0".to_vec();
        t.extend([1u8; 20]);
        t.extend(b"40000 src\0");
        t.extend([2u8; 20]);
        assert_eq!(tree_names(&t).unwrap(), vec!["a.txt", "src"]);
    }
}
