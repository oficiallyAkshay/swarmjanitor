//! Reads and writes the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the
//! verdicts, then one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. This is the one
//! part of the crate that writes a file, and only `cache.json`, through a temporary file and a rename, so a reader
//! never sees half of it. A line is read at a time, so the file is never one string in memory. A missing, broken or
//! other-format file is no cache (`None`), as in Node.

use crate::cache::{HeldKeep, Hit, LookKeep, OwnKeep, Verdicts};
use crate::json::{self, parse, Json};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

/// The format `cache.mjs` writes.
pub const FORMAT: f64 = 4.0;

/// A path as `cache.mjs` joins it: the name alone when the parent is `"\0"`.
fn joined(dir: &str, name: &str) -> String {
    if dir == "\0" {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// One cached verdict: a number is a look keep, `[n, until, hold?]` a keep held for a while, an object a keep of the
/// item's own with its print.
fn hit_of(v: &Json) -> Option<Hit> {
    match v {
        Json::Num(n) => Some(Hit::Look(*n as u32)),
        Json::Arr(a) => {
            let number = a.first()?.as_f64()? as u32;
            let until = a.get(1)?.as_f64()? as i64;
            let hold = a.get(2).and_then(Json::as_f64).map(|h| h as i64);
            Some(Hit::Held(HeldKeep {
                number,
                until,
                hold,
            }))
        }
        Json::Obj(fields) => Some(Hit::Own(OwnKeep {
            extra: fields
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "keep" | "question" | "print" | "until"))
                .map(|(k, f)| (k.clone(), f.render()))
                .collect(),
            keep: v.get("keep")?.as_str()?.to_string(),
            question: v.get("question").and_then(Json::as_f64).unwrap_or(0.0) as u8,
            print: v.get("print")?.as_str()?.to_string(),
            until: v.get("until").and_then(Json::as_f64).unwrap_or(0.0) as i64,
        })),
        _ => None,
    }
}

/// The verdicts of the cache file at `file`. A verdict of a shape this port does not know is left out (it is asked
/// again, which only costs time).
pub fn read_verdicts(file: &Path) -> Option<Verdicts> {
    read_cache(file).map(|c| c.verdicts)
}

/// How many verdicts `each_chunk` hands over at once.
pub const BATCH: usize = 100;

/// The verdicts of the cache file at `file`, `BATCH` (at most) at a time: `each` gets them as the line is read and they
/// are dropped when it returns, so no more than one line's text and one batch are in memory. Gives `None` for a file
/// that is no format 4 cache (`each` is never called then). A line that cannot be read ends the read: the verdicts of
/// the lines before it were handed over, and so were the whole verdicts of that line before the fault; the caller asks
/// about the rest again.
pub fn each_chunk(file: &Path, mut each: impl FnMut(Verdicts)) -> Option<()> {
    let mut lines = BufReader::new(File::open(file).ok()?).lines();
    let head = parse(&lines.next()?.ok()?)?;
    if head.get("format")?.as_f64()? != FORMAT {
        return None;
    }
    for line in lines {
        let mut out = Verdicts::default();
        let whole = line.ok().and_then(|l| {
            json::each_pair(&l, &mut |dir, name, _, v| {
                if let Some(hit) = hit_of(&v) {
                    out.put(&joined(dir, name), hit);
                }
                if out.len() >= BATCH {
                    each(std::mem::take(&mut out));
                }
            })
        });
        if whole.is_none() {
            return Some(());
        }
        if !out.is_empty() {
            each(out);
        }
    }
    Some(())
}

/// The cache file whole: the first line without `format` (kept as it was, so a write leaves `walkedAt`, `roots` and
/// the rest of what Node keeps there) and the verdicts.
#[derive(Debug, Default)]
pub struct Cache {
    pub head: Vec<(String, Json)>,
    pub verdicts: Verdicts,
}

impl Cache {
    /// The look keeps of the first line (`keeps`). An entry that is not whole is `None`, keeping its number's place.
    pub fn keeps(&self) -> Vec<Option<LookKeep>> {
        let Some((_, Json::Arr(list))) = self.head.iter().find(|(k, _)| k == "keeps") else {
            return Vec::new();
        };
        list.iter()
            .map(|k| {
                Some(LookKeep {
                    look: k.get("look")?.as_str()?.to_string(),
                    rule: k.get("rule").and_then(Json::as_str).map(String::from),
                    verdict: k.get("verdict")?.render(),
                    low: k.get("low").and_then(Json::as_bool).unwrap_or(false),
                })
            })
            .collect()
    }
}

/// Reads the cache file at `file`; see `read_verdicts` for what is left out.
pub fn read_cache(file: &Path) -> Option<Cache> {
    read_cache_with(file, Some(None), None)
}

/// Only the first line: the look keeps and what Node keeps beside them, with no verdicts. A look needs no more, and
/// the verdict lines (the bulk of a large file) are never read.
pub fn read_head(file: &Path) -> Option<Cache> {
    read_cache_with(file, None, None)
}

/// The first line and the verdicts of the parent folders `dirs` (as `cache.mjs` writes them). A line that does not
/// name one of them is never parsed, and the others are read and dropped one at a time, so the file is never held
/// whole.
pub fn read_cache_for(file: &Path, dirs: &[String]) -> Option<Cache> {
    read_cache_with(file, Some(Some(dirs)), None)
}

/// The verdicts of the cache file at `file` for the paths in `found` only: a verdict of any other path is dropped as
/// its line is read, so a cache of 90,000 verdicts never sits in memory whole.
pub fn read_verdicts_of(file: &Path, found: &HashSet<String>) -> Option<Verdicts> {
    let mut dirs: Vec<String> = found.iter().map(|p| split(p).0.to_string()).collect();
    dirs.sort();
    dirs.dedup();
    read_cache_with(file, Some(Some(&dirs)), Some(found)).map(|c| c.verdicts)
}

/// `want`: `None` stops after the first line; `Some(None)` reads every verdict; `Some(Some(dirs))` only those of `dirs`.
/// `paths`, when given, keeps only the verdicts of those paths.
fn read_cache_with(
    file: &Path,
    want: Option<Option<&[String]>>,
    paths: Option<&HashSet<String>>,
) -> Option<Cache> {
    let mut lines = BufReader::new(File::open(file).ok()?).lines();
    let Json::Obj(mut head) = parse(&lines.next()?.ok()?)? else {
        return None;
    };
    if head
        .first()
        .and_then(|(k, v)| (k == "format").then_some(v))
        .and_then(Json::as_f64)
        != Some(FORMAT)
    {
        return None;
    }
    head.remove(0);
    let mut out = Verdicts::default();
    let Some(want) = want else {
        return Some(Cache {
            head,
            verdicts: out,
        });
    };
    // A folder as it stands in a line: its key, quoted and escaped as Node writes it.
    let keys: Option<Vec<String>> = want.map(|d| {
        d.iter()
            .map(|d| format!("{}:", Json::Str(d.clone()).render()))
            .collect()
    });
    for line in lines {
        let line = line.ok()?;
        if keys
            .as_ref()
            .is_some_and(|k| !k.iter().any(|k| line.contains(k.as_str())))
        {
            continue;
        }
        let Json::Obj(parts) = parse(&line)? else {
            return None;
        };
        for (dir, names) in parts {
            if want.is_some_and(|d| !d.contains(&dir)) {
                continue;
            }
            let Json::Obj(names) = names else {
                return None;
            };
            for (name, v) in names {
                let path = joined(&dir, &name);
                if paths.is_some_and(|p| !p.contains(&path)) {
                    continue;
                }
                if let Some(hit) = hit_of(&v) {
                    out.put(&path, hit);
                }
            }
        }
    }
    Some(Cache {
        head,
        verdicts: out,
    })
}

/// How many verdicts one line holds, as in `src/cache.mjs`.
pub const CHUNK: usize = 1000;

/// A verdict as Node reads it back.
fn json_of(hit: &Hit) -> Json {
    match hit {
        Hit::Look(n) => Json::Num(*n as f64),
        Hit::Held(h) => {
            let mut a = vec![Json::Num(h.number as f64), Json::Num(h.until as f64)];
            if let Some(hold) = h.hold {
                a.push(Json::Num(hold as f64));
            }
            Json::Arr(a)
        }
        Hit::Own(o) => {
            let mut f = vec![("keep".to_string(), Json::Str(o.keep.clone()))];
            if o.question != 0 {
                f.push(("question".to_string(), Json::Num(o.question as f64)));
            }
            f.push(("print".to_string(), Json::Str(o.print.clone())));
            f.push(("until".to_string(), Json::Num(o.until as f64)));
            for (k, text) in &o.extra {
                if let Some(v) = parse(text) {
                    f.push((k.clone(), v));
                }
            }
            Json::Obj(f)
        }
    }
}

/// A path split at its last `/` into parent and name; a path with none has the parent `"\0"`, as Node does.
fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("\0", path),
    }
}

/// Rewrites the cache file `from` into `to` a line at a time, keeping only the verdicts whose path `keep` accepts.
/// The first line is kept as it was, and each verdict is carried over as it was read, so a field this port does not
/// know stays. At most one input line and one output chunk are in memory, whatever the file holds. `to` is made
/// through a temporary file and a rename, and may be `from`. Gives the number of verdicts kept, or `None` for a
/// file that is no format 4 cache (nothing is written then).
pub fn rewrite_cache(
    from: &Path,
    to: &Path,
    keep: &mut dyn FnMut(&str) -> bool,
) -> std::io::Result<Option<usize>> {
    let Ok(file) = File::open(from) else {
        return Ok(None);
    };
    let mut lines = BufReader::new(file).lines();
    let Some(first) = lines.next().transpose()? else {
        return Ok(None);
    };
    let is_format = matches!(parse(&first), Some(Json::Obj(h))
        if h.first().is_some_and(|(k, v)| k == "format" && v.as_f64() == Some(FORMAT)));
    if !is_format {
        return Ok(None);
    }
    let tmp = to.with_file_name(format!("cache.json.tmp-{}", std::process::id()));
    let done = (|| {
        let mut out = std::io::BufWriter::new(File::create(&tmp)?);
        out.write_all(first.as_bytes())?;
        let (mut kept, mut n) = (0, 0);
        let mut part: Vec<(String, Json)> = Vec::new();
        for line in lines {
            let Some(Json::Obj(dirs)) = parse(&line?) else {
                return Err(std::io::Error::other(
                    "a line of the cache is not an object",
                ));
            };
            for (dir, names) in dirs {
                let Json::Obj(names) = names else {
                    return Err(std::io::Error::other(
                        "a folder of the cache is not an object",
                    ));
                };
                let mut mine: Vec<(String, Json)> = Vec::new();
                for (name, v) in names {
                    if keep(&joined(&dir, &name)) {
                        mine.push((name, v));
                        kept += 1;
                        n += 1;
                        if n == CHUNK {
                            part.push((dir.clone(), Json::Obj(std::mem::take(&mut mine))));
                            let text = Json::Obj(std::mem::take(&mut part)).render();
                            write!(out, "\n{text}")?;
                            n = 0;
                        }
                    }
                }
                if !mine.is_empty() {
                    part.push((dir, Json::Obj(mine)));
                }
            }
        }
        if !part.is_empty() {
            write!(out, "\n{}", Json::Obj(part).render())?;
        }
        out.flush()?;
        Ok(kept)
    })();
    match done {
        Ok(kept) => fs::rename(&tmp, to).map(|_| Some(kept)),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Writes the cache the way Node does: the first line (`format` first, then `head`), then one line for each
/// `CHUNK` verdicts, into a temporary file beside `file` and then a rename. A failed write leaves the old file.
pub fn write_cache(file: &Path, cache: &Cache) -> std::io::Result<()> {
    let tmp = file.with_file_name(format!("cache.json.tmp-{}", std::process::id()));
    let mut first = vec![("format".to_string(), Json::Num(FORMAT))];
    first.extend(cache.head.iter().filter(|(k, _)| k != "format").cloned());
    let mut by_dir: BTreeMap<&str, BTreeMap<&str, Json>> = BTreeMap::new();
    for (path, hit) in cache.verdicts.iter() {
        let (dir, name) = split(path);
        by_dir.entry(dir).or_default().insert(name, json_of(hit));
    }
    (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(Json::Obj(first).render().as_bytes())?;
        let mut part: Vec<(String, Json)> = Vec::new();
        let mut n = 0;
        for (dir, names) in by_dir {
            let mut mine: Vec<(String, Json)> = Vec::new();
            for (name, v) in names {
                mine.push((name.to_string(), v));
                n += 1;
                if n == CHUNK {
                    part.push((dir.to_string(), Json::Obj(std::mem::take(&mut mine))));
                    let line = Json::Obj(std::mem::take(&mut part)).render();
                    f.write_all(format!("\n{line}").as_bytes())?;
                    n = 0;
                }
            }
            if !mine.is_empty() {
                part.push((dir.to_string(), Json::Obj(mine)));
            }
        }
        if !part.is_empty() {
            f.write_all(format!("\n{}", Json::Obj(part).render()).as_bytes())?;
        }
        f.flush()?;
        fs::rename(&tmp, file)
    })()
}

/// What `rewrite_keeping` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rewrite {
    pub kept: usize,
    pub dropped: usize,
}

/// Rewrites the cache file at `file` a line at a time, keeping only the verdicts of the paths in `found` (the
/// repositories the loop found). The head line is copied as it is; kept verdicts are written `CHUNK` to a line into a
/// temporary file beside it, which then replaces the file. Only one line of the file is in memory at a time. A
/// missing, cut or other-format file is left as it is and gives `None`.
pub fn rewrite_keeping(file: &Path, found: &HashSet<String>) -> Option<Rewrite> {
    rewrite_keeping_by(file, |p| found.contains(p))
}

/// As `rewrite_keeping`, with the keep decided by `keep` for each path, so a caller need not hold the paths themselves
/// (the loop holds one 64-bit hash for each repository it found).
pub fn rewrite_keeping_by(file: &Path, keep: impl Fn(&str) -> bool) -> Option<Rewrite> {
    rewrite_keeping_with(file, keep, &Verdicts::default())
}

/// `rewrite_keeping_by`, and the verdicts in `added` are written too: one that the file already holds is replaced, and
/// the others are written after the kept ones, `CHUNK` to a line. The file is still read a line at a time.
pub fn rewrite_keeping_with(
    file: &Path,
    keep: impl Fn(&str) -> bool,
    added: &Verdicts,
) -> Option<Rewrite> {
    let mut lines = BufReader::new(File::open(file).ok()?).lines();
    let head_line = lines.next()?.ok()?;
    if parse(&head_line)?.get("format")?.as_f64()? != FORMAT {
        return None;
    }
    let tmp = file.with_extension(format!("json.tmp-{}", std::process::id()));
    let done = write_kept(&tmp, &head_line, lines, &keep, added);
    match done {
        Some(r) if fs::rename(&tmp, file).is_ok() => Some(r),
        _ => {
            let _ = fs::remove_file(&tmp);
            None
        }
    }
}

/// Writes verdicts as cache lines of `CHUNK` verdicts each, `{ [parent folder]: { [name]: verdict } }`, as they come: a
/// verdict goes straight to the writer, and only the open line's state (its count and its folder) is kept.
struct Lines<W: Write> {
    out: W,
    in_line: usize,
    dir: Option<String>,
}

impl<W: Write> Lines<W> {
    fn new(out: W) -> Self {
        Lines {
            out,
            in_line: 0,
            dir: None,
        }
    }

    /// Text written as it is (the head line).
    fn raw(&mut self, text: &str) -> std::io::Result<()> {
        self.out.write_all(text.as_bytes())
    }

    fn put(&mut self, dir: &str, name: &str, text: &str) -> std::io::Result<()> {
        if self.in_line == 0 {
            self.out.write_all(b"\n{")?;
        }
        if self.dir.as_deref() != Some(dir) {
            if self.dir.is_some() {
                self.out.write_all(b"},")?;
            }
            write!(self.out, "{}:{{", Json::Str(dir.to_string()).render())?;
            self.dir = Some(dir.to_string());
        } else {
            self.out.write_all(b",")?;
        }
        write!(
            self.out,
            "{}:{}",
            Json::Str(name.to_string()).render(),
            text
        )?;
        self.in_line += 1;
        if self.in_line == CHUNK {
            self.close_line()?;
        }
        Ok(())
    }

    fn close_line(&mut self) -> std::io::Result<()> {
        if self.dir.take().is_some() {
            self.out.write_all(b"}}")?;
        }
        self.in_line = 0;
        Ok(())
    }

    fn finish(&mut self) -> std::io::Result<()> {
        if self.in_line > 0 {
            self.close_line()?;
        }
        self.out.flush()
    }
}

fn write_kept(
    tmp: &Path,
    head_line: &str,
    lines: impl Iterator<Item = std::io::Result<String>>,
    keep: &dyn Fn(&str) -> bool,
    added: &Verdicts,
) -> Option<Rewrite> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = Lines::new(BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(tmp)
            .ok()?,
    ));
    out.raw(head_line).ok()?;
    let (mut kept, mut dropped) = (0usize, 0usize);
    for line in lines {
        // Each verdict is written as its own text the moment it is read: no line of the file is built as a tree and no
        // chunk is held before it is written.
        let line = line.ok()?;
        let mut failed = false;
        json::each_pair(&line, &mut |dir, name, text, _| {
            if failed {
                return;
            }
            let whole = joined(dir, name);
            if added.contains(&whole) {
                // Replaced by the verdict this walk judged.
                return;
            }
            if !keep(&whole) {
                dropped += 1;
                return;
            }
            kept += 1;
            failed = out.put(dir, name, text).is_err();
        })?;
        if failed {
            return None;
        }
    }
    for (path, hit) in added.iter() {
        let (dir, name) = split(path);
        out.put(dir, name, &json_of(hit).render()).ok()?;
        kept += 1;
    }
    out.finish().ok()?;
    Some(Rewrite { kept, dropped })
}
