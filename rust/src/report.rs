//! `rust-report.json`: what the Rust preview says about itself each turn, so the two engines can be compared side by
//! side with the programs each one starts. One small JSON object, rewritten each turn in the settings folder. It is
//! the one file the preview writes besides its lock, and it holds numbers only, no path or name.
//!
//! Fields: `footprintBytes` and `peakFootprintBytes` (physical footprint, `docs/rust.md` "How to measure"; on a system
//! with no `proc_pid_rusage` the peak resident size stands in and `footprintSource` says `rss`), `cpuMs` (user plus
//! system time of this process), `programsStarted` (programs this process started; the preview starts none),
//! `acts` (processes ended or folders removed; the preview does neither, so it stays 0), `differs` (walk candidates the
//! Node engine's cache held a verdict for and the walk could not reproduce) and `overBar` (peak footprint above the
//! 5 MB bar).

use crate::consts::{MEMORY_BAR_BYTES, VERSION};
use crate::log::{iso, json_string};
use std::io::Write;
use std::path::Path;

/// What the preview has counted so far.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub turns: u64,
    pub programs_started: u64,
    pub acts: u64,
    pub differs: u64,
    pub candidates: u64,
    pub asked: u64,
}

/// What the kernel says about this process at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub footprint: u64,
    pub peak: u64,
    pub from_footprint: bool,
    pub cpu_ms: f64,
}

impl Reading {
    /// Reads this process now: the footprint on a Mac, the peak resident size anywhere else.
    pub fn take() -> Reading {
        let cpu_ms = crate::cpu_ms();
        match crate::footprint_bytes() {
            Some((footprint, peak)) => Reading {
                footprint,
                peak: peak.max(footprint),
                from_footprint: true,
                cpu_ms,
            },
            None => {
                let rss = crate::peak_rss_bytes().max(0) as u64;
                Reading {
                    footprint: rss,
                    peak: rss,
                    from_footprint: false,
                    cpu_ms,
                }
            }
        }
    }
}

impl Report {
    /// The report text for `reading` at `at_ms`, one line with its newline.
    pub fn render(&self, at_ms: i64, r: &Reading) -> String {
        let mut out = String::from("{\"at\":");
        json_string(&iso(at_ms), &mut out);
        out.push_str(",\"engine\":\"rust\",\"version\":");
        json_string(VERSION, &mut out);
        out.push_str(",\"footprintSource\":");
        json_string(if r.from_footprint { "footprint" } else { "rss" }, &mut out);
        out.push_str(&format!(
            ",\"turns\":{},\"footprintBytes\":{},\"peakFootprintBytes\":{},\"cpuMs\":{:.1},\"programsStarted\":{},\"acts\":{},\"differs\":{},\"candidates\":{},\"asked\":{},\"overBar\":{}}}\n",
            self.turns,
            r.footprint,
            r.peak,
            r.cpu_ms,
            self.programs_started,
            self.acts,
            self.differs,
            self.candidates,
            self.asked,
            r.peak > MEMORY_BAR_BYTES
        ));
        out
    }

    /// Rewrites `file` with the report. A failed write is dropped: the report must never stop the engine.
    pub fn write(&self, file: &Path, at_ms: i64) {
        let text = self.render(at_ms, &Reading::take());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(file)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(peak: u64) -> Reading {
        Reading {
            footprint: 1_500_000,
            peak,
            from_footprint: true,
            cpu_ms: 12.34,
        }
    }

    #[test]
    fn the_line_holds_every_field_the_ticket_names() {
        let report = Report {
            turns: 3,
            differs: 2,
            candidates: 9,
            asked: 4,
            ..Report::default()
        };
        let text = report.render(0, &reading(1_700_000));
        for key in [
            "\"footprintBytes\":1500000",
            "\"peakFootprintBytes\":1700000",
            "\"cpuMs\":12.3",
            "\"programsStarted\":0",
            "\"acts\":0",
            "\"differs\":2",
            "\"overBar\":false",
            "\"footprintSource\":\"footprint\"",
        ] {
            assert!(text.contains(key), "{key} missing in {text}");
        }
        assert_eq!(text.lines().count(), 1);
    }

    /// `test/compare.test.mjs` reads the same file: the Node reader and this writer share one format.
    #[test]
    fn the_line_is_the_one_the_node_reader_is_tested_on() {
        let report = Report {
            turns: 3,
            differs: 2,
            candidates: 9,
            asked: 4,
            ..Report::default()
        };
        let text = report.render(0, &reading(1_700_000));
        let fixture = include_str!("../tests/fixtures/rust-report.json");
        let made = text.replace(
            &format!("\"version\":\"{VERSION}\""),
            "\"version\":\"0.0.0\"",
        );
        assert_eq!(made, fixture);
    }

    #[test]
    fn a_peak_over_five_megabytes_is_flagged() {
        let text = Report::default().render(0, &reading(MEMORY_BAR_BYTES + 1));
        assert!(text.contains("\"overBar\":true"), "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_footprint_is_read_and_the_peak_is_not_below_it() {
        let r = Reading::take();
        assert!(r.from_footprint);
        assert!(r.footprint > 100_000 && r.peak >= r.footprint, "{r:?}");
        assert!(r.footprint < 64 * 1024 * 1024, "{r:?}");
    }
}
