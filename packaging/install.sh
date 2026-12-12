#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")"

case ${HOME:-} in
    /*) ;;
    *) echo 'HOME must be an absolute path.' >&2; exit 1 ;;
esac
case ${XDG_DATA_HOME:-} in
    /*) data=$XDG_DATA_HOME ;;
    *) data=$HOME/.local/share ;;
esac
bin=$HOME/.local/bin
case $bin in
    *[![:print:]]*) echo 'The installation path contains control characters.' >&2; exit 1 ;;
esac

for file in backtrail backtraild backtrail.desktop backtrail.svg; do
    test -f "$file" || { echo "Missing archive file: $file" >&2; exit 1; }
done

# Quote for the desktop-entry string parser, then for Exec tokenization.
command=$(printf '%s' "$bin/backtrail" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')
mkdir -p -- "$bin" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 -- backtrail backtraild "$bin/"
install -m 644 -- backtrail.svg "$data/icons/hicolor/scalable/apps/backtrail.svg"
{
    sed '/^Exec=/d' backtrail.desktop
    printf 'Exec=/usr/bin/env -- "%s"\n' "$command"
} > "$data/applications/backtrail.desktop"
printf 'Installed. Open Backtrail from the menu or run "%s/backtrail".\n' "$bin"
