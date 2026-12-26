# swarmjanitor

<a href="https://github.com/oficiallyAkshay/clonometer"><img alt="clones of this repository, last seven days and all time" src="https://img.shields.io/badge/dynamic/json?url=https://raw.githubusercontent.com/oficiallyAkshay/swarmjanitor/badges/clones.json&query=$.badge&label=clones&logo=github&logoColor=white"></a>

One background engine that keeps a Mac's disk, memory and CPU in check while a swarm of agents works.
It runs on macOS only: on any other system every command prints `not supported` and exits with code 78.

## Setup, and the swap from Virama and Trash Panda

- **`swarmjanitor setup`** copies the old settings into `~/.swarmjanitor/old/virama/config.json` and
  `old/trash-panda/settings.json`, and moves Virama's scripts (`onHot` and kin) into `hooks.json` and the old metrics
  choice, when this tool has none of its own yet. It builds the probe (`mac/.build/release/swarmjanitor-probe`,
  with `swift`) when the installed copy has none, then writes and loads the jobs `io.github.swarmjanitor.engine`,
  `io.github.swarmjanitor.update` (every 5 minutes) and, with the Mac app installed, `io.github.swarmjanitor.app`. It adds the
  session-end hook to `~/.claude/settings.json` and sets `"autoUpdate": true` in `settings.json`. The old tools keep
  running until retire. On the maintainer's Mac only, whose `settings.json` holds `errorTickets`, it also loads the
  hourly error-ticket job `dev.swarmjanitor.error-tickets`, and the engine checks that job every hour
  ([docs/telemetry.md](docs/telemetry.md)).
- **`swarmjanitor retire`** first copies the old logs into `~/.swarmjanitor/old/<tool>/`, where `report --before`
  reads them. Then it unloads and deletes the jobs `dev.virama`, `io.github.trash-panda.tick` and
  `io.github.trash-panda.app`, removes Trash Panda's session-start and session-end hooks, quits and deletes `Virama.app` and
  `Trash Panda.app`, uninstalls the packages `virama` and `@oficiallyakshay/trash-panda` (from npm's global folder and from `~/.local`) and deletes
  `~/.local/bin/virama`. The old folders `~/.virama` and `~/.trash-panda` stay, and so do Virama's rules in
  `/etc/sudoers.d` (the fseventsd guard still tries the same one-command rule when the Mac app's helper is off).
- **`swarmjanitor update`** moves the installed git checkout to the remote's main. It
  restarts the engine through launchd, after building the probe again, whenever the code the engine started from
  (`engine.json` beside its lock) differs from the installed copy, however the copy got there: this run, or another
  program's `git pull`. While a git checkout's engine walks (`walkSince` in `engine.json`, under 15 minutes old) it
  is left running, and restarts itself on the new commit once the walk ends. The update job runs it with `--auto` every 5 minutes, which does nothing unless
  `settings.json` holds `"autoUpdate": true`: set it to false to turn auto-update off. So a merged fix runs within 5
  minutes. The same run loads the engine job again when its file exists but the job is not loaded, and prints
  `loaded the engine job again`. A reload of a job tries its bootstrap for about 10 seconds, until launchd has let go
  of the old job, and a failed one names launchctl's own error. The engine names the commit it runs in its start line
  and in each self line (`commit`), and at start brings an update job written by an older setup up to date.

Each prints one line per change and changes nothing on a second run.

## The engine

`swarmjanitor run` is the one background process; launchd starts it at login and again whenever it dies
(`io.github.swarmjanitor.engine`). A second start finds the lock (`~/.swarmjanitor/engine.pid`) held and exits.
Each minute it reads the commit of its code folder again; once the folder is at another commit, however it got there,
the engine exits with code 75 and launchd starts it on the new code; a walk that runs ends first (at most 15 minutes),
so merges in a row never cut every walk.

- **Watch, every second:** memory pressure, CPU and free disk, by system calls. No program starts.
- **Fast loop (memory, CPU):** one process list when memory pressure reaches warn or critical, then every 5 seconds while it stays there, when CPU stays over 80 percent for 1 minute, and every 30 seconds.
  Its verdict, `hot` while memory pressure is at warn or critical or CPU stays over 80 percent for 1 minute, else `cool`,
  goes to `~/.swarmjanitor/verdict` (one word) at each change and every 10 seconds, so other tools can run less while
  the Mac is hot. A file older than 30 seconds means the engine is down.
- **Slow loop (disk):** a walk when free disk falls under 20 percent, 15 minutes after the last walk ended, and when a
  session ends (at most once in 30 minutes after the last session end's walk ended, or after a restart the last walk began: a session that ends sooner waits for those 30
  minutes or for the 15-minute walk, whichever comes first); a session that ends while a walk runs joins that walk, so sessions that end one after another never walk
  back to back. A session end's walk reads only the rules whose owner is a session (session scratch, worktrees, plain copies) and the verdicts cached for them, never the backstop's tens of thousands of folders, hands over to no clearing and leaves the 15-minute clock alone; under low space it is a whole walk. High CPU never starts it. The 15-minute walk and a session end's walk rest 1 s after each 50 ms slice of work (`walkRestMs`); the rest is no part of the pass's time, so the pass keeps its 3.5 s of work while its CPU spreads over minutes. Open files are read only for
  what may go, after it was found, so a folder whose file was opened during the walk
  is kept, and a walk that lets nothing go reads no open-file list; a kept verdict holds for 7.5 to 15 minutes with
  no look at its folder, and after that for as long as the folder's own print (one stat) is the same. A pass asks folders and removes
  waste for 2.5 seconds, and ends whole 3.5 seconds after its start (a look or a walk over kept verdicts takes seconds
  on a hot Mac) or as soon as memory is hot, so it ends within 5. A walk that is not whole then (a folder not yet asked
  or waste not yet removed after 2.5 seconds, or the 3.5 seconds or hot memory) hands over to the clearing: the pass's
  line says how far it came and why it ended (`rest`), and the same walk goes on from there with no such limit, before
  any other walk, so no folder is read twice and the owners are read once. It is logged as loop `clear`, with what it
  did since the hand-over. Each folder is still judged when found and again just before it is removed; up to 100 that may go are then
  deleted by one `rm` and their act lines written in one write, not one process and one write each. What may go is
  removed as the walk goes: within a rule every 1,000 folders, at the end of a rule once 5 seconds have passed since
  the last batch, and at the walk's end, each batch against its own open-file list. A walk that is cut
  so has removed all it judged but its last batch, and one of 43,000 idle temp folders never holds them all. A keep that only says something could not be read is never
  cached, except one that only the walk's look decides (no session records, no process list): it is the same for
  every folder while that lasts, so it is cached with the look's print and the rule that asked, and reused, without
  reading the folder, until either changes. A keep for a recent change is cached the same way for 7.5 to 15 minutes
  (a change only makes a folder newer, so reusing it can only keep a folder longer), then asked again without an
  open-file list while it still holds; one that names the change it found (the backstop's keep, and that of a session
  scratch folder, a worktree, a plain copy or a temp entry no owner is known for) is held so until that change is the
  idle days old, or the Mac restarts, or until low space can lift it (a day after its change) once space is low. Low
  space is no part of the look's print: when free disk crosses the 20 percent mark, only the keeps low space can lift
  are asked again (a recent change's, a rebuildable thing's, a developer cache's keep for space that is not low), and
  a keep found under low space holds with room too. A keep a failed check gave (git could not run in the folder) is held for 7.5 to 15 minutes, and
  twice as long each time the check fails again, up to a day. A live owner's keep is never cached. The file flags that
  forbid removal (one `find` of the folder) are read last, only for a folder about to go. A repeat walk of 50,000
  folders so takes about 3 seconds, a new engine's first walk too, and the first walk with no cache about 85 seconds of CPU. A whole
  walk leaves in `cache.json` only the kept verdicts of the candidates it saw. A walk saves the cache at most once a
  minute as it goes, and a stop saves it too, so the next engine judges nothing again. The file holds one line for
  each 1,000 verdicts and is read one line at a time. The folders of Claude's transcript history are kept beside it
  in `transcripts.list` (written at most once an hour), so a new engine reads only the folders that changed, not all
  20,000 of them (3 seconds of its first walk). When the last walk began is kept there
  too: a restart walks for low disk only when no walk began in the last 15 minutes, and for a session end only once
  30 minutes have passed since it began. A restart after a longer gap walks over every folder 15 minutes after its
  start, not at once, unless the disk is low: until then the cached verdicts stand. The code folders a walk judges
  are the last ones found (kept there as well), found again beside the walk once they are an hour old. A removal the
  system refuses for want of permission (EACCES) is only named for a day after.
- **Self line, every minute:** its own resident memory, heap, the memory outside the heap that node knows of
  (`externalMb`, and the buffers among it, `arrayBuffersMb`) and CPU over that minute (`cpuPct`), its CPU average
  since the engine started (`avgPct`, CPU time over uptime) and over the last hour (`hourPct`), each a percent of one
  core, read from the system's own CPU time of the engine, the programs it ran and its probe (the hour line's reading;
  with no probe, the node process's alone), and the peak memory since the last hour line, kept in `self-peak.json` across a restart, so a restart cannot
  hide a peak.
  Its memory is read each second; over 150 MB it exits with code 75 and launchd starts it again fresh. `run` starts
  itself again in place (same process id) with a 1 MB young generation (`--max-semi-space-size=1`), a heap that
  is collected once it is 20 percent over what is in use (`--heap-growing-percent=20`: macOS still counts the pages a
  late collection frees as resident), `--optimize-for-size`, no optimizing compiler (`--no-opt --no-maglev`: the
  memory a compile takes outside the heap stays resident after it is freed, 14 MB between walks on a dev Mac),
  and `--expose-gc`: once the heap is 20 MB over what the
  last collection left, and after each walk, the engine collects it and packs what is left into whole pages, so its
  memory between walks stays near its level at the start. For the same reason a metrics send is one `curl` run, never
  the engine's own HTTP client, and the list of transcript folders it keeps between walks holds each name once. A walk holds one candidate at a time, each path once, hands relief its
  finds a thousand at a time, and hands the report at most 1,000 kept and 1,000 unmatched folders; the cache is saved
  at most once a minute during a walk. So a walk of 92,000 folders stays under the mark. A stop ends a running walk at
  once, and a batch of removals at its next folder. A folder is removed by `rm -rf`, a program of its own, so its memory
  never stays in the engine (node's own delete of 30,000 files left 19 to 55 MB resident outside the heap).
- **Guards, beside the loops:** one `top` reading a minute (it costs about 0.8 s of system CPU, so every 5 minutes while fseventsd is under 50 MB) gives fseventsd's memory; past 200 MB it is restarted
  through the Mac app's named helper; with no app, or the helper off, the guard tries the old one-command rule once
  (`sudo -n /usr/bin/killall fseventsd`), which works only where that rule is already there and never asks for a
  password. Swarm Janitor never writes, changes or asks for a sudo rule. Where both fail, it names the fault once, and the slow loop deletes nothing while fseventsd stays over 200 MB. Every hour the
  code folders are found again, in slices of 50 ms with a rest of 3 s after each, so the search's CPU spreads over
  about four minutes and no minute carries it all; the ones Spotlight still indexes go to the Mac app's named helper
  (`Swarm Janitor.app --spotlight-add <folder>...`), or, with no app or the helper off, are only named in the log.
  A start checks a minute after it, or an hour after the last engine's check when that is later.
- **Busy Apple services, a little before the Mac is hot:** when CPU stays over 65 percent for 30 seconds or memory
  pressure leaves normal, the services guard pauses the busy Apple background services (photo analysis, the search
  indexer updater, Siri, contacts) and runs debloat, which switches off the unused ones that can stay off (the list
  starts from mac-os-debloat, MIT). The few system daemons go to the Mac app's named admin helper
  ("Swarm Janitor: Pause unused Apple services"); it never needs System Integrity Protection off. After 5 unbroken
  minutes under both marks everything comes back; a warm reading starts the 5 minutes again, and two switches are at
  least 5 minutes apart. It also restores all at the engine's stop and at a start after a crash, and
  `swarmjanitor services restore` restores all at any time (`swarmjanitor services` shows what is switched).
  Never touched: dictation, FaceTime and iMessage, the developer tools, software updates, the photo library.
  Contacts stay on unless `~/.swarmjanitor/services.json` holds `"contactsOff": true` (keep it off the production
  Mac, whose message monitor and dashboard read them); `"on": false` turns the guard off, `"keep"` lists labels to
  leave alone, and `"marks"` changes the marks.
- **Logs and metrics:** one JSON line for each loop run, verdict change, act and error (with its class). With
  `swarmjanitor metrics on`, anonymous counts and error classes go to PostHog; off by default. Every field:
  [docs/telemetry.md](docs/telemetry.md).
- **Memory-spell line, at the end of each spell:** a spell starts when the kernel's memory pressure level reaches
  warn or critical and ends when it is back to normal. Its line,
  `{"memorySpell":{"start","end","sec","peak","freedMb","handSteps":[],"heavy":false,"tried":{...}}}`, gives the highest level, `heavy` (true when one command of an agent held over 40 percent of the memory in any pass of the spell), the memory of the
  processes ended in it, what its passes tried (`tried`: process lists read, most candidates, acts, folders removed) and, when `freedMb` is 0, `why` no act was possible, and each hand step the engine can see: an app of the owner's that quit during the spell
  (`quit <name> (<MB> MB)`). An empty list is a spell that ended with no hand step. A spell open when the engine stops
  is kept in `~/.swarmjanitor/spell.json` and goes on in the next engine; when that one starts cool, the line ends at
  the stop and says `"cut":"engine stopped"`.
- **Memory heat ends within 5 minutes:** when a spell starts, the process list is read at once and every 5 seconds, and the
  rebuildable cache folders (rules marked rebuildable) are removed at once, largest first, in a short walk beside it. While a spell lasts, idle tool server copies go even under an open session,
  largest first, until memory is cool. Once it has lasted 2 minutes, work with a live owner that a rule matches is
  paused too (never ended), and resumes once memory has been cool for 1 minute. A spell restarted by a new engine counts
  from its first start at once. While memory is hot a slow pass ends at once (`rest` "memory hot" in its line) and the
  clearing after it waits, and goes on once memory is cool (its line says `heldMs`). Past 2 minutes a pass with nothing left to end names in `relief.named` the 5 biggest processes kept
  or matched by no rule and why; past 5 minutes the alert "memory stays hot" names them, at most once an hour.
- **Hour line, every hour:** `{"selfHour":{"cpuMs","windowMs","pct","over"}}`, Swarm Janitor's own CPU over that
  hour as a percent of one core (the engine, the programs it started and reaped, and the probe, read by the kernel).
  `over` is true above 1 percent.
- **Disk hour line, every hour:** `{"diskHour":{"freePct","minPct","lowSec","lowMarkPct"}}`, free disk now, its
  lowest over the hour, and the seconds it spent under the low mark (20 percent), so the log alone shows whether free
  disk held through a day.
- **Canary self-test, every hour, across restarts (the last plant is kept in `cache.json`):** it plants three canaries in `~/.swarmjanitor/canary/`: a folder with unsaved
  work, a folder in use (a file the engine holds open) and a process with a live owner (a `sleep` the engine started).
  The slow loop runs at once on the two folders alone, through the same open-file and keep checks, with a cache of
  its own: the real folders' verdicts and the status file stay as the last real walk left them, and the canary walk
  moves neither walk clock, so a restart on new code costs a second, not a full walk. On a first start (no walk on
  record yet) the canary walk is a full walk, the canaries first, and counts as the first walk. A plant made while a walk runs
  waits for its own walk after that one, logged with reason `canary`. After that run one canary line goes to the
  log, `{"canary":{"planted":3,"survived":3,"lost":[]}}`, and the canaries are removed. A lost canary shows a
  notification and writes `~/.swarmjanitor/halt`: no act runs in either loop (only a resume of paused or slowed work)
  and nothing is planted until a person looks and runs `swarmjanitor resume`, or until the engine starts on a commit
  the canary has not yet tested (an update; the last tested one is kept in `cache.json` as `testedOn`). That start
  runs the self-test at once, halted or not: when every canary survives on the new code the halt is lifted and the
  canary line names it (`"cleared"`, the halt's text); a canary lost in that run keeps the halt.
- **Heavy-command trial, every 10 minutes (the last one is kept in `cache.json` as `heavyAt`):** a real jam is rare, so this
  plants one that uses no memory (`src/heavy-trial.mjs`): an idle stand-in for an agent session with two harmless commands,
  a stand-in for a runaway that meets every condition of the runaway-agent-command rule, and a second that meets every
  condition but one, a different one each trial (its share of memory, unsaved work in its folder, no agent's shell above it).
  The readings are made up (memory critical for the rule's seconds, 1000 MB, 500 MB held by each) and the rule runs on a process list
  of only the planted processes, so no other process is a candidate. One line goes to the log,
  `{"heavyTrial":{"ended":true,"keptAlive":true,"sec":4,"missing":"..."}}`, then both commands and their folders are removed.
- **Status file, after each walk:** `~/.swarmjanitor/status.json`, for the light Mac app:
  `{"at", "rows": [{"agent", "session", "kind", "counts", "clearable", "backstop", "never", "kept"}]}`. One row per agent (the
  owner reader that knew the folder: `desktop`, `headless`, `board`, `command 1`; null when none did), session and kind
  (the rule), each state a list of at most 20 folders, with `counts` giving how many each state holds: `clearable` goes now, `backstop` has no known owner and changed lately
  (it goes once unchanged for the idle days), `never` is protected or not safe to touch, and `kept` is kept for now
  (its owner is alive, it is in use, it holds unsaved work).
- **Session end:** the session's end hook runs `swarmjanitor session-end --pid <its pid>`; the slow loop runs once that process has exited.

## Owner readers

Every rule and the judge ask the same readers (`src/owners/`) whether a thing's owner is over: yes, no or not mine.

- **Desktop app sessions:** the Claude desktop app's session records. An archived session is over; a session with no
  process is paused, and keeps its things.
- **Headless sessions:** Claude's per-process session files (`claude -p` jobs).
- **Board runs:** the setting `boards` in `~/.swarmjanitor/settings.json`, a list of
  `{ "db": <the board's records file>, "worktrees": <its run worktrees>, "work": <optional, its folder per ticket> }` (absolute paths). The engine reads it again
  whenever it changes and gives it to the process rules on each fast-loop pass; an entry that is not two absolute
  paths is refused and named in the log.
  A running or waiting run keeps its worktree; a done, failed or cancelled run is over.
- **Owner commands:** the setting `ownerCommands`; each prints `yes`, `no` or `not mine` for a path.
- **Processes:** from the process list alone. A process whose parent or session process is gone is over, so a record
  reader that fails never blocks memory relief.

A record that vanished is never taken as over. A reader that cannot read its records keeps everything it would decide.
A thing no reader knows goes only once it is unchanged since the last restart or for `idleDays` days (7); while free
disk is under the low mark (20 percent) one day is enough, since a swarm leaves tens of gigabytes a day in the temp
and scratch folders and a Mac seldom restarts. The backstop is asked before the walks of the in-use, unsaved-work and
safe-to-touch questions, and the file flags (one `find` each) only for a folder every other question lets go.

## Rules

Each rule is one file in `src/rules/`, and both loops run every one: the fast loop the process rules on each
process list, the slow loop the folder rules. A rule describes a kind by its shape and ownership, never by a list of
names. It says what it finds (`find`), how its owner is read (`owner`: the session readers, the parent process, or
none), when it counts as idle (`idle`), whether it can be rebuilt, what to do (`remove`, `end`, `pause` or `name`),
its default marks and its default switch. The contract is at the top of `src/rules.mjs`. Adding a rule for everyone
is one pull request with the rule file and its tests; the engine does not change.
Its pull request also adds the rule's planted pair to `test/_lib/planted.mjs`: one finished item and one item to
keep, made real on the Mac. `test/every-kind.test.mjs` runs each rule's loop on its pair in CI on macOS, and checks
that the finished item is removed or ended and the one to keep stays; a rule with no pair fails it.

`~/.swarmjanitor/rules.json` switches rules and sets their marks, and is read again whenever it changes:

```json
{ "orphan-headless-browser": { "on": false, "marks": { "graceMinutes": 10 } } }
```

`listed-run-folders` clears the old run folders a tool leaves in a folder you name. It finds nothing until you list the
parent folders, each at least two levels below your home folder:
`{ "listed-run-folders": { "marks": { "roots": "/Users/you/tool/runs:/Users/you/other/runs", "idleDays": 14 } } }`.
Each folder right inside a root is judged like a temp entry: old, unused, named by no process, no unpushed git work.

`finished-board-runs` sorts the folders an agent board keeps for its runs into finished and live, by the board's own
records (the `boards` setting). A run that is done, failed or cancelled lets its folder go once nothing uses it and no
git work in it is saved only there; a running or waiting run keeps its folder, and so does a folder no run names. It
looks inside a repository folder one level down. A linked git worktree stays with the `worktrees` rule. With no board set
it finds nothing.

`closed-ticket-folders` clears the folders a board keeps per ticket (the `work` of a `boards` entry, folders named by
ticket id such as `oss4507` or `oss-4507-job`). A folder whose ticket is closed (stage `done` in the board's `tickets`
table) goes once nothing uses it and no git work in it is saved only there. A folder of an open ticket stays, and so
does one whose ticket the board does not know; the report names it. With no `work` folder set it finds nothing.

A rule file that does not load, or a part of `rules.json` that fits no rule, mark or type, is refused and named in
the log; the engine runs the rest.

## Relief

What the judge lets go goes through relief (`src/relief.mjs`), in this order, on every run of either loop:

- **All waste, largest first, hot or cool:** a thing whose owner is over, or that cannot be rebuilt. No per-run cap.
- **Then, only under pressure, rebuildable things, largest first:** memory pressure or hot CPU for the fast loop, low
  disk for the slow loop. It stops as soon as the pressure is back under its cool mark; the mark counts only after
  1 minute back under.
- **CPU heat: bulk work is lowered and paused by the bulk-work rules.** While CPU is hot, `lower-bulk-work` lowers the
  processes of a bulk run (the bulk list) and `pause-bulk-work` pauses the newest run, both through the one judge. The
  engine, its probe, a program that listens on a port or a local socket, and a run that holds one are never touched,
  and nothing is ended for heat (`src/rules/`, `src/heat.mjs`).
- **Paused and slowed work resumes when cool.** The list is kept in `~/.swarmjanitor/paused.json`, so a restart
  resumes what the last engine left paused or slowed.
- **Respawning:** anything that comes back within 10 minutes of being ended (a process with the same command, a
  removed folder that is there again), by any rule, is respawning, kept in
  `~/.swarmjanitor/respawning.json`, and only named for a day. The dev-caches rule skips a cache under 1 MB. A list an older engine wrote (bare names) is dropped.

Every act goes through one queue, one at a time (`src/act.mjs`). A process is ended by its id and start time (asked to
stop, force-ended after 10 seconds), and paused (SIGSTOP), slowed (background priority), lowered (`renice 20`) or
resumed the same way: an id the system gave to another process since is never touched. A folder is removed only while
it is the folder that was judged, after a fresh check of its saved work. Each act is one log line, done or refused,
with what it freed: `{"act":{"act":"end","subject":"process","target":"4242 (node)","rule":"...","why":"...","done":true,"freedMb":310,"freedCpuPct":87.5}}` (on `end` and `pause`, `freedCpuPct` is the process's CPU at the reading judged, in percent of one core, `null` with no reading).

The process rules that ship, each ending what it matches (marks in brackets):

| Rule | Ends | Keeps |
|---|---|---|
| `orphan-headless-browser` | a browser started headless or by a test with a temporary profile, whose parent is gone (`graceMinutes` 5) | one whose test or tool still runs |
| `gone-session-leftover` | a process tree an agent session started through its shell or from its scratch folder, once the session is gone (`graceMinutes` 2) | a tree under a live session |
| `unconnected-tool-server` | a tool server a package runner (npx, uvx and kin) started, whose client is gone (`graceMinutes` 2) | one whose client runs |
| `idle-dev-server` | a dev server (a serve command listening on a TCP port) whose CPU time showed no request for `idleMinutes` (60) | one that served a request, or holds a live connection |
| `quiet-headless-job` | a headless agent job (by its session file) with no transcript output for `quietMinutes` (30) and no live board run | a job a live board run owns; every job when no board is set |
| `gone-job-app` | a process whose program (or script) sits in a board run's worktree, once that run is over (`graceMinutes` 2) | one whose run is live, a folder no run names, and every one when no board is set |
| `orphan-test-run` | a test process (a test file, `--test`, a test runner's worker) whose runner is gone (`graceMinutes` 2) | one whose runner runs |
| `idle-simulator` | a booted device simulator no process outside its own tree named for `idleMinutes` (30) | one a session used |

The protected list below wins over every rule. A process no rule matches is never ended: the fast line names the five
largest (`unmatched`, a safe name and its memory), so new rules get written.

## What no rule touches

The judge asks both before any rule's own checks (`src/protected.mjs`).

- **Never reached, in code:** the Downloads folder, the Trash, browser profiles, app data (`~/Library/Application
  Support`, `Containers`, `Group Containers`) and Claude's session history. A folder inside one, or holding one, is
  kept, and no setting changes this.
- **The protected list, in the rules config:** processes no rule ends or pauses. The shipped list (`protected` in `src/facts.json`)
  holds the owner's apps (a program in an Applications folder, not started headless), open Claude sessions and the
  Outcome Factory engine, each session and the engine with every process under it. In a memory spell only, a rule
  marked `inSessions` (idle tool servers) reaches under a session, as a rebuildable thing; the session, the engine
  and the apps themselves are never touched. Add an app in `rules.json`, read
  again whenever it changes:

```json
{ "protected": ["Notes Plus", "modelserver"] }
```

  A name matches a program inside `<name>.app` or a program named `<name>`. The file only adds to the shipped list, so
  quitting the owner's own apps is never an act.

## The judge

One judge decides every candidate, folder or process, by the same questions in order. The first keep wins, and a
check that fails or cannot run keeps. Each verdict carries its reason and the number of the question that kept it.

1. Can its owner be read?
2. Is its owner alive? (No owner known: the backstop decides at question 7.)
3. Is it in use now? (A process inside, a file open inside, a process that names it, a lock.)
4. Does it hold work saved nowhere else? Checked by its kind with plain git, and no host is asked: a git checkout
   with changes, no remote, or commits no remote that still exists holds (a folder remote that is gone, or a host
   remote with no tracking branch left, holds nothing); a plain copy whose files match no pushed commit. A cache goes
   by being rebuildable (question 8).
5. Is it protected? (What no rule touches, above; asked first, since it costs no probe.)
6. Is it safe to touch? (A plain folder, the user's own files, nothing the system protects, nothing on another volume;
   a process of this user, never the system's.)
7. Has it been idle past its rule's mark? With no owner known, a folder must also be unchanged since the last restart
   or for `idleDays` days.
8. Can it be rebuilt? Then it goes only under pressure (low space for a folder, hot memory for a process).

Waste (its owner gone, or idle with nothing unsaved) goes on every run. A process whose owner is alive is never ended,
even when rebuildable: it is paused while CPU is hot or once a memory spell has lasted 2 minutes, else kept. Every folder right inside the temp folder, Claude's
scratch folder and the code folders is judged even when no rule matches (`no-rule-folder`, by the owner questions and
the backstop); a process of this user that no rule matches is only named (`no-rule-process`).

## The acts

Each act is aimed at the exact item the judge decided (`src/act.mjs`), and acts run one at a time, through one queue.

- **End a process:** by its id and its start time, so an id the system gave to another process since is never
  signalled. It is asked to stop; one still running as the same process after 10 seconds is force-ended.
- **Remove a folder:** only while it is the folder that was judged (the same inode and times), and only when the
  judge, asked again just before, still lets it go, its saved work checked by its kind (question 4).
- **Pause, slow, lower, resume:** a process, by its id and its start time.

### Which engine cleans: the `engine` setting

Every release ships both engines, the Node engine and the Rust engine (`rust/`), and one setting picks the one that
cleans: `"engine": "node"` (the default) or `"engine": "rust"` in `~/.swarmjanitor/settings.json`, or the command
`swarmjanitor engine rust` and `swarmjanitor engine node`; `swarmjanitor engine` alone prints the setting. If the Rust
engine removes something it should not, or stops, set it back to `node`: no build and no download.

- Both engines read the setting again at the moment of each act, under one lease (`~/.swarmjanitor/act.lease`), and
  do the act only while the setting names them. A switch waits for the act in progress, and once it returns the other
  engine starts no act, so the two never clean at the same time, also during the switch.
- The switch writes one key of `settings.json` and keeps every other key, the logs, the day in progress and the alert
  hour. A `settings.json` that is not a JSON object is never overwritten.
- The Rust acts (`rust/src/act.rs`) are the five acts above with the same checks. The Rust engine's loop does not call
  them yet; until it does, the Rust engine only reads and logs.
- A Mac with no Rust and no Node can run the release binary `swarmjanitor-rs`: it links only system libraries, and the
  `mac` job of CI runs it with neither on the path.

## Why, and what a run would do

- **`swarmjanitor explain <process id or folder>`** prints the item's rule (or `no-rule-folder`, `no-rule-process`),
  its owner, its verdict (`clearable`, `pause`, `backstop`, `kept`, `never`, or `not a candidate`) and why, with the
  number of the judge's question that kept it. It asks the same rules, judge and settings the loops ask.
- **`swarmjanitor preview`** lists every act one run of both loops would make (act, item, rule, why) and does nothing.
- **Act lines:** each act is logged, done or refused: `{"act":{"act","subject","target","rule","why","done",
  "freedBytes"|"freedMb"|"refused"}}`. A folder's space is its listed size just before it went (cloned files on a Mac count in full, so the disk can get back
  less; `test/clone-free-space.test.mjs` measures it); a process's memory
  is its resident size (`src/act.mjs` `logAct`). Each act line and each kept item also carries `maker`: `{app, company, type,
  source, agent, session}`, `unknown` where nothing shows it (`src/makers.mjs`; the public apps are the data file
  `src/makers.json`, one line each). The source and session stay in this Mac's log; metrics count only known or unknown.
  The day line gives `unknownShare`, the share of cleared bytes whose app is unknown.
- **Spell line, once per CPU-hot spell:** a spell starts when CPU stays over 80 percent for 1 minute and ends at the
  first reading back under: `{"cpuSpell":{"start","end","lengthMs","slowed","paused","handStep"}}`, its start the
  moment CPU went over, the processes slowed and paused in it, and the hand step asked (the stays-hot alert) or null.
- **Disk line, once a minute:** `{"disk":{"lowestBytes"}}`, the lowest free disk read in that minute.
- **Day line, once a day:** `{"day":{"from","to","acts","unmatched"}}`: the acts summed by rule (count, space and
  memory freed), and the 5 largest folders and processes no rule matched, so new rules get written.
- **One alert:** when free disk stays under the low mark or the Mac stays hot for 10 minutes, one notification names
  the 5 biggest holders kept and why, at most one an hour (`src/report.mjs`).
- **A restart loses neither:** the start of the day, the acts summed so far and the time of the last alert of each
  kind are kept in `report.json` in the settings folder (the folders no rule matched in `report-holders.json`), so an
  engine that restarts many times a day still writes one day line every 24 hours, with the acts done before each
  restart, and sends an alert of one kind at most once an hour. A day that ended while no engine ran is written at
  the next start.
- **Alerts are for real failures only:** that alert and a lost canary. An expected skip (the lock held by another
  engine, no probe, a tool that is missing, an item kept) is a log line and never an alert.

## The old tools' numbers

`swarmjanitor report --before` prints what Virama and Trash Panda did in 7 days, from their logs under the home folder:
the memory-hot and CPU-hot spells (how many, the longest), the lowest free disk, the space freed, the processes ended
and paused, the items removed by kind and the alerts sent. `--to <date>` (or `--from <date>`) sets the window, so the
week before the swap is read at the swap. A number no log holds prints as `unknown`, and a log that starts inside the
window is named with its first time. `report --before` takes `--json` for the same numbers as JSON.

## The proof report

`swarmjanitor report --since <date> [--to <date>]` prints, for this Mac, what Swarm Janitor did from `--since` (the
swap) to `--to` (default now), from its engine log (`~/.swarmjanitor/engine.log`): the memory-hot and CPU-hot spells
(how many, the longest), the lowest free disk, the space freed, the processes ended and paused, the items removed by
rule, the alerts sent, its own memory (highest and median) and CPU (mean and highest minute), and the canaries lost.
Below it come the old tools' numbers from `report --before` for the 7 days before `--since`, in the same order, so the
two can be set side by side. `--json` prints both as one JSON object (`{ mac, after, before }`) for a done report to
quote. Run it on each Mac (`src/after.mjs`).

Node cannot read the kernel's memory pressure level or the process list without a program, so the engine starts
`swarmjanitor-probe` (`mac/Sources/Probe`) once and reads both from it. Build it with
`swift build --package-path mac -c release`; with no probe, the engine runs on CPU and disk alone. A probe that
ends is started again and the engine goes on; only one that ends more than 3 times in a minute stops the engine.
The log line of each end says how it ended (`ended`: its exit code or signal, or `TimeoutError` when it gave no
answer in 10 seconds). An answer the engine was too busy to read in time does not count as none.

## Reused parts

This repository holds the parts the engine reuses, copied with their tests:

| Part | Files | From |
|---|---|---|
| The judge: what may be removed, and the owner readers it asks | `src/judge.mjs`, `src/owners/`, `src/cache.mjs`, `src/probes.mjs`, `src/worktree-*.mjs`, `src/platform/` (macOS only) | Trash Panda |
| The process readers: runs of bulk work, memory as `top` counts it, safe process names | `src/proc.mjs`, `src/memreader.mjs`, `src/names.mjs` | Virama |
| The fseventsd restart and its saved log lines | `src/fseventsd.mjs` (run by `src/guards.mjs`) | Virama |
| The Spotlight helper: the code folders to keep out of Spotlight, and the signed launch daemon that adds them | `src/spotlight.mjs`, `mac/` | Virama |

Names: the package and command `swarmjanitor`, the settings folder `~/.swarmjanitor`, variables `SWARMJANITOR_*`,
and background jobs `io.github.swarmjanitor.*`.

## Tests

```sh
swift test --package-path mac     # Spotlight helper rules and the probe; builds swarmjanitor-probe
npm test                          # Node tests (test/*.test.mjs); the engine test starts the built probe
```

CI runs both on macOS, Swift first.

## The scorecard in the app

The menu bar window of the Mac app has a Scorecard section. A picker sets the period (last 6 hours, day, week or month). Rows show what was right, wrong and missed, the disk, memory and CPU freed, the engine's own memory and CPU, and the times it stepped in. A graph below them draws each hot spell, memory and CPU apart. A number the engine does not record yet reads "Not measured yet", and with the engine off the section says so. The app reads it from `/v1/scorecard`.

## The API for the dashboard

The engine answers a dashboard through one written contract, [docs/api/openapi.json](docs/api/openapi.json) (OpenAPI 3.1, version
1.3.0, an example answer for each read and each action). It is JSON over HTTP on `api.sock` in `~/.swarmjanitor`, mode 0600, so only this user can
open it; there is no network port. Reads (`GET`): `/v1/state` (hot or cool, disk, memory, the engine's own load),
`/v1/space` (folders by agent, session or kind), `/v1/items` (the folders of one group, each with its reason), `/v1/history` (by hour
or by maker), `/v1/totals` (the help so far today), `/v1/scorecard` (every number of the proof for 6 hours, a day, a week and a month, worked out as `report --since` works it out from `engine.log`, and the hot times as points; a number the engine does not record yet is null, never zero), `/v1/plan` (what a run would do now: how many things, how much space, in plain
kinds, and the time of the walk it comes from) and `/v1/counts` (agents that run, agents that stopped and are not cleared yet, and
things cleared and times it stepped in over the last hour, day and week). Lists take `limit` and `after`; every answer holds a `cursor`, and `since=<cursor>`
answers `{ "changed": false }` while nothing changed. Answers come from what the engine keeps (its state, `status.json`, `report.json`,
`history.jsonl`): a read starts no walk. The one action is `POST /v1/run`: it starts one normal pass now, with the judge, the rules and every check of any
other pass. While a pass runs it starts nothing and answers 409 `running`, so two starts at once make one pass; while the Mac is hot it
answers 202 `waits` and the pass starts when the Mac is cool. The files stay as they are for their readers. `swarmjanitor api-standin [<socket>]` serves the
examples with no engine. `test/_lib/openapi.mjs` holds the contract tests, which run against any engine on a socket: a field added to an
answer passes them, a field removed or renamed fails them.
