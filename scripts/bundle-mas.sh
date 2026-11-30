#!/usr/bin/env bash
# Builds the Mac App Store edition of Moonmail as a sandboxed .app and, when
# an installer identity is given, the .pkg App Store Connect takes.
# docs/app-store.md explains each step. Nothing here holds an identity,
# profile or secret: they come from the environment.
#
#   MAS_APP_IDENTITY       codesign identity for the app, such as
#                          "Apple Distribution: Name (TEAMID)"; default "-",
#                          an ad-hoc signature for local sandbox testing
#   MAS_INSTALLER_IDENTITY productbuild identity, such as
#                          "3rd Party Mac Developer Installer: Name (TEAMID)";
#                          without it no .pkg is made
#   MAS_PROVISIONING_PROFILE path to the Mac App Store provisioning profile
#                          for dev.moonmail.app; required with a real identity
#   MAS_TEAM_ID            the team ID the profile belongs to; required with it
#   MAS_BUILD_NUMBER       CFBundleVersion, which must grow with each upload;
#                          default the package version
#   MAS_OUT                output folder; default target/mas
set -euo pipefail

if [[ $(uname -s) != Darwin ]]; then
    echo "The Mac App Store build needs macOS" >&2
    exit 1
fi

root=$(cd "$(dirname "$0")/.." && pwd)
out=${MAS_OUT:-$root/target/mas}
identity=${MAS_APP_IDENTITY:--}
installer=${MAS_INSTALLER_IDENTITY:-}
profile=${MAS_PROVISIONING_PROFILE:-}
team=${MAS_TEAM_ID:-}
packaging=$root/packaging/mas
plist_buddy=/usr/libexec/PlistBuddy

if [[ "$identity" != "-" ]]; then
    if [[ -z "$profile" || ! -f "$profile" ]]; then
        echo "MAS_PROVISIONING_PROFILE must name the App Store profile when signing with an identity" >&2
        exit 1
    fi
    if [[ ! "$team" =~ ^[A-Z0-9]{10}$ ]]; then
        echo "MAS_TEAM_ID must be the profile's 10-character team ID" >&2
        exit 1
    fi
fi
if [[ -n "$installer" && "$identity" == "-" ]]; then
    echo "An installer package needs MAS_APP_IDENTITY too; App Store Connect refuses ad-hoc signatures" >&2
    exit 1
fi

cd "$root"
cargo build --locked --release -p moonmail-app --no-default-features --features mas
binary=$root/target/release/moonmail

# Helper programs and gpg are compiled out; a path left behind means a gate
# was missed.
for path in /usr/bin/osascript /usr/bin/qlmanage /usr/bin/dig /bin/launchctl /opt/homebrew/bin/gpg; do
    if grep -qF -- "$path" "$binary"; then
        echo "The App Store binary still mentions $path" >&2
        exit 1
    fi
done

rm -rf "$out"
mkdir -p "$out"
# A throwaway home: bundling materializes the embedded app under the cache,
# and must not read or write the user's own Moonmail settings.
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
HOME="$scratch" XDG_CACHE_HOME="$scratch/cache" XDG_CONFIG_HOME="$scratch/config" \
    MOONMAIL_DATA_DIR="$scratch/archive" "$binary" bundle "$out" >/dev/null
app=$out/Moonmail.app
contents=$app/Contents
info=$contents/Info.plist

version=$("$plist_buddy" -c "Print :CFBundleShortVersionString" "$info")
build=${MAS_BUILD_NUMBER:-$version}
set_key() {
    "$plist_buddy" -c "Delete :$1" "$info" 2>/dev/null || true
    "$plist_buddy" -c "Add :$1 $2 $3" "$info"
}
# Moonframe's bundle asks for the microphone and speech recognition for
# dictation, which Moonmail does not build in.
"$plist_buddy" -c "Delete :NSMicrophoneUsageDescription" "$info" 2>/dev/null || true
"$plist_buddy" -c "Delete :NSSpeechRecognitionUsageDescription" "$info" 2>/dev/null || true
set_key CFBundleVersion string "$build"
set_key LSApplicationCategoryType string public.app-category.productivity
# Standard algorithms only: TLS (rustls) and S/MIME (the Security framework).
# docs/app-store.md has the export-compliance reasoning.
set_key ITSAppUsesNonExemptEncryption bool false
set_key NSHumanReadableCopyright string "Copyright © Moonmail contributors"
plutil -lint "$info" >/dev/null

# Moonframe's toolbox brings the starter's providers and developer mods:
# process providers run bash or python scripts (herdr, agents, skills, t3),
# and the rest serve Developer Mode, Make it yours, terminals and git. This
# build mounts none of them; leave them out rather than ship scripts it
# never runs. The check below proves the app still loads without them.
toolbox=$contents/Resources/toolbox
rm -rf "$toolbox/providers"
for name in changes devtools editor explorer feedback feedback-window forge herdr history skills status system terminal usage; do
    rm -rf "${toolbox:?}/mods/$name"
done
leftovers=$(find "$contents/Resources" -type f \( -name '*.sh' -o -name '*.py' -o -perm -u+x \))
if [[ -n "$leftovers" ]]; then
    echo "The App Store bundle still has scripts or executables in Resources:" >&2
    printf '%s\n' "$leftovers" >&2
    exit 1
fi
HOME="$scratch" XDG_CACHE_HOME="$scratch/cache" XDG_CONFIG_HOME="$scratch/config" \
    MOONMAIL_DATA_DIR="$scratch/check" "$contents/MacOS/moonmail" --check --no-user >/dev/null

install -m 0644 "$packaging/PrivacyInfo.xcprivacy" "$contents/Resources/PrivacyInfo.xcprivacy"

# App Store Connect refuses an icon without the 1024 px image (512pt@2x),
# which Moonframe's bundler leaves out. Rebuild it from the default icon.
iconset=$scratch/AppIcon.iconset
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$root/crates/moonmail-app/icons/wax-seal.png" \
        --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$root/crates/moonmail-app/icons/wax-seal.png" \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$contents/Resources/AppIcon.icns"

entitlements=$scratch/Moonmail.entitlements
cp "$packaging/Moonmail.entitlements" "$entitlements"
if [[ "$identity" != "-" ]]; then
    install -m 0644 "$profile" "$contents/embedded.provisionprofile"
    bundle_id=$("$plist_buddy" -c "Print :CFBundleIdentifier" "$info")
    "$plist_buddy" -c "Add :com.apple.application-identifier string $team.$bundle_id" "$entitlements"
    "$plist_buddy" -c "Add :com.apple.developer.team-identifier string $team" "$entitlements"
fi
plutil -lint "$entitlements" >/dev/null

# One executable, no frameworks or helpers: sign the bundle as a whole.
codesign --force --sign "$identity" --entitlements "$entitlements" --options runtime "$app"
codesign --verify --strict --verbose=2 "$app"
# Read the XML plist with PlistBuddy rather than `plutil -p | grep`: `plutil -p`
# formats booleans as `1` on macOS 15 and `true` on newer macOS, and `grep -q`
# can trip SIGPIPE under `pipefail`.
signed_entitlements=$scratch/signed.entitlements
codesign --display --entitlements - --xml "$app" 2>/dev/null >"$signed_entitlements"
sandbox=$("$plist_buddy" -c "Print :com.apple.security.app-sandbox" "$signed_entitlements")
if [[ "$sandbox" != "true" ]]; then
    echo "The signed app is missing com.apple.security.app-sandbox (got: $sandbox)" >&2
    exit 1
fi

if [[ -n "$installer" ]]; then
    productbuild --component "$app" /Applications --sign "$installer" "$out/Moonmail.pkg"
    echo "$out/Moonmail.pkg"
fi
echo "$app"
