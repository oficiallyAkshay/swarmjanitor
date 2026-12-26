//! The log writer: one JSON line each, on the writer given (standard output in the binary), as the Node engine
//! does. Hand-written: no `serde`.

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

/// One field value.
pub enum Value<'a> {
    Str(&'a str),
    Int(i64),
    Bool(bool),
}

/// Writes `s` as a JSON string, quotes included.
pub fn json_string(s: &str, out: &mut String) {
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

/// An ISO 8601 UTC time with milliseconds, from milliseconds since the epoch.
pub fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let milli = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{milli:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The line for `fields` at time `at_ms`, with its newline.
pub fn line_at(at_ms: i64, fields: &[(&str, Value)]) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    for (key, value) in fields {
        out.push(',');
        json_string(key, &mut out);
        out.push(':');
        match value {
            Value::Str(s) => json_string(s, &mut out),
            Value::Int(n) => out.push_str(&n.to_string()),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        }
    }
    out.push_str("}\n");
    out
}

/// One JSON object under construction: the fields of a log line, in the order they are added.
#[derive(Default)]
pub struct Obj {
    body: String,
}

impl Obj {
    pub fn new() -> Self {
        Obj::default()
    }

    fn key(&mut self, key: &str) {
        if !self.body.is_empty() {
            self.body.push(',');
        }
        json_string(key, &mut self.body);
        self.body.push(':');
    }

    pub fn str(mut self, key: &str, v: &str) -> Self {
        self.key(key);
        json_string(v, &mut self.body);
        self
    }

    /// A string, or `null`.
    pub fn opt_str(mut self, key: &str, v: Option<&str>) -> Self {
        match v {
            Some(v) => return self.str(key, v),
            None => {
                self.key(key);
                self.body.push_str("null");
            }
        }
        self
    }

    pub fn int(mut self, key: &str, v: i64) -> Self {
        self.key(key);
        self.body.push_str(&v.to_string());
        self
    }

    /// A number, or `null`: a whole number prints without a point, as JSON from Node does.
    pub fn opt_num(mut self, key: &str, v: Option<f64>) -> Self {
        self.key(key);
        match v {
            Some(v) if v.is_finite() => self.body.push_str(&v.to_string()),
            _ => self.body.push_str("null"),
        }
        self
    }

    /// A value already in JSON form (an object or an array).
    pub fn raw(mut self, key: &str, json: &str) -> Self {
        self.key(key);
        self.body.push_str(json);
        self
    }

    pub fn strs(self, key: &str, list: &[String]) -> Self {
        let mut out = String::from("[");
        for (i, s) in list.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            json_string(s, &mut out);
        }
        out.push(']');
        self.raw(key, &out)
    }

    /// The object, braces included.
    pub fn build(self) -> String {
        format!("{{{}}}", self.body)
    }
}

pub struct Log<W: Write> {
    out: W,
}

impl<W: Write> Log<W> {
    pub fn new(out: W) -> Self {
        Log { out }
    }

    /// Writes one line. A write that fails is dropped: the log must never stop the engine.
    pub fn write(&mut self, fields: &[(&str, Value)]) {
        let _ = self.out.write_all(line_at(now_ms(), fields).as_bytes());
        let _ = self.out.flush();
    }

    /// Writes one line whose fields are `object` (a JSON object, from `Obj::build`), with the time first.
    pub fn write_object(&mut self, object: &str) {
        let mut line = String::from("{\"at\":");
        json_string(&iso(now_ms()), &mut line);
        if object.len() > 2 {
            line.push(',');
        }
        line.push_str(&object[1..]);
        line.push('\n');
        let _ = self.out.write_all(line.as_bytes());
        let _ = self.out.flush();
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_gives_the_known_dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_798_156_800_123), "2026-12-25T00:00:00.123Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn a_line_is_one_json_object_with_escapes() {
        let line = line_at(
            0,
            &[
                ("a", Value::Str("q\"\\\n\u{1}")),
                ("n", Value::Int(-3)),
                ("b", Value::Bool(true)),
            ],
        );
        assert_eq!(line, "{\"at\":\"1970-01-01T00:00:00.000Z\",\"a\":\"q\\\"\\\\\\n\\u0001\",\"n\":-3,\"b\":true}\n");
    }

    #[test]
    fn an_object_keeps_its_order_and_prints_numbers_as_json_from_node_does() {
        let o = Obj::new()
            .str("a", "x")
            .opt_str("b", None)
            .opt_num("c", Some(95.0))
            .opt_num("d", Some(12.5))
            .opt_num("e", None)
            .int("f", -1)
            .strs("g", &["p".to_string(), "q\"".to_string()])
            .build();
        assert_eq!(o, "{\"a\":\"x\",\"b\":null,\"c\":95,\"d\":12.5,\"e\":null,\"f\":-1,\"g\":[\"p\",\"q\\\"\"]}");
        let mut log = Log::new(Vec::new());
        log.write_object(&o);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(
            text.starts_with("{\"at\":\"")
                && text.contains("\",\"a\":\"x\"")
                && text.ends_with("}\n")
        );
    }

    #[test]
    fn the_writer_writes_one_line_each() {
        let mut log = Log::new(Vec::new());
        log.write(&[("x", Value::Int(1))]);
        log.write(&[("x", Value::Int(2))]);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
    }
}
