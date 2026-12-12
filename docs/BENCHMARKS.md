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

## Block 2: file journal

Release service with file events, move pairing and trash enabled: 12,824 KiB
RSS with one empty test folder; latest executable size 2,826,744 bytes.
The release integration test copied 10,000 seven-byte files in 0.44 seconds
on the local test filesystem. The journal reported 10,000 creations in its
summary, no gap, and 1,000 additional individual moves. A synthetic move from
the project filesystem to a temporary home trash on another filesystem was
recorded once as `trash`. Copy time includes the
filesystem work and is not a measurement of responsiveness during the copy.
A single edit became visible in the database after 5.05 seconds with default
settings, measured by checking every 50 milliseconds.
An isolated mount test verified the per-volume trash layout with relative paths,
reported an unavailable folder after unmount, and resumed recording after
remount and reload. This exercised the real Linux notification mechanism with
synthetic trash entries; the graphical file manager on a removable drive was
not part of the test.

## Block 3: desktop activity

Linux Mint 21.3, release daemon with all implemented event collectors enabled,
one test folder, Xvfb with Metacity, and isolated D-Bus. A synthetic window and
file produced window, application and file entries. The daemon used 14,360 KiB
RSS and no measurable CPU ticks during a 10-second idle sample; the release
binary was approximately 4.54 MB. This sample does not measure CPU use during
sustained desktop activity. Lock and suspend were tested with synthetic signals
over D-Bus; no physical sleep or desktop lock was triggered.

## Block 4: search and timeline

Run `cargo run --release --locked -p backtrail-core --example benchmark_gui_queries`.
The example creates a temporary SQLite journal with 100,000 synthetic paths and
ten days of file activity (1,000,000 events), then runs each query five times.
This measures query time, excluding window rendering. The database is generated
immediately before the measurement, so this is not a cold disk-cache benchmark.

| Query | First run | Median | Target |
|---|---:|---:|---:|
| Exact filename, one match | 3.54 ms | 2.54 ms | < 100 ms |
| Partial filename, 100 matches | 60.14 ms | 60.81 ms | < 100 ms |
| Broad filename term, 100,000 matches | 3.68 s | 3.64 s | < 100 ms |
| Daily timeline, 100,000 file events | 104.92 ms | 98.39 ms | < 300 ms |

In a follow-up audit, deduplicating matching move events before applying the
candidate limit preserved the ranking and yielded medians of 2.60 ms for an
exact name, 57.37 ms for a partial name, and 3.32 s for the broad term. Broad
searches still miss the latency target. Desktop responsiveness under sustained
load has not been measured.

In two fresh-profile trials under Xvfb with software rendering, the release
window mapped about 102 ms after launch (50 ms polling interval). Mapping is
not a direct first-frame measurement.
