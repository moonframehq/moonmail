nightly_toolchain := "nightly-2026-06-20"

default:
    @just --list

# Runs in the macOS login session, which the Keychain needs: see scripts/run-gui.sh.
run *args:
    scripts/run-gui.sh {{args}}

# A read-only build for prototyping: it syncs, but never sends, flags, moves,
# deletes or uploads anything, never changes calendars, and keeps its own
# archive in ~/Library/Application Support/moonmail-read-only (seeded once with
# your account settings, never mail). See "Read-only builds" in docs/guide.md.
run-read-only *args:
    MOONMAIL_FEATURES=read-only scripts/run-gui.sh {{args}}

build-read-only:
    cargo build --locked -p moonmail-app --release --features read-only

# `just run` with account and Keychain debug logs in target/moonmail-debug.log.
debug *args:
    RUST_LOG=error,moonframe=info,moonmail=debug MOONMAIL_RUN_LOG=target/moonmail-debug.log scripts/run-gui.sh {{args}}

demo:
    MOONMAIL_DEMO=1 cargo run --locked -p moonmail-app

build:
    cargo build --locked -p moonmail-app --release

# Build a locally signed macOS app, including the Google desktop OAuth client
# when passed explicitly, via MOONMAIL_GOOGLE_CLIENT_JSON, or from Unix pass
# (`moonmail/google-desktop-client`).
# `identity` names a code-signing identity (see `security find-identity -p codesigning`).
# The default ad-hoc signature changes with every build, and the Keychain then
# asks before each new build reads credentials an earlier build saved.
bundle google_client="" identity="-":
    #!/usr/bin/env bash
    set -euo pipefail
    client={{quote(google_client)}}
    identity={{quote(identity)}}
    tmp_client=""
    trap '[[ -n "$tmp_client" ]] && rm -f "$tmp_client"' EXIT
    if [[ $(uname -s) != Darwin ]]; then echo "This recipe builds a macOS app" >&2; exit 1; fi
    if [[ -z "$client" && -n "${MOONMAIL_GOOGLE_CLIENT_JSON:-}" ]]; then
        client="$MOONMAIL_GOOGLE_CLIENT_JSON"
    fi
    if [[ -z "$client" ]] && command -v pass >/dev/null 2>&1 && pass show moonmail/google-desktop-client >/dev/null 2>&1; then
        tmp_client=$(mktemp)
        chmod 600 "$tmp_client"
        pass show moonmail/google-desktop-client > "$tmp_client"
        client="$tmp_client"
    fi
    if [[ -n "$client" && ! -f "$client" ]]; then echo "Google desktop client file missing" >&2; exit 1; fi
    cargo run --locked --release -p moonmail-app -- bundle target/bundle
    app=target/bundle/Moonmail.app
    plutil -replace NSAppleEventsUsageDescription -string "Moonmail uses SpamSieve to filter incoming mail and train on your Junk and Not Junk corrections." "$app/Contents/Info.plist"
    if [[ -n "$client" ]]; then
        install -m 0644 -- "$client" "$app/Contents/Resources/google-desktop-client.json"
    fi
    codesign --force --deep --sign "$identity" "$app"
    codesign --verify --strict --deep "$app"

check:
    cargo run --locked -p moonmail-app -- --check --no-user

mockup *args:
    cargo run --locked -p moonmail-app --features capture -- mockup {{args}}

# Capture the real GPUI layout with isolated demo data; excludes native WebKit.
screenshot output="target/screenshots/moonmail.png" view="mail":
    cargo build --locked -p moonmail-app --features capture
    python3 scripts/capture.py {{quote(output)}} {{quote(view)}}

# Retake the README's gallery. GPUI captures leave the native reader blank, so
# the mail views get the same page rendered by WebKit. Needs ImageMagick.
screenshots:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --locked -p moonmail-app --features capture
    mkdir -p docs/screenshots
    for view in mail search-results compose settings gmail-setup operations outbox; do
        python3 scripts/capture.py "docs/screenshots/$view.png" "$view"
    done
    for view in mail search-results; do
        reader="$PWD/docs/screenshots/$view.html_url.html"
        [[ -f "$reader" ]] || reader="$PWD/docs/screenshots/$view.plain_url.html"
        swift scripts/reader_shot.swift "$reader" target/reader.png 841 343
        magick "docs/screenshots/$view.png" \( target/reader.png -resize 1682x686! \) -geometry +1318+1148 -composite "docs/screenshots/$view.png"
    done
    rm -f docs/screenshots/*.html
    magick mogrify -resize 1800x -colors 256 docs/screenshots/*.png

login email:
    scripts/run-gui.sh login {{quote(email)}}

password email:
    cargo run --locked -p moonmail-app -- password {{quote(email)}}

sync:
    scripts/run-gui.sh sync

import path:
    cargo run --locked -p moonmail-app -- import {{quote(path)}}

reindex:
    cargo run --locked -p moonmail-app -- reindex

# Render the app icons: 1024 px for the Dock and bundles, small previews for Settings.
icon:
    for name in wax-seal moon-at orbit; do \
        rsvg-convert -w 1024 -h 1024 assets/icons/$name.svg -o crates/moonmail-app/icons/$name.png && \
        rsvg-convert -w 160 -h 160 assets/icons/$name.svg -o crates/moonmail-app/app/mods/settings/icons/$name.png || exit; \
    done

format:
    cargo +{{nightly_toolchain}} fmt --all
    taplo fmt

format-check:
    cargo +{{nightly_toolchain}} fmt --all -- --check
    taplo fmt --check

ci: format-check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace
    cargo clippy --locked -p moonmail-app --all-targets --features read-only -- -D warnings
    cargo test --locked -p moonmail-network -p moonmail-calendar --lib --features read-only

bench *args:
    cargo bench --locked -p moonmail-bench --bench backends -- {{args}}

# Compare warm message selection through a readable offscreen snapshot on macOS.
bench-reader:
    mkdir -p target/reader-bench
    swiftc -O scripts/reader_bench.swift -o target/reader-bench/webkit-peer
    cargo --config 'profile.dev.package.moonmail-app.opt-level=3' run --locked -p moonmail-app --features capture -- reader-bench target/reader-bench target/reader-bench/webkit-peer

bench-check:
    cargo bench --locked -p moonmail-bench --bench backends -- --test

# Loopback CalDAV fixture with two synthetic accounts and an ephemeral default port.
test-caldav port="0":
    python3 fixtures/caldav/server.py {{quote(port)}}

# Offline Work IQ protocol and snapshot replacement tests.
test-workiq:
    uv run --no-project --with 'mcp>=1.25,<2' --with 'icalendar>=6,<8' --with azure-identity --with babel --with tzdata python -B scripts/test_workiq_calendar.py

# Native daemon; fixed local ports unless --ephemeral-ports is supplied.
test-maild *args:
    cargo run --locked -p moonmail-test-maild -- {{args}}

# Starts disposable native listeners automatically; no Docker or credentials.
test-mail:
    cargo test --locked -p moonmail-test-maild
    cargo test --locked -p moonmail-network --test local_mail

test-mail-image:
    docker build -f docker/test-maild.Dockerfile -t moonmail-test-maild:local .

test-mail-docker: test-mail-image
    python3 scripts/test_maild_docker.py

# Disposable keys only. S/MIME requires macOS and OpenSSL.
test-crypto:
    cargo test --locked -p moonmail-crypto

# Native Apple CMS decryption in a dedicated macOS VM.
test-smime-vm:
    scripts/test-smime-vm.sh

# Disposable Stalwart with two synthetic OAuth accounts on loopback.
test-stalwart:
    python3 scripts/test_stalwart.py

bench-jmap:
    python3 scripts/test_stalwart.py --benchmark

# Real independent server with two accounts and validated implicit TLS and STARTTLS.
test-stalwart-imap-smtp:
    python3 -B scripts/test_stalwart_imap.py

coverage-jmap:
    python3 -B scripts/jmap_coverage.py
