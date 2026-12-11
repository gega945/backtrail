# Benchmarks

Method: release build (`cargo build --release`), run on the developer machine
(Linux Mint 21.3, X11), temporary XDG directories, no personal data.
CPU is read from `/proc/<pid>/stat` (utime + stime) over the measured interval.

## Block 1: empty service (no collectors enabled)

| Metric | Target | Result |
|---|---|---|
| RSS at start | < 20 MB (with all collectors) | 9.7 MB |
| RSS after 130 s idle | no growth | 9.7 MB (unchanged) |
| CPU in idle | < 0.5% per minute | 0 clock ticks over 130 s (0.00%) |
| Threads | - | 4 (main, writer, signals, log appender) |
| Release binary size | < 10 MB | 2.0 MB |
| Clean stop on SIGTERM | exit code 0, run closed | exit 0, `end_ts` set |

## D-Bus client cost (`zbus`, blocking, trimmed features)

Separate probe program with a system-bus and a session-bus connection and one
signal subscription each (the way collector 13 will use it):

| Metric | Result |
|---|---|
| RSS of the probe process | 2.9 MB |
| Binary size of the probe | 1.2 MB |

Estimate for the full service: 9.7 MB + 2.9 MB for D-Bus = about 12.6 MB, which leaves
about 7 MB of the 20 MB budget for inotify and X11 collectors. `zbus` stays.
This estimate is re-checked in blocks 2 and 3 with the real collectors running.

## Not measured yet

Everything that depends on collectors or the window: file events under load,
10 000 file copy, window start time, search and timeline speed.
They are measured in blocks 2-4.
