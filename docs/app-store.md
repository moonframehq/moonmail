# Moonmail on the Mac App Store

Moonmail has two macOS builds from the same source:

- The **direct-download build** (`just build`, `just bundle`) has everything,
  as before.
- The **Mac App Store build** (`just bundle-mas`) runs in the App Sandbox. It
  leaves out the capabilities that the sandbox cannot run or that App Review
  would refuse.

Each of these capabilities has a Cargo feature in `crates/moonmail-app`. All
of them are on by default. The App Store build is
`--no-default-features --features mas`. The gated code is compiled out where
Rust allows it, not hidden at runtime. The Luau UI learns what the binary has
in two ways: `app.mail.features` in the provider snapshot (for views), and the
generated `components/moonmail-build.luau` (for the static menus, which load
before any provider data). With both, menus, toolbar buttons, settings and
composer choices disappear instead of turning into dead buttons.

| Feature | Default build | App Store build |
| --- | --- | --- |
| `assistant` | Assistant panel, `moonmail agent`, `moonmail mcp`, agent folder | left out |
| `customize` | Make it yours, Developer Mode, live reload of `app/` | left out |
| `helper-tools` | osascript, launchctl, dig, qlmanage | in-process replacements |
| `live-maildir` | Connect Live Maildir… | left out |
| `msgvault` | msgvault detection and mirroring | left out |
| `openpgp` | OpenPGP through `gpg` (turns on `moonmail-crypto/gpg`) | left out; S/MIME stays |
| `mas` | — | marks the App Store build (sandbox paths, Luau `app_store`) |

`src/features.rs` lists the same set for the UI. `build.rs` writes the Luau
copy from the features Cargo enabled. Tests check that the two agree, and that
the checked-in `app/components/moonmail-build.luau` matches a default build.
The checked-in copy is the one the app folder reads when it runs from source.

## Capability decisions

**Keep** means the feature ships as it is. **Gate** means it is compiled out of
the App Store build. **Adapt** means the App Store build has a different
implementation.

| Capability | Decision | Reason |
| --- | --- | --- |
| Assistant panel (herdr-acp chats with Claude, Codex, …), `moonmail agent`, `moonmail mcp`, the agent folder | **Gate** (`assistant`) | It starts Sheprd's `herdr-acp` and coding agents: executables outside the bundle, which download and run code. The sandbox does not let the app run them, and guideline 2.5.2 forbids it. Compiled out: the `agent` module, both CLI commands, the agent workspace in the container, `agent_request` and `agent_instructions`, the `mail-agent` mod, `providers/chat` and Moonframe's `chat` feature. |
| Make it yours (the sparkle: an ACP agent edits the app's source with live reload) | **Gate** (`customize`) | The app modifies its own code (2.5.2), through an external agent. Compiled out: Moonframe's `acp` feature, `providers/acp`, and `keep(["feedback"])`. |
| Developer Mode, Reload Modules, Inspect Element, Components…, Developer Tools | **Gate** (`customize`) | These are editing tools for the app's own Luau. Moonframe compiles them out when its `studio` feature is off (`moonframe::release()` is then always true). The bundle step also removes the toolbox's `devtools` mod. |
| Live reload of the source `app/` folder | **Gate** (`customize`) | `app_dir` is set only in debug builds that have `customize`. Other builds run only what they embed. |
| User mods, components and shells in the user's Moonframe folder | **Adapt** (`moonframe/fixed`) | In a hosted app, Moonframe lays the user's folder over the app as a full layer. It sits inside the container, so only someone who edits the container could add code there, but the App Store build should not run any. Moonframe's `fixed` feature (below), which `mas` turns on, keeps only that folder's stylesheet. Moonmail's managed fonts live in that stylesheet. |
| `style.luau` overrides | **Keep** | It is Moonmail's own font and size settings, written by the app inside the container. With `fixed` it is the only thing the user's folder contributes. |
| Moonframe packages (`moonframe mod install`, git clones) | **Gate** | These commands exist only with `studio`. Without them, packages cannot be installed. |
| Moonframe toolbox process providers (`agents.sh`, `herdr.sh`, `skills.sh`, `t3.py`, `files.sh`) and starter mods | **Gate** (bundle step) | Nothing in Moonmail mounts or reads them. `bundle-mas.sh` deletes them from `Contents/Resources/toolbox`, fails if any script or executable is left in Resources, then runs `--check` on the pruned bundle. Moonframe still embeds its fallback toolbox in the binary as data, which is never written out or run in a bundle. |
| OpenPGP | **Gate** (`openpgp`) | It runs the user's `gpg` from `/opt/homebrew/bin` and similar paths: an external binary the sandbox cannot run. `moonmail-crypto` has a `gpg` feature. Without it, `Gpg` returns `GpgError::Unavailable` for every call, so PGP/MIME is still recognized and the reader explains why it cannot be checked. The composer offers only S/MIME, and the provider refuses `openpgp`. |
| S/MIME | **Keep** | It uses the macOS Security framework in-process and keys from the user's keychains. No entitlement is needed for the user's own keychain items. |
| msgvault | **Gate** (`msgvault`) | It reads `~/.msgvault` or `$MSGVAULT_HOME` and its SQLite database, outside the container. A security-scoped bookmark to a user-picked msgvault folder would work, but resolving bookmarks needs `unsafe` FFI (see "What is left"). Compiled out: detection at launch, the worker, the CLI commands, the settings buttons. |
| Live Maildir | **Gate** (`live-maildir`) | It watches a folder another program writes, across launches. Reading that folder after a relaunch needs a security-scoped bookmark, which needs reviewed `unsafe` code (see "What is left"). Compiled out: the worker, `maildir_attach`, and the File menu item. |
| Import mail file or folder, Export Selected Originals, Save Attachment, attach files | **Keep** | Each one goes through an open or save panel. The sandbox grants access to what the person picks for the rest of the session, through `files.user-selected.read-write`. Each one reads or writes at once, so nothing needs access after a relaunch. |
| Password dialog (`/usr/bin/osascript`) | **Adapt** (`helper-tools` off) | A sandboxed child osascript cannot reach the window server for the app, and Apple Events would not pass review. `password_sheet.rs` shows an `NSAlert` with an `NSSecureTextField` on the main thread (`dispatch2::run_on_main`). The text goes straight into a `SecretString` and never passes through Luau, snapshots or logs. All the calls are safe objc2 calls. |
| Session check (`/bin/launchctl managername`) | **Adapt** | It only feeds a log line. An App Store app always runs in the user's session, so the App Store build logs `app` instead. |
| MX discovery (`/usr/bin/dig`) | **Adapt** | It is skipped. Known domains (Gmail, iCloud, Fastmail, Outlook, Yahoo, AOL) are still recognized, and for any other domain the person picks the provider. A DNS resolver crate would bring discovery back without a subprocess, but it is a new dependency for one hint. |
| Quick Look (`/usr/bin/qlmanage`) | **Adapt** | The button reads **Open**. It writes the attachment to `previews/` in the archive, which keeps only the latest one, and opens it with NSWorkspace in the app the system picks, but only for passive documents, images and media (PDF, images, plain text, Office and iWork files, audio and video). Any other kind, such as `.command`, `.terminal`, `.jar`, `.html` or `.fileloc`, is only selected in Finder, with a status line saying it can run code. Files a sandboxed app writes are also quarantined, so Gatekeeper checks anything executable. |
| Opening links, unsubscribe pages, OAuth sign-in pages | **Adapt (both builds)** | The `open` crate runs `/usr/bin/open`. On macOS, both builds now call `NSWorkspace openURL` on the main thread instead (`system_open.rs`, and `Auth::with_browser` for sign-in). The CLI `moonmail login` still uses the `open` crate. |
| OAuth loopback callback | **Keep**, with `network.server` | Google, Microsoft and Fastmail use desktop OAuth with PKCE and an `http://127.0.0.1:<port>` redirect (RFC 8252). The listener binds to 127.0.0.1 only and lasts for one sign-in. ASWebAuthenticationSession with a custom scheme would drop the entitlement, but it needs AppKit callbacks that Moonframe does not expose yet. |
| Keychain | **Keep** | Generic-password items go through the Security framework. The sandbox gives the app its own items without an access-group entitlement. Items saved by the direct-download build are not shared with the App Store build, which has a different signature, so people sign in again. |
| Remote images, one-click unsubscribe | **Keep** | They are outgoing HTTPS (`network.client`), happen only after a click, and fetches are bounded and refuse private addresses. |
| Dock badge, menu-bar status item | **Keep** | They are public AppKit APIs, allowed in the sandbox. |
| Archive, search index, blobs, credential locks, `style.luau`, Moonframe state | **Keep** | In the sandbox `HOME` is `~/Library/Containers/dev.moonmail.app/Data`. So `~/Library/Application Support/moonmail`, `~/.config/moonmail/style.luau`, `credential-locks` and Moonframe's state and cache folders all land in the container without code changes. The App Store build also ignores `XDG_CONFIG_HOME`, which could name a folder the sandbox refuses. `MOONMAIL_DATA_DIR` stays as a developer override: apps opened from Finder do not inherit it. |
| `swift` and reader benchmarks, capture, mockups | **Keep out** | They are dev-only: `reader-bench` needs the `capture` feature and is never built for the App Store, and `mockup` exists only with `studio`. |
| Updates (`moonframe/updates`) | Not built | Moonmail never enabled it. The App Store forbids its own updaters, so keep it off. |

## Entitlements

`packaging/mas/Moonmail.entitlements`:

| Entitlement | Why |
| --- | --- |
| `com.apple.security.app-sandbox` | Required for the App Store. |
| `com.apple.security.network.client` | IMAP, SMTP, JMAP, OAuth token exchange, remote images, unsubscribe. |
| `com.apple.security.network.server` | The OAuth redirect listener, on 127.0.0.1 only, during a sign-in. |
| `com.apple.security.files.user-selected.read-write` | Import, export, Save Attachment, attach files. |

When it signs with a profile, `bundle-mas.sh` adds
`com.apple.application-identifier` and `com.apple.developer.team-identifier`.
The app has no Apple Events, camera, microphone, contacts, calendars,
downloads, keychain access groups or temporary exceptions. Printing is not
offered, so `com.apple.security.print` is absent.

## Info.plist and privacy manifest

`bundle-mas.sh` starts from Moonframe's generated Info.plist, then:

- Removes `NSMicrophoneUsageDescription` and
  `NSSpeechRecognitionUsageDescription`. Moonframe adds them for dictation,
  which Moonmail does not build in. The App Store build uses no protected
  resource, so it needs no usage descriptions.
- Sets `LSApplicationCategoryType` to `public.app-category.productivity`.
- Sets `CFBundleVersion` from `MAS_BUILD_NUMBER`. It must grow with each
  upload.
- Sets `ITSAppUsesNonExemptEncryption` to `false`. See "Export compliance"
  below.

`packaging/mas/PrivacyInfo.xcprivacy` ships in `Contents/Resources`. It
declares no tracking and no collected data: mail stays on the Mac, and
credentials stay in the Keychain. It also declares these required-reason APIs:

| Category | Reason | Where |
| --- | --- | --- |
| File timestamp | `C617.1`, `3B52.1` | `stat`/`fstat` through Rust `std::fs::metadata` and SQLite: the archive in the container, and mail files the person imports. |
| System boot time | `35F9.1` | `mach_absolute_time` through `std::time::Instant`, for timeouts and elapsed time. |
| User defaults | `CA92.1` | GPUI and AppKit, for the app's own window and appearance settings. |
| Disk space | `E174.1` | `statfs`/`fstatfs`, imported by the bundled SQLite. It reads the volume's file system type to pick its locking style before it writes the archive. Moonmail shows no disk-space figures. E174.1, "before writing files", is the closest reason. |

`nm -u` on the App Store binary shows `_statfs`, `_fstatfs`,
`_mach_absolute_time` and `_sysctlbyname`. `sysctlbyname` is not on Apple's
list: only `kern.boottime` is, and nothing reads it. Run the check again after
dependency updates.

## Export compliance

Moonmail uses encryption:

- TLS for IMAP, SMTP, JMAP and HTTPS, through rustls.
- S/MIME signing and encryption of message content, through the macOS
  Security framework, which is the in-scope part.

All of it is standard, published algorithms and protocols. None of it is
proprietary. Apple's guidance treats an app that uses only standard
encryption as exempt from uploading export documentation, so the Info.plist
answers `ITSAppUsesNonExemptEncryption = false`. In App Store Connect, the
matching answers are: the app uses encryption; it uses only standard
algorithms; it is a mass-market email client. The owner should confirm this
classification (US EAR 5D992.c, mass market) and the French encryption
declaration before the first release. If either changes, set the key to
`true` and add `ITSEncryptionExportComplianceCode`.

## Building, signing and uploading

```sh
# Lint and test the App Store feature set, and run its UI check (part of `just ci`).
just ci-mas

# Ad-hoc-signed sandboxed app in target/mas, for local sandbox testing.
just bundle-mas

# Signed for upload, with an App Store provisioning profile for dev.moonmail.app.
MAS_APP_IDENTITY="Apple Distribution: NAME (TEAMID)" \
MAS_INSTALLER_IDENTITY="3rd Party Mac Developer Installer: NAME (TEAMID)" \
MAS_PROVISIONING_PROFILE=~/Downloads/Moonmail_Mac_App_Store.provisionprofile \
MAS_TEAM_ID=TEAMID MAS_BUILD_NUMBER=42 \
just bundle-mas
```

`scripts/bundle-mas.sh` works in this order:

1. Builds `--release --no-default-features --features mas`.
2. Fails if the binary still mentions a helper program or gpg path.
3. Runs Moonframe's `bundle` with a throwaway `HOME`.
4. Prunes the toolbox and runs `--check` on the pruned bundle.
5. Edits Info.plist and adds the privacy manifest.
6. Embeds the profile, and adds the identifiers to the entitlements.
7. Signs the single executable with the entitlements and the hardened
   runtime, then verifies the signature and that the app-sandbox entitlement
   is present.
8. With `MAS_INSTALLER_IDENTITY`, runs
   `productbuild --component Moonmail.app /Applications --sign …`.

The repository holds no identity, profile or secret. They all come from the
environment.

The build is arm64 only, for the Mac it is built on. For Intel Macs too, build
`x86_64-apple-darwin` as well and `lipo` the two binaries before step 3.

To upload, use one of these:

- **Transporter.app**: drag `target/mas/Moonmail.pkg` in.
- **altool**: `xcrun altool --upload-app -f target/mas/Moonmail.pkg -t macos --apiKey KEY_ID --apiIssuer ISSUER_ID`,
  with the `.p8` key in `~/.appstoreconnect/private_keys`.
- **iTMSTransporter**: `xcrun iTMSTransporter -m upload -assetFile target/mas/Moonmail.pkg …`.

`notarytool` is for the direct-download build only. App Store builds are
reviewed, not notarized.

To check the sandbox locally, run the ad-hoc bundle with
`open target/mas/Moonmail.app` and look in
`~/Library/Containers/dev.moonmail.app`. Run
`codesign -d --entitlements - target/mas/Moonmail.app` to see the
entitlements. While the app runs, Activity Monitor's *Sandbox* column should
say Yes. An ad-hoc signature cannot open Keychain items that need a team
identity, so test sign-in with a development profile.

## App Store Connect metadata notes

- **Bundle ID**: `dev.moonmail.app`.
- **Category**: Productivity. A secondary category could be Business.
- **Privacy nutrition label**: Data Not Collected. Moonmail has no analytics,
  no crash upload, and no server of its own. Mail goes only between the Mac and
  the person's own mail providers.
- **Sign-in for review**: give a test Fastmail or Gmail account with an app
  password, or explain that review can use the built-in demo. Launching with
  `MOONMAIL_DEMO=1` is not available to reviewers, so prefer a test account.
- **Description**: do not mention the assistant, Make it yours, OpenPGP,
  msgvault or live Maildir. The App Store build does not have them.
- **Encryption**: see "Export compliance" above.

## Review notes (draft)

> Moonmail is a local-first email client. It connects to the user's own IMAP,
> SMTP and JMAP accounts (Fastmail, Gmail, iCloud, Outlook and others) and
> keeps their mail on this Mac. It has no servers or accounts of its own and
> collects no data.
>
> Sign-in uses the provider's OAuth page in the user's browser, with PKCE and
> a redirect to 127.0.0.1. That is why the app has the
> network.server entitlement: the listener binds to the loopback address only,
> and only during a sign-in. An app password can be used instead.
>
> The App Store edition leaves out features of our direct-download build that
> run external programs or change the app's own code: the AI assistant and
> its command-line tools for coding agents, the "Make it yours" customization
> agent and developer tools, OpenPGP through GnuPG, and reading other
> programs' mail stores (msgvault, a live Maildir). They are compiled out, not
> just hidden. S/MIME signing and encryption use the macOS Security framework.
> Importing and exporting mail use the standard open and save panels.
>
> Test account: … (app password: …)

## Moonframe change

`moonframe-packages` gains a feature, `fixed`, which `moonframe/fixed`
forwards; the `mas` feature turns it on. In a hosted app (one that uses
`embedded_app`/`app_dir`), it lays the user's folder over the app only as a
stylesheet layer (`Roots::hosted_fixed`) and leaves out installed packages.
Settings and state still persist there, and the user's `style.luau` (where
Moonmail keeps its font settings) still loads. Mods, components, providers or a
shell put there do not. A fixed host also ignores profiles and refuses a
folder argument or `--profile` on the command line, so nobody can point the
App Store binary at other code.

The change is moonframehq/moonframe#280, merged into `feat/standard-menus` as
`27d7c3be`, which Moonmail pins. When `feat/standard-menus` reaches `main`,
move the pin there.

## What is left

- **Live Maildir and msgvault in the sandbox.** Both need security-scoped
  bookmarks:
  - Create one with `NSURL bookmarkDataWithOptions` while the panel's grant
    is active.
  - Store it in the archive.
  - Resolve it at launch with `URLByResolvingBookmarkData` and
    `startAccessingSecurityScopedResource`.

  objc2 marks the last two `unsafe`, and Moonmail denies `unsafe_code`. The
  clean path is for Moonframe to return bookmark data from `app:pick` and
  resolve it in its own reviewed code.
- **ASWebAuthenticationSession** instead of the loopback redirect. It would
  drop `network.server`, but it needs a presentation-context callback from
  Moonframe.
- **QLPreviewPanel** for a real Quick Look, instead of opening the attachment
  in its default app. It needs an objc2 data-source class.
- **Universal binary** and **App Store icon sizes**: Moonframe's `icns`
  covers the sizes macOS needs, but check App Store Connect's 1024 px icon
  requirement on upload.
- The direct-download build's Keychain items are not visible to the App Store
  build, so people sign in again after switching.
