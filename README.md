# Backtrail

[Русский](README.ru.md)

Backtrail is a local activity journal for your own Linux desktop. It helps you find a file by name or path, follow its recorded moves and renames, see the day's activity, and look up deletions. It records file paths and actions, not file contents.

> **Vibe-coded project.** Backtrail was built with AI assistance and may contain bugs or behave unexpectedly. If you run into a problem, please [report it on GitHub](https://github.com/gega945/backtrail/issues).

![Backtrail file history](docs/images/file-history.png)

## Install on Linux x86-64

Download the package and `SHA256SUMS` from [GitHub Releases](https://github.com/gega945/backtrail/releases). With both files in the same directory, run `sha256sum --ignore-missing -c SHA256SUMS`.

- **Linux Mint / Ubuntu:** `sudo apt install ./backtrail_0.1.0-1_amd64.deb`
- **Per-user install (including Fedora):** extract `backtrail-0.1.0-linux-x86_64.tar.gz`, enter its directory, and run `sh install.sh`. This installs both binaries in `~/.local/bin` and adds a menu entry. A graphical desktop with OpenGL/EGL and the corresponding X11 or Wayland libraries is required.

Open **Backtrail** from the applications menu. In the setup wizard choose your folders and recording options, then explicitly start the service. You can skip setup and return to it in Settings. Closing the window leaves the service running; stop it in **Settings**. Login autostart is optional.

To uninstall, first disable login autostart, save, stop the service, and close the window. Run `sudo apt remove backtrail` for the `.deb` or `sh uninstall.sh` from the extracted archive. Both keep the journal and settings. Avoid installing both variants for the same user.

Package checks: `.deb` on Linux Mint 21.3 (isolated install root) and Ubuntu 24.04 (container); per-user archive on Ubuntu 24.04 and Fedora 44 (containers). Window checks used X11 via Xvfb. Other distributions and native Wayland were not tested for this release.

## Privacy and limits

- Recording is off by default. File monitoring is limited to chosen folders and respects exclusions. Optional desktop collectors can record application names, window titles, and idle periods. Settings lets you disable title storage and exclude apps or windows.
- The journal stays on your computer. Default paths: `~/.local/share/backtrail/backtrail.db` (journal), `~/.config/backtrail/config.toml` (settings), and `~/.local/state/backtrail/` (diagnostic logs). Standard XDG directory overrides apply. **Settings → Erase all history…** clears the journal after confirmation. For full profile removal, uninstall first, then remove these Backtrail directories if you no longer need them.
- History starts when recording is enabled. Window, app, and idle tracking require X11. A move out of monitored folders does not tell Backtrail where the file went. Large bursts of creates/edits may be summarized; broad queries on large journals can take several seconds.
- File notifications depend on inotify: not all network filesystems report changes, and writes to files that stay open are not logged until the file closes. The journal has no automatic retention limit; the main window warns when the size exceeds the configured threshold (1 GiB by default).

See [the sample configuration](packaging/config.example.toml), [database schema](docs/DB_SCHEMA.md), and [contributing guide](CONTRIBUTING.md). Licensed under [GPL-3.0-or-later](LICENSE).
