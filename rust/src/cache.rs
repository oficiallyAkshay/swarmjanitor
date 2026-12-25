//! The Node engine's `cache.json` (format 4), written and read from Rust with no dependency: the first line is one
//! JSON object of everything but the verdicts (`format` first), then one line for each 1,000 verdicts, each
//! `{ [parent folder]: { [name]: verdict } }`. See `src/cache.mjs`. A missing, cut or other-format file reads as no
//! cache (`None`), as in Node: the walk then looks again. This is the only part allowed to write a file, and only the
//! cache file (`tests/no_harm.rs` pins both).
//!
//! The look keeps (`keeps`, Node `src/slow.mjs`) are read with the walk's look: a verdict that is a number names
//! an entry of `keeps`, and the entry answers only under the look it was found under and for the rule that asked.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

/// The cache format this part reads and writes; the same number as `FORMAT` in `src/cache.mjs`.
pub const FORMAT: i64 = 4;
/// The file name in the settings folder.
pub const FILE_NAME: &str = "cache.json";
/// Verdicts in one line of the file.
pub const CHUNK: usize = 1000;

/// A JSON value. A number keeps its text, so an id or a time is written back as it was read.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) => n.parse::<i64>().ok().or_else(|| {
                n.parse::<f64>()
                    .ok()
                    .filter(|f| f.fract() == 0.0)
                    .map(|f| f as i64)
            }),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The value as JSON text.
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.render_into(&mut out);
        out
    }

    fn render_into(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => out.push_str(n),
            Json::Str(s) => render_str(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.render_into(out);
                }
                out.push(']');
            }
            Json::Obj(items) => {
                out.push('{');
                for (i, (k, v)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    render_str(k, out);
                    out.push(':');
                    v.render_into(out);
                }
                out.push('}');
            }
        }
    }
}

fn render_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parses one JSON value; `None` for anything that is not exactly one value.
pub fn parse(text: &str) -> Option<Json> {
    let mut p = Parser {
        b: text.as_bytes(),
        i: 0,
    };
    let v = p.value(0)?;
    p.space();
    (p.i == p.b.len()).then_some(v)
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

// A cache nests four levels; a deeper file is not ours.
const MAX_DEPTH: usize = 64;

impl Parser<'_> {
    fn space(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        self.space();
        (self.b.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    fn word(&mut self, w: &str, v: Json) -> Option<Json> {
        self.b[self.i..]
            .starts_with(w.as_bytes())
            .then(|| self.i += w.len())
            .map(|_| v)
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match *self.b.get(self.i)? {
            b'n' => self.word("null", Json::Null),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.space();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Json::Arr(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut items = Vec::new();
                self.space();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Json::Obj(items));
                }
                loop {
                    self.space();
                    let k = self.string()?;
                    self.eat(b':')?;
                    items.push((k, self.value(depth + 1)?));
                    self.space();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Json::Obj(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let from = self.i;
                while self.i < self.b.len()
                    && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                let n = std::str::from_utf8(&self.b[from..self.i]).ok()?;
                n.parse::<f64>().ok()?;
                Some(Json::Num(n.to_string()))
            }
            _ => None,
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let s = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(s, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                // A pair of escapes makes one character.
                                if self.b.get(self.i..self.i + 2) != Some(&b"\\u"[..]) {
                                    return None;
                                }
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return None;
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            char::from_u32(code)?
                        }
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c => out.push(c),
            }
        }
    }
}

/// One look keep: the verdict a look decided, and the look and rule it holds for.
#[derive(Debug, Clone, PartialEq)]
pub struct Keep {
    pub look: String,
    pub rule: Option<String>,
    pub verdict: Json,
    /// Found while space was low.
    pub low: bool,
}

/// The cache: its first line (without `format`, which is always written first) and the verdicts by parent folder.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cache {
    pub head: Vec<(String, Json)>,
    pub verdicts: BTreeMap<String, BTreeMap<String, Json>>,
}

impl Cache {
    /// A value of the first line, such as `walkedAt` or `keeps`.
    pub fn field(&self, key: &str) -> Option<&Json> {
        self.head.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The verdict of one path, split at its last `/` as Node does.
    pub fn verdict(&self, path: &str) -> Option<&Json> {
        let (dir, name) = match path.rfind('/') {
            Some(i) => (&path[..i], &path[i + 1..]),
            None => ("\0", path),
        };
        self.verdicts.get(dir)?.get(name)
    }

    /// The look keeps (`keeps` of the first line); an entry that is not whole is left out, keeping its number's place
    /// as `None` so every other number still names its own entry.
    pub fn keeps(&self) -> Vec<Option<Keep>> {
        let Some(Json::Arr(list)) = self.field("keeps") else {
            return Vec::new();
        };
        list.iter()
            .map(|k| {
                Some(Keep {
                    look: k.get("look")?.as_str()?.to_string(),
                    rule: match k.get("rule") {
                        Some(Json::Str(s)) => Some(s.clone()),
                        _ => None,
                    },
                    verdict: k.get("verdict")?.clone(),
                    low: k.get("low").and_then(Json::as_bool).unwrap_or(false),
                })
            })
            .collect()
    }

    /// The verdict a cached look keep gives, as `of` of `lookKeeps` in `src/slow.mjs`. `cached` is the item's cached
    /// value: a number, or `[number, until_ms, hold?]` for a keep held for a while. It answers only under `look`, for
    /// `rule`, and a held one only before its `until`. When space is `low` a keep found with room is asked again
    /// (`None`): that only costs a look, and never keeps what Node would let go.
    pub fn look_keep<'a>(
        keeps: &'a [Option<Keep>],
        cached: &Json,
        rule: Option<&str>,
        look: &str,
        now_ms: i64,
        low: bool,
    ) -> Option<&'a Json> {
        let number = match cached {
            Json::Arr(held) => {
                if held.get(1)?.as_i64()? <= now_ms {
                    return None;
                }
                held.first()?.as_i64()?
            }
            n => n.as_i64()?,
        };
        let k = keeps.get(usize::try_from(number).ok()?)?.as_ref()?;
        if k.look != look || k.rule.as_deref() != rule || (low && !k.low) {
            return None;
        }
        Some(&k.verdict)
    }
}

/// Reads `cache.json` in `dir`. `None` when it is missing, cut, not format 4 or not one of ours.
pub fn read(dir: &Path) -> Option<Cache> {
    let mut lines = BufReader::new(File::open(dir.join(FILE_NAME)).ok()?).lines();
    let Json::Obj(mut head) = parse(&lines.next()?.ok()?)? else {
        return None;
    };
    if head.first().map(|(k, v)| (k.as_str(), v.as_i64())) != Some(("format", Some(FORMAT))) {
        return None;
    }
    head.remove(0);
    let mut verdicts: BTreeMap<String, BTreeMap<String, Json>> = BTreeMap::new();
    for line in lines {
        let line = line.ok()?;
        if line.is_empty() {
            continue;
        }
        let Json::Obj(dirs) = parse(&line)? else {
            return None;
        };
        for (parent, names) in dirs {
            let Json::Obj(names) = names else {
                return None;
            };
            verdicts.entry(parent).or_default().extend(names);
        }
    }
    Some(Cache { head, verdicts })
}

/// Writes `cache.json` in `dir` the way Node does: a temporary file, then a rename, so a reader never sees half of it.
pub fn write(dir: &Path, cache: &Cache) -> std::io::Result<()> {
    let tmp = dir.join(format!("{FILE_NAME}.tmp-{}", std::process::id()));
    let mut first = vec![("format".to_string(), Json::Num(FORMAT.to_string()))];
    first.extend(cache.head.iter().filter(|(k, _)| k != "format").cloned());
    (|| {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        f.write_all(Json::Obj(first).render().as_bytes())?;
        let mut part: Vec<(String, Json)> = Vec::new();
        let mut n = 0;
        for (parent, names) in &cache.verdicts {
            let mut mine: Vec<(String, Json)> = Vec::new();
            for (name, v) in names {
                mine.push((name.clone(), v.clone()));
                n += 1;
                if n == CHUNK {
                    part.push((parent.clone(), Json::Obj(std::mem::take(&mut mine))));
                    f.write_all(format!("\n{}", Json::Obj(std::mem::take(&mut part)).render()).as_bytes())?;
                    n = 0;
                }
            }
            if !mine.is_empty() {
                part.push((parent.clone(), Json::Obj(mine)));
            }
        }
        if !part.is_empty() {
            f.write_all(format!("\n{}", Json::Obj(part).render()).as_bytes())?;
        }
        f.flush()?;
        std::fs::rename(&tmp, dir.join(FILE_NAME))
    })()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-cache-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    fn sample() -> Cache {
        let mut c = Cache::default();
        c.head.push((
            "keeps".into(),
            parse(r#"[{"look":"L1","rule":"temp","verdict":{"keep":"session records unreadable"}},{"look":"L2","rule":null,"verdict":{"keep":"x"},"low":true}]"#).unwrap(),
        ));
        c.head.push(("walkedAt".into(), Json::Num("1790000000000".into())));
        let mut tmp = BTreeMap::new();
        tmp.insert("a b".to_string(), Json::Num("0".into()));
        tmp.insert("q\"\n".to_string(), parse(r#"{"keep":"é"}"#).unwrap());
        c.verdicts.insert("/tmp".into(), tmp);
        c.verdicts.insert("\0".into(), BTreeMap::from([("top".to_string(), Json::Num("1".into()))]));
        c
    }

    #[test]
    fn json_round_trips_text_numbers_and_escapes() {
        let text = r#"{"a":[1,-2.5e3,true,false,null,"xé😀\n"],"b":{}}"#;
        let v = parse(text).unwrap();
        assert_eq!(parse(&v.render()).unwrap(), v);
        assert_eq!(v.get("a"), parse(r#"[1,-2.5e3,true,false,null,"xé😀\n"]"#).as_ref());
        for bad in ["", "{", "[1,]", r#"{"a" 1}"#, "1 2", r#""\x""#, "nul"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_cache_written_here_reads_back_whole_and_starts_with_its_format() {
        let d = dir("round");
        let c = sample();
        write(&d, &c).unwrap();
        let text = std::fs::read_to_string(d.join(FILE_NAME)).unwrap();
        assert!(text.starts_with("{\"format\":4,"), "{text}");
        assert_eq!(read(&d).unwrap(), c);
        assert_eq!(c.verdict("/tmp/a b"), Some(&Json::Num("0".into())));
        assert_eq!(c.verdict("top"), Some(&Json::Num("1".into())));
        assert_eq!(c.verdict("/tmp/none"), None);
        let leftover: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().collect();
        assert_eq!(leftover.len(), 1, "only cache.json is left");
    }

    #[test]
    fn a_file_in_the_shape_node_writes_is_read() {
        let d = dir("node");
        let node = "{\"format\":4,\"records\":{},\"keeps\":[{\"look\":\"L1\",\"rule\":null,\"verdict\":{\"keep\":\"k\"}}],\"walkedAt\":5}\n{\"/x\":{\"a\":0,\"b\":[0,99,10]}}\n{\"/x\":{\"c\":0},\"/y\":{\"d\":0}}";
        std::fs::write(d.join(FILE_NAME), node).unwrap();
        let c = read(&d).unwrap();
        assert_eq!(c.field("walkedAt").unwrap().as_i64(), Some(5));
        assert_eq!(c.verdicts["/x"].len(), 3);
        assert_eq!(c.verdicts["/y"].len(), 1);
    }

    #[test]
    fn many_verdicts_are_written_a_chunk_to_a_line() {
        let d = dir("chunks");
        let mut c = Cache::default();
        let names: BTreeMap<String, Json> = (0..2500).map(|i| (format!("n{i}"), Json::Num("0".into()))).collect();
        c.verdicts.insert("/big".into(), names);
        write(&d, &c).unwrap();
        let text = std::fs::read_to_string(d.join(FILE_NAME)).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert_eq!(read(&d).unwrap(), c);
    }

    #[test]
    fn a_missing_cut_or_other_format_file_is_no_cache() {
        let d = dir("bad");
        assert_eq!(read(&d), None);
        for text in ["", "{\"format\":3,\"verdicts\":{}}", "{\"format\":4,\"a\"", "{\"records\":{},\"format\":4}", "{\"format\":4}\n{\"/x\":[]}"] {
            std::fs::write(d.join(FILE_NAME), text).unwrap();
            assert_eq!(read(&d), None, "{text}");
        }
    }

    #[test]
    fn a_look_keep_answers_only_under_its_look_and_rule_and_while_held() {
        let c = sample();
        let keeps = c.keeps();
        assert_eq!(keeps.len(), 2);
        let n0 = Json::Num("0".into());
        let held = parse("[0,2000]").unwrap();
        let ask = |cached: &Json, rule, look, now, low| Cache::look_keep(&keeps, cached, rule, look, now, low).is_some();
        assert!(ask(&n0, Some("temp"), "L1", 1000, false));
        assert!(!ask(&n0, Some("temp"), "L9", 1000, false), "another look");
        assert!(!ask(&n0, Some("other"), "L1", 1000, false), "another rule");
        assert!(!ask(&n0, None, "L1", 1000, false), "no rule is not the rule");
        assert!(ask(&held, Some("temp"), "L1", 1999, false));
        assert!(!ask(&held, Some("temp"), "L1", 2000, false), "held until its time");
        assert!(!ask(&n0, Some("temp"), "L1", 1000, true), "found with room, space is low");
        assert!(ask(&Json::Num("1".into()), None, "L2", 0, true), "found under low space");
        assert!(!ask(&Json::Num("7".into()), None, "L1", 0, false), "no such entry");
        assert!(!ask(&Json::Str("x".into()), None, "L1", 0, false), "an own verdict is no number");
    }

    #[test]
    fn an_entry_that_is_not_whole_keeps_its_number_empty() {
        let mut c = Cache::default();
        c.head.push(("keeps".into(), parse(r#"[{"rule":null},{"look":"L","verdict":1}]"#).unwrap()));
        let keeps = c.keeps();
        assert_eq!(keeps[0], None);
        assert_eq!(keeps[1].as_ref().unwrap().look, "L");
    }
}
