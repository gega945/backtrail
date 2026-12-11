# Dependencies

Every dependency is listed with a one-line reason and its license.
All licenses must be compatible with GPL-3.0-or-later.

| Crate | Used in | Why | License |
|---|---|---|---|
| `rusqlite` (feature `bundled`) | core | SQLite storage; `bundled` avoids depending on the system SQLite version | MIT |
| `serde` | core | Derive (de)serialization for config and socket messages | MIT OR Apache-2.0 |
| `toml` | core | Read and write `config.toml` | MIT OR Apache-2.0 |
| `serde_json` | core, daemon | JSON lines protocol on the control socket | MIT OR Apache-2.0 |
| `signal-hook` | daemon | Clean shutdown on SIGTERM/SIGINT without `unsafe` | MIT OR Apache-2.0 |
| `tracing` | daemon | Logging (counters and errors only, never event contents) | MIT |
| `tracing-subscriber` | daemon | Formatting and writing log lines | MIT |
| `tracing-appender` | daemon | Log file output | MIT |
| `libc` | core | Local-midnight calculation (`localtime_r`, `mktime`) and later `ioprio_set`; each `unsafe` block carries a SAFETY comment | MIT OR Apache-2.0 |
| `tempfile` (dev only) | core, daemon | Temporary directories in tests | MIT OR Apache-2.0 |
| `inotify` | daemon | Read Linux filesystem notifications with move cookies and overflow markers | ISC |
| `globset` | daemon | Match temporary-file masks without requiring UTF-8 filenames | Unlicense OR MIT |
| `rustix` | daemon | Block on inotify and shutdown together; read the effective user ID | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| `x11rb` | daemon | Subscribe to X11 window and idle notifications | MIT OR Apache-2.0 |
| `regex` | daemon | Apply title exclusions before persisting window data | MIT OR Apache-2.0 |
| `zbus` | daemon | Listen for logind and screensaver signals | MIT |
| `futures-lite`, `async-channel` | daemon | Run and cancel D-Bus listeners | Apache-2.0 OR MIT |
| `eframe` | GUI | Native egui window rendered via OpenGL | MIT OR Apache-2.0 |
| `time` | GUI | Format journal timestamps | MIT OR Apache-2.0 |
