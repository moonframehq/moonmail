#!/bin/sh
# Builds Moonmail and runs it in the macOS login (Aqua) session. A shell under
# SSH or a terminal multiplexer's server is in a Background session, where the
# Keychain fails with "User interaction is not allowed", so there the binary
# starts through a small launcher app: LaunchServices opens apps in Aqua.
# Commands that prompt on the terminal (`password`, `connect`) need a Terminal
# window. MOONMAIL_RUN_LOG sends output to a file instead of this terminal.
# MOONMAIL_FEATURES selects Cargo features, such as `read-only`.
set -eu

cargo build --locked -p moonmail-app ${MOONMAIL_FEATURES:+--features "$MOONMAIL_FEATURES"}
root=$(pwd)
binary=$root/target/debug/moonmail

if [ "$(uname)" != Darwin ] || [ "$(launchctl managername)" = Aqua ]; then
    # Under a terminal multiplexer (Herdr, tmux) or SSH on Linux, the shell can
    # inherit a non-graphical session environment without WAYLAND_DISPLAY or
    # DISPLAY, which causes GPUI to start headlessly with no visible window.
    if [ "$(uname)" = Linux ] \
        && [ -z "${WAYLAND_DISPLAY-}" ] \
        && [ -z "${DISPLAY-}" ] \
        && [ -z "${ZED_HEADLESS-}" ]; then
        if command -v systemctl >/dev/null 2>&1; then
            systemd_env=$(systemctl --user show-environment 2>/dev/null || true)
            if [ -n "$systemd_env" ]; then
                while IFS= read -r line; do
                    case "$line" in
                        WAYLAND_DISPLAY=*)
                            export WAYLAND_DISPLAY="${line#*=}" ;;
                        DISPLAY=*)
                            export DISPLAY="${line#*=}" ;;
                        XAUTHORITY=*)
                            export XAUTHORITY="${line#*=}" ;;
                        XDG_SESSION_TYPE=*)
                            export XDG_SESSION_TYPE="${line#*=}" ;;
                        XDG_CURRENT_DESKTOP=*)
                            export XDG_CURRENT_DESKTOP="${line#*=}" ;;
                        DBUS_SESSION_BUS_ADDRESS=*)
                            export DBUS_SESSION_BUS_ADDRESS="${line#*=}" ;;
                    esac
                done <<EOF
$systemd_env
EOF
            fi
        fi
        if [ -z "${WAYLAND_DISPLAY-}" ] && [ -z "${DISPLAY-}" ]; then
            runtime_dir=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
            for sock in "$runtime_dir"/wayland-*; do
                case "$sock" in
                    *.lock) continue ;;
                esac
                if [ -S "$sock" ]; then
                    WAYLAND_DISPLAY=$(basename "$sock")
                    export WAYLAND_DISPLAY
                    break
                fi
            done
        fi
    fi
    if [ -n "${MOONMAIL_RUN_LOG-}" ]; then
        exec "$binary" "$@" >"$MOONMAIL_RUN_LOG" 2>&1
    fi
    exec "$binary" "$@"
fi

app=$root/target/debug/Moonmail-Launcher.app
pid_file=$root/target/debug/moonmail-launcher.pid
mkdir -p "$app/Contents/MacOS"
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>launcher</string>
<key>CFBundleIdentifier</key><string>dev.moonmail.launcher</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSAppleEventsUsageDescription</key><string>Moonmail uses SpamSieve to filter incoming mail and train on your Junk and Not Junk corrections.</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
cat >"$app/Contents/MacOS/launcher" <<LAUNCHER
#!/bin/sh
cd "$root" || exit 1
echo \$\$ >"$pid_file"
exec "$binary" "\$@"
LAUNCHER
chmod +x "$app/Contents/MacOS/launcher"

output=${MOONMAIL_RUN_LOG:-$(tty 2>/dev/null || echo /dev/null)}
case $output in
/*) ;;
*) output=$root/$output ;;
esac
[ -z "${MOONMAIL_RUN_LOG-}" ] || : >"$output"

set -- "$app" --args "$@"
for name in RUST_LOG MOONMAIL_DEMO MOONMAIL_DATA_DIR PATH; do
    if eval "[ -n \"\${$name+set}\" ]"; then
        eval "value=\$$name"
        set -- --env "$name=$value" "$@"
    fi
done

# `open` returning does not stop the app, so Ctrl-C has to.
trap 'kill "$(cat "$pid_file")" 2>/dev/null || true' INT TERM
open -W -n --stdout "$output" --stderr "$output" "$@"
