# Logs and anonymous metrics

## Logs

`swarmjanitor run` writes one JSON line for each thing it does, to its standard output (launchd keeps it in the
engine's log file). These lines stay on your Mac.

| Line | When | Fields |
|---|---|---|
| Start | the engine starts | `start` (its process id), `commit` (the commit of its code folder, null for a package install), `probe`, `node` (its node options), `cpuMs` (the engine's own CPU time the start cost, in ms, from the process's start to this line) |
| Loop run | each fast or slow loop run ends | `loop`, `reason`, `ms`; slow and clear: `cpuMs`, the engine's own CPU time the walk cost in ms, read before and after it (its programs' time is not counted); fast: `processes`; slow: `candidates`, `cached`, `checked`, `goes`, or `paused`, or `stopped` (a stop cut the walk), and `stages`: the ms of each stage (`look` the owner readers, `roots`, `rules` each rule's finding and judging, `open` the open-file reads, `relief` the removals, `canary`, `save` the cache writes, `status`, `wait` the time given to the event loop and to a memory hold, `other` the rest), which add up to `ms`, so a slow walk names its slow stage; `rest`: why a pass ended before the walk was whole (`time`: a candidate not yet asked or waste not yet removed 2.5 seconds after its start, or 3.5 seconds after its start whatever it did then, its look or its walk over cached verdicts; `memory hot`: a pass never waits for memory), with the counts and stages up to then; the clearing after it is the same walk going on with no such limit, logged as loop `clear` with the same fields, each the part since the pass's line (no candidate is read twice), and it waits while memory is hot (`heldMs`) |
| Verdict change | hot becomes cool, or cool becomes hot | `verdict`, `was`, `memory`, `cpuPct` |
| Act | fseventsd is restarted, or folders go to the Spotlight helper | `action`, `result`; `guard`, `added`, `result` |
| Error | anything fails | `error` (the message), `class`; a removal refused for want of permission adds `next` (when it is tried again); a probe that ended adds `ended` (its exit code or signal, or `TimeoutError`) |
| Self | each minute | `self`: `rssMb`, `heapMb`, `externalMb` and `arrayBuffersMb` (memory outside the heap), `cpuPct` (that minute), `cpuMs` and `cpuSec` (the CPU time and the seconds that minute covers: the true average over lines is the sum of one over the sum of the other), `minutePct` (`cpuMs` over `cpuSec`, the share the 1 percent mark reads), `avgPct` (since start), `hourPct` (the last hour), each read from the system's CPU time of the engine, its reaped programs and the probe, as the hour line is, `peakMb` (the highest since the last hour line, kept across a restart) |
| Disk hour | each hour | `diskHour`: `freePct` (now), `minPct` (lowest in the hour), `lowSec` (seconds under the low mark), `lowMarkPct` |

An error's class is `<place>:<kind>`. The place is one of `fast-loop`, `slow-loop`, `verdict`, `guard-fseventsd`,
`guard-spotlight`, `guard-services`, `probe`, `relief`, `report`, `error-tickets`, `update` (the engine could not bring the update job up to date) or `engine`. The kind is a system or Node error code (`ENOENT`, `ERR_INVALID_ARG_TYPE`),
else a standard error name (`TypeError`), else `Error`; the error-ticket watch adds `NotLoaded`, `PassFailed` and
`Stale`, and the probe `Exited` (it ended by itself or by a signal) and `TimeoutError` (it gave no answer).

## Metrics

Metrics are off until you turn them on. While they are off nothing is sent.

- `swarmjanitor metrics on` turns them on; `swarmjanitor metrics off` turns them off and deletes the install id.
- `swarmjanitor metrics` says whether they are on.
- `SWARMJANITOR_METRICS=off` in the engine's environment keeps them off, whatever the setting says.

The choice is the file `~/.swarmjanitor/metrics` (`on` or `off`). The code is `src/metrics.mjs`; a test compares it
with the field lists on this page and checks every event against them.

### What is sent

The engine sends one JSON `POST` over HTTPS to PostHog Cloud (US), `https://us.i.posthog.com/batch/`, at most once a
minute and only when it has an event: `{api_key, batch}`, each entry `{event, distinct_id, timestamp, properties}`.
A send that fails is dropped and never tried again. Each send is one run of the system's `/usr/bin/curl`, with the
JSON on its standard input, so the engine never loads node's own HTTP and TLS code.

#### Properties on every event

| Property | Value |
|---|---|
| `product` | `swarmjanitor` |
| `schema_version` | `1` |
| `$process_person_profile` | `false`: PostHog builds no person profile |
| `$geoip_disable` | `true`: PostHog looks up no location |

#### `engine_started`

| Property | Value |
|---|---|
| `version` | the swarmjanitor version |
| `probe` | whether the kernel reader started |

#### `usage_hourly`

Once a hour, and at a stop. Every value is a count or a time in whole numbers.

| Property | Value |
|---|---|
| `version` | the swarmjanitor version |
| `minutes` | the minutes the counts cover |
| `fast_runs` | fast loop runs |
| `fast_ms_max` | the longest fast loop run, in ms |
| `slow_runs` | slow loop runs |
| `slow_ms_max` | the longest slow loop run, in ms |
| `slow_ms_total` | all slow loop runs together, and the clearings after them, in ms |
| `slow_paused` | slow loop runs that deleted nothing while fseventsd was over its mark |
| `candidates` | items the slow loop's finders named |
| `checked` | items whose kept verdict was not cached |
| `goes` | items that may go |
| `hot_changes` | times the verdict became hot (a return to hot within a minute of cool is not counted) |
| `cool_changes` | times the verdict became cool |
| `fseventsd_restarts` | fseventsd restarts |
| `fseventsd_restart_fails` | fseventsd restarts that failed |
| `spotlight_checks` | Spotlight checks |
| `spotlight_adds` | folders the Spotlight helper took |
| `spotlight_add_fails` | folders the Spotlight helper did not take |
| `errors` | error lines |
| `rss_mb_peak` | the engine's highest memory, in MB |
| `acts_known` | acts done whose item has a known app (a yes or no only: never the app, its company, source, session or path) |
| `acts_unknown` | acts done whose item has no known app |

#### `$exception`

At most once a hour for each error class. PostHog's error tracking keeps one issue for each class.

| Property | Value |
|---|---|
| `version` | the swarmjanitor version |
| `error_class` | the class, `<place>:<kind>` |
| `place` | the place part of the class |
| `$exception_fingerprint` | the class |
| `$exception_list` | one entry: `type` and `value` are the class, `mechanism` is `{handled: true, synthetic: true}` |

A value that is not of the kind listed is left out.

### Never sent

A path, a folder or file name, a process name or command, a repository, a session, an error message, an account or
an email address. Every value is a number, a yes or no, a version number or a word from the fixed lists above; the
code drops anything else.

## The id

`distinct_id` is a random UUID made on your Mac at the first send and kept in `~/.swarmjanitor/metrics-id`. It names
nobody by itself. Turning metrics off deletes it. PostHog's servers see the connection's IP address while they handle
the request; `$geoip_disable` stops any location lookup.

## Where it goes

A PostHog Cloud (US) project the maintainer runs. The key in `src/metrics.mjs` is PostHog's public, write-only project
key: anyone can read it, and it can only add events. There is no PostHog SDK and no automatic capture.

Each new error class opens one fix ticket for the maintainer. `ops/error-tickets.mjs` runs each hour on the
maintainer's own machine, never on yours: it reads, with a read-only key, the error classes PostHog holds for Swarm
Janitor, and files one ticket for each class that has none. The ticket's title holds the class marker
`[sj-error <class>]`, so a class that comes back is not filed again. Only a value of the `<place>:<kind>` shape is
filed. The loop holds no key: it reads both keys when it runs.

The maintainer's `settings.json` turns it on:
`"errorTickets": { "parent": "<issue>", "posthogKeyRef": "<op ref>", "linearKeyFile": "<absolute path>", "env": "NAME=value" }`
(`env` is optional). `swarmjanitor setup` then loads the job `dev.swarmjanitor.error-tickets`, and the engine checks
it at start and every hour: it loads a missing or unloaded job again, and logs an unloaded job, a failed pass and no
pass for 3 hours as the classes `error-tickets:NotLoaded`, `error-tickets:PassFailed` and `error-tickets:Stale`. Each
goes to PostHog like any other class, so the loop files its ticket, or the class stays unticketed where the
maintainer's proof check counts it. A Mac with no `errorTickets` runs no part of this.

## Checking `hot_changes` against the system

`node ops/pressure-compare.mjs sample --out <file> --hours 6` runs on a Mac and writes one line each second of memory pressure and CPU, read by its own `sysctl` and `ps` calls. `node ops/pressure-compare.mjs compare --samples <file> --log <engine log>` counts the hot spells in the samples by the engine's rule and the verdict lines the engine logged over the same hours, and says whether the two counts differ.
