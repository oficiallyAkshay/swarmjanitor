//! The run loop. Each turn reads memory pressure and CPU, asks the watch what to do, logs the verdict changes and the
//! spell lines, and runs a fast pass (reads the process list) when the watch says so. It acts on nothing: a fast pass
//! only reads and logs. None of this may end a process or remove a folder, or write the verdict or status file.

use crate::consts::VERSION;
use crate::heat::{CpuSpells, Marks, Reading, Watch};
use crate::log::{Log, Obj, Value};
use crate::readings::Source;
use crate::spells::{MemorySpells, Seen};
use std::io::Write;
use std::time::Duration;

/// One fast pass: reads the process list, tells the open memory spell, gives the line for the log. Starts no program.
pub fn fast_pass<S: Source>(source: &mut S, spells: &mut MemorySpells, reason: &str) -> String {
    let t0 = source.now_ms();
    let procs = source.processes();
    let seen: Vec<Seen> = procs.iter().map(Seen::from).collect();
    spells.saw_processes(&seen);
    Obj::new()
        .str("loop", "fast")
        .str("reason", reason)
        .int("processes", procs.len() as i64)
        .int("ms", source.now_ms() - t0)
        .build()
}

/// Runs `turns` turns (forever when `None`), each `wait` long, and logs one start line and one stop line.
/// Gives the number of turns run.
pub fn run<W: Write, S: Source>(
    log: &mut Log<W>,
    source: &mut S,
    home: &str,
    turns: Option<u64>,
    wait: Duration,
) -> u64 {
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("start")),
        ("version", Value::Str(VERSION)),
        ("preview", Value::Bool(true)),
    ]);
    let (mut watch, mut cpu_spells, mut mem_spells) = (
        Watch::new(Marks::default()),
        CpuSpells::default(),
        MemorySpells::new(home),
    );
    let mut done = 0;
    while turns.is_none_or(|n| done < n) {
        let t = source.now_ms();
        let reading = Reading {
            pressure: source.pressure(),
            cpu_pct: source.cpu_pct(),
        };
        let tick = watch.tick(t, &reading);
        for line in &tick.lines {
            log.write_object(line);
        }
        if let Some(reason) = tick.fast {
            log.write_object(&fast_pass(source, &mut mem_spells, reason));
        }
        let lines = [
            cpu_spells.tick(t, watch.cpu_hot(), watch.cpu_over_since()),
            mem_spells.update(t, reading.pressure),
        ];
        for line in lines.iter().flatten() {
            log.write_object(line);
        }
        std::thread::sleep(wait);
        done += 1;
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("stop")),
        ("turns", Value::Int(done as i64)),
    ]);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Pressure;
    use crate::types::Process;

    /// A source that reads nothing.
    struct Nothing(i64);

    impl Source for Nothing {
        fn now_ms(&mut self) -> i64 {
            self.0 += 1000;
            self.0
        }
        fn pressure(&mut self) -> Option<Pressure> {
            None
        }
        fn cpu_pct(&mut self) -> Option<f64> {
            None
        }
        fn processes(&mut self) -> Vec<Process> {
            Vec::new()
        }
    }

    #[test]
    fn the_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(
            run(&mut log, &mut Nothing(0), "/h", Some(3), Duration::ZERO),
            3
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.lines().next().unwrap().contains("\"event\":\"start\""));
        assert!(text.lines().last().unwrap().contains("\"turns\":3"));
        // The first turn gives the first verdict and the first fast pass, and nothing else changes.
        assert_eq!(text.lines().count(), 4, "{text}");
    }
}
