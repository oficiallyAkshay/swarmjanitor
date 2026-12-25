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
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;

/// How many levels of folders below the history folder are listed.
const DEPTH: usize = 3;
const HEADER: &str = "swarmjanitor-transcripts 2";
const SEP: char = '\u{1f}';

/// The folder name Claude derives from a working directory.
pub fn claude_scratch_name(p: &str) -> String {
    p.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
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

/// A name as one field of the list: the four characters the list is split on are written as a backslash and a letter.
fn escape(name: &str, into: &mut String) {
    for c in name.chars() {
        match c {
            '\\' => into.push_str("\\\\"),
            '\t' => into.push_str("\\t"),
            '\n' => into.push_str("\\n"),
            SEP => into.push_str("\\s"),
            c => into.push(c),
        }
    }
}

fn unescape(field: &str) -> String {
    if !field.contains('\\') {
        return field.to_string();
    }
    let mut out = String::new();
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('s') => out.push(SEP),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

/// One line of the kept list: `folder<TAB>time:inode<TAB>folders<TAB>transcripts`, the last two joined with `SEP`.
/// The row keeps its line and the places of its fields, so nothing is copied out of it.
struct Row {
    line: String,
    rel: (usize, usize),
    subs: (usize, usize),
    files: (usize, usize),
    ms: u64,
    ino: u64,
    /// Where the line starts in the list.
    off: u64,
}

impl Row {
    fn parse(line: String, off: u64) -> Option<Row> {
        let t: Vec<usize> = line.match_indices('\t').map(|(i, _)| i).take(4).collect();
        if t.len() != 3 || !line.ends_with('\n') {
            return None;
        }
        let (ms, ino) = line[t[0] + 1..t[1]].split_once(':')?;
        let (ms, ino) = (ms.parse().ok()?, ino.parse().ok()?);
        let end = line.len() - 1;
        Some(Row {
            rel: (0, t[0]),
            subs: (t[1] + 1, t[2]),
            files: (t[2] + 1, end),
            ms,
            ino,
            off,
            line,
        })
    }

    fn rel(&self) -> String {
        unescape(&self.line[self.rel.0..self.rel.1])
    }

    fn names(&self, at: (usize, usize)) -> impl Iterator<Item = String> + '_ {
        self.line[at.0..at.1]
            .split(SEP)
            .filter(|n| !n.is_empty())
            .map(unescape)
    }
}

/// What a past look read of one transcript for short scratch numbers.
#[derive(Default, Clone)]
struct ShortHit {
    at: u64,
    all: Vec<String>,
    own: Option<String>,
}

/// What the names kept for transcripts may take in all; a transcript past it is read again for each question.
const MENTION_CAP: usize = 512 * 1024;

struct MentionHit {
    key: String,
    at: u64,
    names: HashSet<String>,
}

/// The bytes of a list kept in memory, shared with the reader that walks them.
struct Bytes(Rc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Where the list lives: a file, or, when the engine has no file to keep it in, a buffer.
#[derive(Clone)]
enum Src {
    File(String),
    Mem(Rc<Vec<u8>>),
}

impl Src {
    fn open(&self) -> Option<Box<dyn BufRead>> {
        match self {
            Src::File(p) => Some(Box::new(BufReader::with_capacity(
                64 * 1024,
                fs::File::open(p).ok()?,
            ))),
            Src::Mem(b) => Some(Box::new(Cursor::new(Bytes(b.clone())))),
        }
    }

    /// True when the list ends with its last line.
    fn complete(&self) -> bool {
        match self {
            Src::Mem(b) => b.ends_with(b"end\n"),
            Src::File(p) => {
                let Ok(mut f) = fs::File::open(p) else {
                    return false;
                };
                let mut tail = [0u8; 4];
                f.seek(SeekFrom::End(-4)).is_ok()
                    && f.read_exact(&mut tail).is_ok()
                    && &tail == b"end\n"
            }
        }
    }
}

/// The rows of a kept list, read one at a time with one row of look ahead. A list that is cut short, was kept for
/// another history folder, or holds a line that is no row is not used: `bad` says so.
struct Rows {
    r: Box<dyn BufRead>,
    pos: u64,
    peeked: Option<Row>,
    ended: bool,
    bad: bool,
}

impl Rows {
    fn open(src: &Src, history: &str) -> Option<Rows> {
        if !src.complete() {
            return None;
        }
        let mut r = src.open()?;
        let mut head = String::new();
        let n = r.read_line(&mut head).ok()?;
        let f: Vec<&str> = head.trim_end_matches('\n').split('\t').collect();
        if f.len() != 3 || f[0] != HEADER || f[1] != history {
            return None;
        }
        Some(Rows {
            r,
            pos: n as u64,
            peeked: None,
            ended: false,
            bad: false,
        })
    }

    fn fill(&mut self) {
        if self.peeked.is_some() || self.ended {
            return;
        }
        let mut line = String::new();
        match self.r.read_line(&mut line) {
            Ok(n) if n > 0 && line != "end\n" => {
                let off = self.pos;
                self.pos += n as u64;
                match Row::parse(line, off) {
                    Some(row) => self.peeked = Some(row),
                    None => {
                        self.ended = true;
                        self.bad = true;
                    }
                }
            }
            Ok(n) => {
                self.ended = true;
                if n == 0 {
                    self.bad = true;
                }
            }
            Err(_) => {
                self.ended = true;
                self.bad = true;
            }
        }
    }

    fn peek(&mut self) -> Option<&Row> {
        self.fill();
        self.peeked.as_ref()
    }

    fn next_row(&mut self) -> Option<Row> {
        self.fill();
        self.peeked.take()
    }

    /// Where the next row would start: the place a row that is new to the list goes.
    fn here(&mut self) -> u64 {
        self.fill();
        self.peeked.as_ref().map_or(self.pos, |r| r.off)
    }

    /// Reads on to the end of the list; true when every row was whole.
    fn finish(&mut self) -> bool {
        while self.next_row().is_some() {}
        !self.bad
    }
}

/// The list as the pass writes it: nothing while every folder holds its print (the list on disk is current), and,
/// from the first folder that changed, a temporary copy that takes the rows before it as they were.
enum Out {
    Off,
    On(Box<dyn Write>, Option<Rc<RefCell<Vec<u8>>>>),
}

/// A buffer the pass writes into when the list has no file.
struct Shared(Rc<RefCell<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One pass over the history folders against the kept list. The list is read a row at a time and the new one written a
/// row at a time, so what is held is one folder's names (the history folder's own are about 20,000), never the tree.
struct Pass<'a> {
    src: &'a Src,
    history: &'a str,
    old: Option<Rows>,
    out: Out,
    tmp: Option<String>,
    changed: bool,
    folders_read: u64,
}

impl Pass<'_> {
    /// Starts writing the new list. The rows of the old one before byte `off` were all kept as they were.
    fn begin_write(&mut self, off: u64) {
        if matches!(self.out, Out::On(..)) {
            return;
        }
        self.changed = true;
        let (mut w, mem): (Box<dyn Write>, _) = match &self.tmp {
            Some(p) => {
                let f = fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(p);
                match f {
                    Ok(f) => (Box::new(BufWriter::with_capacity(64 * 1024, f)), None),
                    Err(_) => (Box::new(std::io::sink()), None),
                }
            }
            None => {
                let b = Rc::new(RefCell::new(Vec::new()));
                (Box::new(Shared(b.clone())), Some(b))
            }
        };
        if off == 0 {
            let _ = w.write_all(format!("{HEADER}\t{}\t{}\n", self.history, now_ms()).as_bytes());
        } else if let Some(mut r) = self.src.open() {
            let mut left = off;
            let mut buf = vec![0u8; 64 * 1024];
            while left > 0 {
                let want = left.min(buf.len() as u64) as usize;
                match r.read(&mut buf[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = w.write_all(&buf[..n]);
                        left -= n as u64;
                    }
                }
            }
        }
        self.out = Out::On(w, mem);
    }

    fn put(&mut self, text: &str) {
        if let Out::On(w, _) = &mut self.out {
            let _ = w.write_all(text.as_bytes());
        }
    }

    /// The old row for folder `rel`, when the old list has it next. Rows of folders that are gone are passed over.
    fn old_row(&mut self, parent: &str, name: &str, rel: &str) -> Option<Row> {
        loop {
            let (at, off) = {
                let row = self.old.as_mut()?.peek()?;
                (row.rel(), row.off)
            };
            let first = if parent.is_empty() {
                at.as_str()
            } else {
                at.strip_prefix(&format!("{parent}/"))
                    .filter(|r| !r.is_empty())?
            };
            if at == rel {
                return self.old.as_mut()?.next_row();
            }
            if first.split('/').next().unwrap_or("") >= name {
                return None;
            }
            self.begin_write(off);
            self.old.as_mut()?.next_row();
        }
    }

    /// Passes over the old rows below `rel`: folders that are gone, or lie below the listed depth.
    fn drop_below(&mut self, rel: &str) {
        let prefix = format!("{rel}/");
        loop {
            let off = {
                let Some(old) = self.old.as_mut() else { return };
                let Some(row) = old.peek() else { return };
                if !rel.is_empty() && !row.rel().starts_with(&prefix) {
                    return;
                }
                row.off
            };
            self.begin_write(off);
            if let Some(old) = self.old.as_mut() {
                old.next_row();
            }
        }
    }

    /// Folder `dir` (list name `rel`, `depth` more levels below it): `known` is its row of the old list. Its row goes to
    /// the new list, then its folders'. False when it is no folder any more.
    fn visit(&mut self, dir: &Path, rel: &str, depth: usize, known: Option<Row>) -> bool {
        let Some(md) = fs::metadata(dir).ok().filter(|m| m.is_dir()) else {
            if let Some(k) = &known {
                self.begin_write(k.off);
            }
            return false;
        };
        let (ms, ino) = print_of(&md);
        let mut subs = Vec::<String>::new();
        match known {
            Some(k) if k.ms == ms && k.ino == ino => {
                if depth > 0 {
                    subs = k.names(k.subs).collect();
                }
                self.put(&k.line);
            }
            other => {
                let Ok(ents) = fs::read_dir(dir) else {
                    if let Some(k) = &other {
                        self.begin_write(k.off);
                    }
                    return false;
                };
                let at = match &other {
                    Some(k) => k.off,
                    None => self.old.as_mut().map_or(0, Rows::here),
                };
                self.folders_read += 1;
                self.begin_write(at);
                let mut files = Vec::<String>::new();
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
                let mut line = String::new();
                escape(rel, &mut line);
                line.push_str(&format!("\t{ms}:{ino}\t"));
                for (i, n) in subs.iter().enumerate() {
                    if i > 0 {
                        line.push(SEP);
                    }
                    escape(n, &mut line);
                }
                line.push('\t');
                for (i, n) in files.iter().enumerate() {
                    if i > 0 {
                        line.push(SEP);
                    }
                    escape(n, &mut line);
                }
                line.push('\n');
                self.put(&line);
            }
        }
        for sub in subs {
            let mut child = String::new();
            if !rel.is_empty() {
                child.push_str(rel);
                child.push('/');
            }
            child.push_str(&sub);
            let kid = self.old_row(rel, &sub, &child);
            self.visit(&dir.join(&sub), &child, depth - 1, kid);
        }
        self.drop_below(rel);
        true
    }
}

/// The transcripts under one history folder, with what is kept between looks.
pub struct Transcripts {
    history_dir: String,
    /// The file the list of folders is kept in, or `None` to keep it in memory only.
    store: Option<String>,
    mem: Rc<Vec<u8>>,
    /// True once this look has brought the list up to date.
    fresh: bool,
    short: HashMap<String, ShortHit>,
    mentions: HashMap<String, MentionHit>,
    /// Bytes the kept `mentions` take, counted by name length plus a fixed cost for each name.
    mention_bytes: usize,
    /// The folders opened to be listed, in all.
    pub folders_read: u64,
}

impl Transcripts {
    pub fn new(history_dir: &str, store: Option<&str>) -> Transcripts {
        Transcripts {
            history_dir: history_dir.to_string(),
            store: store.map(str::to_string),
            mem: Rc::new(Vec::new()),
            fresh: false,
            short: HashMap::new(),
            mentions: HashMap::new(),
            mention_bytes: 0,
            folders_read: 0,
        }
    }

    /// The bytes the kept names of transcripts take now (never more than `MENTION_CAP`).
    pub fn mention_bytes(&self) -> usize {
        self.mention_bytes
    }

    /// Ends the look, so the next one checks the folders again (and reads only the ones that changed).
    pub fn end_look(&mut self) {
        self.fresh = false;
    }

    fn src(&self) -> Src {
        match &self.store {
            Some(p) => Src::File(p.clone()),
            None => Src::Mem(self.mem.clone()),
        }
    }

    /// Brings the list up to date once per look: each folder whose print holds is taken from the list as it is, the
    /// others are read again. The list on disk is the only place the folders are kept.
    fn refresh(&mut self) {
        if self.fresh {
            return;
        }
        self.fresh = true;
        let src = self.src();
        let dir = self.history_dir.clone();
        for attempt in 0..2 {
            let old = if attempt == 0 {
                Rows::open(&src, &dir)
            } else {
                None
            };
            let tmp = self.store.as_ref().map(|p| format!("{p}.tmp"));
            let mut pass = Pass {
                src: &src,
                history: &dir,
                old,
                out: Out::Off,
                tmp: tmp.clone(),
                changed: false,
                folders_read: 0,
            };
            if pass.old.is_none() {
                pass.begin_write(0);
            }
            let known = pass.old.as_mut().and_then(Rows::next_row);
            let known = known.filter(|k| k.rel.0 == k.rel.1);
            pass.visit(Path::new(&dir), "", DEPTH, known);
            let whole = pass.old.as_mut().is_none_or(Rows::finish);
            self.folders_read += pass.folders_read;
            if !whole && attempt == 0 {
                continue;
            }
            if let Out::On(mut w, mem) = pass.out {
                let _ = w.write_all(b"end\n");
                let _ = w.flush();
                drop(w);
                match (tmp, mem) {
                    (Some(t), _) => {
                        if let Some(store) = &self.store {
                            let _ = fs::rename(t, store);
                        }
                    }
                    (None, Some(b)) => self.mem = Rc::new(b.borrow().clone()),
                    _ => {}
                }
            }
            break;
        }
    }

    /// The rows of the list as it is now, after it is brought up to date.
    fn rows(&mut self) -> Option<Rows> {
        self.refresh();
        Rows::open(&self.src(), &self.history_dir)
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
        let base = under(&self.history_dir);
        let mut found = Vec::new();
        if let Some(mut rows) = self.rows() {
            while let Some(row) = rows.next_row() {
                if row.names(row.files).any(|n| n == want) {
                    let rel = row.rel();
                    let at = if rel.is_empty() {
                        String::new()
                    } else {
                        format!("{rel}/")
                    };
                    found.push(format!("{base}{at}{want}"));
                }
            }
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
            let base = under(&self.history_dir);
            // The list could not be read: nothing can be said, so the path counts as taken.
            let Some(mut rows) = self.rows() else {
                return true;
            };
            while let Some(row) = rows.next_row() {
                let rel = row.rel();
                let at = if rel.is_empty() {
                    String::new()
                } else {
                    format!("{rel}/")
                };
                for name in row.names(row.files) {
                    let file = format!("{base}{at}{name}");
                    let Ok(md) = fs::metadata(&file) else {
                        continue;
                    };
                    if mtime_ms(&md) < since || skip(&file) {
                        continue;
                    }
                    match self.names_of(&file, md.len(), &key, roots, &want) {
                        None => return true,
                        Some(true) => return true,
                        Some(false) => {}
                    }
                }
            }
            return false;
        }
        // Not under a listed folder: nothing was read for it, so it cannot be told.
        true
    }

    /// Whether transcript `file`, of size `size`, names `want` under `roots`; `None` when it cannot be read. The names
    /// are kept for the next question while they fit `MENTION_CAP`; past it the file is read again each time.
    fn names_of(
        &mut self,
        file: &str,
        size: u64,
        key: &str,
        roots: &[(String, usize)],
        want: &str,
    ) -> Option<bool> {
        let mut hit = self.mentions.remove(file);
        if let Some(h) = hit.take_if(|h| h.key != key || h.at > size) {
            self.mention_bytes = self.mention_bytes.saturating_sub(cost(&h.names));
        }
        if let Some(h) = &hit {
            if h.at == size {
                let found = h.names.contains(want);
                self.mentions.insert(file.to_string(), hit.take()?);
                return Some(found);
            }
        }
        let (from, mut found) = match hit {
            Some(h) => {
                self.mention_bytes = self.mention_bytes.saturating_sub(cost(&h.names));
                (h.at, h.names)
            }
            None => (0, HashSet::new()),
        };
        // Unreadable: unknown, so every name counts as taken.
        let at = read_lines(file, from, &mut |line| {
            for (dir, depth) in roots {
                names_in(line, &short_root(dir), *depth, &mut found);
            }
        })?;
        let answer = found.contains(want);
        if self.mention_bytes + cost(&found) <= MENTION_CAP {
            self.mention_bytes += cost(&found);
            self.mentions.insert(
                file.to_string(),
                MentionHit {
                    key: key.to_string(),
                    at,
                    names: found,
                },
            );
        }
        Some(answer)
    }
}

/// The bytes a kept set of names takes: each name, and about 48 bytes of set and string for it.
fn cost(names: &HashSet<String>) -> usize {
    names.iter().map(|n| n.len() + 48).sum()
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
