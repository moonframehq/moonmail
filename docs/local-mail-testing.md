# Local IMAP/SMTP test daemon

`moonmail-test-maild` is an ephemeral Rust fixture for Moonmail's real network
adapters. It uses `imap-codec` for IMAP commands/literals, `smtp-proto` for SMTP,
and `rustls`/`rcgen` for TLS. Tests need no email provider, account secrets, DNS
delivery, or Docker. Building dependencies and images still requires downloads
unless already cached.

## Native tests and interactive use

```sh
just test-mail
# Equivalent:
cargo test --locked -p moonmail-test-maild
cargo test --locked -p moonmail-network --test local_mail

# Keep a daemon running in a terminal:
just test-maild
# Or choose free ports and a separate readiness/certificate directory:
just test-maild --ephemeral-ports --state target/test-maild-manual
```

In-process tests start fresh listeners on ephemeral ports, own the server through
`Server::start(Config)`, and shut down its connections/workers on drop. A standalone
daemon runs until stopped (Ctrl-C). All mail disappears on restart.

| Setting | Value |
| --- | --- |
| Accounts | `alice@moonmail.test`, `bob@moonmail.test` |
| Password for both | `moonmail-test-only` |
| Host | `localhost` (default bind: `127.0.0.1`) |
| IMAP implicit TLS | `1993` |
| SMTP implicit TLS | `1465` |
| IMAP STARTTLS | `1143` |
| SMTP STARTTLS | `1587` |
| Folders per account | INBOX, Sent, Archive, Trash, Junk, Drafts |

Each startup writes `ca.der`, `ca.pem`, and finally `ready.json` under
`target/test-maild` (override with `--state`). The JSON contains the four actual
ports. Readiness is published atomically after binding all listeners; it is not a
health probe after process exit. TLS keys stay in memory. Certificates cover
`localhost`, `127.0.0.1`, and `::1`; leaf certificates last seven days.

The test clients explicitly trust that startup's CA through
`RustImap::connect_with_tls`, `SmtpSubmission::submit_with_tls`, and
`check_connection_with_tls`. They keep certificate and hostname verification.
They do not modify system trust or Keychain. The normal application still uses
system trust; this fixture is primarily for automated adapter tests.

To test a separately running native daemon with client-managed Sent:

```sh
MOONMAIL_TEST_MAILD_STATE=target/test-maild cargo test --locked \
  -p moonmail-network --test local_mail local_round_trip -- --exact --nocapture
```

Supplying this variable requires valid readiness/CA files and a reachable daemon;
a failure does not fall back to an in-process fixture. Use a fresh daemon for each
test campaign to avoid filling its small quotas.

## Signed and encrypted messages

Run `just test-crypto` with GnuPG installed. On macOS this also exercises
Apple CMS with OpenSSL as an independent sender and recipient. The exchange
tests generate new Alice and Bob identities each run. GnuPG uses separate
temporary homes and exchanges public keys. S/MIME uses a temporary sender
Keychain, temporary OpenSSL files, and a test CA passed directly to verification.
The assertions compare the complete MIME body, including a binary attachment,
after signing alone, encryption alone, and signing followed by encryption.

Run `just test-smime-vm` inside a dedicated disposable macOS VM to also
exercise Apple's native **receive** path. The runner temporarily selects an
empty test Keychain for the guest account. It checks decryption with the
recipient key missing, imports the one-time recipient identity there, and
repeats the exchange. On exit it restores the guest's original search list
and removes the temporary Keychain. The macOS job in the local-mail workflow
runs both suites.

## Docker

```sh
just test-mail-docker
```

This builds `moonmail-test-maild:local` with `docker/test-maild.Dockerfile`, starts
it as an unprivileged user with a read-only filesystem and temporary `/state`,
publishes random loopback ports, waits for readiness, copies the public CA, runs
the same real-client round trip, and removes the container even on failure.

To run the image manually:

```sh
just test-mail-image
docker run --rm --name moonmail-fixture \
  -p 127.0.0.1:1993:1993 -p 127.0.0.1:1465:1465 \
  -p 127.0.0.1:1143:1143 -p 127.0.0.1:1587:1587 \
  moonmail-test-maild:local
```

In another terminal, copy its public connection material and run the command above:

```sh
mkdir -p target/docker-maild
docker cp moonmail-fixture:/state/ca.der target/docker-maild/ca.der
docker cp moonmail-fixture:/state/ready.json target/docker-maild/ready.json
MOONMAIL_TEST_MAILD_STATE=target/docker-maild cargo test --locked \
  -p moonmail-network --test local_mail local_round_trip -- --exact
```

## CI and coverage

`.github/workflows/local-mail.yml` runs on pushes, pull requests, and manual runs:

- Native daemon/network tests on Linux and macOS.
- Build the Docker image on Linux, then exercise both TLS modes against it.
- No mail-provider secrets or external mail services. Images are built locally
  in the job, not published to a registry.

The normal workspace test run also includes the native tests. Coverage includes
two-way SMTP delivery, UTF-8 body and binary attachment preservation, application
reply construction, durable Outbox, Sent APPEND/reconciliation, server-created
Sent copies, reopened archives/connections, account isolation, trust rejection,
wrong passwords, plaintext-auth rejection, rejected relay, flags, read-only
EXAMINE, stable UIDs, MOVE/targeted expunge, atomic quota failures, and shutdown.

The default server does **not** create SMTP Sent copies: Moonmail saves them with
APPEND. `--server-sent` enables provider-style Sent copies; the separate native
`server_managed_sent_round_trip` test exercises that policy.

## Deliberately limited protocol fixture

This is not a general-purpose mail server or a full IMAP conformance oracle:

- Fixed two-account namespace; SMTP can only send as the authenticated account
  and deliver to these accounts. LOGIN and AUTH PLAIN require TLS. No relay.
- IMAP advertises `IMAP4rev1 UIDPLUS MOVE CONDSTORE IDLE ID NAMESPACE UNSELECT`
  after TLS (`STARTTLS LOGINDISABLED ID` before it) and supports:
  - CAPABILITY, STARTTLS, LOGIN, LOGOUT, NOOP, CHECK, and ID (RFC 2971, in any
    state; it answers with the fixture's name and ignores the client's).
  - LIST and LSUB with an empty reference and `*`, `%`, an exact folder name, or
    an empty pattern (which returns the `/` delimiter). Every folder is always
    subscribed; SUBSCRIBE and UNSUBSCRIBE succeed without changing anything.
  - NAMESPACE (one personal namespace, `""` with `/`).
  - STATUS with MESSAGES, RECENT (always 0), UIDNEXT, UIDVALIDITY, UNSEEN, DELETED
    and HIGHESTMODSEQ.
  - SELECT, EXAMINE, UNSELECT, and CLOSE (which removes `\Deleted` messages from
    a writable selection).
  - IDLE on the selected folder: EXISTS, EXPUNGE, and FLAGS updates from other
    sessions are reported until DONE.
  - APPEND with synchronizing literals, answered with APPENDUID.
  - SEARCH and UID SEARCH with ALL, sequence and UID sets, flag keys (SEEN,
    UNSEEN, FLAGGED, DELETED, ANSWERED, DRAFT and their negations, KEYWORD),
    LARGER/SMALLER, HEADER (a case-insensitive substring of the field), and AND,
    OR and NOT of those.
  - FETCH and UID FETCH, by sequence number or UID, with up to 16 items or the
    ALL/FAST/FULL macros: UID, FLAGS, RFC822.SIZE, INTERNALDATE, ENVELOPE,
    BODYSTRUCTURE, BODY, RFC822, RFC822.HEADER, RFC822.TEXT, and BODY[section]
    or BODY.PEEK[section] with an optional `<start.length>` partial. Sections
    are the whole message, HEADER, HEADER.FIELDS (.NOT), TEXT, numbered parts
    and their MIME headers; HEADER and TEXT of a part address a message/rfc822
    part. UID FETCH also takes CHANGEDSINCE.
  - STORE and UID STORE, single-message UID COPY/MOVE, and UID EXPUNGE.
- ENVELOPE and BODYSTRUCTURE come from a small MIME view: unfolded header
  fields, boundary splitting up to 8 levels and 64 parts per multipart. Encoded
  words are not decoded, groups are flattened, and BODYSTRUCTURE omits
  disposition and language.
- Fixed synthetic INTERNALDATE (`01-Jan-2026`); explicit APPEND dates are rejected.
  No CREATE/RENAME/DELETE, OAuth, QRESYNC, ENABLE, BINARY, ordinary EXPUNGE, or
  unsolicited cross-session notifications outside IDLE. Re-select or re-scan to
  observe other sessions' changes.
- Valid commands it does not implement return a tagged NO. A command it cannot
  parse returns a tagged BAD (an untagged BAD without a readable tag) and the
  session continues; after 32 of them it closes with BYE. Oversized lines and
  literals and non-synchronizing literals still close the connection, since the
  stream cannot be resynchronized. It does not advertise LITERAL+.
- Limits: 1 MiB per message, 32 MiB stored message payloads, 256 messages per
  mailbox, 32 concurrent sessions, 10-second socket inactivity timeouts, bounded
  command lines/literals and flag collections. Payload quota is not a total
  process-RSS limit. COPY/MOVE may need temporary capacity for another copy.
- No persistence, external delivery, spam filtering, or provider-specific Gmail
  label behavior. Restart generates a new CA and randomized UIDVALIDITY; UIDs
  increase monotonically within each mailbox during a run.
- `--no-header-search` (or `Config::header_search_misses`) makes HEADER search
  keys match nothing, as Stalwart 0.15.5 does for `HEADER Message-ID`. The
  `sent_copy_is_verified_when_header_search_finds_nothing` test uses it.

### Manual testing with a desktop client

The daemon answers the commands MailMate and Apple Mail send while connecting
(CAPABILITY, ID, LSUB, STATUS, NAMESPACE) and the sequence-number FETCH with
ENVELOPE and BODYSTRUCTURE they use to list a folder. Connect with implicit TLS
on port 1993 (or STARTTLS on 1143) and SMTP on 1465, as `alice@moonmail.test`
with the password above, after trusting `target/test-maild/ca.pem` for
`localhost` in the client's keychain. This is a convenience for manual checks
only; protocol behavior is verified by the automated tests, and clients may use
commands the fixture refuses.

Keep [live Gmail testing](gmail-testing.md) as a separate optional interoperability
check; this fixture cannot establish Gmail or other provider compatibility.

## Independent Stalwart interop

Run `just test-stalwart-imap-smtp` with Python 3, OpenSSL 3 or later, and the pinned Rust toolchain. The runner downloads the checksum-pinned Stalwart 0.15.5 binary on macOS arm64 or Linux x86-64. Set `STALWART_BIN` to use an existing Stalwart executable. Every run provisions two temporary accounts, a private CA, four loopback mail listeners and a fresh SQLite store. Both clients validate the server certificate against that CA and verify its hostname.

Alice sends Bob a UTF-8 message with a binary attachment through the durable Outbox. Bob's IMAP IDLE worker must observe it within 30 seconds and advance its durable CONDSTORE checkpoint; the polling interval is 15 minutes. Bob replies through SMTP. The suite reopens both archives and compares the delivered MIME with the frozen originals, allowing SMTP trace headers and framing. It checks Sent APPEND, remote flags and keywords, folder creation, renaming and deletion, UID COPY and MOVE, and isolation between the accounts. The complete exchange runs four times, covering implicit TLS and STARTTLS with both password authentication and locally issued OAuth bearer grants.

The local-mail CI workflow runs this suite alongside the native daemon tests and the two-account Stalwart JMAP suite. `just test-stalwart` runs the JMAP suite on its own.
