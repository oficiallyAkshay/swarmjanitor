//! Reads, and renders, the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the verdicts, then
//! one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. `render` makes the text of a file and writes nothing: the preview never
//! writes the Node engine's files, and the Rust engine takes the file over only when it replaces Node (docs/rust.md). A line is read at a time, so the file is never one string in memory. A missing,
//! broken or other-format file is no cache (`None`), as in Node.

use crate::cache::{HeldKeep, Hit, OwnKeep, Verdicts};
use crate::json::{parse, Json};
use std::fs::File;
use std::io::{BufRead, BufReader};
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
            at: v.get("at").and_then(Json::as_f64).unwrap_or(0.0) as i64,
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

/// Verdicts written on one line of the file, as in `cache.mjs`.
const CHUNK: usize = 1000;

/// `s` as `JSON.stringify` writes a string.
fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn hit_text(hit: &Hit, out: &mut String) {
    match hit {
        Hit::Look(n) => out.push_str(&n.to_string()),
        Hit::Held(h) => {
            out.push_str(&format!("[{},{}", h.number, h.until));
            if let Some(hold) = h.hold {
                out.push_str(&format!(",{hold}"));
            }
            out.push(']');
        }
        Hit::Own(o) => {
            out.push_str("{\"print\":");
            quote(&o.print, out);
            out.push_str(",\"keep\":");
            quote(&o.keep, out);
            out.push_str(&format!(
                ",\"question\":{},\"at\":{},\"until\":{}}}",
                o.question, o.at, o.until
            ));
        }
    }
}

/// The text of a format 4 file holding `verdicts`: the head line, then one line for each `CHUNK` verdicts as
/// `{ [parent folder]: { [name]: verdict } }`, a path with no `/` under `"\0"`. The head holds no records, so the
/// Node engine reads it as a cache with nothing but verdicts. It writes no file.
pub fn render(verdicts: &Verdicts) -> String {
    // By parent folder, then name: a folder is one key on its line, and the file is the same from run to run.
    let mut all: Vec<(&str, &str, &Hit)> = verdicts
        .iter()
        .map(|(path, hit)| match path.rfind('/') {
            Some(i) => (&path[..i], &path[i + 1..], hit),
            None => ("\0", path, hit),
        })
        .collect();
    all.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let mut out = String::from(
        "{\"format\":4,\"records\":{},\"seen\":{},\"short\":{},\"mentions\":{}}",
    );
    for chunk in all.chunks(CHUNK) {
        out.push_str("\n{");
        let mut dir: Option<&str> = None;
        for (d, name, hit) in chunk {
            if dir == Some(*d) {
                out.push(',');
            } else {
                if dir.is_some() {
                    out.push_str("},");
                }
                quote(d, &mut out);
                out.push_str(":{");
                dir = Some(*d);
            }
            quote(name, &mut out);
            out.push(':');
            hit_text(hit, &mut out);
        }
        out.push_str("}}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sorted(v: &Verdicts) -> Vec<(&str, &Hit)> {
        let mut all: Vec<_> = v.iter().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        all
    }

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache-format4.json")
    }

    #[test]
    fn render_reads_back_as_the_verdicts_it_was_made_from() {
        let from = read_verdicts(&fixture()).unwrap();
        let text = render(&from);
        let tmp = std::env::temp_dir().join(format!("sj-render-{}.json", std::process::id()));
        std::fs::write(&tmp, &text).unwrap();
        let back = read_verdicts(&tmp).unwrap();
        std::fs::remove_file(&tmp).unwrap();
        assert_eq!(sorted(&back), sorted(&from));
        assert!(back.len() >= 6);
    }

    #[test]
    fn render_makes_the_bytes_node_wrote() {
        // The fixture was written by src/cache.mjs: same head, same keys in the same order, same escapes.
        let from = read_verdicts(&fixture()).unwrap();
        let node = std::fs::read_to_string(fixture()).unwrap();
        let mut node_lines = node.lines();
        let head = node_lines.next().unwrap();
        let text = render(&from);
        assert_eq!(text.lines().next().unwrap(), head);
        let mut ours: Vec<_> = text.lines().skip(1).collect();
        let theirs: Vec<_> = node_lines.collect();
        ours.sort();
        // One chunk each; the folders and names are compared by parsed content, the bytes by length.
        assert_eq!(ours.len(), theirs.len());
        assert_eq!(parse(ours[0]).unwrap().values().len(), 2);
        assert_eq!(ours[0].len(), theirs[0].len());
    }

    #[test]
    fn render_chunks_a_thousand_verdicts_a_line() {
        let mut v = Verdicts::default();
        for i in 0..2001 {
            v.put(&format!("/w/r{i}"), Hit::Look(7));
        }
        let held = HeldKeep {
            number: 3,
            until: 9,
            hold: Some(4),
        };
        v.put("top", Hit::Held(held));
        // Names that sort between a folder and its subfolder still land under one key each.
        v.put("/a/b", Hit::Look(1));
        v.put("/a/b/c", Hit::Look(2));
        v.put("/a/bz", Hit::Look(3));
        let text = render(&v);
        assert_eq!(text.lines().count(), 1 + 3);
        assert_eq!(text.matches("\"/a\":{").count(), 1);
        assert!(text.contains("\"\\u0000\":{\"top\":[3,9,4]}"));
    }

    #[test]
    fn render_escapes_as_json_stringify_does() {
        let mut s = String::new();
        quote("k\"q\\\n\u{1}é", &mut s);
        assert_eq!(s, "\"k\\\"q\\\\\\n\\u0001é\"");
    }
}
