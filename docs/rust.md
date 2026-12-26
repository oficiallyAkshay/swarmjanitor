# Rust guide

Read this before you edit `rust/`. It says what the Rust engine may use, what each part may cost, how to measure it, and why the design is as it is.

**No measurement results here.** A result goes on the ticket, as proof that its line is met, and the pull request text can quote it. The raw output stays in the log of the build. This page holds limits, rules and design choices only, and changes only when one of those changes. Results recorded before this rule: [this page on 2026-12-26](https://github.com/outcome-factory/swarmjanitor/blob/64ec73e/docs/rust.md).

## The bars (set 2026-12-24)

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
| Crates | `libc` only (MIT or Apache-2.0). Add another only with a measured gain, given in the pull request. | `libc` declares every call this engine needs for macOS: `proc_listpids`, `proc_pidinfo`, `proc_pid_rusage`, `proc_pidpath`, `proc_name`, `getattrlistbulk`, `host_statistics64`, `task_info`, `sysctlbyname`, `kevent`, and the struct `rusage_info_v4` with `ri_phys_footprint` ([libc source, apple/mod.rs](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). `mach_task_self` was not found in that file; declare it by hand (see Unsafe). No async runtime, no `serde` (hand-write the one-line JSON logs), no `regex`, no `sysinfo`. Allocator stays the system one: alternative allocators "are likely to increase binary size" ([Perf Book, build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). |
| Threads | One thread. | Each extra thread costs a stack and runtime state; the walk of 40,000 folders is 97 percent system time on one thread (measured), so threads would not cut it, and it is slowed on purpose (`walkRestMs`). A thread pool buys nothing the bar needs. Reopen only with a measured case. |
| Processes | `proc_listpids` and `sysctl KERN_PROC_PID` for each id, for pids and owners (`KERN_PROC_ALL` stays the fallback) (all owners; libproc `proc_pidinfo` saw only the caller's), `proc_pid_rusage` for the footprint of chosen candidates. The existing Swift probe reads `sysctl` `KERN_PROC` and libproc the same way ([Probe.swift](../mac/Sources/SwarmJanitorCore/Probe.swift)). Never start `ps` or `top`. | Node's `top -l 1` takes about a quarter second per reading and starts a program ([memreader.mjs](../src/memreader.mjs)). `ri_phys_footprint` is the physical footprint, the number the bar is stated in ([libc struct](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). |
| Memory pressure | Level: `sysctlbyname("kern.memorystatus_vm_pressure_level")`, as the probe does now. Wait without polling: a `kqueue` with `EVFILT_VM` / `NOTE_VM_PRESSURE` ([xnu sys/event.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/event.h)), or the dispatch memory-pressure source ([Apple docs](https://developer.apple.com/documentation/dispatch/dispatch_source_type_memorypressure)). | The one-second watch can be one `kevent` call with a one-second timeout: it sleeps in the kernel. Mac: a `kevent` wait with `EVFILT_VM` held 1.20 MB; no event arrived during the test, so delivery is not yet observed (see "Memory pressure"). |
| Folders | One thread, depth first, a stack of folders. `getattrlistbulk` reads names and types for many entries per call ([man page](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/getattrlistbulk.2.html)); fall back to `readdir`. Cache one 16-byte entry per folder (a 64-bit hash of its path and its mtime); never keep the paths. | Mac, measured: 40,201 folders, `getattrlistbulk` with an 8 KB buffer and a fixed table of 65,536 eight-byte entries: 1.8 MB peak, about 1.2 s CPU. `std::fs::read_dir` with a `HashMap` held 3.8 MB. Linux proxy: 1.9 MB, 0.23 s. |
| Changes | FSEvents ([docs](https://developer.apple.com/documentation/coreservices/file_system_events)), in `rust/src/sys/fsevents.rs`: a stream on a private dispatch queue (no run loop thread of our own), folder level, one second of coalescing. It feeds `Walker::pass_events`; the folder-times pass stays as the fallback. | Measured on a Mac: the event-fed repeat pass costs about 0.2 percent of Node's repeat walk. |
| Errors | `Result<T, E>` with one small enum error; no `unwrap` or `expect` outside tests; `panic = "abort"` so a panic ends the process and launchd restarts it. One JSON log line per error, same fields as [docs/telemetry.md](telemetry.md). | [Rust API guidelines](https://rust-lang.github.io/api-guidelines/): functions return `Result` with meaningful error types. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html): `panic = "abort"` terminates the process on panic. |
| Unsafe | Allowed only in `rust/src/sys/`, one small function per system call, each with a `// SAFETY:` comment, returning a safe type. Nothing else in the crate uses `unsafe` (`#![deny(unsafe_code)]` outside `sys`). Each wrapper has a test that runs the real call on the test machine (macOS) and checks the shape, and a test that feeds the parser a captured buffer. | [Rustonomicon, FFI](https://doc.rust-lang.org/nomicon/ffi.html); [The Rust Book, unsafe](https://doc.rust-lang.org/book/ch20-01-unsafe-rust.html). |
| Build profile | `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. | Defaults are `opt-level 3`, `lto false`, `codegen-units 16`, `panic unwind`, `strip none` ([Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)). The Perf Book names these settings for size and says to benchmark ([build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). Measured (Linux musl, sleep and walk programs): 370 KB and 388 KB on disk. Binary size does not set memory in use; resident code pages do, so measure both. |
| Signing and start | On Apple silicon the program must carry a signature to run; `codesign -s - <binary>` gives an ad-hoc one (see [Apple, code signing](https://developer.apple.com/documentation/security/code_signing_services)). launchd starts it with `KeepAlive` and a low-priority `ProcessType` ([launchd.plist man page](https://developer.apple.com/library/archive/documentation/Darwin/Reference/ManPages/man5/launchd.plist.5.html)); the Node engine's job file already does the restart. | Not measured. |

## The engine setting

The `engine` setting (`node` or `rust`) picks the engine that cleans. The acts (`rust/src/act.rs`) and the setting with its lease (`rust/src/engineswitch.rs`) are the only code of the crate that signals a process or removes a folder, and `tests/no_harm.rs` limits what those two files may name. Each act takes the lease and reads the setting again at that moment, as `src/engine-switch.mjs` does, and a test of the Node suite checks the two follow one protocol. The release binary links only system libraries.

## Memory and CPU budget

Limits, as peak physical footprint in MB. The basis of a row marked estimate is arithmetic, not a measurement.

| Part | Limit | Basis |
|---|---|---|
| Floor (a program that only sleeps) | 1.2 | Measured |
| Process list and owners | 0.9 | Measured |
| Judge (rules, 400 verdicts, no regex) | 0.15 | Estimate |
| Walk, 40,000 folders | 0.6 | Measured |
| Log | 0.02 | Estimate |
| Wait (`kevent`) | 0.0 | Measured |
| **Total, if nothing is freed between parts** | **2.9** | 2.1 MB left under the 5 MB bar |
| Owner reader: process | 0.1 | Measured |
| Owner reader: headless session files | 0.1 | Measured |
| Owner reader: command (`ownerCommands`) | 0.5 | Measured |
| Owner reader: board records file | 2.8 | Share given to it |
| Owner readers: desktop records, transcripts | none yet | The whole-engine bar applies |
| Git folder reader (`gitobj.rs`, plain-copy finder) | 1.0 | Measured |

**The gap.** The owner readers do not all fit in the 2.1 MB that is left, so they run one after another and each drops its tables after its pass. The desktop and transcript readers have no share of their own yet; their tickets bring them under the whole-engine bar.

CPU limits:

| Work | Limit |
|---|---|
| Steady work of the engine | one hundredth of Node's, about 0.03 ms each second |
| Re-read of every process, each 60 s | 1.8 ms |
| Repeat transcript look over 500 sessions | 0.15 ms |

What enforces them: the `mac` job of `ci` fails a pull request when the loop's peak is over 5 MB, `rust/src/report.rs` marks a report over the bar, and the constants are in `rust/src/consts.rs`.

Accepted, on purpose: the first look costs about 40 ms once per start, because every process is new at that moment. No folder is judged or removed before one full look at what uses it, and that safety is worth more than 40 ms once. The CPU bar is for steady work, so it applies to the re-read, not to this one read.

## How to measure

- Memory: `/usr/bin/time -l <program>` on a Mac, the "peak memory footprint" line; or `proc_pid_rusage` with `RUSAGE_INFO_V4`, field `ri_phys_footprint`, read for the program's own pid; or `footprint <pid>`. Do not use RSS: it counts shared system library pages, and it misses memory that macOS compressed.
- CPU: `ri_user_time` plus `ri_system_time` from the same call, or `getrusage` over the loop.
- Compare with Node on the same Mac, the same tree and the same number of passes.
- Say in the result: the machine kind, the build, the number of runs, and whether the tree was made up.
- Linux is a proxy: [rust-experiments/run.sh](rust-experiments/run.sh) polls `VmHWM` and CPU ticks. A Linux number is labelled Linux and never stands for a Mac number.
- Linux with no C compiler: `rust/.cargo/config.toml` points the musl target at `rust-lld`, so run from `rust/` with `--target x86_64-unknown-linux-musl`.
- The peak footprint of `/bin/ps` itself: `/usr/bin/time -l /bin/ps ...` prints no "peak memory footprint" line for a setuid root program run by another user, only the maximum resident size. Run it as root for the true number. Without root, copy `/bin/ps` to a temporary folder (the copy is not setuid), time that copy with the arguments the engine uses (`-Eaxww -o pid=,lstart=,command=`, and `-o pid=,stat= -p <pids>`), read only the two summary lines (never print the `-E` output: it holds process environments), and label the result as a copy run as the owner.

## Small Rust tools and licences

| Tool | What it teaches | Licence |
|---|---|---|
| `ripgrep` and the `ignore` crate, `fd` | Parallel folder walk; we do not copy it (threads cost memory). | MIT or Unlicense / MIT or Apache-2.0 |
| `libc` crate | The calls above. | MIT or Apache-2.0 |
| Forma / Sculta ([README](https://github.com/wrong-nebula/forma)) | Single static binary, musl and LTO. | GPL-3.0-or-later per its README (one site lists MIT): **do not reuse its code.** |

Not checked: the licences of `ripgrep`, `fd` and the `ignore` crate were stated from memory of their repositories, not read in this run. Read the `LICENSE` files before any reuse.

**Forma and Sculta, compared like with like.** The README table gives "Binary / Install Footprint" 953 MB for Blender against about 5.7 to 7.2 MB native (2.96 MB WASM) for Sculta, and "Peak Memory RSS" 223 MB against about 6 to 14 MB (6.1 MB on macOS, 13.5 MB on Linux). Size on disk and memory are two numbers: the disk row mixes an install folder with one binary, and the memory row is RSS, not footprint. Even the small one needs 6.1 MB of RSS on macOS, above our 5 MB bar, so a small file is no proof of low memory. What they left out is the desktop stack, scripting and import of `.blend` files, which need an optional Blender bridge; their README names only "self-contained LTO musl binaries" and `wasm-opt -Oz`, no opt-level, codegen-units, panic or strip settings, and the method sits in two reports the run could not read.

## Design

### Cadence

The one-second watch, the walk every 15 minutes and the process list every 60 seconds are kept. A slower walk or process list is not a way to meet the bar.

### Walk pass that reads folder times only

The fallback of the event stream. It stats every known folder and opens one only when its time changed. It costs one `lstat` for each folder, so it cannot meet the CPU bar alone.

A folder's time changes only when an entry of that folder is added, removed or renamed. A file written deeper down is not seen by this pass. A rule that needs file contents or sizes needs a read, or the event stream.

### Desktop session records: the file event stream

The loop watches the desktop app's session record folders at file level, with the transcript history. A look in step with the stream reads a record again only when the stream names it, and keeps the tables built from the records (by id, by path, the folders above) until one changes. A quiet look then does no `readdir`, no `stat` and no rebuild. One full look runs first, and again after lost events, a new app folder, or a record folder the stream does not watch.

### Walk design that meets the bar: the file event stream

- FSEvents names the folders that changed (folder level, one second of coalescing), so the cost follows the changes, not the number of folders. The engine reads only those folders.
- The stream takes an event id and replays what happened since, so a restart misses nothing.
- When the kernel drops events, or more than `events::MAX_DIRTY` folders wait, the turn runs one full folder-times pass.
- The stream names real paths, so each walk root is resolved before the stream starts.
- The file level flag is on for the transcript history only, so a build that writes a source tree names no file.

### Memory pressure

The level is read with `sysctlbyname`. No simulation is run, because it needs root. The side-by-side run records the first real event: the loop logs one `pressure` line (time and level) each time the level changes.

### Owner readers cadence

At 500 sessions on a 2 minute pass, four readers miss the CPU bar. Decision (2026-12-25): a slower pass for each, longer by the size of its miss. Decision (2026-12-26): the four read together on a Mac still missed the bar by their sum, so the desktop and board passes were widened again; the bar holds for the sum of the four. The values are in `consts.rs`, and `rust/tests/parts.rs` pins them.

| Reader | Pass |
|---|---|
| Desktop | 18 minutes (`DESKTOP_PASS_EVERY_S`) |
| Headless | 72 minutes (`HEADLESS_PASS_EVERY_S`) |
| Transcripts | 6 minutes (`TRANSCRIPTS_PASS_EVERY_S`) |
| Board in memory | 12 minutes (`BOARD_PASS_EVERY_S`) |

The cost: an answer can be as old as its pass, so a session that ends is cleared later. To undo it, lower a constant.

### Owner answers

- The readers are asked in order: desktop, headless, a board, each owner command. The first `no` keeps the item. `Over` needs a `yes` and no `no`. A reader that cannot be loaded never makes an item removable.
- A missing library, file or table keeps every item.
- An owner command gets the item's path as its last argument and 10 seconds. A failure keeps the item. `owners/command.rs` is the one file that starts a program.
- Board files are read only, through the system `libsqlite3`, loaded with `dlopen`. No row is kept, only a hash of each id. The file is opened with a 64 KiB page cache and no memory map (`PRAGMAS` in `sys/sqlite.rs`), because the library's default cache is 2000 pages and a board file is read once. The hashes stay between looks with a stamp of each file (its size and change time, the change counter in its header, and the size and change time of its write-ahead log, `file_stamp` in `owners/board.rs`); a look that finds the same stamps reads no file, and a stamp that cannot be read reads the rows.

### Full-miss question

A question about a path that no transcript names reads every transcript, the costliest question of the headless reader. `Transcripts::limit_misses` allows one such look for a path in each `FULL_MISS_GAP_S` (one walk pass). A second question inside the gap answers "named", which keeps the item. A keep is the safe side.

The full look keeps, for each transcript written in the last half hour (`RECENT_EMPTY_MS`), where its read stopped, even when it names nothing. The repeat look after the gap then reads only the lines the stream named as appended, not the whole transcript from its start.

When a project folder comes or goes during the gap, the history folder's own print changes. The repeat look then reads that folder once and opens only the new folders and the ones the stream named; every other folder the list holds is trusted with no `stat`.

### Transcript reader

- The folder tree is kept on disk and mapped read only. Paths are built when a question walks the tree, and are not kept.
- What is kept between looks is keyed by a 64-bit hash of the path, never by the path as text.
- With the event stream on, a look trusts every part of the list that the stream did not name. Lost events make the next look check everything.
- The kept time and size of each transcript lie in one flat table (16 bytes a slot, nine tenths full; a size past 4 GB is not kept and is read again each look), sized once for the transcripts a full look will visit, so a table never grows by a move of the whole table. A full look keeps no second copy of them.
- What a look read of a transcript (the names it holds) has a share of 256 KB (`MENTIONS_MAX_BYTES`): transcripts written in the last half hour may use all of it, the rest only half. Past it a transcript is read again by the next full look; a keep is never lost, only a read repeated.
- A look that opened or read 256 folders or transcripts gives the allocator's free pages back to the system (`give_back_memory`).
- Each look also gives them back when it ends. The read buffer and the line buffer of a transcript read are kept for the next transcript, not made again for each of tens of thousands. The chunk list is cut to its length after each walk. A chunk record is 16 bytes (the bytes of a chunk read again live in a side list). The kept time and size of a transcript within one look take 8 bytes, the time rounded up to a second, so a look reads one transcript more at a boundary, never one less.

### Process reads

- The list of process ids once for each pass (`proc_listpids`), then one `sysctl KERN_PROC_PID` record for each id, handed on at once and never held as a table: the whole `KERN_PROC_ALL` table is 648 bytes a process, which raised the loop's peak footprint by about 0.4 MB. Footprint, path, open files and command line are read only for a process a question needs, because the cost is one system call for each process or file.
- What a process showed is kept under its pid and start time, which name one process for good. A known process is read again about once an hour.
- The kernel refuses reads of another owner's processes. A refused read keeps the folder as in use.
- Struct offsets are checked by tests against a real process, not trusted.

### Plain-copy keying starts no git

The Rust loop keys a plain copy (a folder with no `.git`) by the top-level names of each known repository's remote default branch. It reads them from the `.git` folder itself (`gitobj.rs`: `origin/HEAD`, else the newest remote ref, then the commit's tree), the same answer as `git symbolic-ref`, `for-each-ref` and `ls-tree` in `src/worktrees-find.mjs`. Finding starts no program. A tree this reader cannot read gives no names and finds no copy; it never judges one. Judging a copy that was found does start git: `gitcli.rs` (the second file `tests/no_harm.rs` allows to start a program, read subcommands only) answers the three questions of the plain-copy judge in `plaincopy.rs`, and the loop's judge (`lookread.rs`) sends a `plain-copies` folder to it once the walk has named the known repository the copy matches. Git is asked only when every cheaper question of the copy has passed.

### Session scratch folders get a removal verdict; worktrees and plain copies do not yet

`copyrules.rs` ports the own checks of the `session-scratch` rule (the `scratch` kind of `src/judge.mjs`): plain folder, readable session records, owner asked with the folder name as session id, one walk (a finished session lets it go at once, any other must be unchanged since the idle backstop), nothing uses it, file flags. A git checkout or bare repository inside the folder keeps it: its unsaved-work check starts git, which the engine never does. The `worktrees` and `plain-copies` kinds need a `git status` and a commit lookup (and a SHA-1 of the tree, for which no crate is allowed), so they keep their folder with the reason "not ported". A `Remove` is still only an answer; the preview never acts.

### Files the Rust engine may write

- Only its own lock and state files: `spell.json`, `cache.json`, the report (`rust-report.json`) and the kept list of the transcript history. All but the lock and the report are written through a temporary file and a rename. `rust/tests/no_harm.rs` pins which source file may write.
- The Node engine owns `cache.json` while it runs. The Rust loop writes it only with `--own-cache yes` (off by default).
- The cache is read and rewritten a line at a time, and is never held whole.
- A folder's print in the cache is `mtimeMs:ctimeMs:ino`, the order of `folderPrint` in `src/rules.mjs`. A print in another order matches nothing.

### How the Rust preview is compared with Node

The preview rewrites `rust-report.json` each turn. Its `own` and `programs` parts are what the Node engine's hourly `compare` line reads for the Rust side. `differs` counts the verdicts that differ from the keep Node stored for the same folder, and `diffs` lists the first 100 (item, Node's reason, Rust's verdict and reason). A folder whose print changed since Node stored its keep is a new question and never a difference. The hourly `compare` line carries the `diffs` found since the last line; an hour in which no report was read gives `differs` and `rustActs` null, never 0. The preview's job passes `--roots-from-cache yes`, so it walks the roots Node keeps in `cache.json` and its verdicts meet Node's; a report of a binary from before `own` and `programs` is still read from its footprint and CPU fields. The planted-leftover test (`rust/tests/planted.rs`) runs on the Mac check of CI with the rest of `cargo test`.

### How the Rust preview reaches each Mac

`swarmjanitor setup` and the update job build the Rust engine in the installed copy. With no Cargo, or when the build fails, the last good binary stays and `rust.json` says why. The Node engine never waits on it. The preview has its own launchd job, lock (`rust.lock`) and log.

## Cached against the real cache over all roots (2026-12-26)

The cache of the Node engine on the measuring Mac lists 35 roots, then 33, never 38; no Mac reachable holds 38. The 35-root walk below is the measured one, and the 38-root part is closed as 35 roots. The explanation of the differing prints was read before the later merges that changed the look print, so a repeat on current main may give another `cached` count.

### The walk over all roots of the real cache, run on the merged main (2026-12-26)

Measured on an Apple silicon Mac, release build of main with the doc-only merge, `swarmjanitor-rs --dir <copy> --turns 1` with a copy of the Node engine's own `cache.json` (format 4, 3,409 verdicts; the live file is never given) and a `--walk-root` for each of the 35 roots in the cache's `roots.list` (all 35 exist; this Mac's list has 35, not 38). The first pass finished in about 4 minutes (the 13 minute pass earlier waited on a loaded Mac). `walk` line: `folders 261644, cacheVerdicts 3409, cacheKept 2083, cacheDropped 1340, candidates 285, cached 0, checked 285, differs 271, judged 285, wouldRemove 0, keptByJudge 285, cacheWritten false, cpuMs 8415`. `/usr/bin/time -l` peak memory footprint 18,956,744 bytes (over the 5 MB bar; not the subject here).

Why `differs` counts 271 of 285 and `cached` is 0, read from the cache copy itself (a script that read every verdict line and took the folder's print now, in Node's order `mtimeMs:ctimeMs:ino`):

- The folder print is right. Of 760 own keeps in the file, 693 equal the print of the folder now, so the print order and the number format match Node's (the 12 of them whose inode is the same but whose times moved, and the 55 whose inode changed, are folders that were rewritten after the Node walk).
- All 760 own keeps have an `until` in the past, so each needs its print to be equal to be held. The candidates that do hold an own keep are few; the larger part of what the cache keeps for a repository is a look keep or a held keep (the two-element entries: 2,000 of them by kind in the file), and those are held only under the same look print.
- The loop's look print is not Node's. The loop writes the rules part as the empty list and a boot minute of 0 (`look_spec` in `main.rs`), because the rule registry's switches and the boot time are not read, so `look_answer` never accepts a look keep Node wrote. That is the one reason a stored verdict is asked again with no folder change: 271 candidates had a verdict and were asked again. The 14 with none are candidates the Node engine never judged under their own path.
- Cached went from 20 of 639 on the earlier copy to 0 of 285 here: the cache and the candidate set both moved (the Node engine walked again; the 285 candidates are a different set), and its own keeps' `until` times were all past before this run. This is a measurement of a different file, so the two do not compare as a trend.

Not done: pass the registered rules' print and the boot minute into `look_spec` so a Node look keep is answered; until then `cached` stays near 0 on a cache the Node engine wrote. The count of own keeps against look keeps among the 285 candidates was not taken for each candidate (the loop logs no per-candidate kind); the split above is of the whole file.

### A repeat of the all-roots walk on 33 roots (2026-12-26)

The cache's `roots.list` on this Mac now holds 33 roots (all exist); no Mac reachable here has 38, so the 38-root count cannot be measured and the 35-root walk above stands as the measured one. A repeat pass (`swarmjanitor-rs --dir <copy> --turns 1`, a `--walk-root` per root, release build, copy of the Node `cache.json`) gave no `walk` line in about 20 minutes of wall time and was stopped at the run's time limit; the Mac was loaded (load average 9 to 11). So no new `cached` number is taken. The reason a stored verdict's print "differs" is the one found above: the loop's look print is not Node's (empty rules part, boot minute 0), not the folder print.

## Folder print against a Node cache, measured again (2026-12-26)

Read from a copy of the Node engine's own `cache.json` on this Mac (format 4; the live file is never given). Counts only.

- The print format is not the cause of a 0. The copy holds 1,345 own keeps with a print. Node's own `folderPrint` (`mtimeMs:ctimeMs:ino`) of each folder now equals the stored print for 688 of them. Of the rest, 501 folders are gone and 156 changed (138 in every part, 17 in the times, 1 in the inode alone): those are folders rewritten after the Node walk, so no print can match.
- 2,598 other entries are look keeps and held keeps. A candidate that holds only one of those is answered by the look print, not the folder print.
- A walk over the six smaller worktree roots finds 2 candidates, 1 with a held keep and 1 with no verdict. So `cached` of 0 over 1 to 3 candidates is the candidates' own state (no own keep, or a keep whose folder changed), not a print fault.
- The pass over every root in the cache's list did not finish in about 40 minutes (home and temp roots hold hundreds of thousands of folders), so no whole-set `cached` count is taken here. The original 8-worktree set was never recorded; a set measured later must be named in the note that reports it.
- After the print fix merged, the engine machine measured `cached` on a different set: 2 of 125 candidates (above 0). Six smaller roots gave 0 over 1 to 3 candidates each, which is the candidates' own state (no own keep, or a changed folder), not a print fault. The set of 8 worktrees of the first measure was never recorded, so that exact count cannot be taken again.

## The repeat transcript look against one hundredth of Node's CPU (2026-12-26)

Measured on an Apple silicon Mac, release build of main merged with this branch, on a made-up tree of 500 sessions (`lookreads gensessions <root> 500`), 20 repeat looks with nothing changed, each run under `/usr/bin/time -l`. Node side: `node ops/transcripts-repeat.mjs <root> 20 cwd|listing` (CPU from `process.cpuUsage`). The bar is one hundredth of Node's look: about 0.02 ms a look.

| Run | CPU a repeat look | Peak memory footprint | Meets 0.02 ms |
|---|---|---|---|
| Node, asked by working folder | 2.05 ms | 21.4 MB | reference |
| Node, asked by listing | 1.84 ms | 32.3 MB | reference |
| Rust, no stream (`transcripts-events <root> 20 off`) | 1.25 ms (folders read 501, trusted 0) | 2.2 MB | no |
| Rust, folder stream (`transcripts-events <root> 20`) | 0.59 ms (folders read 0, trusted 10,000) | 2.0 MB | no |
| Rust, file stream, answers kept (`transcripts-kept <root> 20`) | 0.007 ms (look only) | 2.2 MB | yes, about 1/290 of Node's |

Only the file stream with the answers kept (no copy of an answer, no `stat` of an unnamed file) is under the bar; the stream alone, with answers copied each look, is not.

## Sum of the owner readers' peaks in one process, and the transcripts reader on a real history

Measured on an Apple silicon Mac, release build, `ownersbench all 3` (new mode: the process, board, desktop, headless and transcripts readers in one process, one pass after another, 400 asks each). The history folder is this Mac's own session history (about 49.6 GB, 8,251 folders), the sessions folder holds 9 records, the board file is a one-line empty board, and the registry is left out. Read only; nothing was ended or removed.

- Peak physical footprint of the one process, by `/usr/bin/time -l`: 14,467,504 bytes (13.8 MB). Inside the process, the footprint peak after each pass: 12.36 MB, 13.73 MB, 13.78 MB. This is the sum for all readers together. It is above the 5 MB bar.
- CPU: first pass 10,708 ms (the transcripts full look), then 292 ms and 303 ms for the repeat passes. Wall time 19.8 s for three passes.
- Answers: 1,200 asks, 375 answered differently from "not mine".
- The first pass sets most of the peak: it is the transcripts full look over the whole history. These figures are from before the transcript reader cuts (flat stat table, reused buffers, pages given back); a later run of the reader alone on a real history is on the ticket, not here.

### Repeat look of the transcript reader, measured on a Mac (2026-12-26)

Release build, 500 made-up sessions, 20 repeat looks, three runs each, CPU time of the whole look over every session. `lookreads transcripts-events` (file stream attached, no folder named): 15.3 to 17.9 ms for 20 looks, which is 0.77 to 0.90 ms for one look, under the 2 ms bar. With the stream off the same look costs about 1.55 ms, also under the bar. `lookreads transcripts-kept` (answers kept): 0.008 ms for one look. `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` are clean; the `owners` and `full_miss_repeat` test files and the `lookreads` unit tests pass.
