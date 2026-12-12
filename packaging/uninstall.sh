#!/bin/sh
set -eu

case ${HOME:-} in
    /*) ;;
    *) echo 'HOME must be an absolute path.' >&2; exit 1 ;;
esac
case ${XDG_DATA_HOME:-} in
    /*) data=$XDG_DATA_HOME ;;
    *) data=$HOME/.local/share ;;
esac
case ${XDG_CONFIG_HOME:-} in
    /*) config=$XDG_CONFIG_HOME ;;
    *) config=$HOME/.config ;;
esac
case ${XDG_STATE_HOME:-} in
    /*) state=$XDG_STATE_HOME ;;
    *) state=$HOME/.local/state ;;
esac
case ${XDG_RUNTIME_DIR:-} in
    /*) runtime=$XDG_RUNTIME_DIR ;;
    *) runtime=$state/backtrail ;;
esac
if [ -S "$runtime/backtrail.sock" ]; then
    echo 'Stop the Backtrail service in Settings before uninstalling.' >&2
    echo 'If a crash left the socket behind, start and stop the service first.' >&2
    exit 1
fi

rm -f -- "$HOME/.local/bin/backtrail" "$HOME/.local/bin/backtraild" \
    "$data/applications/backtrail.desktop" "$data/icons/hicolor/scalable/apps/backtrail.svg" \
    "$config/autostart/backtraild.desktop"
echo 'Backtrail was removed. The journal and settings were kept.'
