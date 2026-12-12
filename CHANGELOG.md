# Changelog

All notable changes are listed here. Format based on Keep a Changelog.

## [0.1.0]

### Added
- Linux x86-64 `.deb` and per-user `.tar.gz` packages, desktop launcher, and installation guides in English and Russian.
- A first-run wizard for language, monitored folders, and recording options. The starter selection is optional; recording requires confirmation.
- Settings for language, monitored folders, exclusions, and recording options, with service controls and a confirmation before erasing history.
- Read-only deletion log showing the original folder, time, and whether an item was deleted or moved to trash.
- Timeline with file and window tracks, date navigation, zoom, filters, and event details.
- First desktop window: file search by name or path and history across file and
  parent directory moves, with Russian and English labels.
- Opt-in X11 window activity, idle time, and application lifecycle journal.
- Window title hiding and exclusions by application or title pattern.
- Opt-in system events from logind and screensavers; lock and sleep pause
  window recording even when system event recording is off.
- Local file journal for selected folders, including move pairing, directory
  renames, temporary-file filters, and bulk activity summaries.
- Trash, purge, and restore events when they can be attributed to selected
  folders or to a previously recorded trash entry.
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

### Fixed
- Keep pending file edits when a file is removed, renamed, or promptly recreated. A move matching both its old and new names now counts only once toward the search candidate limit.
- The first-run recording options scroll when the window is short.
- Live reload leaves unaffected collectors running and applies database batching settings without restarting the service.
- Autostart can be enabled or disabled while the service is stopped; history uses the local offset of each event.
- The erase confirmation shows the number of saved records and the database size.
- Files recreated after a move out of a monitored folder start a new history. Exclusions resolve existing symlink prefixes even when the excluded folder does not yet exist.
- The service no longer changes the session runtime directory permissions.
- History wipe now discards pending file events before resuming collection.
- File monitoring respects home-relative and symlinked folder exclusions and keeps repeated deletions of the same path.
- Short file searches are case-insensitive for Russian names; filename matches rank above folder-only matches.
- The journal opens read-only in the window, which now also shows service errors and size warnings.
- Autostart handles special characters in the service executable path.
