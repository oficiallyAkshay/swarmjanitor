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
    fn the_writer_writes_one_line_each() {
        let mut log = Log::new(Vec::new());
        log.write(&[("x", Value::Int(1))]);
        log.write(&[("x", Value::Int(2))]);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
    }
}
