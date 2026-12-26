# Rust guide

Read this before you edit `rust/`. It says what the Rust engine may use, what each part may cost, and how to measure it.

**State of the evidence (2026-12-24).** The budget table is measured on the dev Mac (Rust 1.100.1, [mac.rs](rust-experiments/mac.rs)). Numbers marked Linux come from an earlier run on a Linux machine (musl, [walk.rs](rust-experiments/walk.rs)); a Linux number is a proxy and never a Mac number.
**Linux test run (2026-12-25, Rust 1.101.0, target `x86_64-unknown-linux-musl`, linker `rust-lld`; no C linker on the machine).** `cargo test --locked`: all tests pass, including the cache, slow-pass and walk ports. `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` report nothing. A Linux result, not a Mac result.
**Linux with no C compiler.** `rust/.cargo/config.toml` points the musl target at `rust-lld`, so run from `rust/`: `cargo test --locked --target x86_64-unknown-linux-musl <name>` (also `cargo clippy --locked --all-targets --target x86_64-unknown-linux-musl -- -D warnings`). Plain `cargo test` on Linux still needs `cc` (`error: linker \`cc\` not found`). The setting covers that target only, so Mac builds do not change. The `events` trial program is macOS only and prints a notice elsewhere.

**Look keeps and held keeps (2026-12-25, Linux test run).** With `--own-cache yes` the loop records a keep that only says its look could not read something as a look keep number, and a keep that ends (in use, a recent change) as `[number, until]`, with the `keeps` entries written in format 4 and renumbered after each walk. The loop's look print has no owner list and a boot time of 0, so it never equals Node's: each engine reuses only the keeps it wrote. The print is taken at start; a later change of `rules.json` shows at the next start. Not yet done: the owner lists and the rule of each candidate (keeps carry no rule), `--own-cache` stays off while Node runs. A Linux result, not a Mac result.

- **Source** means a link to the primary text.
- **Estimate** means arithmetic, not a measurement; each is marked.

## The bars (owner, 2026-12-24)

- CPU: at most one hundredth of the Node engine's.
- Memory: at most 5 MB physical footprint at its highest.
- Fixed: one watcher that always runs, with the one-second watch. No start-on-demand design.
- Floor: a program that only sleeps holds 1.18 MB in C, 1.22 MB in Rust with no standard library and 1.23 MB in Rust with it, on the dev Mac (owner's measurement, 2026-12-24). The Node engine holds 76 MB, 115 MB at its highest. So 5 MB leaves about 3.8 MB for everything the engine does.

## Lessons of the first try

Trash Panda pull request 92 was slower and heavier than Node because it was written before anyone checked what costs time and memory. Rules taken from that:

1. Measure each part as a small program first, on the target Mac, before it joins the engine.
2. A size on disk is not memory in use. Compare like with like (see Forma and Sculta below).
3. Every part has a budget in this file. A part with no budget is not merged.

## Choices

| Topic | Choice | Reason and source |
|---|---|---|
| Crates | `libc` only (MIT or Apache-2.0). Add another only with a measured gain in this file. | `libc` declares every call this engine needs for macOS: `proc_listpids`, `proc_pidinfo`, `proc_pid_rusage`, `proc_pidpath`, `proc_name`, `getattrlistbulk`, `host_statistics64`, `task_info`, `sysctlbyname`, `kevent`, and the struct `rusage_info_v4` with `ri_phys_footprint` ([libc source, apple/mod.rs](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). `mach_task_self` was not found in that file; declare it by hand (see Unsafe). No async runtime, no `serde` (hand-write the one-line JSON logs), no `regex`, no `sysinfo`. Allocator stays the system one: alternative allocators "are likely to increase binary size" ([Perf Book, build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). |
| Threads | One thread. | Each extra thread costs a stack and runtime state; the walk of 40,000 folders is 97 percent system time on one thread (measured, below), so threads would not cut it, and it is slowed on purpose (`walkRestMs`). A thread pool buys nothing the bar needs. Reopen only with a measured case. |
| Processes | `sysctl KERN_PROC_ALL` for pids and owners (all owners; libproc `proc_pidinfo` saw only the caller's), `proc_pid_rusage` for the footprint of chosen candidates. The existing Swift probe reads `sysctl` `KERN_PROC` and libproc the same way ([Probe.swift](../mac/Sources/SwarmJanitorCore/Probe.swift)). Never start `ps` or `top`. | Node's `top -l 1` takes about a quarter second per reading and starts a program ([memreader.mjs](../src/memreader.mjs)). `ri_phys_footprint` is the physical footprint, the number the bar is stated in ([libc struct](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). |
| Memory pressure | Level: `sysctlbyname("kern.memorystatus_vm_pressure_level")`, as the probe does now. Wait without polling: a `kqueue` with `EVFILT_VM` / `NOTE_VM_PRESSURE` ([xnu sys/event.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/event.h)), or the dispatch memory-pressure source ([Apple docs](https://developer.apple.com/documentation/dispatch/dispatch_source_type_memorypressure)). | The one-second watch can be one `kevent` call with a one-second timeout: it sleeps in the kernel. Mac: a `kevent` wait with `EVFILT_VM` held 1.20 MB; no event arrived during the test, so delivery is not yet observed (see Still owed). |
| Folders | One thread, depth first, a stack of folders. `getattrlistbulk` reads names and types for many entries per call ([man page](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/getattrlistbulk.2.html)); fall back to `readdir`. Cache one 16-byte entry per folder (a 64-bit hash of its path and its mtime); never keep the paths. | Mac, measured: 40,201 folders, `getattrlistbulk` with an 8 KB buffer and a fixed table of 65,536 eight-byte entries: 1.8 MB peak, about 1.2 s CPU (see the budget table). `std::fs::read_dir` with a `HashMap` held 3.8 MB. Linux proxy: 1.9 MB, 0.23 s. |
| Changes | FSEvents ([docs](https://developer.apple.com/documentation/coreservices/file_system_events)), in `rust/src/sys/fsevents.rs`: a stream on a private dispatch queue (no run loop thread of our own), folder level, one second of coalescing. It feeds `Walker::pass_events`; the folder-times pass stays as the fallback. | Measured on the Mac below: the event-fed repeat pass costs about 0.2 percent of Node's repeat walk. |
| Errors | `Result<T, E>` with one small enum error; no `unwrap` or `expect` outside tests; `panic = "abort"` so a panic ends the process and launchd restarts it. One JSON log line per error, same fields as [docs/telemetry.md](telemetry.md). | [Rust API guidelines](https://rust-lang.github.io/api-guidelines/): functions return `Result` with meaningful error types. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html): `panic = "abort"` terminates the process on panic. |
| Unsafe | Allowed only in `rust/src/sys/`, one small function per system call, each with a `// SAFETY:` comment, returning a safe type. Nothing else in the crate uses `unsafe` (`#![deny(unsafe_code)]` outside `sys`). Each wrapper has a test that runs the real call on the test machine (macOS) and checks the shape, and a test that feeds the parser a captured buffer. | [Rustonomicon, FFI](https://doc.rust-lang.org/nomicon/ffi.html); [The Rust Book, unsafe](https://doc.rust-lang.org/book/ch20-01-unsafe-rust.html). |
| Build profile | `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. | Defaults are `opt-level 3`, `lto false`, `codegen-units 16`, `panic unwind`, `strip none` ([Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)). The Perf Book names these settings for size and says to benchmark ([build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). Measured (Linux musl, sleep and walk programs): 370 KB and 388 KB on disk. Binary size does not set memory in use; resident code pages do, so measure both. |
| Signing and start | On Apple silicon the program must carry a signature to run; `codesign -s - <binary>` gives an ad-hoc one (see [Apple, code signing](https://developer.apple.com/documentation/security/code_signing_services)). launchd starts it with `KeepAlive` and a low-priority `ProcessType` ([launchd.plist man page](https://developer.apple.com/library/archive/documentation/Darwin/Reference/ManPages/man5/launchd.plist.5.html)); the Node engine's job file already does the restart. | Not measured. |

## Memory and CPU budget

Peak physical footprint on the dev Mac (Apple silicon, 2026-12-24), in MB, read with `proc_pid_rusage` (`ri_lifetime_max_phys_footprint`) at the end of each throwaway program ([mac.rs](rust-experiments/mac.rs), release profile above, ad-hoc signed). "Over floor" is the footprint minus the 1.2 MB a sleeping program holds.

| Part | Way tried | Footprint | Over floor | CPU | Picked |
|---|---|---|---|---|---|
| Sleep loop, one wake each second | `thread::sleep` | 1.20 | 0.00 | 2.8 ms in 20 s | |
| | `kevent` with 1 s timeout, `EVFILT_VM` registered | 1.20 (peak 1.22) | 0.00 | 1.1 ms more per extra 60 s (3.6 ms at 5 s, 4.7 ms at 65 s) | **yes**: one call is the wait and the pressure watch |
| Memory pressure | `sysctlbyname kern.memorystatus_vm_pressure_level` (read gave 1, normal) | 1.20 | 0.00 | 3 ms with start | level read once on each event or tick |
| | `kqueue` `EVFILT_VM` `NOTE_VM_PRESSURE`, no polling | 1.20 | 0.00 | as above | **yes**. Registration works; no pressure event happened in 85 s, so event delivery is **not observed**. The dispatch source was not built. |
| Process list, owners | `sysctl KERN_PROC_ALL` (674 processes, 36 owners, offsets from `struct kinfo_proc`, 648 bytes, uid at 420) | 1.97 to 2.19 | 0.8 to 1.0 | 0.18 ms for each pass (50 passes 9 ms) | **yes**: sees every owner |
| | The 400-process pass: `sysctl KERN_PROC_ALL`, owners by `getpwuid`, the first 400 entries (the Mac held 652 to 674; 13 owners), `procs400` of [mac.rs](rust-experiments/mac.rs), read with `/usr/bin/time -l` ("peak memory footprint"), 3 runs each, 2026-12-25 | List and owners, 1 pass: 1.97, 2.00, 1.97 (0.7 to 0.8 over floor). With `proc_pid_rusage` for each of the 400: 1.95, 1.93, 1.93. 50 passes in one program: 1.97 to 2.93 (the program frees and allocates the buffer again each pass, so the peak is not steady) | 0.7 to 0.8 | List and owners: 0.08 to 0.17 ms for each pass. With `proc_pid_rusage` for each of 400: 0.65 to 0.80 ms for each pass (50 passes, 36 to 43 ms, less 4.5 ms start, over 49) | **measured**: the 400 pass fits the 0.9 MB budget. The kernel list is still the whole table (about 650 entries), so this is an upper bound for a Mac with 400 processes |
| | `proc_listpids` + `proc_pidinfo` + `proc_pid_rusage` | 1.28 to 1.30 | 0.1 | 1.2 ms for each pass | footprint of chosen candidates only: as a normal user it saw 404 processes of one owner, not the others |
| | uid to name by `getpwuid` against reading `/etc/passwd` (131 entries) | 1.97 against 2.19 | | same | `getpwuid`, one lookup for each distinct uid, cached |
| Walk, 40,201 folders, cache | `std::fs::read_dir`, `HashMap<u64,i64>` | 3.78 | 2.6 | 1.40 s | |
| | `getattrlistbulk` 32 KB buffer, `HashMap` | 3.3 to 3.6 | 2.1 to 2.4 | 1.2 s (0.04 user, 1.2 system) | |
| | `getattrlistbulk` 8 KB buffer, fixed table of 65,536 u64 (32 bits of hash, 32 bits of mtime), no growth | 1.78 to 1.83 | 0.6 | 1.16 to 1.23 s | **yes** |

Findings on the way: the `HashMap` growth is most of the walk's memory (the table doubles and both copies live at once); a fixed table halves the footprint. `libc` 0.2.161 has no `kinfo_proc` and no `PROC_ALL_PIDS`: declare the offsets and the constant by hand and test them against a `sysctl` read. The walk is 97 percent system time, so the folder count, not the code, sets its CPU.

Budget for the engine, footprint in MB:

| Part | Budget | Basis |
|---|---|---|
| Floor | 1.2 | Measured. |
| Process list and owners | 0.9 | Measured: 674 processes, 0.8 to 1.0 over floor for 674 processes; 0.7 to 0.8 over floor for the 400-process pass, measured with `/usr/bin/time -l` (table above). |
| Judge (rules, 400 verdicts, no regex) | 0.15 | **Estimate**, not measured. |
| Owner readers: board records file (real board: 20,400 runs, 7,403 tickets, 400 asks) | 2.8 | **Measured** on the real rows of a board on a Mac: 8.2 MB peak for one pass against a 2.0 MB floor (6.2 MB over its share of 2.8), 18.2 MB after 100 passes (see "The board file reader on a Mac"). Over its share and over the 5 MB bar alone: the rows must not be kept whole. The other readers have rows below. |
| Owner reader: process (400 asks) | 0.1 | **Measured**: 1.62 to 1.66 MB peak against the 1.57 MB floor, about 0.1 MB over; 0.2 to 0.4 ms CPU for each pass (list build and 400 asks). The list itself is the "Process list and owners" row. |
| Owner reader: command (`ownerCommands`) | 0.5 | **Measured**: 2.05 to 2.15 MB peak, 0.5 to 0.6 MB over the floor; about 1.1 s of wall time and 1.1 CPU ms for each ask, because each ask starts a program. |
| Owner reader: desktop app records | 7.2 | **Measured, over the bar**: 8.77 to 9.06 MB peak with 578 record files (190 MB of records) on the dev Mac; 2.7 s CPU for the first read, then 0.01 s for each later pass in the same program (the cache holds). One reader alone misses the 5 MB bar and the CPU bar. |
| Owner reader: headless session files | 0.1 | **Measured**: 1.66 MB peak for 5 files, 20 passes 2.02 MB; 0.5 ms to read, 1.1 ms for 400 asks. |
| Owner reader: transcripts (6,778 history folders) | 34 | **Measured, far over the bar**: 35.7 to 43.7 MB peak; a look for changes in the last day read 22,541 folders on the first run (38 s CPU) and 3 on the next with the list kept (36 s CPU, since the changed transcripts are read again); a look for the last hour took 1.9 s CPU. See "The owner readers on a Mac".
| Walk, 40,000 folders | 0.6 | Measured. |
| Log | 0.02 | **Estimate**. |
| Wait (`kevent`) | 0.0 | Measured. |
| **Total, if nothing is freed between parts** | **2.9** | Under the 5 MB bar with 2.1 MB left. Parts run one after another, so the true peak may be lower; the allocator may keep freed pages, so do not count on it. |

Node, same Mac, read from the live engine: footprint 76 MB, peak 111 MB (`footprint <pid>`); `cpuPct` 0.3 to 0.4 in its own log (steady, one minute windows), a slow pass costs 336 ms of CPU in one logged case. One hundredth of Node's steady CPU is about 0.003 percent of one core, 0.03 ms each second.

**CPU: the bar is not met by these ways, and this is the gap.** The wait costs about 0.018 ms each second (0.002 percent), inside the bar. A process list each second costs 0.18 ms (sysctl), six times the bar alone. One walk of 40,000 folders costs 1.2 s; every 15 minutes that is 1.3 ms each second, about 40 times the bar. To fit the bar the walk would run only about every 11 hours, or most passes would skip folders from the cache (a pass that only checks folder times was not measured), and the list would need to run on a change, not each second, which the fixed one-second design does not allow. This needs an owner call on the cadence; the memory bar is met on paper (2.9 of 5 MB), the CPU bar is not.

## How to measure

- Memory: `proc_pid_rusage` with `RUSAGE_INFO_V4`, field `ri_phys_footprint`, read for the program's own pid at the end of a run and after each part; or `footprint <pid>` on the Mac. CPU: `ri_user_time` plus `ri_system_time` from the same call. Do not use RSS alone: macOS compresses memory, and RSS misses it ([memreader.mjs](../src/memreader.mjs) says fseventsd once held 28 GB compressed with RSS 240 MB).
- Linux proxy: [rust-experiments/run.sh](rust-experiments/run.sh) polls `VmHWM` and CPU ticks; the programs are `sleep1.rs` and `walk.rs`, the profile is `Cargo.toml.txt`. Build for the musl target (no C linker was on the run machine).
- Node baseline, same method: node sleeping on a timer, Linux: 46.5 MB peak, so Node's floor alone is ten times the whole Rust budget.

## Small Rust tools and licences

| Tool | What it teaches | Licence |
|---|---|---|
| `ripgrep` and the `ignore` crate, `fd` | Parallel folder walk; we do not copy it (threads cost memory). | MIT or Unlicense / MIT or Apache-2.0 |
| `libc` crate | The calls above. | MIT or Apache-2.0 |
| Forma / Sculta ([README](https://github.com/wrong-nebula/forma)) | Single static binary, musl and LTO. | GPL-3.0-or-later per its README (one site lists MIT): **do not reuse its code.** |

Not checked: the licences of `ripgrep`, `fd` and the `ignore` crate were stated from memory of their repositories, not read in this run. Read the `LICENSE` files before any reuse.

**Forma and Sculta, compared like with like.** The README table gives "Binary / Install Footprint" 953 MB for Blender against about 5.7 to 7.2 MB native (2.96 MB WASM) for Sculta, and "Peak Memory RSS" 223 MB against about 6 to 14 MB (6.1 MB on macOS, 13.5 MB on Linux). Size on disk and memory are two numbers: the disk row mixes an install folder with one binary, and the memory row is RSS, not footprint. Even the small one needs 6.1 MB of RSS on macOS, above our 5 MB bar, so a small file is no proof of low memory. What they left out is the desktop stack, scripting and import of `.blend` files, which need an optional Blender bridge; their README names only "self-contained LTO musl binaries" and `wasm-opt -Oz`, no opt-level, codegen-units, panic or strip settings, and the method sits in two reports the run could not read.

## Kernel readers, measured on a Mac (2026-12-25)

Apple M5, macOS 26.4, release build, `rust/src/bin/readers.rs` (`readers 20`, three runs, run by an ordinary user: 672 to 677 processes, 449 to 455 of them the caller's own). Memory is `/usr/bin/time -l` "peak memory footprint"; CPU is `getrusage` over the loop.

| Reader | Offsets and calls | Each pass | CPU each pass | Result |
|---|---|---|---|---|
| Process list | `sysctl KERN_PROC_ALL`, then `proc_pid_rusage` and `proc_pidpath` for each process | 9.9 to 18.5 ms | 9.1 to 10.8 ms | 672 to 677 processes |
| Listeners | `proc_pidinfo PROC_PIDLISTFDS`, `proc_pidfdinfo PROC_PIDFDSOCKETINFO`; `soi_kind` at 256 (24 + 136 + 96), `soi_proto` at 264, TCP state at 344, local socket peer at 264 and path at 282 | 4.3 to 8.0 ms | 3.5 to 5.7 ms | 35 to 37 listener pids |
| Session marks | `sysctl KERN_PROCARGS2` for each process, environment text parsed in place | 24.0 to 28.6 ms | 20.3 to 21.2 ms | 68 to 75 marked pids |
| Process table only | `sysctl KERN_PROC_ALL`, parsed; no footprint or path read (`readings::entries`) | 0.40 to 0.66 ms | 0.40 to 0.47 ms | 676 to 685 processes |
| Table plus chosen candidates | the table, then footprint and path for the caller's own processes with parent 1 only (`readings::processes_where`) | 4.5 to 6.2 ms | 4.2 to 4.7 ms | 345 candidates |
| Launchd jobs | `sysctl KERN_PROCARGS2` for each process, `XPC_SERVICE_NAME` read from the environment (`owners::launchd_jobs`) | 21.6 to 39.3 ms | 20.4 to 20.8 ms | 335 job pids |
| Marks and jobs, chosen only | the two readers over `owners::chosen_processes` (the roots, their parents and children, picked by `chosen_pids` before any environment is read) | 0.41 ms | 0.41 ms | 6 chosen pids of 754 |
| Peak memory footprint of all readers | | | | 2.49 to 2.62 MB (floor about 1.0 MB) |

- The offsets are checked, not trusted: `rust/tests/listeners.rs` opens a real TCP listener, a real local listener and a connected pair, and compares the pids with `lsof`; it also starts a child with the two session marks set and reads them back. All three tests pass.
- Memory: 2.3 to 2.5 MB at the peak, inside the 2.9 MB budget and the 5 MB bar. Each reader holds under 1.5 MB over the floor.
- CPU: the three readers together cost about 35 ms for one pass of everything. The Node engine's `lsof` pair costs 0.09 to 0.10 s of wall time and about 0.09 s of CPU for each reading and starts two programs; the kernel listener reader is 12 to 25 times cheaper in CPU and starts none. The process list is far above the 0.18 ms of the bare `sysctl` row, because it reads the footprint and path of every process; a pass that reads them only for chosen candidates is the way to the CPU bar, and the CPU bar is still not met by any reader run each second.
- Reading the sockets and the environment sees only processes of the caller's own owner (the kernel refuses the others), as `lsof` and `ps -E` do for an ordinary user.
- Launchd jobs: launchd sets `XPC_SERVICE_NAME` to the job label in the environment of each job and of everything the job starts, so the reader needs no `launchctl` and no new offsets (it reuses the `KERN_PROCARGS2` read). `rust/tests/listeners.rs` starts a child with the variable set and reads the label back, and compares with `launchctl list` (run in the test only): 261 job pids of the caller's own were readable and 259 had the same label. `0` and an empty value mean no job. Sees only the caller's own processes, as the marks do.
- Second Mac run (2026-12-25, Apple M5, macOS 26.4, Rust 1.101.0, commit after the owners.rs compile fix): `cargo build --release --locked`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` are clean, and the five tests of `rust/tests/listeners.rs` pass. `readers 20`, three runs, 706 to 715 processes, 483 to 485 the caller's own: process list 6.5 to 13.1 ms (6.5 to 8.1 ms CPU); process table only 0.39 to 0.42 ms; table plus 379 to 380 candidates 3.5 to 5.3 ms; listeners 4.1 to 4.3 ms with 34 pids; session marks 19.5 to 22.3 ms with 119 to 121 pids; launchd jobs 19.0 to 21.2 ms with 339 pids. Peak memory footprint of all readers 3.10 to 3.20 MB (floor 1.5 MB in this run, so 1.6 to 1.7 MB over it), under the 5 MB bar; resident size 7.4 to 7.5 MB. Same offsets, same results as the table above; the CPU bar is still not met by any reader run each second.
- Third Mac run (2026-12-25, Apple M5, macOS 26.4, Rust 1.101.0, current main): build, clippy and fmt clean, five tests of `rust/tests/listeners.rs` pass. `readers 20`, three runs, 755 to 756 processes, 514 to 515 the caller's own: process list 6.9 to 7.5 ms CPU; process table only 0.15 to 0.39 ms; table plus 395 to 396 candidates 0.16 to 0.47 ms; listeners 3.9 to 4.6 ms with 37 pids; session marks 21.7 to 23.5 ms with 127 to 130 pids; launchd jobs 22.0 to 23.4 ms with 357 pids. Peak memory footprint of all readers 3.02 to 3.20 MB (floor 1.5 MB), under the 5 MB bar. Same offsets and results as the runs above; the CPU bar is still not met by any reader run each second.
- Command-line reader (2026-12-25, Apple M5, macOS 26.4, current main): the raw `KERN_PROCARGS2` answer of a real child (`/bin/sleep 30` with one variable set) is read back in `rust/tests/listeners.rs`: argument count 2, the program path first, then `argv[0]` (the text the caller passed, `/bin/sleep`, not the bare name) and `30`, then the environment. All six tests of that file pass; build, clippy and fmt are clean.
- Process list cut: reading only the table costs 0.4 to 0.66 ms of CPU, against 9 to 10 ms with the footprint and path of all 676 processes, so the cost is about 13 microseconds a process for footprint and path. Reading them for 345 candidates costs 4.2 to 4.7 ms; the saving follows the count chosen, and a rule that picks tens of processes reads about 0.4 ms plus 13 microseconds each. The marks and jobs readers cost about 20 ms because they read the environment of all 454 own processes (45 microseconds each); the same candidate rule applies to them. No reader run each second meets the CPU bar yet.

## Still owed

1. A memory pressure event seen to arrive: still not seen (see the Mac measurement below). No simulation will be run; the side-by-side run records a real event when one happens: the loop logs one `pressure` line (time and level: normal, warn or critical) each time the level it reads changes (test: `a_made_up_pressure_event_logs_one_line_with_time_and_level`).
2. Meeting the CPU and memory bars with the folder-times walk: the trial measured 117 to 133 ms and 6.2 MB, so neither bar is met yet. The event-fed pass meets the CPU bar on a Mac (5.7 ms against Node's 2,670 ms) and not the memory bar (6.8 MB after the cache fill); see the OSS-5608 section. Cadence stays as today (owner ruling in the trial section); the cadence call above is settled by that ruling.
3. Judge and log measured once the engine has them.
4. Licence read of `ripgrep`, `fd` and `ignore`.

## Trial programs in `rust/` (second try, after the budget above)

Three trial programs in `rust/` measure the design in the ticket rulings: one always-running watcher, the
one-second watch kept, the walk every 15 minutes and the process list every 30 seconds kept. The bar for Rust is
at most one hundredth of Node's CPU and at most 5 MB of memory (read as the footprint the Mac charges to the process, the figure in Activity Monitor's Memory column, with the resident size written beside it), reached by cheaper work, not by less of it.
The Node engine is unchanged. Build with `cargo build --release` in `rust/`; test with `cargo test --bin walk` and `cargo test --bin events`.

### Cadence

Kept as it is today. A slower walk or process list is not a way to meet the bar.

### Walk pass that reads folder times only

`walk` stats every known folder and opens a folder only when its time changed. State is one byte arena of
paths, one time per folder and a set of path hashes. Tree: 40,000 folders, 100 of them changed before each
pass, Apple silicon Mac, release build, `rust/target/release/walk run <root> 4 100`.

| Walk | CPU per pass | Peak memory |
|---|---|---|
| Node, full read of every folder (same tree) | about 3,000 ms | 54 MB |
| Rust, first pass (reads everything once) | 1,110 ms | 6.1 MB |
| Rust, later passes (stat all, open 100) | 117 to 133 ms | 6.2 MB |

Memory reading: the bar is the footprint, the memory the Mac charges to the process. The Rust walk alone has a
footprint of 1.6 MB, with a resident size of 5.8 MB (the table's peak, 6.1 to 6.2 MB, is resident size). Shared system
libraries are in memory anyway, so they are not a cost of this program. The Node figure in the table is resident size
only, so the two are compared on resident size here. The bar is met only when the highest footprint of the whole
running watcher is at most 5 MB, read on the Mac in the side-by-side run; until then it is not called met.

Result: about 25 times less CPU than the Node full read, 9 times less resident memory. The CPU is not one hundredth,
so the CPU bar is not met by this pass alone; the footprint is within the memory bar. The stat of 40,000 folders is the floor
of this design (about 120 ms). Choice for OSS-5001: keep the folder-times pass, and meet the CPU bar by
spending the 120 ms on stats once per 15 minutes only (0.013 percent of one core), and by letting the
one-second watch use the file event stream for the hot folders, not this pass. The first version of this
trial kept a map of paths and held 20 MB; the arena brought it to 6 MB. Hash clashes could skip one folder
(a 64-bit hash, one in a billion at this size); build with the full path compared if that matters.

Caveat: a folder's time does not change when a file deeper down changes. It changes only when an entry of
that folder is added, removed or renamed. A file written inside a subfolder is not seen by this pass. The rules that
need file contents or sizes (build outputs that grow in place) still need a read, or the event stream.

### Walk design that meets the bar: the file event stream

`events` does not walk. It asks the system's file event stream (FSEvents, folder level, one second of coalescing) which
folders changed, so the cost follows the changes and not the 40,000 folders. It keeps no list of folders: the engine marks
the folders the stream names as dirty and reads only those. Same tree as above (40,000 folders), a second process adds a
file to some folders, release build, Apple silicon Mac: `rust/target/release/events watch <root> <seconds> [since]` and
`events touch <root> <count>`.

| Watcher | CPU | Memory |
|---|---|---|
| Folder-times pass, every pass | 117 to 133 ms | 6.2 MB peak |
| Event stream, 10 s idle | 0.4 ms in total | 1.6 MB private |
| Event stream, 100 folders changed | 0.5 ms for the batch | 1.6 MB private |
| Event stream, 1,000 folders changed | 3.0 ms for the batch | 1.6 MB private |

Result: 100 changed folders cost about 0.5 ms against 120 ms, about 240 times less, so the one hundredth bar is met with
room and with no stat of every folder; the 15 minute cadence of the folder-times pass is no longer needed for this part.
Memory: the private footprint of the process (`footprint`) is 1.6 MB, the same as the pressure trial. The resident size
that `ps` and `getrusage` report is 5.7 to 5.9 MB because it counts the shared system library pages of CoreServices; those
pages belong to no one process. The bar is physical footprint, not resident size ("The bars" above), so the 1.6 MB is the
number that counts and it is under the 5 MB bar.

Restart: the stream takes an event id and replays what happened since. A run that stopped after event 43054093 and
restarted replayed all 1,001 changes made meanwhile (0 rescans asked). The engine stores the last event id. The stream
asks for a rescan of a subtree (`MustScanSubDirs`) when the kernel dropped events; the engine then runs one full walk of
that subtree, which is the folder-times pass kept as the fallback.

The same caveat holds: the stream names the folder whose entries changed, not a file written in place deeper down. Turn on
the file level flag (`kFSEventStreamCreateFlagFileEvents`) for the rules that need those, at the cost of more events.

### The event-fed repeat pass, built and run on a Mac (OSS-5608)

`sys/fsevents.rs` wraps the stream in one safe type: `Stream::start(root, since, latency, handler)` runs the handler on a
private serial queue with a batch of `Event { path, flags, id }`; dropping the stream stops it. The stream keeps the handler
alive with its own retain and release functions, so a callback that is running while the stream is dropped never reads freed
memory. `Walker::pass_events(dirty)` is the repeat pass it feeds: each folder the stream named that is still a folder is
opened and named in `changed`; no other folder is read or stat. It does not change the cache, so the folder-times pass that
runs as the fallback sees the same times. Tests: `sys::fsevents::tests` (a captured batch) and `rust/tests/fsevents_real.rs`
(the real stream on a temporary tree names the folder that got a file, and the event pass reads only that folder).

Measured on the Mac (Apple silicon, release build, ad-hoc signed, a tree of 40,000 folders made by `walk gen`; `events repeat
<root> 5 3` while another process ran `events touch <root> 100` every three seconds, so about 80 folders per pass reached it
after the stream's one second of coalescing). CPU is `getrusage` of the process, user plus system:

| Repeat pass over 40,001 known folders | CPU for each pass | Share of Node |
|---|---|---|
| Node `walkDirs` (reads every folder), three passes | 2,645 to 2,850 ms | 100 percent |
| Rust folder-times pass, nothing changed (`walkcpu`) | 256 to 312 ms | about 10 percent |
| Rust event-fed pass, two runs of 5 passes, about 80 folders opened for each pass | 5.6 and 5.7 ms | about 0.2 percent (1 in 470) |

The CPU bar (at most one hundredth of Node's CPU for the repeat pass) is met: 5.7 ms against 2,670 ms. Against the Rust
folder-times pass the event-fed pass is about 50 times cheaper, not 240 times: the earlier table counted only the stream's
batch, and each named folder still costs an `lstat` and a `read_dir` (about 70 microseconds). A pass with no event costs nothing.

The memory bar is met by this process after the fix. Before it, the physical footprint after the cache fill (the first full
pass over 40,001 folders) was 6.78 MB: the pass collected the path of every folder it named into `Pass::changed`, 40,000
strings. `Walker::pass_with` hands each name to the caller as the walk finds it and keeps none; the engine's walk counts them
and `events repeat` drops them. Measured again on the Mac (same tree, release build, ad-hoc signed, two runs): 3.56 and 3.57 MB
after the cache fill, 3.60 and 3.62 MB after the rounds (the 40,001 folder cache itself is under 1 MB). Both are under the 5 MB bar.

### Memory pressure event with no polling

`pressure` registers a libdispatch memory pressure source (normal, warn, critical) and sleeps in the dispatch loop.
Idle cost, measured after the program had waited: 0.01 s CPU in total, 1.4 MB resident, no timer.

Event seen: no. `memory_pressure -S` (the system's own simulation) needs root on this Mac (`sysctl:
kern.memorypressure_manual_trigger failed: Operation not permitted`) and no password-free sudo exists, so the
event was neither simulated nor seen. The Mac was not pressed into real shortage. Owner ruling: no
simulation is run with a password. The event stays unseen here; the side-by-side run records a real one when it
happens.

## The engine crate (`rust/`, preview)

The crate `swarmjanitor` builds the binary `swarmjanitor-rs` beside the two trial programs. It is preview only: it holds a lock (`rust.lock` in the settings folder, taken with `flock`, so it never touches the Node engine's `engine.pid`), writes JSON log lines on standard output and runs an empty one-second loop. It never ends a process, removes a folder or writes the hot or cool verdict or the status file; `rust/tests/no_harm.rs` fails the build if a source file names such a call. The one exception is `spell.json` (below). It has no dependency, no thread and no runtime.

Shared by the four ports: `types.rs` (process, folder, owner answer, git answer, verdict) and `consts.rs`. Each port has its module with public functions: `readings.rs`, `owners.rs`, `judge.rs`, `walk.rs`. A part without a body answers keep (the judge) or unknown (the others, which the judge keeps).

### Port 1: readings, heat and spells (OSS-5001)

`readings.rs` reads memory pressure (`sysctlbyname`), whole-machine CPU (`host_statistics`, the tick counters `os.cpus()` sums in Node) and every process of every owner (`sysctl KERN_PROC_ALL`, then `proc_pid_rusage` for CPU time and footprint and `proc_pidpath` for the program path) directly from the kernel, so the Swift probe is not needed and no program is started. The command is the program path, not its arguments. Each system call is one small function in `sys/mac.rs`; the offsets of `struct kinfo_proc` are declared by hand and a test reads this process's own row to check them.

`heat.rs` ports the one-second step of the fast loop (`tick` in `src/engine.mjs`: hot after memory at warn or critical, or CPU over 80 percent for a minute; the reason of each fast pass; the verdict lines with the 60 second cool hold) and `cpuSpells` of `src/heat.mjs`. `spells.rs` ports the memory spell line of `src/spells.mjs` (`carry_json` and `carry_in` give and take the text of Node's `spell.json`, with the same cut line when the next engine starts cool or ten minutes later; the preview writes and removes no file, so storing the text is a later step). `proc.rs` ports the tree helpers of `src/proc.mjs` and the shape helpers of `src/virama.mjs`. Also ported, as pure functions that start no program: `names.rs` (`label`, `split_exe`), `launchd.rs` (`parse_job_pids` of `launchctl list` text and `job_keep`), and in `judge.rs` the never-ended rules of `src/virama.mjs` (`never_end_reason`), the listener list of `listenerPids` from `lsof` text (`parse_listeners`) and `serves` of `src/heat.mjs`. Not ported yet: the kernel readers that give those functions their input (listening sockets, launchd's jobs and a process's `CLAUDE_*` marks, all read today by `lsof`, `launchctl` and `ps -E`), the owner parser `parseOwners` and the question list of the judge.

The run loop reads the three each second, logs the verdict changes and the spell lines on standard output, and runs a fast pass (the process list, read once) every 30 seconds, and every 5 seconds while memory is hot. It never writes the verdict or status file.

Same-as-Node test: `test/cases/heat/readings.json` holds recorded readings and the lines the Node engine gives for them (`test/heat-cases.test.mjs` runs the real engine on them); `rust/tests/heat_cases.rs` feeds the Rust watch the same readings and compares fast passes, reported verdicts and log lines. No program started: `rust/tests/no_program.rs` runs a pass over 400 processes, and `rust/tests/no_harm.rs` scans the sources for every way to start one.

Memory (Mac, release build, 2026-12-24, `/usr/bin/time -l`, one real pass over 623 processes): 1.9 MB peak footprint with `--turns 1` and `--turns 3`, against 1.0 MB with `--turns 0`. A path buffer that was copied at 4 KB for each process had made it 4.3 MB; the string is now copied at its own length. The CI bar of 2 MB stays.

Idle memory bar: at most 2 MB of peak footprint. Measured: Linux (musl, `VmHWM` after two seconds idle): 412 KB, binary 390 KB on disk. This is a Linux number and not a Mac number. The Mac number is read by the `ci` job on every pull request (`/usr/bin/time -l`, "peak memory footprint") and fails the job above 2,097,152 bytes; the value is in the job summary.

### Owners (port of `src/owners/`, preview)

`rust/src/owners/` holds the six readers (`process`, `board`, `command`, `desktop`, `headless`, `transcripts`) and `rust/src/json.rs`, a small JSON reader (no `serde`). Each reader answers `yes` (its session is over), `no` with why, or `not mine`, as the Node reader does. `test/owner-cases/owners.json` holds the shared owner cases: the Node engine (`test/owners-cases.test.mjs`) and the Rust engine (`rust/tests/owners.rs`) both read it and must give the same answer and the same why.

- An owner command is started by `owners::command::run_command` (`ask_program`): the item's path as the last argument, the session id in `SWARMJANITOR_SESSION_ID`, a 10 second limit after which only that child is ended, and any failure keeps the item. It is the one file that starts a program or ends a process, and `rust/tests/no_harm.rs` allows only that file. Linux run (2026-12-25, musl target, not a Mac number): `cargo test --locked --test owners` passes 9 tests, including the three owner-command tests; clippy `-D warnings` and `fmt --check` are clean. The macOS-only code (`cfg(target_os = "macos")`) was not built or run there.
- The crate has no SQLite crate. `Board::from_file` reads a board's records file read only through the system `libsqlite3`, loaded with `dlopen` when a board is read (`rust/src/sys/sqlite.rs`, all `unsafe` there), so a WAL file is read as SQLite reads it. A missing library, file or `runs` table keeps every item; a missing `tickets` table means no ticket is closed. A test build linked statically (musl) cannot load a library, so the board file test skips there and runs on the Mac.
- The transcript history has about 20,000 folders. The list of folders is kept on disk (`Transcripts::new(history, Some(list file))`) as one binary file: a header with the history folder, then the packed chunks, then a last line `end`; a list without it, or kept for another history folder, is not used. It is written to a file of its own and renamed over the list, and a look maps it read only (`rust/src/sys/mmap.rs`), so the packed bytes are clean file pages and not heap. A folder whose time and inode have not changed is not opened again: `folders_read` counts the folders opened, and `rust/tests/owners.rs` shows a second look, and a new engine, opens none. This is the only file the crate writes besides its lock; it is its own cache.
- `rust/src/bin/boardcpu.rs` reads a board's records file as the engine does and prints the file size, the rows of `runs` and `tickets` and the CPU of each pass: `/usr/bin/time -l target/release/boardcpu <records file> 3` on the machine that holds the real board. Measured on the machine that holds the board (2026-12-25, Apple silicon, macOS, release build, the live records file read in place, read only): file 1,953,726,464 bytes (1.95 GB, plus a 33 MB WAL file), 20,580 rows in `runs`, 7,491 in `tickets`. CPU of one pass: 14.0 to 20.7 ms (first pass 15.1 to 20.7, later passes 14.0 to 15.3; three runs of three passes). Peak memory footprint (`/usr/bin/time -l`): 15.4 to 16.3 MB, against 1.95 MB with 0 passes, so one read adds about 13 to 14 MB. **Result: the 5 MB memory bar and the one hundredth CPU bar (0.03 ms each second) are not met** on the real board; one pass each second would cost about 15 ms each second. Not measured: where the 13 to 14 MB goes (the reader's rows or the SQLite page cache).
- Memory and CPU of the desktop and transcript readers, measured on the dev Mac (2026-12-25, `rust/src/bin/ownersbench.rs`, release build, peak footprint read with `proc_pid_rusage` from inside the program; 533 desktop records of 186 MB in all, a history of 22,557 folders and 53,129 transcripts of 42 GB):

| Reader | Before | After | 5 MB bar |
|---|---|---|---|
| Desktop, first look | 8.8 to 9.0 MB, 2,700 ms CPU | 4.7 MB, 600 ms CPU | **met** (0.3 MB to spare) |
| Desktop, repeat look (nothing changed) | 8.9 MB, 27 ms CPU | 4.8 to 4.9 MB, 26 to 28 ms CPU | met |
| Transcripts and desktop, 50 questions, first look | 62 MB, 10.5 s CPU | 8.1 to 8.2 MB, 12 s CPU | **not met** |
| Same, repeat look | 62 MB, 190 to 210 ms CPU | 8.2 to 8.7 MB, 1.8 to 2.0 s CPU for the 50 asks | **not met** |
| Transcript list alone, kept list present | 6.6 to 8.5 MB, 150 to 280 ms CPU | 2.4 to 2.6 MB, 180 to 210 ms CPU | memory **met**, CPU not met |
| Transcript list alone, no kept list (first listing) | 13.0 to 13.6 MB, 1.8 to 2.4 s CPU | 6.4 MB, 1.8 to 1.9 s CPU | **not met** (1.4 MB over) |

  What changed: a desktop record is cut to its few top-level keys by a scanner that skips the rest (records hold up to a megabyte of settings), instead of building the whole JSON tree; a transcript line is held at most 256 KiB at a time (longer lines are read in windows that share 4 KiB, so a number on the edge is whole in the next window); the kept list is loaded a line at a time, and the transcript names are shared between the kept tree and the look's listing. The by-name table is gone: a session's transcript is found by one pass over the names.
  Second cut (2026-12-25, same Mac and history, list only: one look that lists the history and finds a name, `LISTONLY=1 ownersbench`): the kept list of folders is now packed bytes in one buffer, one chunk for each folder below the history folder and one for each folder two levels down with its subtree (a name `<uuid>.jsonl` takes 16 bytes), read back to a tree only when a folder in a chunk changed; the list file is read a line at a time, and the names of a large folder go straight into its chunk. The listing of a look is gone (a look walks the chunks). Footprint of that look: 24.5 MB before, 8.8 to 9.0 MB after (kept bytes: 2.46 MB for 53,145 transcripts and 22,500 folders); CPU of a repeat look 150 to 180 ms, as before.
  Third cut (2026-12-25, a second Mac, a history of about 22,600 folders; list file 6.0 MB, packed 2.87 MB): the kept list is loaded into one buffer reserved to half the file size at once (a growing buffer held its old and its new copy together), and the read buffer is 16 KiB. Footprint of the list-only look: 8.0 MB before (8.00 and 8.03 in two runs), 7.1 to 7.2 MB after (three runs). Read inside the load: 1.57 MB at start, 6.34 MB when the rows are done; of the 4.8 MB the load adds, 2.87 MB is the packed list and about 1.1 MB is the one 1.1 MB line of the file, held in a 2 MB string that the Mac's allocator does not give back when it is dropped (`malloc_zone_pressure_relief` was tried after the load and after each look and changed nothing). With the engine's 1.5 MB, the list and that line, the look is above 5 MB before it asks anything, so this layout cannot reach 5 MB: it needs the packed list kept on disk and mapped read only (clean file pages are not charged to the footprint), or a smaller scope.
  Fourth cut (2026-12-25, same Mac as the first row, history of 22,722 folders; list file 3.0 MB): the kept list is a binary file mapped read only, and a chunk read again after the map lives in memory of its own until the next write (`Kept` no longer splices one buffer). Footprint of the list-only look with a kept list: 2.38 to 2.64 MB in nine looks of three runs (6.6 to 8.5 MB before; 8.5 MB was the look after a folder changed), CPU of a repeat look 182 to 206 ms, as before. The first listing with no list: 9.5 MB (13.0 to 13.6 MB before). With the desktop reader and 50 questions (`ownersbench`, 533 records): 8.1 to 8.2 MB on the first look and 8.2 to 8.7 MB on later looks (31 to 32 MB before), CPU 2.0 s and 12 s for the asks of a look. The desktop reader alone is 4.7 to 4.8 MB. Result: the transcript list alone meets the 5 MB bar once a list exists; the first listing, the 50 questions beside the desktop reader and the CPU bar do not.
  Check of the fourth cut on the merged tree (2026-12-25, a Mac, release build, `transcheck`, `/usr/bin/time -l`, a planted history of 22,500 folders with 67,501 folder rows; list file 5.5 MB): a look with a kept list peaks at 3.23 to 3.29 MB in two runs, so the transcript reader is under the 5 MB bar once a list exists. The first listing with no list peaks at 6.19 to 6.23 MB in two runs, over the bar by about 1.2 MB, and happens once. With 5,000 folders: 2.08 MB with a list and 2.98 MB without.
  Sixth cut (2026-12-25, same Mac, same planted history of 22,500 folders with 67,501 folder rows, `transcheck look` under `/usr/bin/time -l`): the first listing no longer keeps a `Chunk` (32 bytes) for each of the 45,000 chunks while it walks; the length and transcript count of each go to `<list file>.body.rows` as 8 bytes a chunk, and the list is written from both files (`Spill` in `rust/src/owners/transcripts.rs`; a first try, a vector of 8-byte rows in memory, gave 5.05 to 5.10 MB). Footprint of the first listing with no list: 6.26 MB before, 3.57 to 3.65 MB after (five runs), and a second look with the list 3.2 MB. The transcript reader is now under the 5 MB bar on the first listing and with a list. Not changed: the CPU bar and the 50 questions beside the desktop reader.

  Fifth cut (2026-12-25, same Mac, history of 22,742 folders, one folder of 26,532 subfolders; first listing with no list, `LISTONLY=1 ownersbench`): each chunk of a first listing is written to `<list file>.body` as it is made and only its place is kept, and the list is written from that file (`rust/tests/owners.rs`, `a_first_listing_goes_to_a_spill_file_and_the_list_is_written_from_it`; a spill that cannot be written falls back to a walk in memory). Footprint of the first listing: 9.6 to 9.7 MB before, 6.37 to 6.41 MB after (three runs), CPU 1.8 to 1.9 s. Still **not met**: read at points inside the walk, the root folder names add 1.0 MB, and one folder with 26,532 subfolders holds its sorted name list at once (3.2 MB of the growth came in the first 5,000 chunks, where that folder is). Next cut: hold those names packed in one buffer.
  What is left (before the fourth cut): the transcript reader holds 8.8 to 9.0 MB, not 5 MB. About 2.5 MB is the packed list; the rest is what loading the list file leaves behind (one line of it is 1.1 MB) and the 1.5 MB of the engine itself. The CPU of a repeat look is one `stat` of each of 22,500 folders (150 ms) and is not near one hundredth of Node's; only fewer `stat` calls (a smaller scope, such as the folders of live sessions, or file events) can lower it. File events are built since (see Event mode below for the measured repeat look). The readers are not wired to the engine and must not be until this is met.
  Sixth cut (2026-12-25, same Mac, first listing with no list, `LISTONLY=1 ownersbench`): the folder names of a listing are packed in one buffer (`Packed` in `transcripts.rs`) and sorted by index, so no name is copied. Footprint of the first listing: 6.4 MB before, 5.67 to 5.83 MB after. Still **not met** (0.7 to 0.8 MB over the 5 MB bar); the 50-question look (8.1 to 8.7 MB) and the CPU bar are also still open. The merge with main was resolved on a machine with no Rust toolchain, so CI is the first build of it.
- **Full-miss question.** A `mentioned` question over a path no transcript names reads every transcript, the costliest question of the headless reader. `Transcripts::limit_misses(gap)` limits it: after such a look for a path, a second question for the same path inside `gap` answers "named", so the item is kept and nothing is read (`full_looks` counts the full looks; test `a_full_miss_question_is_not_asked_again_inside_its_gap`). A keep is the safe side: the limit never removes an item. The engine loop builds its reader with `Transcripts::for_loop` (`rust/src/main.rs`), which sets the gap from `FULL_MISS_GAP_S` in `consts.rs` (one walk pass, 900 s, the cadence the loop already has); test `the_loop_reader_limits_full_misses_to_one_walk_pass`. Built and checked on a Mac (2026-12-25, Apple silicon, Rust 1.101): `cargo build --release`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` pass, and `cargo test --test owners` passes (20 tests, both limit tests among them). **Measured CPU** (`ownersbench transcripts 6 <history> <list> 86400000`, with `LIMIT=1` for the limited run; a made-up history of 22,500 folders from `lookreads gensessions`; two runs each): with no limit, the first full miss costs 6.3 to 6.8 s of CPU and each repeat full miss 0.36 to 0.80 s; with the limit, the first costs 3.9 to 5.5 s and the five repeat questions inside the gap cost 0.0 ms. Over one gap of 900 s the limit therefore holds the cost to one full look, and the next full look after the gap is a repeat look of about 0.4 to 0.8 s. **Result: the one hundredth bar is not met.** Node's steady CPU is 0.3 to 0.4 percent (about 3 to 4 ms each second), so one hundredth is about 0.03 to 0.04 ms each second, or 27 to 36 ms in a gap of 900 s; a repeat full look each gap is about 0.5 ms each second, roughly 15 times over that bar. The limit bounds how often the question is asked; it does not make one full look cheap. Only fewer transcripts read in a full look (for example only the files the file event stream named since the last look) can reach the bar. The engine loop does not yet ask a `mentioned` question for a path, so no live loop number exists. **Files named since the last miss (2026-12-25).** With a file level stream (`attach_file_events`), the look after a gap no longer reads every transcript: each file the stream names gets a counter value (`note_dirty_files`), a miss records the counter, and the next look for that path reads only the files named after it (`Transcripts::named_looks` counts them). Unnamed files hold what the earlier miss saw; lost events, more than 100,000 named files, another set of roots or an earlier cut-off time fall back to a full look. The skip test is assumed to only grow between two looks (sessions that are over stay over). Test `a_full_miss_after_its_gap_reads_only_the_files_the_stream_named_since` (fails on the old reader: the look visited every file). Measured on a Mac (Apple silicon, release build, 22,500 folders and files from `lookreads gensessions`, `ownersbench transcriptsmiss 5 <history> <list> <named>`, no gap so each question is a look, two runs each): the first full miss costs 5.3 to 6.2 s of CPU; each repeat miss costs 0.01 to 0.04 ms with 1 file named and 0.10 to 0.35 ms with 20 named, against 0.36 to 0.80 s for a repeat full miss before. One hundredth of Node's steady CPU is 27 to 36 ms in a gap of 900 s, so the bar is met with about 100 times to 1,000 times to spare. Peak footprint of the bench is 32.7 MB, set by the first full look, not the repeat. Not measured: a real session store, and a live loop turn (the loop still asks no `mentioned` question for a path).
- **Event mode.** `Transcripts::attach_events` makes a look trust every chunk of the kept list that holds no folder the file event stream named (no `lstat`; `folders_trusted` counts those chunks): `note_dirty` takes the named folders, `events_lost` makes the next look check every folder again, and a named history folder itself makes a whole look. The run loop feeds both from the same stream as `Walker::apply` (`WalkJob.transcripts`, `events_once` in `run.rs`). The engine binary builds the reader (`main.rs`: history folder from `settings::history_dir`, list kept in `transcripts.list` in the settings folder), attaches events and adds the history folder to the stream's roots; with no history folder or no stream it passes `None`. The judge reads transcripts through the same reader (`with_transcripts` in `main.rs`), so each loop turn that judges a folder asks it. Not done: no Mac CPU number exists for the event-fed repeat look against the one hundredth bar (the repeat look measured above is the unfed one). The loop calls the reader as an owner pass: `run::TranscriptJob` takes the history stream each turn (`events`), reads no folder and logs nothing when the stream named nothing, and otherwise calls `refresh` and logs one `transcripts` line with the folders named, the folders opened and the CPU ms (`main.rs` builds it when a history folder and a stream exist). Measured on a Mac (2026-12-25, Apple silicon, macOS 26.4, release build, `ownersbench transcriptsevents 100 <history> <list file> <named>`, a history of about 22,860 folders read only, `/usr/bin/time -l`): the first look in event mode opens every folder and costs 1.7 to 2.6 s of CPU. A repeat look (`refresh` after one folder was named, 100 looks, four runs) opens no folder and costs 28 to 31 ms of CPU for each look (named 1: 28.1, 30.2 and 29.6 ms; named 5: 30.7 ms). Peak memory footprint of the process is 29.5 to 29.8 MB, over the 5 MB bar. 30 ms at a look each second is about 1,000 times the 0.03 ms bar: the cost is the walk over the kept list, which a refresh does not yet skip.  That measurement was taken on the list before the packed-list reader merged; it is to be taken again on the packed list. Re-measured on the packed list (2026-12-25, Apple silicon, release build, history of about 23,000 folders, 7,200 of them projects, same command, two runs each): a refresh the stream named nothing for now skips the walk over the kept list (`kept_walks` counts the walks; test `a_refresh_the_stream_named_nothing_for_does_not_walk_the_kept_list`) and costs 0.006 ms of CPU for each look (0.6 ms in 100 looks), which meets the 0.03 ms bar. A refresh after one folder was named still walks the list's chunks: 3.4 and 4.1 ms for each look (named 1), 3.6 and 4.1 ms (named 5), over 100 times the bar, so it is not met; the walk visits all chunks to find the named one. Peak memory footprint of the process: 3.7 MB (6.6 MB on the run that made the list), under the 5 MB bar once the list exists. The timed look of the engine turn also stays: every 30 s (`TRANSCRIPT_LOOK_EVERY_S`, `Transcripts::look`) it logs a `transcripts` line with `opened` and `cpuMs`; test `the_loop_takes_a_transcript_look_and_logs_the_folders_it_opened`. Second measurement (`transcpu <history> events`, `rust/src/bin/transcpu.rs`, made-up history of 21,169 folders, 27 by 27 by 28, one transcript each, Apple silicon, 2026-12-25): the first look 988 ms CPU; three repeat looks 1.4 ms CPU each, 756 chunks trusted for each look, no folder opened. Without events the same tree costs 84 to 104 ms for each repeat look. The tree is made up and Node's own number on it was not run. Third measurement (2026-12-25, same Mac, same made-up history of 21,169 folders, three runs of `transcpu <history> events changed`): the first look 1.3 to 1.4 s CPU; the three repeat looks 3.2 to 3.4 ms CPU each; a look after one new folder with one transcript was made directly under the history folder 83 to 110 ms CPU (the history folder itself was named, so the look checks every folder again, and opens 2); the look after that 3.3 to 3.4 ms. A loop turn with the stream running (`swarmjanitor-rs --dir <settings> --walk-root <small folder> --turns 30`, `CLAUDE_CONFIG_DIR` on a made-up config whose `projects` is that history, a new folder with a transcript made two levels down after 14 s and another folder 4 s later): the first turn's `transcripts` line opened 21,169 folders for 1,486 ms CPU; the turns the stream named nothing for logged nothing; the two turns it named logged `transcripts` with `named` 2 and 1, `opened` 2 and 2, `cpuMs` 4 and 4. Peak memory footprint of the whole run (`/usr/bin/time -l`): 2,982,296 bytes, under the 5 MB bar. The measurement of a look with a folder that really changed and of a loop turn with the stream running is done; Node's own numbers on this made-up tree were not run, so the one hundredth ratio is not stated. With a file level stream (`attach_file_events`, below) the loop also feeds the files the stream named; the engine binary builds its reader with `Transcripts::for_loop` and then `attach_file_events`.
- **Event mode, read with `/usr/bin/time -l` (2026-12-25).** Same Mac (Apple silicon, macOS 26.4, release build), same kind of made-up history (21,169 folders, one transcript each, 27 by 27 by 28 under the root). `transcpu <history> events <repeats>` (the third argument is new: the number of repeat looks after the first) was run under `/usr/bin/time -l` three times each with 0, 100 and 400 repeat looks. User plus system CPU of the whole process: 1.04 to 1.39 s with 0 repeats (the first look and the start), 1.30 to 1.62 s with 100, 2.00 to 2.27 s with 400. With the events on, every repeat look trusted all 756 chunks and opened no folder (`folders_read` stayed at 21,169, the first look's count). From the 100 and 400 runs, a repeat look costs about 2.4 ms ((2.20 - 1.48) s over 300 looks; the runs vary by about 0.2 s, so read it as 2 to 3 ms). That is under the one hundredth bar of about 27 ms (met, at about one tenth of it; the in-process `getrusage` reading above, 0.9 to 2.3 ms, agrees). Peak memory footprint: 3.06 to 3.21 MB in every run, so it does not grow with the number of looks. The 0.15 ms reading of the bar is a different question (see the 500-session section below). Not measured: Node's own number on this tree, so 27 ms is one hundredth of the walk's repeat pass, not of a Node transcript look; a real session store.
- The process owner, the process list, the board reader and the command and headless readers were measured on a Mac too (section "The loop's look reads on a Mac" at the end); they have no budget row of their own yet. The desktop and transcript readers have the rows above.
- `owners::ask_readers` ports `askOwners` of `src/judge.mjs`: it asks the readers in order (desktop, headless, a board, each owner command) and gives `Mine` on the first `no`, `Over` when any reader said `yes`, `NotMine` when every reader said `not mine`, and `Unknown` only when no reader could be loaded. So a `not mine` from a board or a command no longer hides a `yes` of a session reader. Tests: `owners::reader_tests` (Linux musl, built with `rust-lld`; not a Mac number). `owners::set::OwnerSet` loads the desktop, headless and process readers once per look (a reader whose records cannot be read is left out) and answers `of_folder` and `of_process` through it, with boards and commands handed in as extra readers; the free `owner_of_folder` and `owner_of_process` stay as the no-reader answer. Written without a Rust toolchain on the build machine: not yet compiled or run, so it needs `cargo test --locked set::tests`, clippy and fmt on a machine that has one.
- **Named-folder lookup in the repeat look (2026-12-25).** A refresh after the stream named folders no longer walks every chunk of the kept list: the chunks lie sorted by folder, so `Kept::first_of` finds the first chunk of each named folder by binary search and only those folders' chunks are visited (`chunks_visited` counts them; test `a_refresh_after_a_named_folder_looks_up_its_chunks_and_visits_no_other`). Measured on a Mac (2026-12-25, Apple silicon, release build, `ownersbench transcriptsevents 100 <history> <list file> <named>`, a history of 23,301 folders read only, two runs each): a repeat look after one folder was named costs 0.016 and 0.018 ms of CPU for each look (1.6 and 1.8 ms in 100 looks), down from 3.4 to 4.1 ms, under the 0.03 ms bar. After five folders were named it costs 0.035 and 0.067 ms for each look (3.5 and 6.7 ms in 100 looks), over the bar; it opens no folder and trusts the rest. Peak footprint 6.8 to 6.9 MB on the runs that made the list. The first look with a list costs 197 to 209 ms.
- **Event-fed look, measured on a Mac (OSS-5915).** `lookreads transcriptsfed <root> <passes> [bylist]` feeds the reader above from `sys::start_events` and `sys::take_dirty` and prints the CPU of each look and `trusted`, the folders it trusted with no `lstat` (`folders_trusted`). Measured (Apple silicon, release build, a made-up history of 22,500 folders and 22,500 session files from `lookreads gensessions`, two runs, 5 repeat looks each, `bylist` so the look reads the list of folders): the first look stats every folder and costs 3.6 to 4.7 s of CPU; each repeat look stats no folder, as designed, and still costs 265 to 345 ms of CPU. Footprint peak 26.5 MB (`/usr/bin/time -l`), most of it the first look's list. **Result: the feed removes the folder stats, not the cost.** The repeat cost is not the folder stat but the size check of each session file (`fs::metadata`, plus an `exists` when a working folder is named), because a file that only grew does not change its folder, so a folder level stream cannot say it is unchanged. The one hundredth bar is not met by this change. The lever left is the file level flag (`kFSEventStreamCreateFlagFileEvents`): name the files that grew and size-check only those. The run loop feeds the reader (`run.rs`), but no loop turn asks it a question yet.
- **File-fed look, measured on a Mac (OSS-5915).** The lever is built, and was measured on the reader before the packed kept list replaced it (the merged reader is not re-measured: the build machine for this change had no Rust toolchain). `start_events_with_files` turns on the file level flag for the history folder only (the other roots stay folder level, so a build writing a source tree names no file). `events::Queue` keeps a file only when its name ends in `.jsonl` (`Dirty::files`, at most 100,000, then `files_lost`); a file made, removed or renamed also names its folder. `Transcripts::attach_file_events` and `note_dirty_files` make a look trust the time and size kept for every file the stream did not name (`files_trusted`, no `stat`),. Same tree and tool as above (22,500 folders and files, `bylist`, release build, ad-hoc signed, `lookreads transcriptsfed <root> 5 bylist`): each repeat look costs **57 to 71 ms** of CPU (two runs, 4 repeat looks each), down from 308 to 344 ms with the folder level feed (`folderlevel` argument, same run), a fall of about 4.8 times. The first look is unchanged (2.6 to 4.5 s). Peak footprint 31.3 MB against 26.7 MB: the kept time and size of each file cost about 4.6 MB. What is left is the work in memory of 22,500 questions (a key, two lookups and a copy of the kept hit each). No Node number for this look is recorded, so the one hundredth bar is still not shown met. Tests: `tests/owners.rs` (three file-fed looks), `events::tests` (file queue and its bound).
- **File-fed look on the packed reader, measured on a Mac (OSS-5915, 2026-12-25).** `tests/owners.rs` (16 tests), `tests/owners_questions.rs` (4) and the `events` unit tests (7) compile and pass in a release build. Same tool and tree as above (22,500 folders and files from `lookreads gensessions`, release build, `lookreads transcriptsfed <root> <passes>`, `/usr/bin/time -l`). **Questions that name a working folder**: each repeat look costs 44 to 82 ms of CPU (two runs, three repeat looks each; the first look 2.0 to 2.7 s), peak footprint 16.9 MB. That is under the 230 to 300 ms the ticket names, and the file feed is what keeps it there. **Questions that give no working folder (`bylist`)**: each repeat look costs 94 to 108 s of CPU (one run, four repeat looks), 22,500 folders trusted with no `lstat`, peak footprint 18.2 MB. Cause: each question walks every chunk of the packed list to find its session name, so a look is 22,500 questions times 22,500 names; the older reader measured above answered from a map and cost 57 to 71 ms. Result: the repeat cost the ticket names is met for questions with a working folder; the by-list look needs a name index (or one pass that answers all questions of a look) before the one hundredth bar can be tested, and no Node number for this look is recorded.
- **Name index for the by-list look (OSS-5915, 2026-12-25).** A question that gives no working folder now finds its session by a sorted index of `(hash of name, chunk)`, 8 bytes for each transcript, built by the first such question of a list and dropped when a chunk changes; it walks only the chunks whose name hash matches (`Transcripts::chunks_walked`). Same tool and tree as above (22,500 folders and files, release build, `lookreads transcriptsfed <root> 5 bylist`, `/usr/bin/time -l`, two runs): each repeat look costs **81 to 92 ms** of CPU (94 to 108 s before), 22,500 folders trusted with no `lstat`, peak footprint 18.5 MB (18.2 MB before). First look 3.7 to 4.3 s. Tests: `tests/owners.rs` (20 tests, one new) pass. Still open: no Node number for this look is recorded, so the one hundredth bar is not shown met; and the peak footprint is above the 5 MB bar for this tree.
- **Node number for the repeat look, and the ratio (OSS-5915, 2026-12-25).** Same Mac and tool family as above, a made-up history of 22,500 folders and 22,500 session files (`lookreads gensessions <root> 22500`). Node is `node ops/transcript-look-bench.mjs <root> <passes>` (`shortScratchesOf` once for each of the 22,500 sessions in each pass): 1 pass 3.9 s of CPU, 21 passes 14.0 to 14.8 s (two runs each), so a repeat pass costs **505 to 543 ms** of CPU (peak footprint 49 MB at 1 pass, 69 MB at 6). Rust is `lookreads transcriptsfed <root> 5 bylist` (file-fed, name index): repeat looks 44 to 108 ms (two runs, four repeat looks each), first look 3.5 to 4.4 s, peak footprint 19.2 MB. **Ratio Rust to Node for a repeat look: 0.08 to 0.21, about one twelfth to one fifth, not one hundredth.** The one hundredth bar (about 5 ms here) is **not met**. Node is not fed by events, so it stats each session file each pass; Rust still pays the work in memory of 22,500 questions (a key, a hash lookup and a copy of the kept hit each). Only a look that answers fewer questions (the sessions the file stream named, not every session) can go under the bar. Not measured: a real session store.
- **Repeat look of the loop's transcript owner pass, measured on a Mac (2026-12-25).** The pass is built: `run::TranscriptJob` takes the history stream each turn, and `main.rs` builds it with the file level stream and the packed list (test `the_transcript_job_reads_on_the_first_turn_and_when_the_stream_names_something`). Measured with the real loop on current main (Apple silicon, macOS 26.4, release build, `swarmjanitor-rs --dir <settings> --walk-root <small folder> --turns 30` under `/usr/bin/time -l`, `CLAUDE_CONFIG_DIR` on a made-up config whose `projects` is a made-up history of 22,500 folders from `lookreads gensessions`, kept list present, three runs): a turn the stream named nothing for logs nothing and opens no folder. A turn after a session file grew in an existing folder (the usual case; `named` 1, five looks in two runs) opened 0 folders and cost 0 ms of CPU by the loop's millisecond clock (under 1 ms). A look after a new folder was made under the history (`named` 3) opened 3 folders and cost 295 to 325 ms, because the history folder itself was named and the look checks every chunk again. The first turn with a kept list cost 296 to 297 ms; with no list (first run) it opened 22,501 folders for 1,863 ms. Peak footprint of the whole loop: 5.06 MB with a kept list (5.42 MB on the run that wrote the list), about 0.06 MB over the 5 MB bar. Not measured: Node's number on this tree under the loop, so the one hundredth ratio is not stated; a real session store. A made-up tree, not a real one.
- **Live loop turn that asks a `mentioned` question for a path, measured on a Mac (2026-12-26).** The judge asks the headless reader about each folder the cache did not answer; a folder with an over headless session whose working folder is that path reaches `Transcripts::mentioned` through the loop's own reader (`for_loop`, file events attached). Measured with the real loop (Apple silicon, macOS 26.4, release build, `swarmjanitor-rs --dir <settings> --walk-root <folder> --turns 4` under `/usr/bin/time -l`, `HOME` and `CLAUDE_CONFIG_DIR` on a made-up home whose `projects` holds 22,500 folders from `lookreads gensessions`, each walk folder a made-up repository with an over headless session file): the first walk's `cpuMs` is 2,138 to 2,208 ms for 1, 5 and 20 questions alike (one full look; the cost does not grow with the number of folders asked), peak footprint 15.0 to 15.2 MB; with the kept list from an earlier run present, 20 questions cost 694 ms in the walk and 0 ms in the transcript pass. With no folder to judge, the transcript pass alone costs 670 ms on its first turn. **Result: the first full look is far over the one hundredth bar (27 to 36 ms in a gap of 900 s), and the 5 MB footprint bar is not met in a loop that judges (15 MB).** Not measured: the repeat walk after the gap of 900 s with the file event stream naming files (`WALK_EVERY_S` fixes the walk cadence, so it needs a 16 minute run), and a real session store. A made-up tree. The script that built the home is `.proof/loopmiss.sh` of the run and is not kept in the repository.

- **Look that answers only the sessions the stream named (OSS-5930, 2026-12-25).** `Transcripts::keep_answers` (needs `attach_file_events`) keeps the last answer of each session with the working folders it was asked with; `short_scratches_of` gives that answer back with no read for a session whose transcript the stream did not name since (`answers_kept`), and `named_sessions` lists the sessions the stream did name, so a look can ask only those. Lost events drop every kept answer. The engine binary turns it on beside `attach_file_events`. Test: `a_look_answers_only_the_sessions_the_stream_named_and_keeps_the_other_answers` in `tests/owners.rs` (21 tests in the file pass in a release build on the Mac). Measured on an Apple silicon Mac (release build, ad-hoc signed, 22,500 folders and sessions from `lookreads gensessions`, `lookreads transcriptsfed <root> 6 bylist keep`, `/usr/bin/time -l`): asking every session each look and getting the kept answers costs **15.7 to 20.7 ms** of CPU for each repeat look (one run, five looks), against Node's 505 to 543 ms above: a ratio of about 0.03 to 0.04, not one hundredth. Asking only the named sessions (`... bylist keep named`, two runs, five repeat looks each, nothing changed between looks) costs **0.01 ms** for each repeat look, under the bar of about 5 ms; the first look costs 3.4 to 3.5 s and the peak footprint is 27.3 MB, above 5 MB. The one hundredth CPU bar is met for a look that asks only the named sessions and an idle history; no look in the engine does that yet, because the readers (`headless.rs`, `desktop.rs`) still ask for every session each pass, so with them the repeat look is the 16 to 21 ms above. Not measured: a look after sessions changed, and a real session store.
- **Build, tests and repeat-look CPU re-run on a Mac (OSS-5930, 2026-12-25).** Apple silicon, macOS 26.4, Rust 1.101.0, current branch head: `cargo build --release --locked --all-targets`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` are clean; `tests/owners.rs` (21 tests) and `tests/owners_questions.rs` (4) pass in a release build. `lookreads transcriptsfed <root> 6 bylist keep named` on 22,500 folders and sessions (two runs, five repeat looks each): each repeat look costs **0.00 to 0.01 ms** of CPU, first look 3.4 to 3.9 s, peak footprint 28.1 MB. Without `named` (`... bylist keep`, one run): repeat looks 8.7 to 20.1 ms, first look 3.5 s. Same result as the row above: the bar of about 5 ms is met only for a look that asks the named sessions. Re-run on the head merged with main (2026-12-25, same Mac, release build): clippy with warnings denied and `cargo fmt --check` clean; `tests/owners.rs` (22 tests) and `tests/owners_questions.rs` (4) pass; `lookreads transcriptsfed <root> 6 bylist keep named`, two runs, five repeat looks each: 0.00 to 0.01 ms of CPU for each repeat look, first look 3.9 to 4.0 s, peak footprint 30.0 MB.

### Owner readers cadence (decision 2026-12-25)

At 500 sessions on a 2 minute pass, the desktop, headless, transcript and board-in-memory readers miss the CPU bar of 0.03 ms each second by 6x, 36x, 3x and 3x (figures from the ticket that measured them; no run of ours repeats them yet). Decision: a slower pass, not kept answers. Each reader's pass grows by its miss, so its CPU each second falls to the bar. The values are in `consts.rs` and `rust/tests/parts.rs` pins them.

| Reader | Pass |
|---|---|
| Desktop | 12 minutes (`DESKTOP_PASS_EVERY_S`) |
| Headless | 72 minutes (`HEADLESS_PASS_EVERY_S`) |
| Transcripts | 6 minutes (`TRANSCRIPTS_PASS_EVERY_S`) |
| Board in memory | 6 minutes (`BOARD_PASS_EVERY_S`) |

Cost: an answer can be as old as its pass, so a session that ends is cleared later. Undo: lower a constant. The run loop now has `OwnerJob` (`run::run_all`): each reader runs at its own pass and logs one `owners` line with its CPU (a unit test on Linux proves the cadence; the engine's `main` does not pass the readers yet, as their inputs are not settled). Measured again on an Apple silicon Mac (macOS 26.4, release build, 2026-12-25, `lookreads <reader> ... 1` against `... 11` on a made-up tree of 500 sessions, the difference over 10 repeat passes): a repeat pass costs 18.4 ms (desktop), 123 ms (headless), 3.2 ms (transcripts) and 0.7 ms (board in memory). At the new passes that is 0.026, 0.028, 0.009 and 0.002 ms each second, all under the bar of 0.03. Footprint 1.9 to 3.3 MB for each reader alone. The tree is made up; a real session store was not measured. Still open before the engine wires the readers: their inputs.

## The disk walk and its cache in Rust (preview, OSS-5004)

Ported from `src/slow.mjs`, `src/cache.mjs`, `src/worktrees-find.mjs`, `src/worktree-git.mjs` and `src/worktree-liveness.mjs`, plus `guardedGit` and `protectedBranches` of `src/judge.mjs`. It reads only. Where each part lives: `find.rs` (repository finder, scratch folders), `walk.rs` (folder-time cache and the walk that rests), `cache.rs` (when a cached keep answers without a look), `gitq.rs` (porcelain parse, guarded git arguments, protected branches), `liveness.rs` (live folders, lsof parse). The three constants the walk takes from the judge (`PROTECTED_BRANCHES`, `GIT_SAFE`, `GIT_POINTERS`) are in `consts.rs`, so the judge port reads the same values.

- **Same candidates as Node.** `test/rust-walk-parity.test.mjs` builds a tree of 50,000 folders and `rust/tests/walk_port.rs` builds the same tree; each compares to `rust/tests/fixtures/walk-50k.json` (100 repositories, 320 plain folders).
- **Rests while memory is hot.** `Pacer` waits before each folder while the hot flag is set, and rests `WALK_REST_MS` after each `SLICE_MS` of work, as `slowPass` does with `hold` and `pause`.
- **Folder cache.** One record for each folder: name, time, end of subtree (18 bytes plus the name), no path kept. The first pass opens every folder; a repeat pass reads one `lstat` for each folder and opens none unless its time changed. Same caveat as above: a file written deeper down does not change a folder's time.

Measured on Linux (musl, release build, a tree of 50,000 folders; a Linux number, not a Mac number), `rust/target/<target>/release/walkcpu <root>` against `walkDirs` of `src/walk.mjs` over the same tree (`process.cpuUsage`), two repeat passes each:

| Walk | CPU, repeat pass with nothing changed | Peak memory |
|---|---|---|
| Node (`walkDirs`, reads every folder each time) | 239.5 ms and 206.4 ms | 63 MB |
| Rust folder-time cache | 88.0 ms and 55.2 ms | 5.9 MB (cache itself 1.5 MB) |

First pass: Rust 2,214 ms (cold), Node 367 ms. The Rust first pass is slower on this machine: it stats each folder as well as reading it. The Mac run is in the next section.

Mac, same two measures on one tree (2026-12-25, Apple silicon, macOS 26.4, release build, ad-hoc signed, a tree of 40,000 folders made by `walk gen`). Node: `node scripts/walk-cpu.mjs <root> 3` (`walkDirs`, `process.cpuUsage`). Rust: `events repeat <root> 5 3` while `events touch <root> 100` ran every three seconds in another process (about 100 folders named for each pass):

| Walk | CPU, repeat pass | Share of Node |
|---|---|---|
| Node `walkDirs`, three passes | 2,643.5, 2,540.1 and 2,391.4 ms | 100 percent |
| Rust event-fed pass (`events repeat`), 5 passes, 505 folders opened in all | 7.49 ms a pass (37.47 ms in total) | about 0.3 percent (1 in 340) |
| Rust folder-times pass inside the same `events repeat` run | 319.5 ms | about 12 percent |

The Linux figures above are 206 to 240 ms for Node on 50,000 folders; the Mac Node walk is about ten times that, and the Rust event-fed pass is under one hundredth of Node's (about 26 ms) on the Mac tree. Footprint of the `events repeat` process: 3.46 MB after the cache fill, 3.75 MB peak after the rounds.

### The slow pass, the cache file and the loop (preview, OSS-5004, second part)

- `json.rs` is a small reader for the Node engine's `cache.json` (no `serde`); `cachefile.rs` reads format 4 (one head line, then one line for each chunk of verdicts) a line at a time and gives each verdict as an own keep, a keep held for a while, or a look keep number. The write side is `cachefile.rs`'s writer (see "Mac measurement" below); the loop does not call it. The fixture `rust/tests/fixtures/cache-format4.json` was written by `src/cache.mjs` itself.
- `slow.rs` ports the loop of `slowPass` for a walk with no look: an own keep holds without a look at the item until its `until`, then its print is read; the others are named in `asked` for the judge (OSS-5003). Keeps held for a while and look keeps are reused in Node only with the walk's look, so here they are asked again. That costs time and removes nothing.
- `run::run_with` runs the walk at its first turn and then every `WALK_EVERY_S` turns when `--walk-root <folder>` is given, and logs one `walk` line (folders, opened, changed, cache verdicts, candidates, cached, checked, CPU ms). The binary's `hot` reads `kern.memorystatus_vm_pressure_level` (2 or 4 is hot) through `sys::pressure_level`; the walk waits while it is hot and rests `WALK_REST_MS` after each slice. Tests: `rust/tests/slow_port.rs`.
- The process list is a second job of the loop (`run::run_jobs`, `ProcessJob`): every `PROCESS_LIST_EVERY_S` turns it calls `readings::processes_where` with the candidate rule `readings::orphan_of` (own user, parent pid 1) and logs one `processes` line (candidates, CPU ms). `processes_where` reads the raw `KERN_PROC_ALL` table once and builds a `Process` only for an entry the rule accepts. Offsets are those of the 648-byte `kinfo_proc` (pid 40, uid 420, ppid 560, comm 243); the pid and uid offsets are checked on a Mac by a test that finds the test's own process. Footprint and CPU are left at zero until the chosen candidates are read.
- Decision (2026-12-25): the Node engine owns `cache.json`. The Rust loop reads it and does not write it, as long as the Node engine runs: the writer in `cachefile.rs` exists and is tested, but no loop calls it. A Rust loop that writes the file needs verdicts of its own. The judge's rules and folder questions are ported (see the judge section below), and the loop hands the judge its own look and the owner set (`lookread::Owners::ask`, the desktop records, then the headless files, then board runs, in the Node order; see "The judge with a real owner in the loop"). What keeps the decision in force is that owner commands are not run and the look print has no owner list, so its verdicts and keeps do not always match Node's, and a file of them could hold folders that Node would remove. When the Rust engine replaces the Node engine, it takes the file over in the same format 4, so Node can still read it (the fixture `cache-format4.json` pins the format); until then the two never write one file.
- `lookprint.rs` ports `lookPrint` (SHA-256, no crate): the print of a walk's look equals Node's for the same inputs (test: `the_look_print_equals_what_node_prints`), so a look keep can be matched by either engine. The rules part of the print arrives as JSON text until the rule registry is ported.
- `slow::record_judged` records a judged own keep after the check (a pure step: the print read before and after must match; a removal and the held, look and transient keeps are not recorded). Not done: the loop calling the `cache.json` writer (it waits for the loop's own look: rule registry, owner and process lists, and its keeps; see the decision above), and the Mac measurement now stands in the next section. A walk blocks the one-second watch while it runs (it is paced, so a first pass of 40,000 folders takes tens of seconds); a thread or a slice per turn is a later call.


### Cargo build and test on Linux (preview, OSS-5540)

All numbers here are Linux, never a Mac number. Machine: x86_64 Linux with Rust 1.101 from rustup and no C compiler, so the musl target was used with `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld`.

- `cargo test --locked --target x86_64-unknown-linux-musl` on the crate as it stands (the `events` trial program now builds to a one-line message off a Mac, so no file is left out): 95 tests passed, 0 failed (Linux, 2026-12-25, measured before main's later Rust changes were merged in; this checkout has no cargo to repeat it), among them the `events::tests` and `run::tests` ones. `RUSTFLAGS="-C linker=rust-lld -C link-self-contained=yes"` links without a C compiler.
- `cargo clippy --locked --target x86_64-unknown-linux-musl --all-targets -- -D warnings` and `cargo fmt --check`: no finding (Linux).
- `cargo build --release --locked` for `swarmjanitor-rs`, `walk`, `walkcpu` and `pressure` on musl: built; `ls -l` of `swarmjanitor-rs` shows 458,360 bytes (disk size, not memory).
- Not done on Linux: the `events` stream itself and every Mac measurement; the Mac section below holds them.

### Cargo build, test, lint and Mac measurement (preview, OSS-5540)

Machine: Apple silicon Mac, Rust 1.101.0 from rustup, 2026-12-25. These are Mac numbers.

- `cargo build --release --locked`: built every binary, including `events`. `cargo test --locked`: 34 tests passed, 0 failed (lib 7, `events` 1, `walk` 1, `no_harm` 5, `parts` 2, `slow_port` 8, `walk_port` 10). `cargo clippy --locked --all-targets -- -D warnings`: no warning. `cargo fmt --check`: no difference.
- Idle engine, `/usr/bin/time -l swarmjanitor-rs --dir <empty> --turns 2`: peak memory footprint 1,048,912 bytes (bar: 2,097,152); 0.00 s user and 0.00 s system; binary 353,008 bytes on disk.
- `events watch <root> 3`, idle: peak memory footprint 1,638,784 bytes.
- Walk, a tree of 25,051 folders, `walkcpu` against `walkDirs` of `src/walk.mjs` (`process.cpuUsage`):

| Walk | CPU, first pass | CPU, repeat pass with nothing changed | Peak memory footprint |
|---|---|---|---|
| Node `walkDirs` | 1,940 ms | 1,786 ms and 1,743 ms | 20.5 MB |
| Rust folder-time cache (two runs) | 1,958 and 1,865 ms | 163 and 213 ms; 207 and 216 ms | 5.6 MB |

The repeat pass costs about one ninth of the Node walk in CPU and about 0.27 times its memory. The one hundredth CPU bar is not met by the folder-time pass (the stat of every folder is the floor, as the design above says) and the memory is above 5 MB at this tree size. The `events` design above is the one that meets the bar. `getattrlistbulk` and the memory pressure event are measured in the section after these two.

### Mac measurement of the engine's walk, with `getattrlistbulk` (2026-12-25)

`sys::list_subfolders` reads the folders under one folder with `getattrlistbulk` on a Mac (8 KB buffer, name and object type, no stat for each entry) and with `read_dir` elsewhere; the walk calls it when it opens a folder. `rust/tests/bulk.rs` checks it against folders, links, files, long names and more entries than one buffer holds. Measured on an Apple silicon Mac (macOS 26.4, arm64, Rust release build), a tree of 40,000 folders (8 wide at the top, 6 wide below, 6 deep), `walkcpu <root>` and `/usr/bin/time -l` ("peak memory footprint"), two runs each:

| Walk | First pass CPU | Repeat pass CPU (nothing changed) | Peak footprint |
|---|---|---|---|
| Rust, `read_dir` (before) | 2,681 and 2,771 ms | 308 to 321 ms | 7.57 MB |
| Rust, `getattrlistbulk` (after) | 2,695 and 2,482 ms | 304 to 337 ms | 7.54 to 7.57 MB |
| Node `walkDirs`, full read each pass (`process.cpuUsage`) | 2,861 ms | 2,676 ms | 20.3 MB |

Result: `getattrlistbulk` changes nothing measurable here. The first pass is dominated by one `lstat` for each folder and the repeat pass reads nothing else, so the listing call is not the cost. Bars: the repeat pass costs about one ninth of Node's CPU (310 against 2,676 ms), not one hundredth, and the peak footprint is 7.5 MB, not 5 MB. Neither bar is met by this walk. The earlier trial number (117 to 133 ms, 6.2 MB) came from the `walk` trial program, which keeps a path arena and a hash set; the engine's walk keeps a name arena and builds a `Vec` of names for each opened folder, and costs more on this tree. The cache itself is 1.3 MB; where the other 5 to 6 MB of footprint goes is found in the next paragraph.

Where the footprint went (2026-12-25, same Mac, a tree of 40,215 folders, release build, `/usr/bin/time -l`): the first pass returned the path of every new folder as a `String` in `Pass::changed`, 40,215 small allocations, about 2.1 MB of the 7.0 MB peak. `Walker::pass_with` hands each changed folder to a callback and keeps none; the engine's `walk_once` and `walkcpu` use it and only count. Peak footprint fell from 7.00 MB to 4.87 MB, two runs each (4,882,792 and 4,866,408 bytes), under the 5 MB bar. `rust/tests/walk_port.rs` (`a_pass_can_report_changes_without_holding_their_paths`) pins it. The rest is the cache (1.3 MB, old and new copy alive in a repeat pass) and the floor.

CPU is still not at the bar, and the cause is the design, not the code: the repeat pass is one `lstat` for each of 40,215 folders. It costs 260 to 337 ms in the engine's walk, and the trial program `walk` (path arena, hash set, no engine code) measured 172 to 276 ms on the same Mac and the same tree, so the engine is at that floor (the 117 to 133 ms of the earlier trial was a quieter machine). One hundredth of Node's repeat pass (2,676 ms) is about 27 ms. Only the file event stream design above (0.5 ms for 100 changed folders) is under it; the folder-times pass cannot be.

Memory pressure: `pressure` (libdispatch memory pressure source) was started on this Mac and waited 6 seconds; the level read 1 (normal) and no event arrived, 7.2 ms CPU at start. A real warn or critical event was not seen, and none was forced: `memory_pressure -S` needs root and filling memory on a shared machine is a risk the owner has not approved. The engine's hot check (`kern.memorystatus_vm_pressure_level` through `sys::pressure_level`) is unit-tested only.

### The cache file written, and look keeps read (OSS-5493)

`cachefile.rs` now also writes the Node `cache.json` (format 4: a first line of everything but the verdicts, kept as it was read, then one line for each 1,000 verdicts) and reads the look keeps (`keeps`). It is the one part allowed to write a file, and only `cache.json`, through a temporary file and a rename, and it removes that temporary file when a write fails; `tests/no_harm.rs` pins both. A kept verdict of the item's own keeps every field Node wrote (`at`, `liftsAt`, ...), so Node reuses it as it was. `slow::slow_pass_with` takes the walk's look: a number verdict (or a held one before its time) keeps the item only under its own look and rule, and a keep found with room is asked again while space is low. With no look, nothing changes. Tests: `rust/tests/slow_port.rs`. Built and tested on Linux (musl target, self-linked; `events` bin stubbed because it links Apple frameworks): `slow_port`, `no_harm`, `walk_port` and `parts` pass, and clippy and fmt are clean. The Node engine reads a file the Rust build wrote: `test/rust-cache-write.test.mjs` runs `readCache` of `src/cache.mjs` on `rust/tests/fixtures/cache-written-by-rust.json` and finds every verdict Node wrote into `cache-format4.json` (Rust leaves out `question: 0`, which Node reads as no question); `slow_port.rs` pins the fixture bytes.

Measured (2026-12-25, Apple silicon Mac, release build, `/usr/bin/time -l`), a cache of 90,000 verdicts written by `src/cache.mjs` (6,382,416 bytes). `cachecheck <in> <out>` reads it and writes it back: the output is the same size, 6,382,416 bytes, and `readCache` finds 90,000 verdicts in it. Rust read and write: 99 to 234 ms to read and 343 to 566 ms in all (CPU, three runs), peak footprint 93.3 MB. Node `readCache` of the Rust file: 489 ms of CPU (a second run: 472 ms for Node's own file), peak footprint 80.8 to 80.9 MB for both files, so the Rust file costs Node no more than its own. Result: the memory bar is not met for the rewrite. `read_cache` holds every verdict at once, 93.3 MB against Node's 80.8 MB for a read. `cachefile::rewrite_cache` now does this a line at a time (below).

`cachefile::rewrite_cache(from, to, keep)` reads one line (1,000 verdicts) at a time, keeps the verdicts whose path `keep` accepts, carries each over as it was read and writes one chunk line at a time through a temporary file and a rename. Measured (2026-12-25, Apple silicon Mac, release build, `/usr/bin/time -l`, "peak memory footprint"), `cachecheck <in> <out>` on a 90,000-verdict cache of 7,375,826 bytes in format 4 (a generated file of own, held and look verdicts): peak footprint 2,834,840 bytes in three runs (the 5 MB bar is met; the whole-file read was 93.3 MB), CPU 236 to 279 ms for read and write, and the output is byte for byte the input. Node `readCache` reads the output. With a prefix that keeps 300 verdicts: 2,867,608 bytes. `rust/tests/slow_port.rs` (`a_streamed_rewrite_keeps_only_the_verdicts_asked_for_and_each_as_it_was`) pins the keep filter, the unchanged bytes of a keep-all rewrite, a file that is no cache and a broken line. Not done: the run loop still reads the whole cache with `read_cache`; it calls `rewrite_cache` with the repositories it found as `keep` in a later change.

### The loop reads only the verdicts of what it found

`cachefile::read_head` reads the first line of `cache.json` and nothing else; `cachefile::read_cache_for` reads a line at a time and keeps only the verdicts of the paths it is given. `run::walk_once` calls `read_cache_for` with the repositories the walk found, so the loop holds the head and its repositories' verdicts, never the whole file (the 90,000-verdict rewrite above held 93.3 MB). The `walk` log line gives `cacheVerdicts` (now the verdicts held for the repositories found) and `lookKeeps` (the look keeps of the head). Tests: `rust/tests/slow_port.rs` (`the_head_alone_and_only_the_wanted_verdicts_are_read`, `the_loop_holds_the_verdicts_of_the_repositories_it_found`).

Measured (2026-12-25, Apple silicon Mac, release build, `/usr/bin/time -l`, "peak memory footprint"). `readcheck <file> <paths>` on a generated 90,000-verdict cache of 9,105,021 bytes (Node `readCache` finds 90,000 verdicts in it), asking for 300 paths: peak footprint 3,195,288, 3,178,904 and 3,178,904 bytes in three runs (the 5 MB bar is met; reading the whole file held 93.3 MB), CPU 200 to 231 ms, of which the head alone is 8 to 11 ms, and all 300 verdicts found.

The readers run together: `readtogether <cache> <paths> <history dir> <list file> <days>` (`rust/src/bin/readtogether.rs`) reads the cache as above, then lists the real session store (`~/.claude/projects`: 6,937 project folders, 22,709 folders in all, 42 GB) and asks the transcripts changed in the last day whether they name a path, twice in one process. Peak footprint 39.5 to 39.7 MB (two runs; 41.7 MB peak resident after the first look, 43.9 MB after the second). CPU: the cache read adds 0.2 s, and the first look at the store adds 39.1 s (22,709 folders opened, the whole run 48 to 64 s real). A second look in the same process opens no folder (`folders_read` stays 22,709) and costs 0.65 s more. Result: the session store is far over the 5 MB bar and over any per-walk CPU budget; the cache read is not the cost. The 39 MB is the store, not the cache: the reader keeps a listing of every transcript file and the names read from the recent ones. A warm run (the list file kept from the run before) opens 3 folders instead of 22,709 but still costs 38.4 s of CPU and a peak footprint of 46.6 MB, so the cost is reading the transcripts changed in the last day for the names they hold, not listing folders. Not measured: the process and board readers beside these two, and a longer window than one day.

### The judge's rules and folder questions in Rust (preview, OSS-5538)

`rust/src/judge.rs` ports `questions` and the `no-rule-folder` and `no-rule-process` rules of `src/judge.mjs`, asked in the Node order: never reached, owner readable, owner alive or over, changed lately (one stat of the folder), in use (a process inside, a file open inside, a process naming it, a lock held inside), unsaved work (from the git answer), protected, safe to touch (a plain folder of this user, a user's process that is not the system's), idle (a walk for the first later change), then the system flags. The first keep wins, and a check that cannot run keeps the item. Everything the judge cannot read for itself comes in through `Look` (cwds, open files, process list, protected list, flagged paths, times); an unread part is `None` and keeps. `judge(item)` with no look taken still keeps, and says so. It starts no program and removes nothing: a `Remove` is only the answer.

- Idle days: 7, or 1 while space is low; the backstop is the later of the last restart and now minus the idle days.
- Tests: `rust/tests/judge_port.rs` (each question, both subjects), `rust/tests/parts.rs`.
- Not ported: rules from `rules.json`, rule kinds with their own checks, the full `inspect` walk (nested volumes, hard links), `checkoutsSaved` (the git answer comes from the owners part). No Mac measurement of the judge's memory or CPU yet; the 0.15 MB budget above stays an estimate.
- Linux run of the whole crate (not a Mac number): `cargo check`, `clippy --all-targets -D warnings` and `fmt --check` pass; `cargo test` passes in every file with `RUSTFLAGS="-Clinker=rust-lld -Clink-self-contained=yes" cargo test --locked --target x86_64-unknown-linux-musl`, since that machine has no `cc`. Code under `cfg(target_os = "macos")` was not compiled there.

### The memory spell file (preview, OSS-5530)

`spell.rs` ports the spell tracker of `src/spells.mjs` (warn or critical starts a spell, normal ends it; the carry mark is 10 minutes) and logs a `memorySpell` line when one ends. `spellfile.rs` is the one source file that writes, renames or removes: it keeps an open spell as `spell.json` in the settings folder at a stop (a temporary name, then a rename) and reads and removes it at the next start, in the shape the Node engine writes, so either engine goes on with the other's spell. `rust/tests/no_harm.rs` exempts only that file, checks that it names no other forbidden call and no other `.json` path, and that only `run.rs` calls it. Not done: the process list in the spell (`freedMb` is 0 and no hand step is seen), and the nested `tried` counts in the log line. Tests ran on Linux (musl); not run on a Mac.

## The event stream feeds the engine turn (OSS-5611)

`swarmjanitor-rs` with `--walk-root` starts the file event stream (`sys::start_events`: FSEvents, folder level, one second of coalescing, the system's own dispatch queue, so this process adds no thread). `events.rs` holds what the stream named until the next turn (each folder once, sorted; a lost event or more than 10,000 folders turns into one full pass). On a turn that is not a walk turn, `run.rs` takes the queue and calls `Walker::apply`, which re-reads only the named folders and copies every other known folder with no `lstat`; the loop logs one `events` line with `named`, `folders`, `opened`, `changed` and `cpuMs`. Another system has no stream, so the timed walk stands alone there.

Status: built, and the Rust tests of `events` and `run` pass on a Mac. Measured on an Apple silicon Mac, release build, `swarmjanitor-rs --walk-root <folder>`, one `events` log line read for the turn after 100 folders changed (a new file in each):

| Tree | Named | `cpuMs` of the `events` turn | One hundredth of Node's repeat pass (2,676 ms) |
|---|---|---|---|
| 601 folders | 97 to 99 (opened 97 to 99) | 5, 8, 9, 10 (four runs) | about 27 ms: met |
| 601 folders, re-run on the merged code (fresh tree) | 92 (opened 90) | 9 (one run; later runs on the same tree add no new file, so no folder time changes) | about 27 ms: met |
| 40,401 folders | 100 | 8, 9, 8, 9 (four runs) | about 27 ms: met |

On the 40,401-folder tree the walk before it took 3.1 to 3.6 s of CPU and long in wall time, so most touches landed while it ran and `opened` shows only 6 to 11 of the 100 named folders; the turn's cost is the copy of the known tree plus the named folders, and the 601-folder runs show every named folder opened. Peak memory footprint of the whole run on the 601-folder tree: 2.2 MB. A bug found by this run and fixed: the stream names real paths (`/private/tmp/...`), so a `--walk-root` given through a symlink (`/tmp/...`) matched no known folder and every turn opened 0 folders; `main` now resolves each root (`events::real_roots`) before the stream and the walk start.

### The full-pass limit of the event queue, built and measured

The limit is `events::MAX_DIRTY` (10,000 folders): past it, or on a dropped event, the queue gives `rescan` and the turn runs one full `Walker::pass` in place of `apply`. Built and run on an Apple silicon Mac (macOS 26.4, Rust 1.101.0, 2026-12-25): `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings` give nothing; `cargo test --locked --lib events` passes 5 tests, including the flood and the dropped event.

CPU of a full pass, release build, 52,202 folders, `walk run <root> 4 0`: cold pass 3,678 ms; steady passes 226, 219, 218 and 229 ms (stat of every folder, none opened); peak memory footprint 6.6 MB. One hundredth of Node's repeat pass is about 27 ms, so one rescan turn does not meet the CPU bar: it costs about 8 times the bar. That holds only when rescans are rare.

Forcing a real rescan did not work: a flood of 10,600 and of 12,000 new folders was named by the stream as 2 folders (it coalesces to the parent), so `rescan` stayed false and the `events` turn cost 642 and 848 ms for 8,407 and 12,002 opened folders (whole engine peak footprint 11.2 and 9.7 MB with 50,000 folders known). Only a kernel-dropped event reaches the limit, and none was seen or forced. So the rescan turn's CPU in the loop is the steady full pass above, not read from a `rescan:true` log line on a Mac.

The rescan turn is now seen as a log line on a Mac. The queue takes its limit from `SWARMJANITOR_MAX_DIRTY` when that is set (`events::Queue::from_env`; unset, the limit is `MAX_DIRTY`), so a small flood forces what the stream's coalescing hides from a big one. With the limit at 10 and a tree of 21 folders, a burst of 30 new folders gave `{"event":"events","named":0,"rescan":true,"folders":51,"opened":44,"cpuMs":2}` from the real loop and a second burst of 25 gave a second `rescan:true` line; a burst under the limit gave `rescan:false`. The new unit test `a_smaller_limit_asks_for_the_full_pass_sooner` passes with the 5 earlier ones (6 tests of `events`; fmt and clippy give nothing). What stays open: a kernel-dropped event at the real limit of 10,000 was not seen, and the full pass on 52,202 folders still costs about 8 times the CPU bar.

### Owner marks and the judge's question list (preview, OSS-5001 remainder)

- `owners::parse_owners` ports `parseOwners` of `src/virama.mjs`: the `CLAUDE_PID` and `CLAUDE_CODE_SESSION_ID` marks are read from the environment text after the known command, only when the start (within two seconds) and the command match the record; two different answers count as none. The caller gives the local offset from UTC in seconds, since `ps` prints local time and the crate has no time zone code.
- `judge::QUESTIONS` lists the steps in the order the Node judge asks them. The pure questions are ported (`owner_readable`, `protected`, `process_safe`, `rebuildable_keep`); the rules, the folder questions (in use, unsaved work, changed lately, system flags) and the look are ported in `judge_with` (see the preview section above); `judge(item)` with no look taken keeps on purpose, because an unread look fails closed.
- Tests: `rust/tests/owners_questions.rs`. Built and run on an Apple silicon Mac (macOS 26.4, Rust 1.101.0, 2026-12-25): `cargo test --locked` passes 49 tests in all, 0 failed, of which `owners_questions` is 4; `cargo clippy --locked --all-targets -- -D warnings` gives no warning and `cargo fmt --check` no difference. The memory and CPU of the whole pass with these parts is in the next section.

## A 400-process pass on a Mac (OSS-5570)

Program: `rust/src/bin/pass400.rs`, built with the release profile above. One pass reads the process list with `sysctl` (`KERN_PROC_ALL`: pid, parent, owner, start time, short name), then for the first 400 processes reads the footprint and CPU time with `proc_pid_rusage`, looks up each owner name once (`getpwuid`, cached), asks the judge for a verdict (it takes no look here, so it answers keep) and logs one line. Run it as `pass400 <processes> <passes>`.

Measured on the dev Mac (Apple silicon, macOS 26.4, 688 processes running, 400 read), peak memory read from outside by `/usr/bin/time -l` ("peak memory footprint"), CPU read inside by `getrusage` (user plus system):

| Run | Peak memory | CPU |
|---|---|---|
| Floor: start, read nothing, end (`pass400 0 0`) | 1.02 to 1.07 MB | 5.7 ms to start |
| One pass of 400 processes (three runs) | 1.85 to 1.87 MB | 12.8 to 14.1 ms in all; the first pass is about 7 ms over the floor, mostly the first owner lookups (22 owners) |
| 20 passes | 1.88 MB | 59.6 ms in all |
| 100 passes | 1.98 MB | 214.2 ms in all, so about 2.0 ms for each later pass |

Reading: a pass holds about 0.8 MB over the floor, inside the 0.9 MB budget of "Process list and owners" and far inside the 5 MB bar. The footprint of 100 passes is 0.1 MB above one pass, so the memory does not grow with the number of passes. The CPU is about 2 ms each pass, which is 0.2 percent of one core when a pass runs every second; that is about 70 times the one-hundredth bar of 0.003 percent. Nearly all of it is the 400 `proc_pid_rusage` calls (the list itself costs about 0.18 ms, as measured above), so a pass each second does not meet the CPU bar; a pass must run on a change or every few minutes, or read the footprint only for processes the judge asks about. The judge here has no rules, so its real cost is still an estimate (0.15 MB).

The field offsets of `kinfo_proc` are declared by hand and checked against the live list by `the_live_list_gives_this_process_its_own_parent_owner_and_footprint` (`cargo test --locked --bin pass400`).

The peak footprint of /bin/ps itself is not measured, because it is setuid root and needs a run as root; no run here uses a password, and an ordinary copy of it is ended by macOS at once with no output, so that is no measurement either.

## The loop's look reads on a Mac (OSS-5947)

Program: `rust/src/bin/lookreads.rs`, release profile, ad-hoc signed. It measures one part for each run, so `/usr/bin/time -l` ("peak memory footprint") is that part's own peak: `lookreads procs <all|orphan> <passes>` (the process list through `processes_where`, the whole list or the candidate rule `orphan_of`), `owners <passes>` (`ProcessOwner` built from the whole list, then one `ask` for each process), `print <rules> <passes>` (`look_print` over a rules text of that many made-up rules), and `keeps <file> <passes>` (`read_cache` and `keeps()`) on a file made by `gen <file> <keeps> <verdicts>`. The CPU is user plus system of the whole process, read inside by `getrusage`, so it includes the start. Added in the second pass: `head <file> <passes>` (`read_head`, the first line only), `found <file> <folders> <passes>` (`read_cache_for`, the first line and the verdicts of the first `<folders>` made-up folders), and the owner readers on a made-up tree of 500 sessions made by `gensessions <root> <n>`: `transcripts`, `desktop` and `headless` (each `<root> <passes>`; one history folder, one app record and one headless file for each session, each asked about once each pass), `command <passes>` (`ask_program` on `/bin/sh -c 'echo yes'`), `board <runs> <passes>` (`BoardOwner` over rows in memory, one ask for each run) and `boardfile <db> <passes>` (`Board::from_file` over a SQLite file of 3,000 runs and 3,000 tickets made with the `sqlite3` tool). Tests: `the_made_up_cache_reads_back_with_its_keeps_and_verdicts` and `the_made_up_sessions_are_read_by_each_owner` (`cargo test --locked --bin lookreads`), and `a_look_reads_the_first_line_and_only_the_verdicts_it_asks_for` (`cargo test --locked --test slow_port`).

Measured on an Apple silicon Mac (macOS 26.4, 769 processes running, 2026-12-25; the second pass below, M5, 755 processes), three runs each unless one value is shown, footprint in MB:

| Read | Peak footprint | Over the floor | CPU |
|---|---|---|---|
| Floor (`lookreads floor`: start, read the footprint, end) | 1.57 | 0 | 10.5 to 11.2 ms to start |
| Process list, candidate rule (389 built) | 2.18 | 0.61 | 11.5 to 12.3 ms in all; 100 passes 62.8 ms, so 0.5 ms for each pass |
| Process list, whole (769 built) | 2.28 | 0.71 | 11.4 to 11.9 ms in all; 100 passes 63.4 ms, so 0.5 ms for each pass |
| Owner map and 769 questions | 2.33 to 2.34 | 0.76 to 0.77 | 10.2 to 12.5 ms in all; 100 passes (76,900 questions) 29.3 ms, so 0.2 ms for each pass |
| `look_print` over 40 rules (2,221 bytes) | 1.61 | 0.04 | 1,000 passes 46.4 ms, so 0.04 ms for each print |
| Keeps in the first line of the cache: 2,000 keeps, no verdicts (139,236 bytes) | 2.72 to 2.74 | 1.15 to 1.17 | 15.5 to 16.1 ms in all, so about 5 ms for the read |
| Same, with 90,000 made-up verdicts (8,060,368 bytes) | 38.9 | 37.3 | 234 to 269 ms in all |
| First line only (`read_head`), same file | 2.69 to 2.72 | 1.12 to 1.15 | 13 to 15 ms in all; 100 passes 288 ms, so 2.8 ms for each read |
| First line and the verdicts of 5 folders (900 verdicts) (`read_cache_for`), same file | 3.80 to 3.83 | 2.2 to 2.3 | 25 to 44 ms in all; 100 passes 2,399 ms, so 24 ms for each read |
| Same, 20 folders (3,600 verdicts) | 5.47 to 5.52 | 3.9 to 3.95 | 63 to 70 ms in all; 100 passes 6,750 ms, so 67 ms for each read |
| Transcript list: 500 sessions, one transcript for each (two files in each of 500 folders) | 2.03 to 2.11 | 0.46 to 0.54 | 38 to 57 ms in all; 20 looks 205 ms, so about 10 ms for each look after the first |
| Desktop reader: 500 app records, 500 asks | 3.23 to 3.26 | 1.65 to 1.69 | 88 to 91 ms in all; 20 passes 471 ms, so about 23 ms for each pass |
| Headless reader: 500 session files, 500 asks | 2.38 to 2.43 | 0.8 to 0.86 | 142 to 177 ms in all; 20 passes 2,598 ms, so about 130 ms for each pass |
| Owner command: one start | 1.59 to 1.61 | 0.02 to 0.04 | 11 to 12 ms in all; 50 starts 67 ms, so about 1.1 ms for each start in this process (the child's own time is not counted) |
| Board reader, rows in memory: 3,000 runs and 3,000 tickets, 3,000 asks | 2.72 to 2.75 | 1.15 to 1.18 | 28.5 ms in all; 100 passes 1,251 ms, so 12 ms for each pass |
| Board records file (`Board::from_file`): 3,000 runs and 3,000 tickets | 2.65 | 1.08 | 9 to 16 ms in all; 100 reads 352 ms, so 3.4 ms for each read |

Reading:

- The process list and the owner map fit the 0.9 MB budget of "Process list and owners" (0.6 to 0.8 over the floor). The candidate rule does not make the list cheaper in time here: the table is read once either way, and 389 of 769 entries are built against 769.
- Memory does not meet the 5 MB bar when the cache file holds many verdicts: `read_cache` keeps every verdict, 38.9 MB for 90,000 on this file shape (the earlier 93.3 MB number was for a cache written by Node with longer verdicts). `read_head` and `read_cache_for` are built (`rust/src/cachefile.rs`): the first line costs 1.1 MB over the floor whatever the size of the file, and each verdict kept costs about 0.6 KB (2,700 more verdicts, 1.7 MB more footprint), so the bar of 5 MB holds up to about 3,000 verdicts of the found folders with 2,000 keeps in the first line (20 folders here, 3,600 verdicts, reads 5.5 MB: over). A line that does not name a found folder is not parsed (a text search of the line), which took the read of 20 folders from 150 ms to 67 ms and of 5 folders to 24 ms. The loop does not call them yet: it has no look of its own (see the decision above), so no loop reads the file.
- The five other readers each fit the 5 MB bar alone (peak footprint 2.0 to 3.3 MB for 500 sessions or 3,000 runs). They were not run together in one process, so the sum is not a measured number; added by their "over the floor" column it is about 8 MB if every reader's tables were alive at once, which is over the bar. They do not need to be: a reader's tables are dropped after the pass, and the readers can run one after another, but that is a loop design that no code yet does.
- CPU of the five readers, against the bar of 0.03 ms each second, with a pass every 2 minutes (120 s): desktop 23 ms is 0.19 ms each second (6 times the bar), headless 130 ms is 1.1 ms each second (36 times), transcripts 10 ms is 0.08 (3 times), board in memory 12 ms is 0.1 (3 times), board file 3.4 ms is 0.03 (at the bar), and a command start is 1.1 ms in this process each time it is asked. So the bar is met by the board file read alone; the others need a longer pass, fewer asks for each pass (the headless cost is mostly the 500 asks, about 0.26 ms each, each ask looking at every running session's folder), or an answer kept between passes. This is a made-up tree of 500 sessions; the size of a real one is not known here, so these are costs per session, not a claim about a real look.
- CPU: each read costs 0.04 to 0.5 ms. One hundredth of Node's steady CPU is about 0.03 ms each second. A look read once each pass (a pass runs every few minutes, not each second) costs well under that bar on average (about 1 ms of reads per pass is under 0.01 ms each second at a 2 minute pass); read each second, the process list alone is 0.5 ms, about 17 times the bar. The first read in a process costs 5 to 7 ms more than a later one (first owner lookups and page faults).
- Command lines (2026-12-25, Apple silicon Mac, macOS 26.4, release build, `/usr/bin/time -l`, about 747 processes, 486 of this user's whose arguments could be read): `cargo test --locked` passes in full on this Mac, with `readings` tests for the argument parser and for a process that cannot be read. `lookreads cmdlines <passes>` reads the whole process list, then `command_lines_where` for this user's processes (the same two calls as `read_processes`). One pass: 17.3, 19.4 and 27.9 ms CPU in all (floor 11.1 to 11.7 ms to start), peak footprint 2,785,688, 2,769,304 and 2,785,688 bytes, 1.2 MB over the floor and 0.54 MB over the process list alone (2,245,016 bytes). 100 passes: 1,788 ms CPU, so about 17 ms for each pass for the command lines over the process list (63 ms for 100 list reads), about 0.035 ms for each line read (one `sysctl` of `KERN_PROCARGS2` each). The bar of one hundredth of Node's CPU (about 0.03 ms each second) is met only when a pass runs about every 10 minutes or less often (17 ms in 600 s is 0.028 ms each second); at a 2 minute pass it is 0.14 ms each second, about 5 times the bar, so the loop should read command lines on the slow pass only, or only for the processes a rule asks about.
- **Repeat transcript look in event mode.** `lookreads transcripts-events <root> <passes> [off]` makes one full look, then `<passes>` looks with no folder named dirty, and prints `first_look_cpu_ms`, `repeat_cpu_ms`, `folders_read` and `folders_trusted`. The look gives no working directory, so the reader lists the history (a look that finds the folder from the working directory lists nothing, so event mode changes nothing for it); `off` runs the same looks with no event stream. Test: `a_repeat_look_in_event_mode_opens_no_folder` (`cargo test --locked --bin lookreads`). Measured (2026-12-25, Apple silicon, macOS 26.4, release build, `/usr/bin/time -l`, "peak memory footprint"), `lookreads gensessions <root> 500` then `transcripts-events <root> 20`, 3 runs each: first look 59.8 to 62.7 ms of CPU in both modes (501 folders read). The 20 repeat looks: 90.3 to 93.7 ms with events (4.5 to 4.7 ms each; 0 folders opened, 10,020 trusted) and 132.1 to 149.2 ms with `off` (6.6 to 7.5 ms each; every folder measured again). Peak footprint 2,998,680 to 3,080,600 bytes with events and 2,982,296 to 3,031,448 bytes with `off` (under the 5 MB bar), against 2,081,176 bytes for the `transcripts` row (looks that find the folder from the working directory, 197 ms for the run). Event mode saves about a third of the CPU of a repeat look and adds no measurable memory. The first `transcripts-events` run found that the first version of the program never listed the history (its looks gave a working directory, so `folders_read` stayed 0 and the test failed); it now gives none.
- Not measured: the readers on a real session store (the folders were made up and small: 20 lines in each transcript), and the readers run together in one process.

### Rewriting `cache.json` a chunk at a time

`cachefile::rewrite_keeping(file, found)` reads the Node engine's format 4 file a line at a time, copies the head line as it is, keeps only the verdicts whose path is one of the repositories the loop found (`found`), and writes them 1,000 to a line (`CHUNK`, as `src/cache.mjs`) into a temporary file with mode 0600, then renames it over the file. One line is in memory at a time, never the whole file. A missing, cut or other-format file is left as it is. `json.rs` gained `Json::write` (the `JSON.stringify` form). Test: `the_rewrite_keeps_only_found_repositories_a_chunk_at_a_time` in `rust/tests/slow_port.rs` (90,000 verdicts, one third kept).

Measured on Linux (x86-64, musl build, rust 1.101, release profile; not a Mac number): a 90,000-verdict file of 3.0 MB with 30,000 kept (`found` held as 30,000 strings, read from a file before the rewrite) left the peak resident size (`VmHWM` in `/proc/self/status`) at 4,640 kB before and after the rewrite, so the rewrite added nothing above the test harness floor, and the resident size moved by 24 kB. Test `the_rewrite_keeps_only_found_repositories_a_chunk_at_a_time` passes (`cargo test --locked --test slow_port`, 10 of 10; the `events` bin is macOS only, so it was set aside to build on Linux).

The loop in `run.rs` now calls the rewrite after each walk with the repositories the walk found (a walk that found none leaves the file alone), and the `walk` log line carries `cacheKept` and `cacheDropped`. Measured on a Mac (2026-12-25, Apple silicon, macOS 26.4, release build, `/usr/bin/time -l`, "peak memory footprint"): `cachekeep <cache.json> <found-file>` (`rust/src/bin/cachekeep.rs`, a trial program that calls `rewrite_keeping`) on a cache of 90,000 verdicts (45,000 own and 45,000 held, 6,266,910 bytes) written by `src/cache.mjs` itself. The loop found 600 verdicts' worth of paths (300 repositories): 3,228,056, 3,195,288 and 3,228,056 bytes (the 5 MB bar is met), 0.16 to 0.17 s user and 0.01 s system, 175 to 184 ms of CPU by `getrusage`. With a found set of 60,000 paths (every third repository, 30,000 verdicts kept) the footprint is 7,618,968 and 7,651,736 bytes: the found set itself is about 4.4 MB there, so the footprint grows with the number of repositories found, not with the size of the file. The loop finds hundreds of repositories, not 30,000, so the first number is the one that stands; the second is the limit. For comparison, Node's `readCache` of the same file peaks at 91 to 92 MB (92,319,408 bytes after reading the rewritten file, 91,221,464 for a read of the original).

Node reads the file Rust rewrote: A script that runs `readCache` on both outputs finds exactly the found verdicts (600 and 30,000), each equal to the verdict Node wrote. The small case is pinned in the repository: the fixture `rust/tests/fixtures/cache-rewritten-by-rust.json` is the output of `rewrite_keeping` on `cache-format4.json` for four found paths, pinned by `the_cache_file_the_loop_rewrites_is_the_pinned_fixture_node_reads` (`rust/tests/slow_port.rs`; set `SJ_WRITE_FIXTURE=1` to write it again), and `test/rust-cache-write.test.mjs` reads it with `readCache`. The wiring test `the_loop_walks_first_then_every_n_turns_and_logs_each_walk` and the full `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` pass on this Mac.

On Linux the wiring test `the_loop_walks_first_then_every_n_turns_and_logs_each_walk` and `no_harm` (which now names `cachefile.rs` as the second file that may rename and remove its own temporary file) were compiled and pass, with `cargo fmt --check` and `cargo clippy --lib --test slow_port --test no_harm -- -D warnings` (musl target; the macOS-only `events` bin was set aside).

Measured on a Mac (2026-12-25, release profile, `/usr/bin/time -l`, trial program `rust/src/bin/cacherw.rs`, a 90,000-verdict file of 4.6 MB, 30 lines of 1,500 verdicts): "peak memory footprint" with the found list loaded and no rewrite 5,996,952 bytes (30,000 found paths); with the rewrite 7,356,824 bytes (30,000 kept, 60,000 dropped). The rewrite adds 1.36 MB. With an empty found list the process is 1,573,248 bytes without the rewrite and 2,605,464 with it (adds 1.03 MB). The whole-file rewrite it replaces peaked at 93.3 MB. The rewrite is under the 5 MB bar by itself (1.0 to 1.4 MB); the 4.4 MB of the 30,000-path found set is the loop's own list, not the rewrite, and it is the part that decides whether a process that holds a list that size stays under 5 MB in all.

Measured with most verdicts kept (2026-12-25, **Linux**, x86-64, musl release build, `cachekeep` of `rust/src/bin/cachekeep.rs`; the peak is `getrusage` maximum resident size, not a Mac "peak memory footprint", so it stands for no Mac number). A cache of 90,000 verdicts (45,000 repositories, 6,446,910 bytes, format 4) rewritten with the loop's found set holding 10, 50, 90 and 100 percent of the repositories, three runs each:

| Found set | Verdicts kept | Peak resident (3 runs) | Found set loaded, no rewrite | Rewrite adds | CPU, read and write |
|---|---|---|---|---|---|
| 10 percent | 9,000 | 2.34 to 2.47 MB | 1.32 MB | about 1.1 MB | 105 to 121 ms |
| 50 percent | 45,000 | 5.22 to 5.25 MB | 4.42 MB | about 0.8 MB | 141 to 165 ms |
| 90 percent | 81,000 | 8.90 to 8.99 MB | 8.39 MB | about 0.6 MB | 200 to 206 ms |
| 100 percent | 90,000 | 8.95 to 8.97 MB | 8.54 MB | about 0.4 MB | 209 to 225 ms |

Reading: the kept verdicts are not held: `write_kept` keeps at most one chunk (1,000 verdicts) before it writes, so the rewrite adds 0.4 to 1.1 MB at every share, and the share kept lowers that figure a little. The peak rises with the found set (the `HashSet` of paths the loop hands in: about 8.4 MB for 90,000 paths), as the earlier 30,000-path measure showed; it does not rise with the kept verdicts. A keep-all rewrite returns the file byte for byte (`cmp` on the 100 percent file). The 5 MB bar holds for a found set under about 45,000 paths on Linux; the loop finds hundreds. The Mac numbers are in the next paragraph. Test: `a_rewrite_that_keeps_nine_verdicts_in_ten_keeps_each_one_and_no_line_passes_a_chunk` (`cargo test --locked --test slow_port`, 16 of 16 on Linux).

Measured with most verdicts kept, on a Mac (2026-12-25, Apple silicon, macOS 26.4, release build, `/usr/bin/time -l`, "peak memory footprint"): the same shape of cache (45,000 repositories, 90,000 verdicts, format 4, 3,251,897 bytes, made by a script with the shape of `gen_cache` in `rust/tests/slow_port.rs`), rewritten by `cachekeep` with the found set at 10, 50, 90 and 100 percent of the repositories, three runs each. The fourth column is the same program given the found set and a file that is no cache, so it loads the set and rewrites nothing.

| Found set | Verdicts kept | Peak footprint (3 runs) | Found set loaded, no rewrite | Rewrite adds | CPU, read and write |
|---|---|---|---|---|---|
| 10 percent | 9,000 | 4.11 to 4.16 MB | 2.92 MB | about 1.2 MB | 125 to 144 ms |
| 50 percent | 45,000 | 8.00 to 8.18 MB | 6.91 MB | about 1.1 MB | 140 to 185 ms |
| 90 percent | 81,000 | 12.98 to 13.06 MB | 11.80 MB | about 1.2 MB | 227 to 238 ms |
| 100 percent | 90,000 | 13.04 to 13.27 MB | 12.12 MB | about 1.1 MB | 213 to 236 ms |

Result: the kept verdicts are not held. The rewrite adds 1.1 to 1.2 MB at every share, so the peak rises with the found set (the paths the loop hands in), not with the verdicts kept. The 5 MB bar is met at 10 percent and missed from 50 percent, and every miss is the found set itself: 9,000 to 90,000 paths, where the loop finds hundreds (300 repositories peaked at 3.2 MB). A keep-all rewrite returns the file byte for byte (`cmp` on the 100 percent run). The Mac footprint is larger than the Linux resident size above for the same shares (13.3 against 9.0 MB at 100 percent), as the two numbers count different things.

The loop's found set (`walk_once` in `rust/src/run.rs`) is now built by moving the strings of `CodeRepos::found` into the `HashSet`, where it cloned every path before: one copy of each of the 30,000 paths less alive while the cache is rewritten. Not measured: this was written on a Linux machine with no Rust toolchain, so no build, test or Mac peak-footprint number exists for it yet. The 5 MB bar at 30,000 repositories stays open until `/usr/bin/time -l` is read on a Mac (`cacherw` trial program, "peak memory footprint"); the walk tree (old and new copy alive during a pass) is the next part to shrink if the number is still over.

## The board file reader on a Mac (OSS-5499)

Test: `cargo test --locked --release --test owners a_board_is_read_from_its_records_file` ran on the dev Mac (Apple silicon, macOS 26.4) and passed with no `SKIPPED` line, so the system `libsqlite3` was loaded with `dlopen` and a WAL-mode-free file with an extra column was read as the Node reader reads it.

Program: `rust/src/bin/ownerbench.rs`, release profile. `ownerbench <file> <passes> <items>` reads the file with `Board::from_file`, builds the owner and asks it about `items` worktree folders, each pass. File: a synthetic copy made for the run (6,000 runs, 6,000 tickets, 0.6 MB); no live board file was opened. Peak memory is read from outside by `/usr/bin/time -l` ("peak memory footprint"), CPU inside by `getrusage`.

| Run | Peak memory | CPU |
|---|---|---|
| Floor: start, read nothing (`0 0`) | 1.57 MB | 11.5 ms to start |
| 1 pass, 400 asks (three runs) | 4.39 to 4.41 MB | read 8.3 to 8.7 ms, 400 asks 8.6 to 9.0 ms |
| 20 passes | 5.21 MB | read 6.3 ms, asks 7.4 ms for each pass |
| 100 passes | 5.36 MB | read 5.0 ms, asks 5.9 ms for each pass |

Reading: one pass holds 2.8 MB over the floor, and repeated passes rise to 3.8 MB over (the allocator keeps freed rows), so the reader alone takes most of the 5 MB bar for a board of this size. The CPU is about 11 to 17 ms for each pass, which is far above the one-hundredth CPU bar when a pass runs each second; the 400 asks cost about as much as reading the file. The rows are two `String` pairs each, so memory and CPU grow with the board's row count: a smaller or pruned file costs less, and the real size of the board's file was not measured. The fix to try next is to read only the rows of runs not over, or to ask the file for one run at a time, instead of keeping every row.


## The owner readers on a Mac (OSS-5499)

Program: `rust/src/bin/ownersbench.rs`, release profile: `ownersbench <reader> <passes> ...` for `process`, `command`, `desktop`, `headless` and `transcripts`. It reads only: the desktop app's own session records and registry, `~/.claude/sessions`, and `~/.claude/projects`; the transcript list goes to a file in `/tmp`. Peak memory comes from `/usr/bin/time -l` ("peak memory footprint"), CPU from `getrusage` inside. Dev Mac, Apple silicon, macOS 26.4, 2026-12-25; floor 1.57 MB.

| Reader | Run | Peak memory | CPU |
|---|---|---|---|
| Process | 1 pass, a list of 400 built in memory, 400 asks (3 runs) | 1.62 to 1.66 MB | 0.2 to 0.4 ms |
| | 100 passes | 1.70 MB | 0.17 ms for each pass |
| Command | 20 asks of `/bin/sh -c "echo no"` | 2.05 MB | 22.6 ms CPU, 3.3 s wall |
| | 60 asks | 2.15 MB | 62.8 ms CPU, 10.2 s wall |
| Desktop | 1 pass, 578 record files, 400 asks (2 runs) | 8.77 to 8.85 MB | 2.71 to 2.73 s to read, 1.2 to 1.3 ms for the asks |
| | 20 passes in one program | 9.06 MB | 2.96 s in all (the first pass is nearly all of it) |
| Headless | 1 pass, 5 files, 400 asks (2 runs) | 1.66 MB | 0.5 ms to read, 1.1 to 1.2 ms for the asks |
| | 20 passes | 2.02 MB | 6.1 ms to read and 21.6 ms for the asks, in all |
| Transcripts | look for changes in the last day, no list file yet | 38.1 MB | 38.2 s, then 0.7 s for the second look (22,541 folders opened) |
| | the same, list file kept (5.6 MB) | 43.7 MB | 35.6 s, then 0.6 s (3 folders opened) |
| | look for changes in the last hour, list file kept | 35.7 MB | 1.5 s, then 0.4 s |

Reading:

- **Process, headless**: well inside the budget. This bench builds the process list in memory, so only the lookup is measured here; the list itself is the 400-process pass above.
- **Command**: memory is fine; the cost is the program each ask starts, 1.1 s of wall time. 400 asks would take about 7 minutes, so a command reader must be asked only for the items the other readers did not settle.
- **Desktop**: misses both bars on this Mac. The records are 190 MB on disk and the reader keeps a cut copy of each of 578; the first read takes 2.7 s. The cache keeps later passes cheap, so a long-lived engine pays once, but the reader alone is 7.2 MB over the floor. The next change to try is to keep only the ids and paths of each record.
- **Transcripts**: misses both bars by a wide margin. A look that must read every changed transcript holds 36 to 44 MB and costs 36 to 38 s CPU; the list of folders is 5.6 MB on disk. Keeping the list makes a new engine open 3 folders instead of 22,541 but does not shorten the time to read the changed transcripts. This reader needs a streaming read that keeps no names, and a short window.
- With desktop and transcripts read in the engine, the sum of the readers is far above the 5 MB bar. Both need a smaller design before the Rust engine can replace Node's owner part.

### On a real board (OSS-5965, 2026-12-25)

The Mac that holds the board has a live records file (1.95 GB, WAL mode, in use). The bench reads only the two columns the reader reads, so the run used a copy of just those: `runs` (id, state) and `tickets` (id, stage), made with one read-only `sqlite3` attach, never the live file itself. Real rows: 20,400 runs (about 0.68 MB of text) and 7,403 tickets (about 0.09 MB); the copy is 1.0 MB. Same program and commands as above, 400 asks each pass, Apple silicon, macOS 26.4.

| Run | Peak memory | CPU |
|---|---|---|
| Floor: start, read nothing (`0 0`) | 2.02 MB | 7.2 ms to start |
| 1 pass, 400 asks (three runs) | 8.23 MB | read 4.5 to 5.4 ms, 400 asks 6.4 to 7.0 ms |
| 20 passes | 13.94 MB | read 4.6 ms, asks 5.5 ms for each pass |
| 100 passes | 18.22 MB | read 4.9 ms, asks 5.9 ms for each pass |

Reading:

- One pass holds 6.2 MB over the floor: over the 2.8 MB share and over the 5 MB bar by itself. The synthetic copy of 6,000 runs had predicted about 2.8 MB; the real file has 3.4 times the runs and the cost grew 2.2 times.
- Memory climbs with repeated passes, 10 MB over the floor after 100 (the allocator keeps freed rows). An engine that rereads the file each pass will not hold the bar; it must read once and keep little, or read only the runs not over.
- CPU is 11 to 12 ms for each pass (read about 5 ms, 400 asks about 6 ms). Against the bar of 0.03 ms each second: a pass every 2 minutes (120 s) is about 0.1 ms each second, 3 times the bar; a pass each second is 11 to 12 ms each second, far over.
- The part that grows is the rows held as `String` pairs; the next change is to keep only the ids of runs not over, or to ask the file for one run at a time.

## The loop's look on a Mac

Program: `rust/src/bin/lookprobe.rs`, release profile above. One pass reads the four inputs of `judge::Look`: the process list (`sysctl KERN_PROC_ALL`, every owner), the working folder of each process (`proc_pidinfo` `PROC_PIDVNODEPATHINFO`), the paths of the files each process holds open (`PROC_PIDLISTFDS`, then `proc_pidfdinfo` `PROC_PIDFDVNODEPATHINFO` for each vnode), and the protected list (`protected` of `src/facts.json`, read with `json.rs`). It builds the `Look`, asks the judge about each process with it, and prints the CPU of each step. Run it as `lookprobe <facts.json> <passes>`. It starts no `lsof` or `ps`. It is a trial program, not the engine: the loop does not call it yet.

Measured on the dev Mac (Apple silicon, macOS 26.4, Rust 1.101.0, 2026-12-25, 768 to 775 processes), peak read from outside by `/usr/bin/time -l` ("peak memory footprint"), CPU read inside by `getrusage`:

| Run | Peak memory | CPU of the pass |
|---|---|---|
| Floor: start, read nothing (`lookprobe <facts> 0`) | 1.56 MB | |
| One pass, three runs | 3.24, 3.26, 3.33 MB | 27.8, 34.9, 35.1 ms (list 1.0 to 1.2, folders and open files 25 to 33, protected list 0.2 to 0.4, judge 0.7 to 1.3) |
| 100 passes | 3.74 MB | 33 to 35 ms each (3.44 s in all) |

A pass read 517 working folders and 4,737 to 4,740 open paths from 768 processes; 502 reads were refused (another owner's processes), so `unreadable_may_be_in` is true on a Mac for a user who is not root, and the judge keeps those folders as "in use" (fail closed), as `liveness.rs` says.

Against the budgets:

- **Memory bar, 5 MB:** met. Peak 3.24 to 3.33 MB for one pass and 3.74 MB for 100 passes, so it does not grow with the passes.
- **Budget of the parts:** not met. The look's inputs are 1.7 to 1.8 MB over the floor, against 0.9 for the process list and 0.15 for the judge (1.05 together; the table has no row for open paths). Most of it is the 4,740 open paths held at once as `String`s. The total of the table, 2.9 MB, becomes about 3.3 MB with the look. Still inside the bar, with 1.7 MB left.
- **CPU bar, one hundredth of Node:** not met. The Node look costs one `lsof` over every process: 0.31 to 0.40 s of CPU (user plus system, two runs) and 8.0 to 8.2 MB, plus starting the program. The Rust look costs 28 to 35 ms, about a tenth of that (about 8 to 12 percent), not a hundredth (3 to 4 ms). The cost is the 4,700 `proc_pidfdinfo` calls, one for each open file. The list and the protected list cost 1.5 ms together.
- **Memory against Node:** 3.3 MB against 8.1 MB for `lsof` alone.

### The look read as far as a question needs it (second part)

The measure above showed the cost is the 4,700 `proc_pidfdinfo` calls. `rust/src/lookloop.rs` (`LookSource`) now reads them only when a folder question needs them, and keeps each process's reading under its pid and start time (`sys/procfiles.rs` holds the two reads, moved out of the probe). A process question (the judge's `process`) needs only the process list and the protected list, so a turn that asks only that reads no file. A folder question reads the working folder and open files of the processes that are new, or whose reading is older than `FILES_TTL_MS` (60 s); a process that is gone is dropped. A file a process opens in that time is seen after 60 s at most, and a process another owner holds stays unreadable, so `unreadable_may_be_in` is true and the judge keeps those folders, as before.

Wired: `run::ProcessJob` takes an optional `LookJob`. On a process turn with candidates it reads the whole list (about 1 ms), puts each candidate to the judge, and logs one `look` line (`asked`, `kept`, `processes`, `filesRead`, `cpuMs`). `swarmjanitor-rs --facts <facts.json>` gives the protected list; with none the list is unread and the judge keeps every process. The loop asks no folder question yet, so it reads no open file. `lookprobe` now measures both: each pass is a process question over every process, then a folder question.

Measured on the same Mac (macOS 26.4, 760 processes, release build, 2026-12-25; peak from `/usr/bin/time -l`, CPU read inside by `getrusage`):

| Run | Peak memory | CPU of the pass |
|---|---|---|
| First folder question, three runs (reads all 760 processes) | 3.67, 3.67, 3.69 MB | 38.9, 39.8, 41.3 ms in all (folder look 36.5 to 38.8; list 1.3 to 1.5; process question 0.9 to 1.2) |
| 100 passes (pass 1 on: 0 to 1 process read) | 4.19 MB | pass 1: 3.0 ms; pass 2: 2.6 ms; pass 99: 1.9 ms (list 0.6 to 1.1, process question 0.7 to 0.9, folder look 0.7 to 1.1) |

Against the bars:

- **Memory bar, 5 MB:** met. 3.7 MB for one pass, 4.2 MB for 100 passes (the kept paths are held for 60 s; the probe's 100 passes keep them all).
- **CPU bar, one hundredth of Node's look (0.31 to 0.40 s, so 3 to 4 ms):** met for a question that follows another within 60 s: 1.9 to 3.0 ms, of which the process list is about half. Not met for the first question, or the first after 60 s, which reads every process again: 38 to 41 ms. Where the loop asks a folder question on each of its turns (a one-second turn) the average is then 3 ms plus 40 ms every 60 s, about 3.7 ms; a loop that asks every 30 s pays 40 ms per question, about a tenth of Node, not a hundredth.
- **Budget of the parts:** the look holds 4,700 paths as `String`s (about 1.7 MB over the floor), so the 0.9 MB list row and 0.15 MB judge row are still exceeded together; the total stays inside the 5 MB bar.

Tests: `cargo test --locked --lib lookloop` (4: a process question reads no file; a folder question reads only new or old processes; an unreadable part marks the look unreadable; the protected list), `run::tests::the_look_job_puts_the_candidates_to_the_judge_and_reads_no_file`, and `sys::procfiles::tests` (this process's own folder and a file it holds open, read by the real calls). Left open: the loop asks no folder question yet; when it does, the first question each 60 s costs 40 ms, and a change of process list that reads only the new processes needs the TTL to be the only refresh.

Measured again on a Mac (Apple silicon, 756 processes, release build, 2026-12-25, three runs of `lookprobe <facts.json> 1`): peak 3.64, 3.65, 3.74 MB (`/usr/bin/time -l`); first folder question 36.9, 37.7, 41.3 ms of CPU (folder look 34.9 to 38.9; list 1.1 to 1.3; process question 0.9 to 1.1), 513 working folders, 4,722 open paths, 243 processes unreadable. The memory bar holds and the first-question CPU is the same as above: about ten times the 3 to 4 ms bar, set by the 4,700 `proc_pidfdinfo` calls.

Not run: Linux (the program is macOS only). `lookprobe` has no test of its own; its reads are tested through `cargo test --locked --lib lookloop`.

## The judge with a real owner in the loop (OSS-5984, 2026-12-25)

`rust/src/lookread.rs` takes the look and calls the judge for each folder the slow pass asks about. `Judging` (the `run::Judge` of a `WalkJob`) takes one look at the start of a walk that has folders to judge, and `judge_folder` asks the judge about each folder. The walk line gains `judged`, `wouldRemove` and `keptByJudge`; nothing is removed, and a `Remove` is only counted.

| Part of the look | How it is read | Fails closed how |
|---|---|---|
| Owner | the desktop app's session records and Claude's headless session files, with the transcript history (`owners::desktop`, `owners::headless`), asked in the Node order: one `no` keeps, one `yes` is over | a record that cannot be read makes `owners_readable` false and every folder keeps |
| Processes, working folders, open files | `sysctl` for the list, then libproc `proc_pidinfo` (`PROC_PIDVNODEPATHINFO`, `PROC_PIDLISTFDS`) and `proc_pidfdinfo` for each process of this user | a process of this user that cannot be read sets `unreadable_may_be_in`; no list keeps |
| Git | no program is started: a `.git` entry in the folder, inside it (8 levels, 20,000 entries) or above it answers `Unknown`, else `NotARepo` | any doubt is `Unknown`, which keeps |
| File flags | `st_flags` of each entry inside (`uchg`, `uappnd`, `schg`, `sappnd`, `sunlnk`) | a scan that cannot finish names the folder, which keeps |

Board runs (`boards` of `settings.json`, read through the system SQLite library, read only) and the user's protected apps (`protected` of `rules.json`) are read into the look at each walk (`rust/src/lookconf.rs`). Owner commands are not run, because the preview starts no program: when `settings.json` names one, the look keeps every folder. A board file that cannot be read keeps every folder too. Not read yet, so left to the Node engine: owner commands, the scratch-folder number of an item, and the boot time (0, so the idle days alone set the backstop, which keeps at least as much). No cost of these reads was measured; the code was compiled, linted and its tests run on Linux (see the Linux run line above), not on a Mac.

Evidence (2026-12-25, Rust 1.101.0, `x86_64-unknown-linux-musl`, a Linux result and no Mac number): `cargo test --locked --lib --test judge_folder --test no_harm --test slow_port --test judge_port --test parts` passes (judge_folder: 5 tests); `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` report nothing for the new code (the Mac-only `pass400` and `events` binaries do not build on Linux). The libproc readers (`sys::proc_pids`, `proc_info`, `proc_fd_path_info`) are Mac-only and their struct offsets are checked only by unit tests of the parsers on made-up bytes; no memory or CPU was measured on a Mac for the look, so the judge's budget stays an estimate.


## The transcript reader's memory on a Mac (OSS-6049)

Note (after merging the packed kept list, a later design): the figures in the tables below were measured on the earlier reader. On the merged reader only the cache cut applies: `names_of` keeps an entry only for a transcript that named something. `transcripts_memory.rs` held 1.91 MB at its highest for 6,000 folders before that cut and passes its 0.9 MB budget after it (a count of allocated bytes on Linux or Mac, not a Mac footprint; no Mac footprint was measured for the merged reader).

Method: `ownersbench transcripts <passes> <history> <list file> <ago>` (`rust/src/bin/ownersbench.rs`; an `<ago>` of -1 only lists the folders and asks one name, any other value runs `mentioned` and reads each changed transcript), release build, `/usr/bin/time -l` "peak memory footprint", Apple silicon Mac, 2026-12-25, a made-up history of 21,169 folders three levels deep with one transcript in each leaf (27 by 27 by 28), the list file already kept (1.2 MB). The empty program holds 1.57 MB.

| Run | Before | After |
|---|---|---|
| Load the list, list the folders, ask one name | 16.4 to 16.5 MB | 5.9 MB |
| Load the list, then `mentioned` reading all 21,169 transcripts | 22.4 MB (21.5 MB with a smaller per-file cache) | 8.4 MB |

What changed in `rust/src/owners/transcripts.rs`: the list is read a line at a time and each folder joins its parent as the rows arrive (the rows are written folder before the folders below it), where it read every row into a table and then joined them through a map of path strings; a folder holds its folder names and transcript names as one text each, not a string each; the listing of a look holds names and folders end to end in two texts, with a table of hashes for finding a name, not a map of strings; the per-transcript cache is keyed by a 64-bit hash of the path, holds the key of the question once and holds each name list as a boxed slice. Test: `rust/tests/transcripts_memory.rs` counts the bytes live at their highest while a new reader loads the kept list of 6,000 folders (1.52 MB after, 3.47 MB before, bar 2 MB). That figure is a count of bytes asked of the allocator, not a Mac footprint.

That was the first cut; the second cut is in the next section. What remains is the folder tree (about 64 bytes for each folder in its parent plus its transcript names) and the copy of the names the listing makes. Next: let the listing read names and folders from the tree instead of holding a copy, and keep only the transcripts that named something in the cache. The hash key makes a cache entry belong to the wrong transcript only if two paths share a 64-bit hash (about 1 in 10^11 for 21,000 files).

### Second cut: the tree is the list, and only a transcript that named something is cached

Same method and the same made-up history of 21,169 folders, on a Mac, 2026-12-25, two passes in one program, the list file already kept.

| Run | Before this cut | After |
|---|---|---|
| Load the list, list the folders, ask one name | 8.18 MB | 4.59 to 4.60 MB |
| Load the list, then `mentioned` reading all 21,169 transcripts | 11.98 MB | 4.88 to 4.95 MB |

Both are under the 5 MB bar (read as 5,000,000 bytes), with 0.05 to 0.12 MB to spare for the reader alone; the other parts of the engine are not counted in these rows.

What changed in `rust/src/owners/transcripts.rs`: the listing no longer copies names, folders or a table of hashes. A question walks the folder tree (`each_file`) and builds each path in one text it reuses; a transcript is told by its place in that walk, and its time and size are held in two plain arrays made when a question reads them (12 bytes for each transcript). The cache of what a transcript named keeps an entry only when the transcript named a path under a listed folder; one that named nothing is read again from its start when it is asked about again, and only the transcripts that changed since the asked time are asked about. The kept list is written a row at a time to a side file and moved over the list, so a write no longer holds the whole list (1.2 MB here) in memory. A transcript over four gigabytes is held as four gigabytes less one, so it is read again from the start each look.

Test: `reading_every_transcript_of_6000_folders_keeps_nothing_for_those_that_named_nothing` in `rust/tests/transcripts_memory.rs` counts the bytes asked of the allocator: 0.63 MB at its highest and 0.57 MB kept after, against 3.23 MB and 3.09 MB on the code before this cut (the test fails there). That figure is a count of allocated bytes, not a Mac footprint; the table above is the Mac footprint.

### The loop's own look, first part (OSS-5900)

`ownlook.rs` builds the judge's `Look` from the process list (`readings::processes`) and `judge_folders` counts keeps and removals for asked paths. The walk job no longer calls it: after merging the fuller look of `lookread.rs` (the `Judge` job of `run.rs`), the loop judges through that one, and `ownlook` stays as a tested library with no caller in the loop. `judge_asked` (the verdict with the number of the question that kept the item) and `record_judged` (the cache rule for an own keep) are the parts this change adds for writing `cache.json` later; nothing is cached by the loop yet and `cache.json` is still written by Node alone. Tests: `ownlook` unit tests and the `judge_port` and `slow_port` tests; Linux (musl) run only, no Mac number.

### The loop writes `cache.json` when it owns the file (OSS-5900)

`swarmjanitor-rs --own-cache yes` (default off) makes the loop own `cache.json`. Each folder the judge is asked about gets its print before and after the check (`run::folder_print`, `ino:mtimeMs:ctimeMs`, the form of `folderPrint` in `src/act.mjs`) and `Judge::ask_asked` gives the verdict with its question number; `slow::record_judged` records an own keep whose print did not change, and the walk then writes the whole file in format 4 with `cachefile::write_cache` (head line kept as read, temporary file and rename). The walk line gains `recorded` and `cacheWritten`. Without the flag the loop works as before: it reads the file and only drops the verdicts of repositories it no longer finds. Keeps held for a while and look keeps are not written yet (the loop's walk has no look print), so Node asks those again; that costs time and removes nothing. The decision of 2026-12-25 stands: the flag is turned on only when the Rust engine replaces the Node engine, so the two never write one file. Tests (Linux, `cargo test --locked --test judge_folder`): a first walk writes the keep in format 4 and a second asks the judge about nothing; with the flag off a missing file stays missing. Clippy and fmt are clean. Not measured on a Mac.

The loop's own memory after a walk (2026-12-25, OSS-6033; written on a Linux machine with no Rust toolchain, so nothing here was built, tested or measured, and no Mac number exists for it). Three cuts, aimed at the 0.5 MB the earlier 5.5 MB reading stood over the 5 MB bar at 30,000 repositories: (1) `walk_once` holds the found repositories as a sorted `Vec<u64>` of path hashes (8 bytes each, 0.24 MB for 30,000) in place of a `HashSet<String>` (the paths themselves, about 2 to 4 MB with their headers), and `rewrite_keeping_by` asks it for each path of the file; the found paths, the plain-folder list, the asked list and the read verdicts are dropped before the rewrite; (2) a built `Tree` gives back the slack of its five columns (`shrink_to_fit`), since a column that doubled while it grew holds up to twice its use; (3) `rewrite_keeping` stays as it was for the trial programs, as a call of `rewrite_keeping_by`. A 64-bit hash collision would keep one verdict too many in the file, never drop one. Open: read "peak memory footprint" with `/usr/bin/time -l` on a Mac for the 30,000-repository run (`cacherw` trial program) before the bar is called met.

### The repeat transcript look on a Mac, against the 0.15 ms bar

Measured 2026-12-25 on a dev Mac (Apple silicon, macOS 26.4, release build, `cargo build --release --locked --bin lookreads`), with `/usr/bin/time -l target/release/lookreads transcripts <root> <passes>` on a made-up tree of 500 sessions (`lookreads gensessions <root> 500`; 20 lines in each transcript, so a synthetic tree, not a real store). Each pass calls `short_scratches_of` once for each of the 500 sessions, after `end_look`. CPU is `getrusage` inside the process, so it includes the start.

| Passes | CPU in all | Peak memory footprint | `time -l` user + sys |
|---|---|---|---|
| 1 | 54.1 ms | 2.06 MB | 0.01 + 0.03 s |
| 2 | 61.6 ms | 2.03 MB | 0.02 + 0.04 s |
| 21 | 217.2 ms | 2.11 MB | 0.06 + 0.15 s |
| 101 | 890.0 ms | 2.20 MB | 0.21 + 0.67 s |

A repeat pass (nothing changed) costs (890.0 - 54.1) / 100 = 8.4 ms for all 500 sessions, which is 0.017 ms for each session (the 21-pass run gives 8.2 ms, 0.016 ms). Reading against the bar:

- Bar read as the cost of one session's repeat lookup (0.15 ms): met, at about one ninth of it.
- Bar read as the cost of a whole repeat look over every session: not met for 500 sessions (8.4 ms against 0.15 ms). The cost is mostly system time (0.67 s of 0.88 s): each repeat lookup still finds the session's transcript files and reads their size, it does not answer from a kept result alone. Not measured: Node's number on the same tree, so the "one hundredth of Node" ratio is not stated here; and a real session store.

### Node on the same 500-session tree (2026-12-25)

Same Mac, same tree (`lookreads gensessions <root> 500`), each run under `/usr/bin/time -l`. Node is `node ops/transcript-look-bench.mjs <root> <passes>`, which calls `shortScratchesOf` once for each session in each pass. Rust was run again beside it (`lookreads transcripts <root> <passes>`).

| Passes | Rust CPU in all | Rust footprint | Node CPU in all | Node footprint |
|---|---|---|---|---|
| 1 | 52.1 ms | 2.06 MB | 393.8 ms | 21.0 MB |
| 21 | 205.6 ms | 2.13 MB | 550.8 ms | 21.8 MB |
| 101 | 763.9 ms | 2.20 MB | 1569.8 ms | 23.2 MB |

A repeat pass over 500 sessions costs, from the 1 and 101 pass runs: Rust 7.1 ms (0.014 ms each session), Node 11.8 ms (0.024 ms each session). From the 1 and 21 pass runs: Rust 7.7 ms, Node 7.9 ms.

- Ratio Node to Rust for a repeat pass: 1.0 to 1.7. The one hundredth bar (Rust at 1 percent of Node's CPU) is **not met** on this tree: Rust costs about as much as Node for the repeat look.
- Cause: both spend the repeat pass in system calls, a file existence check and a size read for each session, so the kept answer does not remove the cost. Rust is far smaller in memory (2 MB against 21 MB), but not in repeat CPU.
- The 0.15 ms bar holds only when read as the cost of one session's lookup (0.014 ms). A pass that answers every session from the kept result with no system call would be needed to reach one hundredth of Node.
- Not measured: a real session store. The tree is synthetic (20 lines in each transcript).

### The walk against a copy of the real cache (2026-12-25)

Measured on an Apple silicon Mac, release build, `swarmjanitor-rs --dir <copy> --turns 3` with a copy of the Node engine's own `cache.json` (3,003 verdicts) so the live file is never rewritten. Roots: five backstop roots from the cache's `roots` list (a clones folder, two swarm and worktree folders, two build worktree folders), 7,241 folders.

`walk` line: `folders 7241, opened 7241, changed 7241, cacheVerdicts 3003, candidates 2, cached 0, checked 2, differs 2, judged 2, wouldRemove 0, keptByJudge 2, cpuMs 5082`.

- Cached is 0 of 2. The Node cache holds 16 verdicts under these roots; the Rust finder found 2 repositories and neither was answered from the cache (`differs 2`).
- So keying the finders did not yet make the real cache answer: the finder reaches 2 of the 16 repositories the Node engine knows, and for those 2 the print the Rust walk takes does not match the stored one (the walk's candidates carry no print in `run.rs`, `print: Box::new(|| None)`).
- A first try over all 38 roots of the cache did not finish its first pass in 10 minutes (the walk waits and rests under load), so it gave no number.
- Not measured: cached against the real cache over all roots; why 14 of 16 repositories are not found.

### The walk after the finders take a print (2026-12-25)

The walk now gives each repository it finds the print the Node engine writes: the folder's change and status times in milliseconds and its inode (`folder_print` in `find.rs`). Before, the print was empty, so no stored verdict could match. Every one of 130 stored prints of repositories on this Mac equals what the Node formula gives for the folder now (130 of 130), so the format is the same.

Measured on an Apple silicon Mac, release build, `swarmjanitor-rs --dir <copy> --turns 3` with a copy of the Node engine's `cache.json` (3,011 verdicts), so the live file is never rewritten. Roots: five folders that hold repositories (a clones folder, a developer folder and three worktree folders), 6,881 folders.

`walk` line: `folders 6881, candidates 9, cached 8, checked 1, differs 1, judged 1, wouldRemove 0, keptByJudge 1, cpuMs 3962`.

- Cached is 8 of 9 candidates (the walk before the print: 0 of 2 on another set of five roots, so the two counts do not compare one to one).
- The one that differs was asked again and kept by the judge. Why its print does not match is not measured.
- Not measured: cached over all 38 roots of the cache. The first try did not finish in 10 minutes, and this run did not repeat it.

Measured on a Mac (2026-12-25, OSS-6033, Apple silicon, macOS 26.4, release build, the `swarmjanitor-rs` loop itself with an empty home folder so no transcript reader runs, one turn, `--walk-root` on a synthetic tree of 30,000 repositories each with a `.git` folder: 60,031 folders, no cache file). `/usr/bin/time -l` "peak memory footprint": 10,371,480 bytes (the engine with the real history folder: 17,416,624 bytes). This is the loop with its judge, not the `cacherw` trial program, and it does not meet the 5 MB bar. Peak resident size after each step of `walk_once` (a temporary print, taken out again): after the walk pass 7.44 MB, after `find_code_repos` 9.86 MB (+2.4 MB for the 30,000 found paths), after the slow pass 11.89 MB (+2.0 MB: the verdicts and the asked list), after the judge and the freed paths 12.98 MB, after the rewrite 12.98 MB (the rewrite adds nothing; the floor is 1.57 MB). So the hash set of found paths (the cut built in b46a78e) is not where the memory is: the walk tree and its pass hold about 6 MB over the floor, and the path strings of `find_code_repos` and the slow pass 4.4 MB more, all alive at once. Next cuts to try: walk the folders for repositories in the same pass as the tree, instead of a second walk that keeps a path string for each repository; hand each found path to the slow pass and the judge one at a time and keep none; find out why the pass alone holds 6 MB for a tree of 1.1 MB of columns. The bar stays open.

Measured against a real Node `cache.json` on a Mac (2026-12-25, Apple silicon, macOS 26.4, release build, a copy of the file the Node engine wrote: 849,096 bytes, 3,070 verdicts; the copy, never the live file, was the loop's `--dir`). `swarmjanitor-rs --dir <copy> --turns 1` with `--walk-root` on the 68 backstop roots the cache names (`roots.list`): 618 s wall, 4.26 s user, 25.72 s system, peak memory footprint 17,220,040 bytes (a first walk over 193,506 folders; that footprint is over the 5 MB bar and is not the subject here). The `walk` line: `candidates` 639, `cached` **0**, `checked` 639, `differs` 36, `cacheVerdicts` 3070. So `cached` is still 0 of 639 on the real file: the fix did not bring a single cached keep.

Cause, read with `keycheck <cache.json> <root>...` (`rust/src/bin/keycheck.rs`, a trial program that reads only): of the 639 repositories the loop found, 29 have a verdict under their own path (20 own keeps, 9 held keeps, 0 look keeps) and 610 have none. The loop asks the judge about the repository folders `find_code_repos` finds, but the Node engine never judges a repository's main checkout (`linkedCopies` in `src/worktrees-find.mjs` skips it): its verdicts are keyed by the linked worktrees git lists for each repository, the plain copies and the session scratch folders. The two sets of keys barely meet, so the keys of the found repositories are not the Node engine's keys. Not done: make the loop's candidates the same folders as Node's (linked worktrees from each repository's worktree list, plain copies, scratch folders) and measure `cached` again on the same copy.

Measured again after the loop's candidates became the linked worktrees (read from each repository's `.git/worktrees/*/gitdir`) and the session scratch folders (2026-12-25, same Mac and release build, a fresh copy of the Node `cache.json`: 3,088 verdicts). `keycheck` with the home folder as root: 29 worktrees found, 12 have a verdict under their own path (11 own keeps, 1 held keep), 17 have none (newer than the Node engine's last walk, or judged under another path form). With `--walk-root` on the two roots that hold repositories with linked worktrees (7,941 folders): 71 s wall, 2.6 s user, 2.8 s system, peak memory footprint 13,369,752 bytes. The `walk` line: `candidates` 8, `cached` **0**, `checked` 8, `differs` 7. `keycheck` on the same roots: 7 of 7 worktrees have a verdict under their own key (6 own, 1 held). So the keys now meet (before the change 29 of 639 did), and `cached` is still 0 because the 7 differ: the cached keep's print does not equal the print the loop reads for the folder. A walk of the whole home folder as root ran over 20 minutes without ending and was stopped. Cause of the difference found below; plain copies are not done (they need git's answer for the remote's top-level names).

Why the print differs (2026-12-25): the Node walk writes a folder's print as `mtimeMs:ctimeMs:ino` (`folderPrint` of `src/rules.mjs`), and the loop wrote `ino:mtimeMs:ctimeMs` (the order of `folderPrint` of `src/act.mjs`, which is the print a removal compares and is never cached). The real cache shows the first order (`"print":"1796670067059.4307:1796670067059.4307:117176714"`). The two orders never match, so no cached own keep was ever held. `lookread::folder_print` now writes Node's order and `run::folder_print` calls it. Test: `a_folder_has_a_print_and_a_file_or_a_missing_path_has_none` (`cargo test --locked --lib a_folder_has_a_print`): it failed first (`left: "1798242256238.1912"`, `right: "1366454945"`, the inode where the mtime belongs) and passes now. Measured on the same Mac with `keycheck` (it now also counts own keeps whose stored print equals the folder's print now) on a fresh copy of the real file (3,326 verdicts), home folder as root: 29 worktrees found, 11 own keeps, 11 of 11 have the print the folder has now (`printSame` 11), 1 held keep, 17 none. Before the change `cached` was 0 and `differs` 7 of 8 candidates on the smaller roots. A whole-home walk with `swarmjanitor-rs --walk-root $HOME` did not reach its `walk` line within the 14 minute cap, so `cached` from the loop's own `walk` line is not measured; the keep-by-keep count above is what was read. Not done: the `walk` line's `cached` on a real cache (a walk root that holds the repositories and ends in minutes: the repositories with linked worktrees sit directly in the home folder, whose walk is too long for one run).

`lookprint::rules_json`, `look_print_rules` and `boot_minute` build the rules part of the look print from rule entries (`[name, on, owner, judge, marks]`) and the boot minute, as `rulesPrint` and `bootMinute` of `src/daemon.mjs` do; the test `the_rules_print_and_boot_minute_equal_what_node_prints` pins the values Node printed for the same input. Not done: the rule registry itself (the files of `src/rules/`, their switches and marks), the owner list, and the loop's own look keeps. No Rust toolchain was on the machine that wrote this change, so the test was not run there; CI runs it.

### The rule registry's data in Rust (OSS-5900)

`rust/src/rules.rs` holds each rule's name, subject, owner, judge kind, default switch and default marks (`rules-registry.json`, printed from `src/rules.mjs`), and `folder_entries` applies the user's `rules.json` (a rule's `on` and marks, with a mark's type checked and what fits nothing named) to give the `RuleEntry` list of `lookprint::look_print_rules`. Tests: `rust/tests/rules_registry.rs` (the default print and a print with user settings equal the values Node printed for the same input, and the refusals read as Node's) and `test/rust-rules-registry.test.mjs` (the data file equals what Node loads, so a rule file that changes without it fails). Run on Linux (musl, rust-lld): 3 of 3 pass, `no_harm` passes, clippy and fmt are clean. Not done: the loop does not call it yet (it needs the walk's owner and process lists to say whether they were read, and the held and look keeps written from that print), the `find` and `idle` of each rule, and turning on `--own-cache` when the Rust engine replaces Node.

### Rust tests on a Mac with the event-fed transcript reader (2026-12-25)

On a dev Mac (Apple silicon, macOS 26.4), `cargo test --locked` in `rust/` on the merged main passes in full (62 library tests, 17 in `owners.rs`, 10 in `no_harm.rs`, 20 in `slow_port.rs`, 11 in `walk_port.rs`, and the rest of the suites; none failed), and `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` are clean. The repeat transcript look CPU on that Mac is the table above (a repeat pass over 500 sessions: Rust 7.1 to 8.4 ms, Node 11.8 ms; the one hundredth bar is not met).

### Rust tests and the repeat look on a Mac, run again (2026-12-25)

On a dev Mac (Apple silicon, macOS 26.4) `cargo test --locked --release` in `rust/` passes in full (83 library tests, 20 in `slow_port.rs`, 16 in `owners.rs`, and the rest of the suites; none failed), and `cargo clippy --locked --all-targets -- -D warnings` and `cargo fmt --check` are clean. Repeat look, made-up history of 22,500 folders and sessions (`lookreads gensessions <root> 22500`), release build: `lookreads transcriptsfed <root> 5 bylist` costs 77 to 89 ms of CPU for each repeat look (two runs, three repeat looks each), with 22,500 folders trusted and no `lstat`; the first look costs about 4.1 to 4.2 s. Node, `node ops/transcript-look-bench.mjs <root> 6` on the same tree, costs 6.9 s of CPU in 6 passes (two runs), about 0.5 to 0.6 s for a repeat pass. Ratio Rust to Node for a repeat look: about 0.14 to 0.17, **not one hundredth** (that is about 5 ms). What is left is the work in memory of 22,500 questions in each look; only a look that answers the sessions the file stream named, and keeps the other answers, can go under the bar. Not measured: a real session store.
### Cache rewrite and other folder rules

Cache rewrite and other folder rules (2026-12-25): the loop finds repositories only, so a rewrite that kept only found keys dropped the verdicts of every other folder rule (2,761 of 3,109 in the real cache were out of reach of the found keys; the count is from the ticket, not measured here). The rewrite in `run.rs` now keeps a verdict when its path was found or its folder still exists (`symlink_metadata`, one call for each verdict); a gone repository has no folder, so its verdict still goes. Only the Node walk, which sees every rule, drops a verdict of another rule. Test: `the_loop_rewrite_keeps_verdicts_of_folders_that_still_exist_beside_found_repositories` (`cargo test --locked --test slow_port`), Linux musl run; it failed first (`cacheKept` 0, `cacheDropped` 2) and passes now. No Mac number.

## The walk at 30,000 repositories: the cache read and the judge (OSS-6066, 2026-12-25)

The cache read and the judge's own copies are cut; the 5 MB bar is still **not met** at 30,000 repositories.

Cuts: when the loop does not own `cache.json`, `walk_once` no longer reads the whole file. `cachefile::each_chunk` hands over at most 100 verdicts at a time; each chunk answers the candidates it names (found by search in the packed, sorted list of found paths, `find::find_found`) and is dropped, and a folder the slow pass asks about is judged at once, so neither the kept verdicts nor the asked paths are held together. The judge's look is lent to each question and not copied for each folder (`lookread::judge_folder_asked`). The judged keeps are held for the rewrite only when a cache file is given.

Measured on a Mac (Apple silicon, macOS 26.4, release build, `/usr/bin/time -l` "peak memory footprint", 30,000 made-up repositories, 60,001 folders, two runs each, load average 7 to 13, so not a quiet Mac; Mac numbers):

| Case (empty home folder) | Before (main) | After |
|---|---|---|
| No cache, no judge | 11.0, 13.0 MB | 5.5, 5.6 MB |
| No cache, counting judge | 28.4, 29.5 MB | 5.2, 5.8 MB |
| No cache, real judge | 38.3, 40.5 MB | 7.6, 8.0 MB |
| 30,000 kept verdicts, no judge | 33.7, 34.7 MB | 5.9, 5.9 MB |
| 30,000 kept verdicts, real judge | 35.0, 35.8 MB | 6.0, 6.0 MB |

Reading:

- The cache read now adds about 0.4 MB (5.9 against 5.5). It added 22 MB before. This part is cut.
- Judging 30,000 folders with a counting judge adds nothing now; before, the judged keeps held for the rewrite added 17 MB when no file was given.
- The real judge adds about 2 MB with no cache file (7.6 against 5.5): the look it takes once, and the judge's per-folder state. It adds 0.1 MB when a cache file answers every folder.
- With the real home folder of the machine (about 10,600 project folders of sessions) the real judge peaks at 12 MB: the look it takes is the session records of that home, which is the owner reader's cost and does not depend on the number of repositories.
- The bar is missed by 0.5 MB with no judge and by 1 to 3 MB with the real judge. The floor of an idle loop is 2 MB (1.95 MB measured), so about 3.5 MB comes from the folder pass over 60,001 folders and the packed found list. Next cut to try: find the repositories in the same pass as the tree, and measure again on a quiet Mac (the load average here was 7 or more).

### The walk over all roots of the real cache, after the finders are keyed (2026-12-25)

Measured on an Apple silicon Mac, release build (`cargo build --release --locked`), `swarmjanitor-rs --dir <copy> --turns 3` with a copy of the Node engine's `cache.json` (3,313 verdicts), so the live file is never rewritten, and a `--walk-root` for each of the 35 roots of the cache's `roots` list (all 35 exist). The Mac was not quiet (load average 6 to 7). The first pass finished in about 13 minutes of wall time; the earlier try over the roots stopped waiting at 10 minutes.

`walk` line: `folders 236888, opened 236888, changed 236888, cacheVerdicts 3313, cacheKept 2611, cacheDropped 1305, candidates 639, cached 20, checked 619, differs 16, judged 619, wouldRemove 0, keptByJudge 619, recorded 0, cacheWritten false, cpuMs 35079`.

- Cached is 20 of 639 candidates, up from 0 of 609 before the finders took the print. Of the 619 asked again, 16 have a stored verdict whose print differs; the other 603 were asked because the cache holds no verdict under this walk's key for them (inferred from the counts, not checked one by one). Why those hold none is not measured.
- No removal: `wouldRemove 0`; the judge kept all 619.
- CPU 35 s for 236,888 folders; the wall time is the walk's pacing under load, not work.
- Not measured: why 16 prints differ, and why 603 candidates have no stored verdict.
