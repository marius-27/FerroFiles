#!/bin/bash
# Runs the tests of the real window in a virtual desktop session, apart from
# your own: nothing appears on your screen and your settings are not used.
# Needs KWin (kwin_wayland) and dbus-run-session.
#
#   scripts/ui-tests.sh [test name filter...]
#   BACKEND=x11 scripts/ui-tests.sh    on X11, through Xwayland
#   SCALE=2 scripts/ui-tests.sh        on a high-DPI screen
#   THEME=Breeze scripts/ui-tests.sh   with a desktop-wide GTK theme set
#   SHOTS=folder scripts/ui-tests.sh   also saves pictures of the window
set -euo pipefail
cd "$(dirname "$0")/.."

binary=$(cargo test --locked --bin ferrofiles --no-run --message-format=json 2>/dev/null |
    grep -o '"executable":"[^"]*"' | cut -d'"' -f4 | tail -1)
[ -x "$binary" ] || { echo "The tests do not build; see: cargo test --no-run" >&2; exit 1; }

# The program that ssh runs to ask for passwords.
FERROFILES_BINARY=$(cargo build --locked --bin ferrofiles --message-format=json 2>/dev/null |
    grep -o '"executable":"[^"]*"' | cut -d'"' -f4 | tail -1)
export FERROFILES_BINARY

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/run"
mkdir -p "$work/home/Downloads"
if [ -n "${SHOTS:-}" ]; then
    mkdir -p "$SHOTS"
    FERROFILES_SHOTS=$(realpath "$SHOTS")
    export FERROFILES_SHOTS
fi

unset DISPLAY WAYLAND_DISPLAY
export HOME=$work/home XDG_RUNTIME_DIR=$work/run
export XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state
export XDG_DATA_HOME=$HOME/.local/share XDG_CACHE_HOME=$HOME/.cache
export GDK_BACKEND=${BACKEND:-wayland} GDK_DEBUG=no-portals GTK_A11Y=test
export GIO_USE_VFS=local GSETTINGS_BACKEND=memory

if [ -n "${THEME:-}" ]; then
    mkdir -p "$XDG_CONFIG_HOME/gtk-4.0"
    printf '[Settings]\ngtk-theme-name=%s\n' "$THEME" >"$XDG_CONFIG_HOME/gtk-4.0/settings.ini"
fi

# KWin starts the tests as its session and ends with them, but does not pass
# on their result, so that goes through a file.
cat >"$work/session" <<SESSION
#!/bin/bash
timeout 100 "$binary" --ignored --skip measure --test-threads=1 $* >"$work/log" 2>&1
echo \$? >"$work/result"
SESSION
chmod +x "$work/session"

xwayland=()
[ "$GDK_BACKEND" = x11 ] && xwayland=(--xwayland)
timeout 110 dbus-run-session -- kwin_wayland --virtual --no-lockscreen \
    --width 2800 --height 1900 --scale "${SCALE:-1}" "${xwayland[@]}" \
    --socket ferrofiles-test --exit-with-session "$work/session" >"$work/kwin" 2>&1 || true

cat "$work/log" 2>/dev/null || tail "$work/kwin"
exit "$(cat "$work/result" 2>/dev/null || echo 1)"
