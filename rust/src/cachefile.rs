//! Reads and writes the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the
//! verdicts, then one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. A line is read at a
//! time, so the file is never one string in memory. A missing, broken or other-format file is no cache (`None`), as in
//! Node. `write_verdicts` is called only by the `cachecheck` trial program: the engine loop never writes the file.

use crate::cache::{HeldKeep, Hit, OwnKeep, Verdicts};
use crate::json::{parse, Json};
use crate::log::json_string;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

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
    read_verdicts_where(file, |_| true)
}

/// As `read_verdicts`, and keeps only the verdicts whose path `wanted` accepts, so a chunk is parsed and then let go:
/// the peak is one chunk and the verdicts wanted, never the whole cache (90,000 verdicts held 28.7 MB).
pub fn read_verdicts_where(file: &Path, wanted: impl Fn(&str) -> bool) -> Option<Verdicts> {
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
                let path = joined(&dir, &name);
                if wanted(&path) {
                    if let Some(hit) = hit_of(&v) {
                        out.put(&path, hit);
                    }
                }
            }
        }
    }
    Some(out)
}

/// Verdicts written on one line, as `CHUNK` of `cache.mjs`.
const CHUNK: usize = 1000;

/// The first line of a file with nothing else in it, as `empty()` of `cache.mjs` writes it.
const EMPTY_HEAD: &str = r#"{"format":4,"records":{},"seen":{},"short":{},"mentions":{}}"#;

/// A path as its parent folder and name; a path with no `/` has the parent `"\0"`, as `split` of `cache.mjs`.
fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("\0", path),
    }
}

fn hit_json(hit: &Hit, out: &mut String) {
    match hit {
        Hit::Look(n) => out.push_str(&n.to_string()),
        Hit::Held(h) => match h.hold {
            Some(hold) => out.push_str(&format!("[{},{},{}]", h.number, h.until, hold)),
            None => out.push_str(&format!("[{},{}]", h.number, h.until)),
        },
        Hit::Own(o) => {
            out.push_str("{\"print\":");
            json_string(&o.print, out);
            out.push_str(",\"keep\":");
            json_string(&o.keep, out);
            // `at` (when the keep was made) is not held here; Node reads only `until` back.
            out.push_str(&format!(
                ",\"question\":{},\"at\":0,\"until\":{}}}",
                o.question, o.until
            ));
        }
    }
}

/// The first line of `file` when it is a format 4 cache (what Node keeps there is not ours to drop).
fn format4_head(file: &Path) -> Option<String> {
    let mut line = String::new();
    BufReader::new(File::open(file).ok()?)
        .read_line(&mut line)
        .ok()?;
    let line = line.trim_end_matches('\n');
    let h = parse(line)?;
    (h.get("format").and_then(Json::as_f64) == Some(FORMAT)).then(|| line.to_string())
}

/// The head of `file` when it is a format 4 cache, else an empty head.
fn head_of(file: &Path) -> String {
    format4_head(file).unwrap_or_else(|| EMPTY_HEAD.to_string())
}

/// One line of verdicts, a newline first; empty for no verdicts.
fn chunk_line(part: &BTreeMap<&str, Vec<(&str, &Hit)>>) -> String {
    if part.is_empty() {
        return String::new();
    }
    let mut line = String::from("\n{");
    for (i, (dir, names)) in part.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        json_string(dir, &mut line);
        line.push_str(":{");
        for (j, (name, hit)) in names.iter().enumerate() {
            if j > 0 {
                line.push(',');
            }
            json_string(name, &mut line);
            line.push(':');
            hit_json(hit, &mut line);
        }
        line.push('}');
    }
    line.push('}');
    line
}

/// Writes `verdicts` as a format 4 file at `file`, through a temporary file beside it and a rename, as `save` of
/// `cache.mjs` does. The head line of a format 4 file already there is kept as it is. Paths are in order, so the same
/// verdicts give the same bytes.
pub fn write_verdicts(file: &Path, verdicts: &Verdicts) -> std::io::Result<()> {
    let mut tmp = PathBuf::from(file);
    tmp.as_mut_os_string()
        .push(format!(".tmp-{}", std::process::id()));
    let mut out = BufWriter::new(File::create(&tmp)?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    out.write_all(head_of(file).as_bytes())?;
    let mut sorted: Vec<(&String, &Hit)> = verdicts.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut part: BTreeMap<&str, Vec<(&str, &Hit)>> = BTreeMap::new();
    let mut n = 0;
    let flush = |part: &mut BTreeMap<&str, Vec<(&str, &Hit)>>, out: &mut BufWriter<File>| {
        let line = chunk_line(part);
        part.clear();
        out.write_all(line.as_bytes())
    };
    for (path, hit) in sorted {
        let (dir, name) = split(path);
        part.entry(dir).or_default().push((name, hit));
        n += 1;
        if n == CHUNK {
            flush(&mut part, &mut out)?;
            n = 0;
        }
    }
    flush(&mut part, &mut out)?;
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, file)
}

/// Changes to a cache file: a path with `Some(hit)` is put (replacing a verdict or added), a path with `None` is dropped.
pub type Changes = HashMap<String, Option<Hit>>;

/// Applies `changes` to the format 4 cache at `file` one chunk at a time: a line is read, its verdicts changed and
/// written to a temporary file, then the next line is read, so the peak is one chunk and `changes`, never the whole
/// cache. A path not found in the file is added after the last chunk. A missing, broken or other-format file is an
/// empty cache. Chunks need no order; Node reads any. The temporary file is renamed over `file` at the end, so a
/// reader sees the old file or the new one.
pub fn rewrite_verdicts(file: &Path, changes: &Changes) -> std::io::Result<()> {
    let mut tmp = PathBuf::from(file);
    tmp.as_mut_os_string()
        .push(format!(".tmp-{}", std::process::id()));
    let mut out = BufWriter::new(File::create(&tmp)?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    // A failed write leaves the temporary file, as `write_verdicts` does: no source file here removes a file.
    rewrite_into(file, changes, &mut out)?;
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, file)
}

fn rewrite_into(file: &Path, changes: &Changes, out: &mut BufWriter<File>) -> std::io::Result<()> {
    let head = format4_head(file);
    out.write_all(head.as_deref().unwrap_or(EMPTY_HEAD).as_bytes())?;
    let mut done: HashSet<String> = HashSet::new();
    // Only a format 4 file has chunks to carry over.
    if head.is_some() {
        if let Ok(f) = File::open(file) {
            for line in BufReader::new(f).lines().skip(1) {
                let Some(Json::Obj(dirs)) = parse(&line?) else {
                    break;
                };
                let mut kept: Vec<(String, Hit)> = Vec::new();
                for (dir, names) in dirs {
                    let Json::Obj(names) = names else { continue };
                    for (name, v) in names {
                        let path = joined(&dir, &name);
                        match changes.get(path.as_str()) {
                            Some(Some(hit)) => {
                                done.insert(path.clone());
                                kept.push((path, hit.clone()));
                            }
                            Some(None) => {
                                done.insert(path);
                            }
                            None => {
                                if let Some(hit) = hit_of(&v) {
                                    kept.push((path, hit));
                                }
                            }
                        }
                    }
                }
                write_chunk(&kept, out)?;
            }
        }
    }
    let mut added: Vec<(String, Hit)> = changes
        .iter()
        .filter(|(k, _)| !done.contains(*k))
        .filter_map(|(k, v)| v.clone().map(|h| (k.clone(), h)))
        .collect();
    added.sort_by(|a, b| a.0.cmp(&b.0));
    for chunk in added.chunks(CHUNK) {
        write_chunk(chunk, out)?;
    }
    Ok(())
}

fn write_chunk(items: &[(String, Hit)], out: &mut BufWriter<File>) -> std::io::Result<()> {
    let mut sorted: Vec<&(String, Hit)> = items.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for piece in sorted.chunks(CHUNK) {
        let mut part: BTreeMap<&str, Vec<(&str, &Hit)>> = BTreeMap::new();
        for (path, hit) in piece.iter().map(|x| (&x.0, &x.1)) {
            let (dir, name) = split(path);
            part.entry(dir).or_default().push((name, hit));
        }
        out.write_all(chunk_line(&part).as_bytes())?;
    }
    Ok(())
}
