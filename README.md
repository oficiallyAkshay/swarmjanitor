# swarmjanitor
One background engine that keeps a Mac's disk, memory and CPU in check while a swarm of agents works.

The engine is not built yet. This repository holds the parts it reuses, copied with their tests:

| Part | Files | From |
|---|---|---|
| The judge: what may be removed, and the owner readers it asks | `src/judge.mjs`, `src/owners/`, `src/cache.mjs`, `src/probes.mjs`, `src/worktree-*.mjs`, `src/platform/` (macOS only) | Trash Panda |
| The process readers: runs of bulk work, memory as `top` counts it, safe process names | `src/proc.mjs`, `src/memreader.mjs`, `src/names.mjs` | Virama |
| The Spotlight helper: the code folders to keep out of Spotlight, and the signed launch daemon that adds them | `src/spotlight.mjs`, `mac/` | Virama |

Names: the package and command `swarmjanitor`, the settings folder `~/.swarmjanitor`, variables `SWARMJANITOR_*`,
and background jobs `io.github.swarmjanitor.*`.

## Tests

```sh
npm test                          # Node tests
swift test --package-path mac     # Spotlight helper rules
```

CI runs both on macOS.
