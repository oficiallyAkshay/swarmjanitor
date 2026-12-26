//! The plain-copy judge: port of `folderTreeId`, `nestedRepoOrLinkOut`, `commitOfTree`, `matchesPushedCommit` and the
//! `plainCopy` rule of `src/judge.mjs`. A plain copy is a folder with no `.git` that holds the files of a commit a known
//! repository has pushed.
//!
//! This file starts no program. The three answers git gives (the object format, the commit whose tree has a given id,
//! and whether a remote that still exists holds a commit) come in through `GitSource`; `src/bin/plaincopy.rs` reads
//! them with git and measures what the starts cost. The hashes (SHA-1 and SHA-256) are written here because
//! `docs/rust.md` allows no crate for them.

use crate::judge::{
    backstop, change_after, in_use, keep, keep_until, Change, Look, Out, COULD_NOT_FINISH,
};
use crate::liveness::within;
use crate::types::{OwnerAnswer, Verdict};
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Folders git ignores that a copy may still hold (`CACHE_SEGMENTS`).
pub const CACHE_SEGMENTS: [&str; 6] = [
    "node_modules",
    "coverage",
    ".nyc_output",
    "graphify-out",
    "__pycache__",
    ".pytest_cache",
];
/// Said when no commit on a remote has the copy's files (`UNMATCHED_COPY`).
pub const UNMATCHED_COPY: &str = "its files match no commit on the remote";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Sha1,
    Sha256,
}

/// A streaming SHA-1 or SHA-256: 64 bytes of buffer and eight words, no allocation.
pub struct Hasher {
    algo: Algo,
    h: [u32; 8],
    buf: [u8; 64],
    n: usize,
    total: u64,
}

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Hasher {
    pub fn new(algo: Algo) -> Hasher {
        let h = match algo {
            Algo::Sha1 => [
                0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0, 0, 0, 0,
            ],
            Algo::Sha256 => [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
        };
        Hasher {
            algo,
            h,
            buf: [0; 64],
            n: 0,
            total: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total += data.len() as u64;
        while !data.is_empty() {
            let take = (64 - self.n).min(data.len());
            self.buf[self.n..self.n + take].copy_from_slice(&data[..take]);
            self.n += take;
            data = &data[take..];
            if self.n == 64 {
                let block = self.buf;
                self.block(&block);
                self.n = 0;
            }
        }
    }

    fn block(&mut self, b: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]);
        }
        match self.algo {
            Algo::Sha1 => {
                for i in 16..80 {
                    w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
                }
                let [mut a, mut b2, mut c, mut d, mut e] =
                    [self.h[0], self.h[1], self.h[2], self.h[3], self.h[4]];
                for (i, wi) in w.iter().enumerate() {
                    let (f, k) = match i {
                        0..=19 => ((b2 & c) | (!b2 & d), 0x5a827999),
                        20..=39 => (b2 ^ c ^ d, 0x6ed9eba1),
                        40..=59 => ((b2 & c) | (b2 & d) | (c & d), 0x8f1bbcdc),
                        _ => (b2 ^ c ^ d, 0xca62c1d6u32),
                    };
                    let t = a
                        .rotate_left(5)
                        .wrapping_add(f)
                        .wrapping_add(e)
                        .wrapping_add(k)
                        .wrapping_add(*wi);
                    e = d;
                    d = c;
                    c = b2.rotate_left(30);
                    b2 = a;
                    a = t;
                }
                for (i, v) in [a, b2, c, d, e].into_iter().enumerate() {
                    self.h[i] = self.h[i].wrapping_add(v);
                }
            }
            Algo::Sha256 => {
                for i in 16..64 {
                    let s0 =
                        w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                    let s1 =
                        w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                    w[i] = w[i - 16]
                        .wrapping_add(s0)
                        .wrapping_add(w[i - 7])
                        .wrapping_add(s1);
                }
                let mut v = self.h;
                for i in 0..64 {
                    let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
                    let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
                    let t1 = v[7]
                        .wrapping_add(s1)
                        .wrapping_add(ch)
                        .wrapping_add(K256[i])
                        .wrapping_add(w[i]);
                    let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
                    let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
                    let t2 = s0.wrapping_add(maj);
                    v = [
                        t1.wrapping_add(t2),
                        v[0],
                        v[1],
                        v[2],
                        v[3].wrapping_add(t1),
                        v[4],
                        v[5],
                        v[6],
                    ];
                }
                for i in 0..8 {
                    self.h[i] = self.h[i].wrapping_add(v[i]);
                }
            }
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        let bits = self.total * 8;
        self.update_pad();
        let mut tail = [0u8; 8];
        tail.copy_from_slice(&bits.to_be_bytes());
        // `update_pad` left room for the 8 length bytes.
        self.buf[56..64].copy_from_slice(&tail);
        let block = self.buf;
        self.block(&block);
        let words = if self.algo == Algo::Sha1 { 5 } else { 8 };
        self.h[..words]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect()
    }

    fn update_pad(&mut self) {
        self.buf[self.n] = 0x80;
        self.n += 1;
        if self.n > 56 {
            self.buf[self.n..].fill(0);
            let block = self.buf;
            self.block(&block);
            self.n = 0;
        }
        self.buf[self.n..56].fill(0);
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn blob_of_file(path: &Path, size: u64, algo: Algo) -> std::io::Result<Vec<u8>> {
    let mut h = Hasher::new(algo);
    h.update(format!("blob {size}\0").as_bytes());
    let mut f = File::open(path)?;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finish())
}

struct Entry {
    key: Vec<u8>,
    head: Vec<u8>,
    id: Vec<u8>,
}

/// The git tree id of the folder as git would store it, with the cache folders left out and empty folders dropped;
/// `Ok(None)` for an empty folder, an error for a file git cannot store. No link is followed (`folderTreeId`).
pub fn folder_tree_id(dir: &Path, algo: Algo) -> std::io::Result<Option<String>> {
    Ok(tree_bytes(dir, algo)?.map(|b| hex(&b)))
}

fn tree_bytes(dir: &Path, algo: Algo) -> std::io::Result<Option<Vec<u8>>> {
    use std::os::unix::ffi::OsStrExt;
    let mut entries: Vec<Entry> = Vec::new();
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let name = ent.file_name();
        if name.to_str().is_some_and(|n| CACHE_SEGMENTS.contains(&n)) {
            continue;
        }
        let p = ent.path();
        let m = fs::symlink_metadata(&p)?;
        let (mode, id): (&str, Vec<u8>) = if m.file_type().is_symlink() {
            let target = fs::read_link(&p)?;
            let t = target.as_os_str().as_bytes();
            let mut h = Hasher::new(algo);
            h.update(format!("blob {}\0", t.len()).as_bytes());
            h.update(t);
            ("120000", h.finish())
        } else if m.is_dir() {
            match tree_bytes(&p, algo)? {
                Some(id) => ("40000", id),
                None => continue,
            }
        } else if m.is_file() {
            (
                if m.mode() & 0o100 != 0 {
                    "100755"
                } else {
                    "100644"
                },
                blob_of_file(&p, m.len(), algo)?,
            )
        } else {
            return Err(std::io::Error::other("a file git cannot store"));
        };
        let nm = name.as_bytes();
        let mut key = nm.to_vec();
        if mode == "40000" {
            key.push(b'/');
        }
        let mut head = format!("{mode} ").into_bytes();
        head.extend_from_slice(nm);
        head.push(0);
        entries.push(Entry { key, head, id });
    }
    if entries.is_empty() {
        return Ok(None);
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    let body: usize = entries.iter().map(|e| e.head.len() + e.id.len()).sum();
    let mut h = Hasher::new(algo);
    h.update(format!("tree {body}\0").as_bytes());
    for e in &entries {
        h.update(&e.head);
        h.update(&e.id);
    }
    Ok(Some(h.finish()))
}

/// A `.git` below the top (a nested repository) or a link resolving outside the folder keeps the copy
/// (`nestedRepoOrLinkOut`). No link is followed.
pub fn nested_repo_or_link_out(dir: &Path) -> Option<&'static str> {
    let Ok(real_dir) = fs::canonicalize(dir) else {
        return Some("files unreadable");
    };
    let real_dir = real_dir.to_string_lossy().to_string();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            return Some("files unreadable");
        };
        for ent in rd {
            let Ok(ent) = ent else {
                return Some("files unreadable");
            };
            let p = ent.path();
            let Ok(ft) = ent.file_type() else {
                return Some("files unreadable");
            };
            let is_git = ent.file_name() == ".git";
            if is_git && cur != dir {
                return Some("a nested repository");
            }
            if ft.is_symlink() {
                match fs::canonicalize(&p) {
                    Ok(t) if within(&t.to_string_lossy(), &real_dir) => {}
                    _ => return Some("a link out"),
                }
            } else if ft.is_dir() && !(is_git && cur == dir) {
                stack.push(p);
            }
        }
    }
    None
}

/// The first line of `git log --remotes --format=%T %H` output whose tree is `tree`: its commit (`commitOfTree`'s
/// matching). `lines` are read one at a time, so the caller may stop reading at the match.
pub fn commit_of_tree_line(line: &str, tree: &str) -> Option<String> {
    let rest = line.strip_prefix(tree)?.strip_prefix(' ')?;
    Some(rest.trim().to_string())
}

/// What git says about a known repository. Each call may start git.
pub trait GitSource {
    /// The repository's object format (`rev-parse --show-object-format`); SHA-1 when git cannot say.
    fn algo(&self) -> Algo;
    /// The first commit on a remote branch whose tree is `tree`; `Err` when git could not print the whole history.
    fn commit_of_tree(&self, tree: &str) -> Result<Option<String>, String>;
    /// True when a remote that still exists holds `commit`; `None` when git could not say.
    fn remote_holds(&self, commit: &str) -> Option<bool>;
}

/// What a plain-copy answer carries: the verdict, the number of the question that kept it, and when a keep can lift.
pub struct PlainAnswer {
    pub verdict: Verdict,
    pub question: u8,
    pub lifts_at: Option<i64>,
}

/// The plain-copy rule, asked in the Node order: a plain directory, no git link, owner readable, owner over, not in
/// use, nothing unreadable inside, idle, no nested repository or link out, files match a pushed commit. Only a live
/// owner keeps the copy at the owner question; the idle question applies to every copy, as in the Node rule.
/// `git` is asked only when every cheaper question has passed.
pub fn judge_plain_copy(
    path: &str,
    owner: &OwnerAnswer,
    look: &Look,
    git: &dyn GitSource,
) -> PlainAnswer {
    let o = plain_copy(path, owner, look, git);
    PlainAnswer {
        verdict: o.verdict,
        question: o.question,
        lifts_at: o.lifts_at,
    }
}

fn plain_copy(path: &str, owner: &OwnerAnswer, look: &Look, git: &dyn GitSource) -> Out {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    let Ok(m) = fs::symlink_metadata(path) else {
        return keep(COULD_NOT_FINISH).q(6);
    };
    if m.file_type().is_symlink() || !m.is_dir() {
        return keep("not a plain directory").q(6);
    }
    if Path::new(path).join(".git").exists() {
        return keep("it has a git link");
    }
    if !look.owners_readable {
        return keep("its owner cannot be read: session records unreadable").q(1);
    }
    match owner {
        OwnerAnswer::Mine { .. } => {
            return keep("its owner is alive: its session is not over").q(2)
        }
        OwnerAnswer::Over { .. } => {}
        OwnerAnswer::NotMine | OwnerAnswer::Unknown => {}
    }
    if let Some(why) = in_use(path, look) {
        return keep(why).q(3);
    }
    if look.unreadable_may_be_in {
        return keep("a process that could not be read may be inside").q(3);
    }
    {
        match change_after(path, backstop(look)) {
            Change::Nothing => {}
            Change::At(at) => {
                return keep_until(
                    "something in it changed since the last restart and within the idle days, or that could not be checked",
                    at,
                    look,
                )
            }
            Change::Unreadable => {
                return keep("something in it changed since the last restart and within the idle days, or that could not be checked").q(7)
            }
        }
    }
    if let Some(why) = nested_repo_or_link_out(Path::new(path)) {
        return keep(why).q(4);
    }
    let tree = match folder_tree_id(Path::new(path), git.algo()) {
        Ok(Some(t)) => t,
        Ok(None) => return keep("an empty folder").q(4),
        Err(_) => return keep(COULD_NOT_FINISH).q(4),
    };
    let commit = match git.commit_of_tree(&tree) {
        Ok(Some(c)) => c,
        Ok(None) => return keep(UNMATCHED_COPY).q(4),
        Err(_) => return keep(COULD_NOT_FINISH).q(4),
    };
    if git.remote_holds(&commit) != Some(true) {
        return keep(
            "the commit it matches is on no remote that still exists, or git could not say",
        )
        .q(4);
    }
    let short: String = commit.chars().take(12).collect();
    Out {
        verdict: Verdict::Remove(format!("a plain copy whose files all match commit {short} on the remote, unchanged since the last restart or for the idle days, and nothing uses it")),
        lifts_at: None,
        question: 0,
    }
}
