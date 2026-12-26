# Peak footprint of ps itself (measured)

Machine: Apple silicon Mac, macOS 26.4, `/usr/bin/time -l`, three runs each.

Method: a copy of `/bin/ps` in a temporary folder (the copy is not setuid, so `time` prints the footprint line), run as the owner, not as root. Only the summary lines were read; the `-E` output holds process environments and was sent to `/dev/null`.

| Call the engine makes | Peak memory footprint | Maximum resident size | CPU |
|---|---|---|---|
| `-Eaxww -o pid=,lstart=,command=` (every process) | 3.23 to 3.24 MB | 3.52 to 3.54 MB | 0.00 user, 0.00 sys, 0.01 s real |
| `-o pid=,stat= -p <50 pids>` | 1.36 MB | 1.65 MB | 0.00 user, 0.00 sys, 0.00 s real |

Not measured: the setuid `/bin/ps` run as root (no root on this machine). The copy run can differ from it. Run `sudo /usr/bin/time -l /bin/ps ...` once to confirm.
