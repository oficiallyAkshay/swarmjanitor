//! Reads and writes the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the
//! verdicts, then one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. A line is read at a
//! time, so the file is never one string in memory. A missing, broken or other-format file is no cache (`None`), as in
//! Node. `write_verdicts` is called only by the `cachecheck` trial program: the engine loop never writes the file.

use crate::cache::{HeldKeep, Hit, OwnKeep, Verdicts};
use crate::json::{parse, Json};
use crate::log::json_string;
use std::collections::BTreeMap;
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

/// The first line of `file` when it is a format 4 cache (what Node keeps there is not ours to drop), else an empty head.
fn head_of(file: &Path) -> String {
    let Ok(f) = File::open(file) else {
        return EMPTY_HEAD.to_string();
    };
    let mut line = String::new();
    let ok = BufReader::new(f).read_line(&mut line).is_ok();
    let line = line.trim_end_matches('\n');
    match parse(line) {
        Some(h) if ok && h.get("format").and_then(Json::as_f64) == Some(FORMAT) => line.to_string(),
        _ => EMPTY_HEAD.to_string(),
    }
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
        if part.is_empty() {
            return std::io::Result::Ok(());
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
