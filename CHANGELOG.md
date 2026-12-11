# Changelog

All notable changes are listed here. Format based on Keep a Changelog.

## [Unreleased]

### Added
- Block 1: project skeleton and service core.
- Cargo workspace with `core`, `daemon` (`backtraild`) and `gui` (`backtrail`) crates.
- Configuration: `config.toml` with all features off by default, atomic save, 0600 permissions.
- Feature dependency graph with `can_enable`, cascade disable and consistency check.
- SQLite schema (migration 001) with WAL, FTS5 trigram search over paths, public layout.
- Service: batched writer thread, Unix control socket (`status`, `reload`, `shutdown`, `wipe`),
  single-instance lock, clean shutdown on SIGTERM/SIGINT, autostart entry toggle.
- Crash recovery: heartbeat every 60 s, unfinished runs closed at next start with a `gap` record.
- UI strings module with `ru` and `en`.
- GPL-3.0-or-later license, CI workflow (fmt, clippy, test).
