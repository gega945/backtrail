# Contributing to Backtrail

Use the Rust toolchain pinned in `rust-toolchain.toml`. On Linux, install Xvfb and `dbus-daemon` for the desktop integration test. From the repository root run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Use a temporary profile with separate `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, and `XDG_RUNTIME_DIR` when testing recording or erasing history; set runtime directory permissions to `0700`. For bug reports, include the distribution, session type (X11 or Wayland), and reproduction steps. Remove personal paths, window titles, and other private information from attachments.

To build release packages on Debian/Ubuntu, install `cargo-deb` (`cargo install cargo-deb --version 3.8.0 --locked`) and run `sh packaging/build.sh`. Packages and checksums go to `target/dist/`. A matching version tag builds a draft GitHub release for review.
