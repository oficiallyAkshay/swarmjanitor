//! Reads the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the verdicts, then
//! one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. Read only: the preview never
//! writes the Node engine's files. A line is read at a time, so the file is never one string in memory. A missing,
//! broken or other-format file is no cache (`None`), as in Node.

use crate::cache::{HeldKeep, Hit, OwnKeep, Verdicts};
use crate::json::{parse, Json};
use std::collections::HashSet;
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
        Json::Obj(_) => Some(Hit::Own(OwnKeep {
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
    let mut lines = BufReader::new(File::open(file).ok()?).lines();
    let head = parse(&lines.next()?.ok()?)?;
    if head.get("format")?.as_f64()? != FORMAT {
        return None;
    }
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
    Some(out)
}

/// Verdicts written on one line of the file, as `CHUNK` in `cache.mjs`.
pub const CHUNK: usize = 1000;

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
    let mut lines = BufReader::new(File::open(file).ok()?).lines();
    let head_line = lines.next()?.ok()?;
    if parse(&head_line)?.get("format")?.as_f64()? != FORMAT {
        return None;
    }
    let tmp = file.with_extension(format!("json.tmp-{}", std::process::id()));
    let done = write_kept(&tmp, &head_line, lines, found);
    match done {
        Some(r) if fs::rename(&tmp, file).is_ok() => Some(r),
        _ => {
            let _ = fs::remove_file(&tmp);
            None
        }
    }
}

fn write_kept(
    tmp: &Path,
    head_line: &str,
    lines: impl Iterator<Item = std::io::Result<String>>,
    found: &HashSet<String>,
) -> Option<Rewrite> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut out = BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(tmp)
            .ok()?,
    );
    out.write_all(head_line.as_bytes()).ok()?;
    let mut part: Vec<(String, Vec<(String, Json)>)> = Vec::new();
    let (mut n, mut kept, mut dropped) = (0usize, 0usize, 0usize);
    let mut flush = |part: &mut Vec<(String, Vec<(String, Json)>)>, n: &mut usize| -> Option<()> {
        if *n > 0 {
            let obj = Json::Obj(
                part.drain(..)
                    .map(|(d, names)| (d, Json::Obj(names)))
                    .collect(),
            );
            let mut text = String::from("\n");
            obj.write(&mut text);
            out.write_all(text.as_bytes()).ok()?;
        }
        *n = 0;
        Some(())
    };
    for line in lines {
        let Json::Obj(dirs) = parse(&line.ok()?)? else {
            return None;
        };
        for (dir, names) in dirs {
            let Json::Obj(names) = names else {
                return None;
            };
            for (name, v) in names {
                if !found.contains(&joined(&dir, &name)) {
                    dropped += 1;
                    continue;
                }
                match part.last_mut() {
                    Some((d, ns)) if *d == dir => ns.push((name, v)),
                    _ => part.push((dir.clone(), vec![(name, v)])),
                }
                kept += 1;
                n += 1;
                if n == CHUNK {
                    flush(&mut part, &mut n)?;
                }
            }
        }
    }
    flush(&mut part, &mut n)?;
    out.flush().ok()?;
    Some(Rewrite { kept, dropped })
}
