#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")/.."

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
test -n "$version"
if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != "v$version" ]; }; then
    echo "Expected release tag v$version." >&2
    exit 1
fi

case ${CARGO_TARGET_DIR:-} in
    /*) ;;
    '') CARGO_TARGET_DIR=$PWD/target ;;
    *) CARGO_TARGET_DIR=$PWD/$CARGO_TARGET_DIR ;;
esac
export CARGO_TARGET_DIR
out=$CARGO_TARGET_DIR/dist
mkdir -p -- "$out"
cargo build --workspace --release --locked
cargo deb -p backtrail-gui --no-build --output "$out/"

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
name=backtrail-$version-linux-$(uname -m)
mkdir -- "$stage/$name"
install -m 755 -- "$CARGO_TARGET_DIR/release/backtrail" "$CARGO_TARGET_DIR/release/backtraild" \
    packaging/install.sh packaging/uninstall.sh "$stage/$name/"
install -m 644 -- packaging/backtrail.desktop packaging/backtrail.svg LICENSE COPYRIGHT README.md README.ru.md "$stage/$name/"
mkdir -p -- "$stage/$name/docs/images" "$stage/$name/packaging" "$stage/$name/crates/core/migrations"
install -m 644 -- docs/DB_SCHEMA.md docs/DEV_QUERIES.md "$stage/$name/docs/"
install -m 644 -- docs/images/file-history.png "$stage/$name/docs/images/"
install -m 644 -- packaging/config.example.toml "$stage/$name/packaging/"
install -m 644 -- crates/core/migrations/001_init.sql "$stage/$name/crates/core/migrations/"
install -m 644 -- CONTRIBUTING.md "$stage/$name/"
tar -czf "$out/$name.tar.gz" -C "$stage" "$name"
(
    cd -- "$out"
    sha256sum "backtrail_${version}-1_"*.deb "$name.tar.gz" > SHA256SUMS
)
