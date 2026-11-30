<h1 align="center"><strong>Experimental</strong></h1>

<p align="center">
  <img src="crates/moonmail-app/icons/wax-seal.png" width="160" alt="Moonmail: a cream envelope sealed with Moonframe's striped moon, on a teal badge in a brown tile">
</p>

<h1 align="center">Moonmail</h1>

<p align="center">
  A local-first mail client for macOS, built around Correspondence.<br>
  Your archive stays on your Mac.
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> ·
  <a href="#gallery">Gallery</a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="#what-it-does-not-do-yet">What it does not do yet</a> ·
  <a href="docs/guide.md">Guide</a>
</p>

Moonmail is a desktop mail client on [Moonframe](https://moonframe.dev), laid
out like MailMate: mailboxes down the side, a dense message list on top,
Correspondence and the reader below. Correspondence shows everything exchanged
with the people on the selected message, separately from its reply thread. It
is not affiliated with MailMate.

## Install

Moonmail has no release yet, so build it from source. You need
[rustup](https://rustup.rs), Xcode Command Line Tools and
[Just](https://just.systems). The first build compiles Moonframe and GPUI and
can take several minutes.

```sh
just demo    # 72 synthetic messages; no network or credentials
just run     # your own archive, in ~/Library/Application Support/moonmail
just debug   # the same, with account logs in target/moonmail-debug.log
just ci
```

## Gallery

<p align="center">
  <img src="docs/screenshots/mail.png" alt="The Moonmail window: mailboxes and account folders on the left, a dense message list on top, Correspondence below it and the reader on the right">
  <br>
  <sub><b>The window.</b> Mailboxes, the message list, Correspondence and the reader. Demo data.</sub>
</p>

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/search-results.png" alt="The mail window filtered by the query from Clara or to Clara, not in Trash, with matching messages listed">
      <br>
      <sub><b>Search.</b> Fields and Boolean operators on a local index.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/compose.png" alt="The composer window replying to Clara, with From, To, Cc, Bcc and Subject rows, quoted text and two attached files">
      <br>
      <sub><b>Composer.</b> Its own window, so you can keep reading.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/settings.png" alt="The Settings window on Appearance: color scheme, a choice of three app icons, and font rows">
      <br>
      <sub><b>Settings.</b> Laid out like System Settings, with three app icons to pick from.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/gmail-setup.png" alt="The Add Account sheet with a Gmail address identified as Google, offering an app password or browser sign-in">
      <br>
      <sub><b>Accounts.</b> Enter an address and Moonmail finds the provider.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/outbox.png" alt="Outbox with the message list on the left and the selected outgoing message and its delivery actions on the right">
      <br>
      <sub><b>Outbox.</b> Read outgoing mail in your preferred mailbox layout and see the delivery status of each message.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/operations.png" alt="Mail operations listing queued, failed and unknown moves with their actions">
      <br>
      <sub><b>Mail operations.</b> Every remote change is queued and can be inspected.</sub>
    </td>
  </tr>
</table>

## What it does

- **Accounts**: up to 32, over IMAP and SMTP. Fastmail, Gmail, Microsoft,
  iCloud, Yahoo, AOL and custom servers, with credentials in macOS Keychain.
  Fastmail and other JMAP servers, such as Stalwart, also support native JMAP sync and submission. [JMAP servers](docs/guide.md#jmap-servers), [setup and interop tests](docs/fastmail-testing.md).
- **Sync**: folders, flags and keywords, by hand or on a timer, with original
  messages kept byte for byte.
- **Live Maildir** shares a local mail tree with Mutt and mbsync. Connect it from the File menu to follow deliveries, moves, expunges and flag changes. [Shared Maildir setup](docs/guide.md#share-a-live-maildir-with-mutt-and-mbsync).
- **msgvault** archives are found automatically in `$MSGVAULT_HOME` or `~/.msgvault` and mirrored read-only, one account per email source, with msgvault's folders, read state and deletions kept current. [msgvault setup](docs/guide.md#see-a-msgvault-archive).
- **Local import** supports nested Maildir and Maildir++ folders, mboxrd and length-framed mbox, and individual or grouped EML files from the File menu and CLI.
- **Reading**: threads, Correspondence, and sanitized HTML with remote images
  blocked by default. Load images for one message or enable automatic loading in Reading & Lists.
- **Search**: fields, Boolean operators, saved searches and partitions, on a
  local index.
- **Writing**: separate composer windows, identities, signatures, attachments
  and a durable outbox that never resends a message on its own.
- **Organizing**: move, copy, archive, tags, folder management and folder-entry
  rules, with every remote change queued and visible.
- **Make it yours**: restyle it in Settings, or ask a coding agent to change it
  while it runs.
- **Assistant**: a chat panel (⌘J) running Claude, Codex, OpenCode, pi or
  Gemini over ACP, through Sheprd's `herdr-acp`. It can do anything you can do in
  Moonmail, asks before anything that writes, never sends without your click,
  and logs every step.
  [Assistant and agent tools](docs/guide.md#assistant-agent-cli-and-mcp).
- **Agent tools**: the same tools for any agent, as `moonmail mcp` (stdio MCP
  server) or `moonmail agent` (JSON CLI), while the app is open; the window
  updates as each change lands.

## What it does not do yet

- It has not been proven against real accounts: tests use synthetic mail and a
  local mail server, so expect rough edges with your provider.
- It runs on macOS only, and there is no signed release.
- Google sign-in uses a packaged or imported desktop OAuth client. Microsoft uses an imported client. Gmail also supports app passwords.
- INBOX supports IMAP IDLE. Folder reconciliation supports CONDSTORE and QRESYNC. Million-message account performance is unmeasured.
- POP3, Exchange (EWS) and Microsoft Graph are unsupported. Gmail supports label edits and shared bodies across folders.
- Composing is plain text. Sync exchanges drafts with the account’s mapped Drafts folder.
- Local mail is not encrypted by Moonmail, so rely on disk encryption.

The [guide](docs/guide.md) covers every feature, account setup, limits and
development.

## License

[MIT](LICENSE)

### Calendars

Moonmail shows Fastmail and iCloud calendars through CalDAV and Google calendars through Calendar API v3. Browse day, week, month and year views, or attach a read-only iCalendar folder fed by the optional Microsoft Work IQ helper. See the [calendar setup and invitation guide](docs/guide.md#calendars). Run the two-account scheduling fixture with `just test-caldav` and the protocol tests with `cargo test --locked -p moonmail-calendar`. Run `just test-workiq` for the offline Microsoft calendar export tests. The CalDAV fixture uses `alice@example.test` and `bob@example.test`, both with password `fixture`, and discards its data on exit.
