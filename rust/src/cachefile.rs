//! Reads and writes the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the
//! verdicts, then one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. This is the one
//! part of the crate that writes a file, and only `cache.json`, through a temporary file and a rename, so a reader
//! never sees half of it. A line is read at a time, so the file is never one string in memory. A missing, broken or
//! other-format file is no cache (`None`), as in Node.

use crate::cache::{HeldKeep, Hit, LookKeep, OwnKeep, Verdicts};
use crate::json::{parse, Json};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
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
    for line in lines {
        let Json::Obj(dirs) = parse(&line.ok()?)? else {
            return None;
        };
        for (dir, names) in dirs {
            let Json::Obj(names) = names else {
                return None;
            };
            for (name, v) in names {
                if let Some(hit) = hit_of(&v) {
                    out.put(&joined(&dir, &name), hit);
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
const CHUNK: usize = 1000;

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

/// Opens a format 4 cache file and gives its first line (without `format`) and the lines of verdicts still to read.
fn open_lines(file: &Path) -> Option<(Vec<(String, Json)>, std::io::Lines<BufReader<File>>)> {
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
    Some((head, lines))
}

/// The verdicts of the cache file at `file` for the paths in `keep` only. One line is held at a time, so the memory
/// is one chunk and the kept verdicts, never the whole file.
pub fn read_verdicts_of(file: &Path, keep: &HashSet<String>) -> Option<Verdicts> {
    let (_, lines) = open_lines(file)?;
    let mut out = Verdicts::default();
    for line in lines {
        let Json::Obj(dirs) = parse(&line.ok()?)? else {
            return None;
        };
        for (dir, names) in dirs {
            let Json::Obj(names) = names else {
                return None;
            };
            for (name, v) in names {
                let path = joined(&dir, &name);
                if keep.contains(&path) {
                    if let Some(hit) = hit_of(&v) {
                        out.put(&path, hit);
                    }
                }
            }
        }
    }
    Some(out)
}

/// Rewrites the cache file at `file` without the verdicts of paths outside `keep`, a line at a time: the first line
/// is copied as it was, each line of verdicts is filtered and written at once, into a temporary file and then a
/// rename. Gives how many verdicts stay. A missing, broken or other-format file is left as it is (`None`), and so is
/// the file when a write fails.
pub fn rewrite_cache(file: &Path, keep: &HashSet<String>) -> Option<usize> {
    let (head, lines) = open_lines(file)?;
    let tmp = file.with_file_name(format!("cache.json.tmp-{}", std::process::id()));
    let result = (|| -> Option<usize> {
        let mut first = vec![("format".to_string(), Json::Num(FORMAT))];
        first.extend(head);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .ok()?;
        f.write_all(Json::Obj(first).render().as_bytes()).ok()?;
        let mut kept = 0;
        for line in lines {
            let Json::Obj(dirs) = parse(&line.ok()?)? else {
                return None;
            };
            let mut part: Vec<(String, Json)> = Vec::new();
            for (dir, names) in dirs {
                let Json::Obj(names) = names else {
                    return None;
                };
                let mine: Vec<(String, Json)> = names
                    .into_iter()
                    .filter(|(name, _)| keep.contains(&joined(&dir, name)))
                    .collect();
                kept += mine.len();
                if !mine.is_empty() {
                    part.push((dir, Json::Obj(mine)));
                }
            }
            if !part.is_empty() {
                f.write_all(format!("\n{}", Json::Obj(part).render()).as_bytes())
                    .ok()?;
            }
        }
        f.flush().ok()?;
        fs::rename(&tmp, file).ok()?;
        Some(kept)
    })();
    if result.is_none() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
