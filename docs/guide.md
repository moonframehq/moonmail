# Moonmail guide

The full reference: every feature, its limits, and how to develop Moonmail.

Moonmail is a runnable, local-first Rust mail client on [Moonframe](https://moonframe.dev), built around a separate
MailMate-style **Correspondence** pane. The initial macOS base includes a synthetic
demo, persistent mail, search, multi-provider authentication, IMAP sync, and SMTP sending.

## Start here

Install Rust through rustup, Xcode Command Line Tools, and [Just](https://just.systems).
The repository pins Rust **1.99.0**. The first build compiles Moonframe/GPUI and can
take several minutes.

```sh
just demo                  # launch 72 synthetic messages; no network or credentials
just run                   # open your own archive (initially empty)
just debug                 # same, with account logs in target/moonmail-debug.log
just build                 # target/release/moonmail, with embedded app resources
just check                 # headless UI check using a temporary synthetic archive
```

When browser sign-in returns to Moonmail and setup stops, run `just debug` and retry Add Account.
The Fastmail trace in `target/moonmail-debug.log` shows the callback, token exchange,
IMAP and SMTP checks, and authentication rejection codes. These events omit account
addresses, tokens, and raw server replies.

### Click latency and performance logs

Opening a message does only what the reader needs at once: mark it read, load
its stored text, write the reader page, and publish the window. The work that
grows with the archive runs on threads with their own database connections:
list and sidebar counts, the Correspondence or Reply Thread page, attachment
and image decoding for originals over 1 MiB, and the one-time List-Id index of
older mail. Their results appear on the provider's next tick, at most 100 ms
later. Opening an already-read message keeps the cached counts. Opening an
unread message updates the affected folder, list, All Messages and Inbox
counts immediately. Filtered, capped or still-loading counts can need a
background recount. SQLite uses WAL and deferred transactions for reading
Correspondence and saved searches. Marking a message read is a durable write
and can still wait for another writer.

Every step on the click path is timed. Any step on the provider thread slower
than 16 ms is logged as a warning with its breakdown, whatever the log level:

```text
WARN moonmail::perf: slow on the UI thread name="select" detail="message 3" ms=25.6
  laps="mark read 0.4, detail 0.7, links 2.2, read original 9.7, inspect 2.7, prepare reader 8.6, …"
```

`just debug` (or `RUST_LOG=moonmail::perf=debug,moonframe::perf=debug`) logs
every step, the background queries (`worker.counts`, `worker.related`,
`worker.folders`, `worker.inspect`, `worker.list_backfill`) and Moonframe's
side: how long the views took to apply each publish and how long each frame
took to build. To time clicks on your own mail without changing it, copy the
archive and run the ignored probe against the copy:

```sh
cp -cR ~/Library/Application\ Support/moonmail /tmp/moonmail-copy
MOONMAIL_MSGVAULT=0 MOONMAIL_PERF_ROOT=/tmp/moonmail-copy \
  cargo test --release -p moonmail-app perf_tests -- --ignored --nocapture
```

For a screenshot, choose **View → Toggle Scramble Mode**. Wait for **Scramble Mode**
at the bottom of the mail, composer, or settings window, then capture that window.
Private fields display invented words and sample addresses. The reader shows a
synthetic message, and the assistant conversation is hidden.
Choose the same command to resume editing and using the window’s controls.
Scramble Mode starts off each time you launch Moonmail.
Development builds on a branch also show Moonframe’s checkout label below the app.

The MailMate-style layout has a full-height mailbox sidebar, a dense message table
across the top, **Correspondence below-left**, and the message reader below-right.
Use the **Left / Top layout switcher** in the toolbar, press **⇧⌘L**, or choose **View → Message List on Left** / **Message List on Top** to switch between the vertical list beside the reader (Mail.app style) and the horizontal table above the reader (MailMate style) independently of the toolbar and sidebar preset. **Settings → Appearance → Message list layout** (and **Reading & Lists**) have the same choices, with an option to follow the window layout’s default. Moonmail remembers the choice when reopened.
Drag the dividers to resize the panes. Tables use compact, striped rows; the reader
has a small From/Subject/Date/To header and follows the system light/dark appearance.
Select a related message without losing the original correspondence anchor.
The separate reply-thread view follows account-scoped References/In-Reply-To graphs,
including missing ancestors and parents arriving after their replies.
Use the **thread-list toolbar button** to group the main listing; disclosure
carets expand/collapse replies. Groups are paged as units, preferring matching
messages without parent links, then earliest date/local ID. Expanded replies obey
the current folder, filter and search; each expansion shows at most 100 messages.
Click **From**, **Subject**, or **Date** to sort; click again to reverse. Date
sorting uses the newest matching member for a thread. Text sorts are ASCII
case-insensitive with stable ID tie-breakers. Correspondence sorts its displayed
bounded result separately.

Cycles terminate safely. Conflicting copies of a Message-ID lose their automatic
ID links; identical-byte copies can share a conversation. Explicit reference links
remain. Thread processing retains at most 256 references (oldest plus nearest 255)
and reports omitted/malformed links in the reader; original headers stay intact.
Existing archives migrate metadata in resumable 100-message transactions on open;
opening waits for completion. Each expanded page nests replies under their nearest visible parent. A branch’s disclosure folds its descendants independently. Missing or ambiguous parents start separate branches on the page.

Click **Inbox** at the top of the sidebar to read incoming mail from all accounts together. Expand its arrow and select an account to read just that inbox. **All Messages** also includes mail filed in other folders.

The sidebar has collapsible mailbox shortcuts and per-account **Sources** trees.
Server folder delimiters and non-selectable structural parents are preserved.
After a complete successful server folder list, vanished folders leave navigation
and their remote occurrences/pending flags retire together. Original mail remains
archived; failed folder lists do not retire anything.
**Mailbox → Manage Folders…** creates folders, renames a subtree, or deletes a named
leaf and its server contents. Deletion requires typing its full name; downloaded
original bytes remain archived. INBOX is protected. Remote changes queue for Sync,
revalidate namespace membership and UIDVALIDITY, and preserve mailbox IDs and role
overrides on acknowledged rename. Inspect uncertain results in **Mail operations**;
they never retry automatically. Pending folder edits and transfers exclude one
another within an account. Local/demo folder edits apply immediately.

Use the **Archive**, **Trash**, or **Move & folders** controls to file mail. Check
up to 100 individual message rows for a bulk move; a collapsed thread row selects
only its representative, not unseen replies. Changing folder/search/page clears
the checked selection. Moves are account-scoped; ambiguous source memberships
require choosing the source folder first.

**Move & folders** also offers explicit read/unread and flag/unflag actions for
the selected messages. Flags update every live occurrence and queue remote intent
atomically; a pending transfer on any selected message rejects the entire batch.
These actions affect checked representatives, not hidden thread replies.

**Mailbox → Mark All as Read** (also in **Move & folders**) marks every unread
message in the selected folder read, or in every account's Inbox when the unified
**Inbox** is selected, beyond the 75-row page and the 100-message selection limit.
Other folders' copies of the same message are marked too, as a single-message edit
does. The change is journalled with the same durable remote-flag intent as other
flag edits and applies on the next Sync; messages with a pending move or copy are
left unread and counted in the status line. All Messages, searches and smart
mailboxes are not a single mailbox, so the command asks for a folder there.

The list header counts every page of the current list, not only the loaded page:
`812 messages · 85 unread` for a folder, threads when grouped, and the search,
Unread or Flagged filter when one applies. Unread counts messages, as the sidebar
does; **All Messages** shows a message filed in two folders once. Counting stops at
10,000 to stay quick in very large archives and then reads `10000+`.

**Mailing Lists** (in the sidebar's Views and the Mailbox menu) groups live mail by
its `List-Id` header across accounts, largest first, with message and unread
counts; the largest 200 are shown. Click a list to search it with `list:`. The
header is read when a message is stored. Mail stored by an earlier version is
indexed in the background from its saved original, 50 messages per tick, so the
view fills in after an upgrade. Navigation never reads message bodies.

**Move & folders → Color & symbol…** gives the selected folder one of nine colors
and a symbol from a fixed set. The choice is a preference on this Mac (in
`mailbox-styles.json` beside the archive) and changes only the sidebar.

**Mailbox → Tags & Keywords…** adds/removes an IMAP keyword on up to 100 selected
messages, across their live folder occurrences. Wire names are case-insensitive
ASCII atoms (up to 255 bytes); Unicode friendly labels are account-local mappings.
Renaming a label does not rename the server keyword. The reader selection's keyword
union and the first 500 account labels appear in the panel.

Keyword edits and remote intent commit atomically. Complete sync inventories publish
server membership while preserving pending local edits; failed scans cannot clear
tags. Keyword STORE validates UIDVALIDITY, UID and explicit PERMANENTFLAGS support.
Lost acknowledgments retry idempotent add/remove on the next Sync. Unsupported or
stale operations remain visible, with paged **Retry** / **Discard intent**
controls; discarding restores observed state on the next complete Sync. Absent or
empty PERMANENTFLAGS are conservatively unsupported because the pinned adapter
does not distinguish them. Incoming observations and local additions are bounded
to 128 keywords per occurrence. Transfers wait for earlier keyword intent; blocked
edits fail a queued transfer before dispatch. Cancel that failed transfer and queue
it again after resolving the keyword operation.

**Mailbox → Folder-Entry Rules…** configures up to 100 ordered filing rules for
physical folders. New rules start disabled in the editor. Conditions accept
metadata fields (`account:`, `in:`, `is:`, `keyword:`, `tag:`, `sender-address:`,
`recipient-address:`, `after:`, `before:`)
and Boolean operators. Use a subject phrase such as `subject:"quarterly invoice"`, or leave the condition empty to match every entry. **Preview matches** checks current messages using the same condition as automatic filing. Choose a keyword action or a destination in the same account. Destination chains must be acyclic. Body conditions and smart-mailbox triggers remain unsupported.

An enabled rule runs when a new folder occurrence is ingested or created by a local
copy/move. Rules run in creation order; later rules see earlier keyword changes.
The action, remote keyword intent, and matching-run history commit with the folder
entry. Restart, reindex, repeated sync, and copying to an existing occurrence do
not replay rules. Actual exit/reentry and a replacement UIDVALIDITY namespace are
new entries. Saving, enabling, or editing a rule leaves existing members alone.
**Apply to selected** explicitly evaluates the current version against up to 100
selected source-folder members, including disabled rules. Keywords affect every live occurrence. A move files the occurrence from the rule’s source folder. Pending
transfers or keyword limits produce blocked history entries; resolve the cause and
apply explicitly. Storage failures roll back entry and action together. History
pages 100 matching runs at a time and retains old names/revisions after rule deletion.
When ingest queues a rule edit, the account worker runs another write pass.

Server SPECIAL-USE roles drive shortcuts and Archive/Trash destinations, including
localized folder names. **Move & folders** lets you assign Archive/Trash overrides
or restore server defaults. Missing/ambiguous roles require an explicit choice;
a missing overridden folder never silently redirects to a different destination.

Remote moves persist locally and wake the account worker, which drains queued transfers in batches of up to 100.
Queued messages remain in the source view until the server acknowledges the move;
destination messages are refreshed by the same sync. **Mail operations** shows
queued, running, done, failed, and uncertain outcomes, with cancellation before
dispatch. A crash or lost reply after dispatch becomes **unknown** and is never
automatically retried: sync, inspect both folders, then dismiss the record.
Existing read/star intent is applied before moving; new flag edits wait until the
move finishes or is cancelled. Local demo/import moves apply immediately.

**Undo** in **Mail operations** reverses a move or a Trash, one at a time or
checked in bulk. A queued move is cancelled, so nothing reaches the server. A
finished move queues the reverse move, and the message lists in its old folder
at once. The server gives the moved copy a new UID; Undo moves back exactly
that copy, using the UID the server reported for the move, or the one copy
there with identical bytes when the server reported none. It waits until sync
has seen the copy (run Sync and Undo again) and refuses when several identical
copies leave it ambiguous. Undoing the queued reverse move makes the original undoable again.
Copies, failed and uncertain moves have no Undo: the source is intact, or the
outcome needs checking first. Local moves apply at once and keep no record, and
the history holds the latest 100 transfers.

**Copy here** and **Message → Copy to Mailbox…** use the same account/source checks and
durable journal, retaining the source. Standalone COPY works without UIDPLUS;
acknowledged copies without a UID mapping complete and are discovered by ordinary
sync. Lost acknowledgments remain unknown and never repeat automatically. Repeated
local copies preserve an existing destination occurrence and its flags.

Servers without MOVE can use a UIDPLUS fallback: COPY one UID, durably retain its
destination UID mapping, verify that destination's exact bytes against the archive,
revalidate the source UIDVALIDITY, then delete and UID EXPUNGE only that source UID.
Ordinary EXPUNGE is never used. Missing mapping, mismatched bytes/epochs, interrupted
copy, and uncertain removal preserve an **unknown** operation for inspection.
Cancellation after copying retains the source; uncertain copies are never repeated
automatically. Verification is bounded to 64 MiB. Live-server interoperability is
still unverified.

**⌘,** or the toolbar gear opens a separate **Settings** window, modeled after
Moonmux, with macOS-style grouped settings: Appearance, Fonts, Reading & Lists,
Internet Accounts, and Storage. The **Fonts** browser lists installed macOS
families through Core Text, supports search, and previews the selected family and
size without saving it. Choose Interface, Message Lists, or Reader, then **Apply**.
The defaults match the
reference MailMate setup: **JetBrains Mono 12** for lists, **System 12** for the
interface, and **Helvetica 12** for the reader. The interface and lists share a
size; the reader has its own. Changes apply live. Threaded-list and mark-as-read
preferences are saved too. System/Light/Dark appearance uses Moonframe's setting.

**Settings → Appearance → Folder row height** adjusts the folder list in every layout.
Rows start at 20 pt. Use − or + to adjust them live in 2 pt steps up to 32 pt.
In the Mail.app layout, use the **View**
menu to go to the first, previous, or next page of messages.

**Settings → Reading & Lists → Message renderer** changes the open message immediately.
The choice is stored as `"reader_renderer": "native"` or `"reader_renderer": "webkit"`
in the archive’s `preferences.json`. Existing and new profiles default to WebKit.
Native draws selectable text, headings, table rows and styled boxes directly in GPUI.
It keeps the selected message in memory. Complex layouts can differ from WebKit,
and oversized or deeply nested documents fall back to text. Both renderers block
remote resources. Local CID images (parts of the message itself) are shown
automatically; remote images still need **Load images**.

**Settings → Reading & Lists → Message columns** controls main-list column order,
visibility, and widths. From, Date, and To can be hidden; Subject stays visible
and fills the remaining space. To displays recipients without sorting. Fixed
widths range from 80–300 points, with at most 700 points visible in total. Thread
disclosure moves to Subject when From is hidden. Changes apply immediately and
survive restart; Correspondence keeps its compact Subject/Date layout.

Preferences live in `preferences.json` beside the archive. Font overrides occupy
a managed block in `~/.config/moonmail/style.luau` (`moonmail-demo` for the demo,
or the `--user` directory); other user styling is preserved. `XDG_CONFIG_HOME`
overrides the config base directory.
⌘N composes, ⌘F focuses search, ⌘R syncs, and ⌘↑/↓ navigates messages across
main-list page boundaries (see [Menus and keyboard shortcuts](#keyboard-shortcuts)). First / Previous / Next page controls preserve the
current folder, filter, search, grouping and sort order.
Search is submitted with Enter or the Search button; clear the field and submit
to restore the current folder. Drafts save locally as you type.
A search runs within the selected folder, account, Inbox or Unread/Flagged view.
Outbox, Drafts, People, Mailing Lists and the other panes have no mail list of
their own, so a search submitted from one of them searches **All Messages** across
accounts. Whenever the list changes scope (another folder, a search, a filter),
a message that the new list does not contain leaves the reader and stops anchoring
Correspondence; select a result to read it.

Search accepts literal words/quoted phrases, fields (`subject:`, `body:`, `from:`,
`to:`, `cc:`, `filename:`), exact `account:` and `in:` mailbox names, `is:unread`, `is:read`,
`is:starred`, `keyword:` wire names, exact account-local `tag:` labels,
`list:` mailing-list ids from the `List-Id` header (case-insensitive, such as
`list:dev.lists.example.org`), and `after:` / `before:` calendar dates. Uppercase `NOT`, `AND`, `OR`
and parentheses compose conditions; adjacent terms mean AND. Precedence is NOT,
then AND, then OR. Date boundaries are UTC midnight: after is inclusive, before
exclusive. Text fields use FTS token matching, not exact email-address equality.
Use `sender-address:` for exact parsed From addresses or `recipient-address:` for
exact To/Cc addresses. These preserve local-part case and fold ASCII domain case,
matching Correspondence; they do not infer Bcc recipients.

```text
(from:clara OR cc:julian) subject:"design review" NOT is:read
in:INBOX after:2026-01-01 before:2027-01-01
keyword:project-work OR tag:"Follow up"
```

Quote literal operator words or text containing a colon, such as `"OR"` or
`"https://example.org"`. Invalid syntax reports an error and retains the previous
query. Limits are 4 KiB input, 64 conditions and 16 nested levels.
**Saved searches** stores up to 100 named queries; saving the same name replaces
it. Opening evaluates current mail across all folders and clears toolbar flag
filters. Include `in:` / `account:` to retain a scope in the saved query.
Use **Use source** to select other saved searches before saving: their results
are combined with OR, then filtered by the current query. Sources can themselves
have sources. **Edit** reloads the saved name, query and source selections. Parent
edits affect descendants on refresh; cyclic dependencies, missing sources and
combined queries over the search limits are rejected atomically. Remove source
dependencies before deleting a parent. Submitting the toolbar query directly
leaves the saved-source context.

Saved searches are **Smart Mailboxes** in the sidebar, each with its unread
count; click one to open it. **Save** beside the toolbar search field, as in
MailMate's search bar, opens Saved searches with the current query named after
itself: rename it and choose **Save query**. Sidebar counts cover all accounts and
folders, unthreaded, re-run at most every five seconds, and stop at 10,000. A
saved search that can no longer be evaluated shows no count. Partition groups are
not yet listed as sidebar children; use **Partitions**.

**Saved searches → Partitions** automatically groups the complete resolved query
by sender address, To/Cc address, or IMAP keyword. The field choice persists with
that saved search. Groups count distinct live messages and unread messages before
paging; multiple addresses/keywords can put a message in several groups. Empty
values are omitted. First/Next controls cover all groups in 100-value pages.
**Open group** intersects the saved predicate with the exact group value, retaining
that filter across navigation, refresh and parent-search edits. Changing the field
or opening the parent search clears the group filter. These are a paged group view;
automatic sidebar subfolders and virtual-membership rule triggers remain future work.

**⌘L** opens the mailbox chooser; **⌘⇧M** opens the move chooser and **⌘⌥M** the
copy chooser. Type words from
the folder path or account address, use ↑/↓ to select, then Enter. Escape cancels.
At most 100 matching folders are shown; keep typing to narrow. Move destinations
are restricted to the selected messages' account, and a selection/source-folder
change invalidates a stale move action. **⌘⇧A** archives the selection; **⌘⇧U**
marks the current message unread.

**⌘⌥↑/↓** seeks unread messages in the current folder/search/flag scope without
wrapping. In grouped mode it advances to the previous/next unread conversation,
expands it, and selects its earliest matching unread member, even beyond the first
100 replies. **⌘⇧↑/↓** moves between threads and enables grouped view. The Message menu
also offers **Mark Entire Thread Read/Unread**: this affects all live members across
folders in that account, independent of the displayed page or search filter. A
pending/uncertain move on any member rejects the entire flag change atomically.

**Save .eml…** above the reader exports the original, hash-verified message bytes
through the native save panel. The filename includes its local message ID.
`moonmail export MESSAGE_ID DESTINATION.eml` provides the same export from the CLI.
Existing files are never replaced; MIME headers, attachments and line endings
are preserved exactly. Importing the exported `.eml` recovers those original bytes.

**File → Export Selected Originals…** exports up to 100 selected messages to a new
private subfolder of a chosen directory. Each `.eml` preserves exact original bytes;
`manifest.json` records IDs, filenames, SHA-256 hashes and sizes and is written last.
`moonmail export-many DIRECTORY ID [ID ...]` does the same from the CLI. Repeated
exports create new folders. Ordinary errors remove the incomplete new export;
after a crash, a folder without a manifest is incomplete. Import the exported
folder to recover message contents. This export does not include folder membership,
flags, drafts, settings, or credentials.

Each **Compose**, **Reply**, or **Reply All** opens an independent saved draft in
a separate, resizable native composer window. The mailbox remains usable: read,
search, or navigate other messages while writing. The focused composer has compact
address rows, optional Cc/Bcc fields, a borderless writing surface, and Send at the
top. **Save & close** retains the draft; sending or discarding closes its window
only after the operation succeeds. Each draft has its own window. Reopening an already open draft raises that window. **Drafts** uses the same dense message-table styling as the inbox,
paging 50 metadata rows at a time, newest edits first. Click a row to reopen it;
discard is available in the composer. Opening loads its body and private recipients.
Failed saves leave the last saved version active and report an error.

### Reading a message

The reader header shows From, Subject, Date, Received, To and Cc with display
names (`Alice Fixture <alice@stal.test>`). Reply-To appears when it differs from
From. Bcc appears only for copies in a Sent or Drafts mailbox, and only when the
stored original kept a Bcc header. The message list has a paperclip column for
messages with files; inline CID images do not count. Messages archived before
this version get their paperclip the first time you open them, because the
navigation list never reads bodies to compute it.

Files appear in a strip under the header with their size, **Quick Look** and
**Save…**. Dragging a file out of the strip is not supported yet. A part without
a filename gets a name from its type or Content-ID, such as `image.png` or
`invite.ics`. Attached messages (`message/rfc822`) are also rendered below the
body with their own From/Subject/Date/To/Cc block. Up to four attached messages
of up to 8 MiB each are shown, and each remains available as an `.eml` file.

A calendar invitation (`text/calendar`, for example METHOD:REQUEST) shows a card
above the body with the title, time, organizer and location of the first event.
Times are shown as written in the invitation (UTC, the named TZID, or "floating
time"). For a single-event request addressed to the receiving account, **Email
acceptance** sends an iMIP REPLY to the displayed organizer through the mail
outbox. This replies by email. To update an invitation already present on your
calendar, accept it in Calendars.

### Calendars

Open **Settings → Internet Accounts**. Add the account if needed, then choose
**Connect Calendar…** under its address. Connected accounts show **Reconnect Calendar…**.

| Account | Calendar sign-in |
| --- | --- |
| Fastmail | Enter a Fastmail app password with calendar access. |
| iCloud, including me.com | Enter an Apple app-specific password for the account. |
| Google | Enable Google Calendar API on the desktop OAuth client's project. Sign in with the account's primary address and grant calendar list and event access. |

For an Other mail account, enter its HTTPS CalDAV discovery URL before choosing **Connect Calendar…**. The local fixture also accepts loopback HTTP.

Mail sign-in alone does not connect a calendar. Calendar credentials live separately in Keychain. Open **Calendar sources** to
choose a calendar under its account or switch to the local folder. **Day**, **Week**, **Month** and
**Year** follow the selected date. Weeks begin on Monday. Select a day for its
hourly grid, a month heading in Year for its month grid, or an event for details.
The arrows move one period and **Today** returns to the current date. Timed
events use the computer's local time. All-day dates retain their original dates.

Moonmail reopens the last selected calendar for this archive. While Calendars is
open, it checks the selected remote calendar about once a minute for new events,
invitations, and responses, including while mail is syncing. **Refresh** checks
immediately. Use **+** to schedule a timed event with one guest
(enter both times in UTC). Open a pending event and choose **Accept invitation**
to update your attendee status. CalDAV acceptance supports individual events
addressed to the account. Email acceptance also requires the attendee to match
the receiving account. Aliases, declines and tentative replies are unsupported.

#### Work IQ and local iCalendar folders

Open **Calendar sources → Choose .ics folder…**. Moonmail remembers the folder
for this archive and reads all top-level UTF-8 `.ics` files together. The
default is the `Calendars` subfolder of the archive. The folder works offline
and refreshes about once a minute while active, or immediately with **Refresh**.
A parser or I/O error leaves the last displayed calendar available. Write
complete files under temporary names and rename them into place. Multiple
VEVENTs and already-expanded occurrences are supported. Exporters must expand
recurrence rules before writing. Limits are 10,000 files, 32 MiB per folder and
10,000 displayed events per period. Folder calendars are read-only.
For folder and CalDAV events, Moonmail accepts UTC, floating times, and IANA
time zone names such as `America/New_York`. Export events with custom time
zones in UTC. Moonmail reports an unsupported time zone during refresh.

The optional Work IQ helper runs on the computer that has Microsoft 365 access.
Give it a private folder accessible to Moonmail, either directly or through
your organization's approved file sync. Register a public client application
in your Microsoft Entra tenant, enable public client flows for device sign-in,
and have the administrator grant the delegated `WorkIQ.Read` permission. The
tenant must enable Work IQ and permit calendar reads. [Microsoft permissions reference](https://learn.microsoft.com/en-us/microsoft-365/copilot/extensibility/work-iq/permissions)

From the repository, with `uv` installed, run:

```sh
uv run scripts/workiq_calendar.py "$HOME/Calendars/Work" \
  --tenant YOUR_TENANT_ID --client-id YOUR_PUBLIC_CLIENT_ID --interval 300
```

Complete the device sign-in on the work computer. The helper reads your
primary Microsoft 365 calendar through Work IQ's structured `calendarView`.
Each successful run atomically replaces `workiq.ics`, including updates and
removals. Other files in the folder are preserved. It exports 90 days of
history and 365 days ahead by default. Change these with `--past-days` and
`--future-days`, or omit `--interval` for a single export. A running helper
can refresh its sign-in in memory. Restarting it requires signing in again.
[Work IQ tool reference](https://learn.microsoft.com/en-us/microsoft-365/copilot/extensibility/work-iq/mcp/tool-reference)

When you open a message from a search, words from the plain and `body:` search
terms are highlighted in the body. The highlight is a case-insensitive word match
and can differ slightly from the search index tokenizer.

**Raw** (View → **Show Raw Message**, ⌥⌘U) shows the original bytes after their
content hash is verified, read-only and decoded as UTF-8 for display (the first
4 MiB; use **Save .eml…** for the complete original). **Source** (View → **Show
HTML Source**) shows the HTML alternative as text. Press the button again to
return to the message. **Zoom In**, **Zoom Out** and **Actual Size** (⌘=, ⌘−,
⌘0, or the reader's − / % / + buttons) scale the reader from 50% to 200% for the
session.

**Unsubscribe…** appears when a message has a `List-Unsubscribe` header. With
`List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058) and an HTTPS URL
on a public host and the default port, **Unsubscribe** sends the one-click POST
after you confirm it; the prompt names the host. The request carries no cookies,
credentials or referrer and does not follow redirects. Moonmail does not verify
that a DKIM signature covers the header, so only confirm for senders you
recognize. A `mailto:` method opens a draft addressed to the list; it is never
sent automatically. An HTTP(S) page opens in your browser.

Use **Attachments…** above the reader to inspect every file, including inline
images and attached messages. **Quick Look** previews a temporary copy on macOS. Search for a filename directly or use `filename:line-items-Q4.csv` to restrict the search to attachment names. **Save As…** opens the native save panel and writes
the transfer-decoded bytes unchanged. Suggested filenames are reduced to safe
basenames. Choose a new destination: existing files are never overwritten.

In a draft, the paperclip opens the native multi-file picker. Files are copied
into immutable local storage before the draft is updated, so later source-file
edits/deletion do not change the message. Use the attachment's × to detach it. Drafts
support up to 16 files and 25 MiB total before MIME encoding. Sending verifies
every blob and embeds the files in the frozen MIME; missing/corrupt files fail
preparation without queuing a partial message.

The sparkle button at the top right opens Moonframe's **Make it yours** dialog:
describe a change or inspect an element, then use an installed ACP coding agent
to edit the app. Development UI changes reload in the running window.

<a id="keyboard-shortcuts"></a>

### Menus and keyboard shortcuts

The menu bar follows MailMate's order: **File**, **Edit**, **View**,
**Mailbox**, **Message**, **Window** and **Help**. Each item shows its
shortcut, and the shortcut works wherever the item does.

| Menu | Item | Shortcut |
| --- | --- | --- |
| File | Settings… | ⌘, |
| File | New Message | ⌘N |
| Edit | Undo, Redo, Cut, Copy, Paste, Select All | ⌘Z, ⇧⌘Z, ⌘X, ⌘C, ⌘V, ⌘A |
| Edit | Find… (the search field) | ⌘F |
| Edit | Select All Messages (the list clicked last) | ⌘A |
| View | MailMate, Mail.app and Moonmail layouts | ⌘1, ⌘2, ⌘3 |
| View | Toggle Sidebar, Toggle Assistant | ⌥⌘S, ⌘J |
| View | Actual Size, Zoom In, Zoom Out | ⌘0, ⌘=, ⌘- |
| View | Show Raw Message | ⌥⌘U |
| View | Back, Forward | ⌘[, ⌘] |
| Mailbox | Go to Mailbox… | ⌘L |
| Mailbox | Sync | ⌘R |
| Message | Forward | ⇧⌘F |
| Message | Move to Mailbox…, Copy to Mailbox… | ⇧⌘M, ⌥⌘M |
| Message | Archive, Mark as Unread | ⇧⌘A, ⇧⌘U |
| Message | Move to Trash | ⌫ |
| Message | Next/Previous Message, Unread, Thread | ⌘↓/↑, ⌥⌘↓/↑, ⇧⌘↓/↑ |
| Message | Report Junk, Mark as Not Junk | ⇧⌘J, ⌥⇧⌘J |
| Message | Mute Thread | ⌃⌘M |
| Window | Minimize | ⌘M |

**Window** also offers Zoom and lists the open windows (the main window and
each composer). **Help** opens this guide and the issue tracker in the browser.

Edit's items act on the focused text field, or on the message text when the
reader has focus.

With no text field focused, ⌘A selects every message in the list you clicked
last: the main list, or **Correspondence** / **Reply Thread**. Shift-click
selects a contiguous range of rows from the anchor row, and ⌘-click adds or
removes individual rows. All selected rows are highlighted in both lists; a
plain click on a row clears the multi-selection. ⌫ (Message → Move to Trash)
then trashes the selected messages, or the open message when only one is
selected. Select All checks at most 500 messages; repeat it for more. Trash
is queued in batches of 100. A message that cannot move alone, such as one
stored in two folders or one with a pending move, is skipped and counted in the
status line while the others move. Other bulk actions (flags, junk, export)
still take at most 100 checked messages. **Settings…** sits in File because Moonframe owns the
application menu. Moonframe's developer tools (View → Components…, Reload
Modules, Undo Last Change, Inspect Element, Developer Tools, Slow Animations)
are hidden in a bundled app: turn on **Moonmail → Developer Mode** to show
them; the choice is kept. A `just run` build from source starts with them on,
and `--release` or `--dev` overrides the choice for one run.

### Junk, muting, history, and the toolbar

Click **Report Junk** beside **Archive**, or use **Message → Report Junk**
(⇧⌘J), to report the checked messages or the selected message. Moonmail queues
the report immediately and syncs it to each message’s account. A customized
toolbar can add **Report Junk** through **Customize Toolbar**.

The default destination is the account’s Junk mailbox. Gmail identifies its
Spam mailbox over IMAP even when its name is localized. For Fastmail, enable
spam learning on a folder in Fastmail and select that folder under **Settings →
Junk Mail → Report Junk destination**. The same setting works for other IMAP
and JMAP accounts. How a provider uses a report for training depends on its
server settings. [Fastmail’s spam learning instructions](https://www.fastmail.help/hc/en-us/articles/1500000278142-Improving-spam-protection)

Moonmail sets `$Junk`, clears `$NotJunk`, and files the message. A server
that rejects the junk keywords can still accept the folder move. Without
a usable destination, Moonmail applies the keywords and reports that it left
the message in place. For ambiguous source folders, open the message in its
source mailbox and report it there. **Mark as Not Junk** (⌥⇧⌘J) reverses the
keywords and moves a message from Junk or the reporting folder into Inbox.
Pending and failed server operations appear in **Mail operations**.

On macOS, install SpamSieve and enable **Settings → Junk Mail → Use SpamSieve**.
Allow Moonmail to control SpamSieve when macOS asks. **Filter new mail in**
defaults to all Inboxes. You can select a physical mailbox or a saved smart
mailbox, including one that searches message text. Newly synchronized messages
are eligible during initial sync and later syncs. Existing mail can be checked
with **Message → Evaluate with SpamSieve**. A score of 50 or higher files mail
in Junk. The per-account reporting destination is for explicit reports.

The reader shows the latest score. Enable **SpamSieve Score** under **Settings →
Reading & Lists** to see it beside each message. **Recompute SpamSieve Score**
refreshes a score without starting a new filing operation. A filing already
in progress completes normally.

**Train on corrections** sends explicit Junk and Not Junk commands to SpamSieve.
Moving mail into Junk also trains it as spam. Moving mail out trains it as good,
except when moving it to Trash. **Mark as Not Junk below** optionally applies
the server keyword to low scores. Under **Settings → Reading & Lists**, **Load images
for Not Junk messages** allows automatic remote images in trusted messages.
Junk, Trash and the spam-learning folder block remote images, including manual
loads. Both score-based trust and automatic loading of trusted images default
to off. If filtering pauses, fix the reported error in **Settings → Junk Mail**
and click **Retry**. Queued work survives restarts. Disabling SpamSieve clears
its queue.

**Message → Mute Thread** (⌃⌘M) mutes the selected message's whole thread in its
account and marks its unread messages read. New replies to a muted message
arrive already read and are muted in turn, following MailMate. A reply whose
To includes the account's address or one of its identities is not muted.
Neither are the replies beneath it, so a conversation addressed to you stays
visible. When a reply's parent is not in the archive, Moonmail checks the
nearest ancestor it does have. The reader shows **Muted thread** with a button
that also moves this account's muted replies from the Inbox to its Archive
folder. Without an Archive folder they stay in the Inbox, read. Mute state is
local to Moonmail and keyed by Message-ID: it survives restarts and reindexing
but is not shared with other mail clients. MailMate can file a reply in its
parent's mailbox; Moonmail only offers Archive.

**View → Back** (⌘[) and **Forward** (⌘]) return to mailboxes and messages you
viewed in this window. Opening a mailbox and reading a message there is one
step. History keeps the last 100 places and is not saved when you quit. A
mailbox that has been deleted is skipped. If a message has gone, Back opens its
mailbox.

**View → Customize Toolbar…** chooses the main toolbar's buttons and their order.
It adds Back, Forward, Junk, Not Junk, and Mute to the usual buttons. Separators
group buttons: a capsule in the Mail.app layout, a square group in Moonmail, a
divider in MailMate. The sidebar toggle, title, search, and Assistant always
stay. Until you change it, each layout shows its own default. After a change,
every layout uses your list. **Restore layout default** returns to the default.
The list is saved in `preferences.json`.

Moonmail has no window tabs yet: Moonframe does not open main windows as native
macOS tabs. [Window tabs](window-tabs.md) describes the Moonframe change this
needs.

## Signed and encrypted mail (S/MIME and OpenPGP)

Moonmail checks S/MIME (`multipart/signed` with `application/pkcs7-signature`,
and `application/pkcs7-mime`) and PGP/MIME (`application/pgp-signature`,
`multipart/encrypted`) messages. S/MIME uses the macOS Security framework and
your keychains. OpenPGP runs your own `gpg --batch`. Moonmail looks for it on
`PATH`, then in `/opt/homebrew/bin`, `/usr/local/bin`, and
`/usr/local/MacGPG2/bin`. Keys and passphrases stay in the keychain and
gpg-agent: Moonmail holds no key material.

**Reading.** When you select a signed message, a row under the reader header
shows one of these results:

- **Valid**: the bytes match and the signer is trusted.
- **Partly signed**: a valid signature covers one MIME part, but the message
  has other text or attachments the signature does not cover.
- **Invalid**: the message changed after signing, or the key was revoked.
- **Unknown key**: no certificate or public key is available, so the
  signature cannot be checked.
- **Not trusted**: the signature is intact, but the certificate does not chain
  to a trusted authority, or the key is not certified in GnuPG.
- **Signer mismatch**: the signature is good, but the certificate or key binds
  none of the From addresses. For OpenPGP, only user IDs that GnuPG holds
  fully or ultimately valid bind an address or name the signer: a user ID
  anyone added to their own key without certification does not, even when it
  is the key's primary user ID. Marginal validity counts as not trusted.

The notice names the result before the signer, and shortens long signer names,
so a sender-chosen name cannot push the warning out of view.

Selecting a signed message verifies it on a worker. **Show details** displays
the S/MIME signer, issuer, validity dates, serial number, certificate chain
and SHA-256 fingerprint, or the GnuPG signature and
trust records. S/MIME requires Apple's email certificate policy and a matching
From address, and checks revocation by OCSP when the certificate names a
responder (an unreachable responder does not fail the check). **Save certificate** adds a verified sender's public certificate
to Keychain. For an unknown OpenPGP signing key, **Look up key** retries using
your GnuPG configuration. GnuPG still evaluates the retrieved key's trust.
Moonmail never fetches a signing key on its own: the request can tell the
sender's key server or domain that you opened the message.

The reader handles detached and opaque S/MIME signatures, OpenPGP/MIME,
and whole-body ASCII-armored encrypted or clear-signed PGP in a text/plain
part. Under multipart/mixed the notice identifies the MIME part a signature
covers and the result is at best **Partly signed**. A mailing-list footer
remains outside that signature. Attached messages and files are separate from
the displayed body. An encrypted part is opened only when it is the message's
only body: beside other text it is reported but not decrypted, because a
sender could otherwise have you decrypt, and quote in a reply, ciphertext
hidden behind text they wrote. A message with several Content-Type header
fields that describe its structure is not checked, since parsers disagree
about which one applies.

**Show signed messages as signed** (Settings → Reading & Lists, on by default)
displays a `multipart/signed` message from exactly the entity its signature
covers, in the native reader. The stored body is shown briefly while the
signature is checked. Turned off, signed mail uses your chosen renderer and
stored body, so text outside the signature, or text another MIME parser reads
differently, could appear beside a valid result. A signed-only message armored as `PGP MESSAGE` asks
for **Decrypt** like an encrypted one, then shows as signed.

**Decrypting and replying.** Click **Decrypt** or choose **Message → Decrypt
Message**. GnuPG or Keychain may prompt for access. Moonmail displays the
recovered body in the native reader and verifies signatures inside it. The
original bytes stay in the archive. **Include in search** makes the first
65,536 characters of that body searchable for this session. Moonmail remembers
the selected message IDs on disk. The in-memory index holds the 128 most
recently included messages and closes at app exit. After restarting, choose
**Settings → Reading & Lists → Unlock search** to reopen those originals and
rebuild the index in RAM. A message that can no longer be decrypted is
skipped and stays in the list. **Clear list** removes the selection.

Reply, Reply All, and Reply to List on an opened encrypted message create an
encrypted reply. Its saved draft carries a reference to the original ciphertext.
At queue time Moonmail opens that original, appends the quoted text, then
encrypts the outgoing message. The composer shows that quoted text, from
memory only, below the body; after a restart, decrypt the original again to
see it. Keychain or GnuPG can prompt again after a restart. **Remove encrypted
quote** drops the reference and allows you to disable encryption. Drafts with
encrypted quote references, and drafts marked **Encrypt** (by you or by a
rule), stay local and are not uploaded to the server's Drafts folder.

**Sending.** Choose **S/MIME** or **OpenPGP** in the composer footer, then
select **Sign**, **Encrypt**, or both. Sign-and-encrypt signs the MIME entity
before encrypting it. The subject and routing headers remain visible. To and
Cc recipients share one encrypted delivery. Each hidden Bcc recipient receives
a separate encrypted delivery with the visible To/Cc headers and a distinct
Message-ID. The sender can decrypt every copy. All copies enter the Outbox
in one transaction once all keys are usable. Each copy has its own delivery,
retry and cancellation state. Editing a copy restores only its intended
envelope recipients. A transport failure leaves later copies queued.

An explicit draft choice survives restart and Outbox editing. Older saved
drafts use your current defaults. When restoring an older encrypted Outbox
message without saved choices, Moonmail selects signing and encryption because
the outer envelope hides whether the original was signed.

**Security defaults.** In the Moonmail data directory, the `security` object
in `preferences.json` configures ordered rules and identity mappings. Restart
Moonmail after editing the file. The first matching rule selects the protocol,
signing and encryption. Sender and recipient conditions both apply when
present. Recipient matching includes To, Cc and Bcc. Patterns accept a mailbox,
`*@domain`, or `*`. Changing a draft's controls overrides its rule.

```json
{
  "security": {
    "rules": [
      {"sender": "alice@example.org", "recipient": "*@example.net", "protocol": "openpgp", "sign": true, "encrypt": true}
    ],
    "pgp_keys": {"alice@example.org": "0123456789ABCDEF0123456789ABCDEF01234567"},
    "smime_serials": {"alice@example.org": "01234567"},
    "verified_rendering": true,
    "collect_certificates": false,
    "lookup_keys": false
  }
}
```

Replace example identifiers with your full GnuPG fingerprint or certificate
serial number in hexadecimal. Use lowercase addresses for map keys. Enabling
`collect_certificates` saves verified signers' public certificates to Keychain.
Enabling `lookup_keys` permits WKD recipient-key discovery when sending.
Signing keys are fetched only with **Look up key**, which works with both
options off. An S/MIME recipient certificate must pass the email certificate
policy for that address (trusted chain, unexpired, unrevoked); a certificate
that merely carries the address is refused. Moonmail's
composer produces 7-bit MIME for signing. S/MIME uses the Security framework's
default content cipher.

## Connect email accounts

Use **Settings → Internet Accounts → Add Account…** (or **Connect an account…** in
the sidebar before any account exists), enter an email address,
then **Continue**. Moonmail recognizes common provider domains and checks DNS MX
records for custom domains using the system resolver. You can also **choose from
a list** for custom domains; **Other Mail Account** stays below the scrolling list. Presets cover Fastmail, Gmail/Google Workspace,
Microsoft 365/Outlook, iCloud, Yahoo, and AOL. **Other Mail Account** accepts your
IMAP/SMTP hosts, ports, separate login usernames, and implicit TLS or required
STARTTLS, or a JMAP server (see [JMAP servers](#jmap-servers)). Choosing TLS or STARTTLS moves a port only while it is still the other
mode's default (993/143, 465/587); a port you typed is kept. Both services must
authenticate before an account is registered.
Enter **Your name** (the From display name, so mail goes out as
`Alice Example <alice@example.org>` rather than a bare address) and an optional
**Description**, shown in the sidebar and Settings instead of the provider name.
An unnamed identity for the account's own address also uses this name.
**Check** verifies a connected account without sending mail; **Details…** edits the
name and description, takes the account offline, and lists certificate exceptions,
without signing in again; **Reconnect…** updates its credentials/settings. The
offline demo never connects.

**Take Offline** pauses all network work for one account and is saved with it:
no sync, IDLE, polling or sending (Send leaves the message queued in Outbox) until
**Take Online**. Its local mail, drafts and search stay available.

**Make Read-Only** keeps an account syncing but stops Moonmail from changing its
server: no sending, no read, flag, tag or label changes, no moves, copies or
permanent deletions, no folder edits, no draft or Sent uploads, no calendar
invitations or replies, and no one-click unsubscribe. IMAP folders
are opened with `EXAMINE` and JMAP sessions only read. What you do meanwhile
stays queued (in Mail Operations and the Outbox) and goes out after **Allow
Changes**; when changes are waiting, Moonmail first says how many the next Sync
will send and asks you to confirm. Messages in the Outbox are not sent then;
send them from the Outbox when you are ready. The **Dry Run** screen in the activity bar lists each held-back change
with the command the server would have received, such as
`UID MOVE 12 "Archive" from INBOX`; it appears while an account is read-only or
its log has entries, and **Clear log** empties it.

The rule is enforced by the type system: every server write (the
`RemoteChanges` trait, JMAP `change` and `upload`, `Submission`, the calendar's
`invite` and `accept`, and one-click unsubscribe) takes a `WriteAccess`, which
only `Account::write_access` creates and which a read-only account never gets.
The raw IMAP connection and JMAP HTTP sender are private to their adapters, so
no other code can send a command around the token. Connections for a read-only
account also refuse writes at run time and open IMAP folders with `EXAMINE`.
The test mail server keeps a tripwire of every command that could change mail;
the read-only tests, including one running the background sync worker, check
it stays empty.

#### Read-only builds

`just run-read-only` (or `just build-read-only` for a release binary) builds
Moonmail with the `read-only` Cargo feature, for prototyping against real
accounts without risk:

- Every account is read-only whatever its setting. `WriteAccess` becomes a type
  with no values, so the compiler proves no mail server write can run.
- Calendar invitations and one-click unsubscribe take the same `WriteAccess`,
  so they cannot run either. Mail to send stays in the Outbox.
- The build keeps its own archive in
  `~/Library/Application Support/moonmail-read-only`. On first launch it copies
  `account.json` and `preferences.json` from the normal archive (never mail) and
  then syncs from the servers; credentials come from the Keychain as usual.
  Changes queued while prototyping therefore never reach the normal archive,
  where a normal build would send them. Delete that folder to start over.
  Setting `MOONMAIL_DATA_DIR` overrides it; do not point a read-only build at
  the normal archive.
- The status bar says "Read-only build", the **Dry Run** screen is always in the
  activity bar, and **Make Read-Only** is unavailable in Settings.

Outgoing Message-IDs use the sending address's domain
(`<random-uuid@example.org>`); an alias uses its own domain.

### Gmail and Google Workspace

Select **Google · Gmail**, then **Use app password…** if your Google account offers
app passwords (normally requires 2-Step Verification and may be restricted by your
organization). The native secure-entry dialog keeps the password out of UI state.
If your build supplies a registered Google desktop client, choose **Sign in with Google**.
For browser sign-in using your own client:

1. Create your own Google Cloud OAuth client with application type **Desktop app**.
   Configure the consent screen and allow the Gmail scope `https://mail.google.com/`.
   Add your account as a test user if the application is in testing.
2. Download its client JSON and choose **Import OAuth client…** in Moonmail.
3. Choose **Sign in with Google**, authorize the same email address, then **Sync**.

Imported clients and account tokens are stored in Keychain. On macOS, `just bundle /path/to/desktop-client.json` builds the release app, copies the client to
`target/bundle/Moonmail.app/Contents/Resources/google-desktop-client.json`, and signs it ad hoc for local use.
Omit the path to build the app without a Google client. Apply your distribution signature to the configured app before archiving it.
A Keychain import takes precedence. The source checkout includes no registration. Google's testing-mode grants can expire after seven days; broader
distribution of this restricted mail scope requires Google's verification process.
See [Google desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app)
and [Gmail XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol).

Gmail labels exposed through IMAP appear as folders. Advertised `\All` maps to
Archive even with localized names. Gmail saves its own Sent copies by default.
Drafts stay local until submission.

### Folder sync and Gmail labels

Move & folders → Manage folders lists every discovered folder. Pause sync to keep a folder in
the tree with its last local contents. Enable sync to refresh it on the next
run. **Sync: …** sets an IMAP folder's synchronization schedule (click to cycle):
the account interval from Settings › Synchronization, every 1, 5, 15 or 60
minutes, or **Manual only**. The worker wakes for the shortest schedule, and an
automatic pass refreshes only the folders that are due; a manual INBOX is not
watched with IDLE. **Sync** always refreshes every enabled folder. Schedules are
saved with the account; JMAP synchronizes the whole account and ignores them. Newly discovered Gmail Important folders start paused. All Mail starts
enabled so archived mail remains available.

Gmail inventory requests the message ID, thread ID and labels together. A
message already downloaded through one folder can appear in another without a
second body download. In Tags & keywords, the Gmail controls edit server labels
on the selected messages. Pending operations survive restart and run on Sync.
Gmail Archive removes the Inbox label unless an explicit Archive folder override
is configured.

### Microsoft, iCloud, Yahoo, AOL, and custom servers

Microsoft browser sign-in uses a user-owned Entra desktop/public client. Register
**Mobile and desktop applications** with redirect URI `http://localhost/`, support
the account types you need (organizational and personal accounts for Outlook.com),
and configure delegated Exchange Online `IMAP.AccessAsUser.All`, `SMTP.Send`, and
offline access. Import a JSON file containing `{"client_id":"YOUR-APPLICATION-UUID"}`;
no client secret is needed. The callback uses a dynamically allocated localhost
port. The mailbox must allow IMAP and SMTP AUTH; tenant policy may require admin
consent. Outlook.com users must enable IMAP in web settings. Common personal domains
use `smtp-mail.outlook.com:587`; organizational accounts use `smtp.office365.com:587`.
This is IMAP/SMTP support, not Exchange/EWS or Microsoft Graph.
See [Microsoft mail OAuth](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth).

iCloud, Yahoo, and AOL use their provider-issued app passwords. Custom servers use
**Connect with password…**; leave a username blank to use the account email.
Both services currently share one password. Plaintext is not offered. OAuth
accounts use their provider's fixed preset endpoints and usernames.

When a custom server's certificate is not trusted by macOS (for example a
self-signed certificate on your own server), the connection fails before any
password is sent and the dialog offers **Show Certificate…**. It shows each
server's subject, issuer, names, validity and SHA-256 fingerprint, and why macOS
refused it. **Trust This Certificate for This Account** stores a pin: that account
then accepts exactly that certificate from that host, over TLS or STARTTLS as
configured, with the handshake signature still checked. Any other certificate from
the host fails, even one macOS would trust, until you remove the exception in
**Details…**. Exceptions are per account and per host, only for IMAP/SMTP Other Mail
Accounts, and never relax TLS to plaintext. The pin is not checked for expiry: you
trusted those exact bytes. Connections made with explicit test trust roots
(`connect_with_tls`, `submit_with_tls`) do not consult pins.

CLI equivalents (close the GUI first):

```sh
just run oauth-client google /path/to/desktop-client.json
just run login you@gmail.com google
just run password you@icloud.com icloud
just run connect /path/to/account.json
```

Custom `account.json` example (no password in this file):

```json
{"email":"you@example.org","provider":"other",
 "imap_host":"imap.example.org","imap_port":993,"imap_tls":"implicit","imap_username":"you@example.org",
 "smtp_host":"smtp.example.org","smtp_port":587,"smtp_tls":"starttls","smtp_username":"you@example.org",
 "sent_copy":"append"}
```

### JMAP servers

Any JMAP server (RFC 8620 and RFC 8621), such as Stalwart, can sync and send.
Choose **Other Mail Account**, open **Server settings…**, and select **JMAP**.
Enter the server's hostname, such as `mail.example.org`, or its full session URL.
A hostname means `https://mail.example.org/.well-known/jmap`. Choose **Password**
to sign in with Basic authentication, with an optional username (blank uses the
email address), or **API token** for a bearer token. The secret is entered in the
native secure dialog and kept in macOS Keychain, bound to this JMAP account: it is
never offered to an IMAP server or to Fastmail.

Before registering the account, Moonmail checks that:

- the session URL uses `https://` (plain HTTP is accepted only for `127.0.0.1`
  test fixtures) and has no embedded username or password;
- the session grants `urn:ietf:params:jmap:mail` for the primary mail account
  and `urn:ietf:params:jmap:submission` for the same account;
- an Identity exists for the account's email address.

Moonmail uses only the core, mail and submission capabilities, with no Fastmail
extensions. It reads the server's `maxObjectsInGet`, `maxObjectsInSet` and
`maxConcurrentRequests` limits (capped at 128, 128 and 4). Sending imports the
frozen message into the Drafts mailbox and submits it with EmailSubmission. On
success, the server moves it into Sent, so the server needs mailboxes with the
`drafts` and `sent` roles. Moonmail never appends its own Sent copy for a JMAP
account. Flags, keywords, moves, copies and folder create, rename and delete use
`Email/set` and `Mailbox/set`. Automatic sync listens on the session's
EventSource URL and also polls at the configured interval.

Limits: API, upload, download and EventSource URLs must have the same origin as
the session URL. Moonmail follows up to three redirects from the session URL,
also within that origin. If `example.org/.well-known/jmap` redirects to another
host, enter that host instead. JMAP accounts have no browser OAuth sign-in for
servers other than Fastmail. As with Fastmail JMAP, sync covers the whole
account: per-folder pause, editable remote drafts, and Empty Trash or Empty Junk
need IMAP. A session that grants mail but not submission is refused, because
Moonmail has no SMTP fallback for JMAP accounts.

With the CLI, put the JMAP settings in `account.json` and run
`just run connect /path/to/account.json`. The prompt asks for the JMAP password
or API token. `jmap_auth` is `basic` or `bearer` (the default), and
`jmap_username` is optional. `jmap_url` accepts a hostname or a session URL:

```json
{"email":"you@example.org","provider":"other","transport":"jmap",
 "jmap_url":"mail.example.org","jmap_auth":"basic","jmap_username":"you"}
```

### Fastmail and credential lifecycle

Choose **Sign In with Fastmail**, authorize in your browser,
then click **Sync**. Alternatively, close the window and run:

```sh
just login you@fastmail.com  # OAuth public-client registration + PKCE
just sync                   # download folders, reconcile UIDs, upload pending flags
just run
```

For a Fastmail app password, use `just password you@fastmail.com`; the password is
entered at a hidden terminal prompt. Use an app password, not your login password.
OAuth credentials and app passwords are stored in macOS Keychain. OAuth supports
loopback callbacks, state/issuer validation, rotating refresh tokens, and revocation
through **Disconnect** beside an account or `just run disconnect EMAIL` (omit
EMAIL for the first connected account). An interrupted refresh
requires reconnecting rather than risking reuse of a rotated refresh token.
Google refresh preserves an existing refresh token when the response omits one;
Microsoft rotations are persisted. Microsoft Disconnect removes the local grant;
manage server-side application consent in your Microsoft account separately.
Keychain items (service `dev.moonmail.account`) trust the app that created them
by its code signature. `just bundle` signs ad hoc, and an ad-hoc signature (its
cdhash) changes with every build. A new build cannot read an item an earlier build
or `just run` created, so macOS asks for your login keychain password; choose
**Always Allow** to add this build. Saving over such an item succeeds silently
but keeps the old access list, so this prompt can appear right after Add Account
when the address was connected by an earlier build. To avoid it across rebuilds,
sign with a stable identity: `just bundle "" "Apple Development: …"` (any
code-signing identity from `security find-identity -p codesigning`), or delete the
old item in Keychain Access before connecting.
Authentication operations share a per-Keychain-account lock across archives and
processes. Contending operations fail before reading or changing credentials;
retry after the other operation completes. Lock files live in
`~/Library/Application Support/moonmail/credential-locks/`, independently of
`MOONMAIL_DATA_DIR`, and remain in place after release.

Each connected account has a worker that owns its authenticated IMAP session.
INBOX changes wake the worker through IDLE. Full folder checks run every 15 minutes
by default and provide polling for servers without IDLE. Local flag, keyword,
transfer and folder edits wake the owning worker after the local commit.

Compose opens a window for each draft so you can edit several replies alongside the mailbox.
Drafts appear as compact message-style rows. **Save & close** keeps the draft;
successful queueing or discarding closes the composer.

Sync uploads local edits and imports other devices’ drafts when the account has
one selectable Drafts role. Choose **Use as Drafts** in **Move & folders** to
resolve an ambiguous role. Remote drafts open in the plain-text composer.
Bcc and attachments are part of the server draft. Concurrent edits can produce
two drafts, preserving both versions. If APPEND loses its acknowledgement, Sync
looks for the upload’s unique Message-ID. Check the server before manually
retrying an unknown upload in **Mail operations**.

In **Move & folders**, select **Delete Permanently** for the selected Trash or
Junk message, or **Empty Trash** / **Empty Junk** for the last synced inventory.
Confirm the account and folder. Sync deletes only the confirmed UIDs, preserving
later arrivals and locally archived MIME. Deletion requires UIDPLUS. Check
**Mail operations** for unsupported servers, changed UIDVALIDITY, or interrupted
commands. Retrying a deletion verifies the original UIDVALIDITY again.

For any other synced server folder, **Move & folders → Empty “Folder”…** queues
the same permanent deletion for every message in its last synced inventory. Type
the folder's full name to confirm. Each message is removed alone with `UID STORE
\Deleted` and `UID EXPUNGE`; Moonmail never sends a bare `EXPUNGE`, so messages
another app marked deleted but did not expunge are left alone, and there is no
separate "expunge deleted messages" command. Messages with a pending move, and
mail that arrives after you confirm, are kept. Local folders cannot be emptied.

**Settings → Reading & Lists → Unread counts** controls the **Dock badge** (unread
Inbox messages across accounts; on by default, hidden at zero) and **Menu bar
counts** (unread Inbox and flagged messages beside the clock, with Sync in its
menu; off by default). Both are macOS only.

Compose has **To**, **Cc**, and **Bcc** fields accepting display names, quoted
commas, and address groups. Unicode display names are supported; mailbox addresses
must be ASCII. At most 100 unique recipients can be sent, deduplicated To → Cc → Bcc
by exact local part and case-insensitive domain. Bcc-only messages are supported;
Bcc recipients live in the local draft and delivery envelope, never delivered MIME.
**Send message** freezes the MIME
bytes and envelope in the durable outbox before making one submission attempt.
Outbox uses the same top or left message-list position as Inbox. Select a recipient and subject to read the frozen message and see its delivery actions.
Outbox shows **Submitted** after server acceptance and **Sent** once the Sent copy is verified. An
interrupted/ambiguous attempt becomes **unknown**, and is never automatically
resent. Check your server's Sent folder before composing a replacement. SMTP
acceptance does not prove final delivery.

Like MailMate's, the Outbox empties on success: once the Sent copy is verified
(or Sync finds it in Sent), the message leaves the default Outbox view and the
sidebar count. **Show sent history** in the list footer shows every entry,
including verified, cancelled and older untracked ones; **Hide sent history**
returns to the messages that still need attention. The list updates as the
Send worker and Sync record each step.

**Queue only** freezes a message without starting a network operation. Outbox
history pages all records and lets you send queued messages, cancel queued/failed entries,
or **Return to drafts**. Returning creates an independent draft with the original
To/Cc/Bcc, body, reply ancestry, account, and attachment references, and atomically
cancels the original. Older outbox entries without a compose snapshot cannot be
restored. **Retry submission** is available after a definite rejection or a failure before submission. It reuses the same frozen bytes and envelope. Sending, accepted,
cancelled, and unknown outcomes cannot be retried or returned to drafts.

**Forward** creates an independent draft with empty recipients, public original
headers and quoted text, and copied attachments. It starts a new conversation
without reply ancestry or hidden recipients. **Message → Forward Text Only** omits
files when desired or when the original exceeds the draft's attachment limits.
Forwarded text is capped at 64,000 characters with an explicit truncation notice.

**Message → Forward as Attachment** attaches the whole original instead: its
archived bytes, verified against their SHA-256, go in as a `message/rfc822`
part named after its subject (`Release plan.eml`), so the recipient opens it
as a message with its own headers and attachments. It must fit the 25 MiB
draft limit. The bytes are not changed: an original SMTP can carry as it is
(CRLF line ends, no NUL, lines up to 998 bytes) goes unencoded (`7bit` or
`8bit`); any other, such as a bare-LF mbox import, goes base64-encoded. Any `.eml` file you attach goes as
`message/rfc822` the same way.

**Message → Reply to List** answers a mailing-list message at its
`List-Post` address (RFC 2369): To is the list alone and Cc is empty, with a
reply's subject, quote and threading. A message without List-Post (or with
`List-Post: NO`) reports that there is no list to reply to.

**Message → Redirect…** (MailMate's Bounce) resends the selected message
unchanged to new recipients. The composer shows only From, To, Cc and Bcc.
Sending prepends Resent-Date, Resent-From, Resent-To, Resent-Cc and
Resent-Message-ID (RFC 5322 §3.6.6) to the original's verified bytes; its
From, Subject, Date, Message-ID, body and attachments stay the original's,
so replies go to the original sender. Bcc recipients are only in the
envelope. The envelope sender (SMTP `MAIL FROM`, or JMAP's `mailFrom`) is the
redirecting account or identity, the address in Resent-From, never the
original sender: the account's server authenticates the submission, SPF and
DMARC are the account's own, and bounces come back to it. Recipients' servers
may still judge the original From's DMARC policy, so some redirects of mail
from strict domains can be refused or filed as junk. The original's
Return-Path and Delivered-To trace headers are dropped (a kept Delivered-To
can look like a mail loop), and line endings become CRLF. Redirect drafts,
and drafts that will be encrypted, stay local and are not uploaded to the
server's Drafts folder. Because a
redirect keeps the original Message-ID, its Outbox entry does not track a
sent copy by that ID.

**Markdown.** The **Plain text** button in the composer's footer switches a
draft to **Markdown** (and back); the choice is saved with the draft. A
Markdown message is `multipart/alternative`: the text/plain part is exactly
what you typed, and a text/html part is rendered from it as GitHub-flavored
Markdown (headings, emphasis, lists, quotes, code, tables, links). CommonMark
joins a single line break into a space in the HTML; leave a blank line, or end
a line with two spaces, to break it. Raw HTML you type is escaped, never sent
as HTML, and only safe link protocols become links. Plain-text drafts stay
text/plain only.

**Recipient suggestions.** Typing in To, Cc or Bcc lists matching addresses
under the field: the address or the sender's display name contains what you
typed since the last comma. People you have written to come first, then the
newest correspondence. Suggestions come from the newest 20,000 messages in
the archive, so older-only correspondents are not offered; your own accounts
and identities, and addresses already in the field, are left out. ↑/↓ choose,
Return or Tab inserts `"Name" <address>, `, Escape or a click elsewhere
dismisses. Display names come from messages the person sent; someone you only
wrote to shows by address. macOS Contacts are not consulted yet.

Connect up to 32 accounts in **Settings → Internet Accounts**. A new message is
from the account of the selected mailbox or account in the sidebar; in the
unified Inbox, from the selected message's account. Otherwise (no selection,
a saved search, or a local folder) the first connected account is the default. The compact **From** menu lists connected
accounts and their configured aliases, with checkmarks, arrow/Enter navigation,
Escape dismissal, and **Manage accounts…**. Selecting a row saves the sending
account and alias together; its account supplies the credentials and SMTP settings.
To/Cc/Bcc, edited body/signature text, attachments, and reply ancestry are preserved.
Accounts sync independently and report their own connection errors. Disconnecting keeps local mail, drafts, and frozen outbox
entries. Sending requires their original account to be reconnected; drafts can
instead choose a different From account. Legacy blank-account drafts require an
explicit From selection. No default-account substitution occurs for outbox items.

**File → Identities & Signatures…** manages up to 32 sending identities per account:
display name, address, optional Reply-To, and a plain-text signature (16 KiB).
Choose an account to edit, then **Make default** for new messages, or the **From**
row in a draft to select a sender explicitly. Replies prefer a configured identity addressed in To/Cc (or
the original From when replying to your own sent mail) and exclude all configured
owned addresses from Reply-All. Domain case is folded; local-part case, plus
suffixes, and dots are preserved. Configure aliases authorized by your provider.
Credentials always belong to the account, while the chosen address is used for
both From and the SMTP envelope sender. Drafts freeze the identity; changing or
removing it in settings does not rewrite saved drafts. A changed or deleted alias
is not checked as though it still matched the frozen draft. A signature is inserted
once when creating a draft. Switching identity preserves your edited body; use
**Insert signature** to explicitly insert the newly selected signature.

Replies retain the parent's References (falling back to its In-Reply-To) across
draft saves and append the immediate parent once at submission. Outgoing chains
retain at most 100 distinct IDs, preserving the root and newest ancestors.
Malformed historical IDs are omitted; a malformed immediate parent is rejected.
Existing archives recover missing parent headers lazily from original MIME.
Replies prefer Reply-To over From; Reply All also includes original To/Cc while
excluding the known account address. Replies to your own sent messages target
original recipients. Hidden Bcc recipients are never copied into replies. Quoted
plain text is capped at 64,000 characters with a visible truncation marker.
Drafts remember their account, and sending through a different account is rejected.

**Live provider OAuth, IMAP, and SMTP interoperability still requires authenticated
account tests.** Development checks use synthetic mail and fake adapters; they do
not access personal archives or send email.

For a live check, connect in **Internet Accounts**, run **Check**, then **Sync**.
Open an Inbox message, verify its body/attachments, and reply to a test address you
control. Confirm the selected **From** account, SMTP acceptance in Outbox, and a
single remote Sent copy after Sync. Restart and Sync again to check persistence.
For Gmail, also test Archive on a disposable message and confirm it remains in
All Mail. With a second account connected, verify From selection and independent
folder trees. Account credentials are entered locally, never through the chat.

## Service-independent mail tests

Run **`just test-mail`** for real SMTP/IMAP adapter tests against a disposable Rust
daemon, **`just test-maild`** to run it locally, or **`just test-mail-docker`** to
build and test its Docker image. Both TLS and STARTTLS are covered, with no email
provider accounts or secrets. CI builds the image and runs the same round trip.

See **[Local IMAP/SMTP testing](local-mail-testing.md)** for credentials,
ports, certificate trust, Docker commands, CI, and the supported protocol subset.

## Live Gmail CI

Standalone setup checklist: **[Gmail testing — setup for later](gmail-testing.md)**.

`.github/workflows/gmail-live.yml` runs the ignored integration test in
`crates/moonmail-network/tests/gmail_live.rs` on a macOS runner. Create **two
dedicated Gmail accounts** (not plus/dot aliases of one mailbox), enable 2-Step
Verification, and generate an app password for each. Add these GitHub repository
Actions secrets:

| Secret | Value |
| --- | --- |
| `GMAIL_TEST_A_EMAIL` | First test account's primary Gmail address |
| `GMAIL_TEST_A_APP_PASSWORD` | Its app password, without display spaces |
| `GMAIL_TEST_B_EMAIL` | Second test account's primary Gmail address |
| `GMAIL_TEST_B_APP_PASSWORD` | Its app password, without display spaces |

Once the workflow is on the default branch, choose **Actions → Gmail live round
trip → Run workflow**. Set repository Actions variable `GMAIL_LIVE_ENABLED=true`
to also enable the daily 07:23 UTC run. Runs are serialized, and only default-branch
code receives these secrets; pull requests do not trigger this workflow. Normal
`just ci` compiles the test but leaves live network testing ignored.

The test authenticates both IMAP/SMTP services, sends one uniquely tagged message
A → B with a UTF-8 body and synthetic attachment, syncs B, constructs Moonmail's
reply, sends B → A, and verifies both Inbox deliveries, reply ancestry, and exactly
one observed Sent copy per message. It reopens its local archives and reconnects
before checking again. Sending is limited to those two addresses, with no SMTP
retries; delivery polling has an eight-minute deadline. This exercises the real
network, MIME, local archive, outbox, reply, sync, and Sent-reconciliation paths.

Messages remain in the dedicated accounts for inspection, under subjects beginning
`[Moonmail CI]` followed by a UUID. The test does not delete mail. It syncs these
accounts into disposable temporary archives, so keep them small and synthetic.
No mailbox/credential artifacts are uploaded; logs contain phase labels and run IDs.
Gmail may delay or classify delivery as Spam, and Google account policy may prevent
app-password authentication. Failures are reported rather than treated as passes.
This does not cover OAuth consent, refresh, Keychain persistence, or the GUI.

To run locally with the same four secrets already exported in your shell:

```sh
MOONMAIL_LIVE_GMAIL=1 cargo test --locked -p moonmail-network --test gmail_live gmail_round_trip -- --ignored --exact --nocapture
```

## Assistant, agent CLI, and MCP

Agents can do anything you can do in Moonmail: read and search, file, tag and
flag, write rules and saved searches, manage folders and accounts, write and
send email, and drive the window itself. Tools that change mail or the app ask
you first, through the agent's own permission prompt. Sending is held by
Moonmail itself, whatever the agent does: every call, reads included, is
logged.

Choose **New chat** in the right-hand Assistant panel for a fresh conversation.
Your first message starts the selected agent. Choose **Prompt** to inspect the
recent sent prompts, newest first, including the mail context delivered with
each message. Queued messages appear here once delivered. The transcript keeps
the tail of long prompts and a bounded number of recent entries. Moonmail’s
workspace instructions appear below the prompts. Choose **Back to chat** to
return to the conversation.

**Sending needs your click.** `send_draft` (and `app_action` with `queue`)
never send. They put a card in the assistant panel showing From, To, Cc, Bcc,
attachments, subject and body, with **Review**, **Deny** and **Send**. The
panel opens by itself while one waits. Send approves exactly what the card
shows: if the draft changed since, nothing goes out and the card says so. An
agent edit to the draft cancels its pending send; a denial is final. The agent
waits up to five minutes for your answer, then checks back with
`request_status`. Agents cannot send from the Outbox (`send`, `outbox_retry`).
This holds even for an agent running with permissions bypassed.

**Assistant panel.** Press ⌘J (View › Toggle Assistant, or the bot button) to
open a conversation beside your mail. Use **A−** or **A+** in the Assistant
header to resize the current conversation as you read. Moonmail remembers
the size for future chats. It runs over the Agent Client Protocol
through Sheprd's `herdr-acp`, as Sheprd's own chats do: one persistent session
per conversation, which outlives the app and reattaches at the next launch.
Pick the agent (Claude, Codex, OpenCode, pi, Gemini, Copilot: whatever
`herdr-acp agents` lists) and its model in the panel's header. The first prompt
includes the open email’s ID, subject and sender, plus the folder, checked
messages, search and pinned Correspondence or Reply Thread anchor. Follow-ups
include the open email or mail view when it changes. Clearing the selection
tells the assistant that no email is open. If the earlier context is missing
from the recent transcript, Moonmail includes it again.

The assistant can read earlier exchanges with `correspondence`. The MCP tool
`app_state` returns the pane's pinned message, current rows in display order
and whether another page is available under `app.related`. Each row has an ID
the assistant can pass to `message` to read its text. When the agent wants to
use a tool that writes, the
panel shows the question with the agent's options (Allow, Always allow,
Reject). Open a tool run to see its results. Each muted preview wraps to three
lines. Click it to read the original text, and click again to collapse it.
Long results have Previous and Next buttons.

The list button shows the activity log. The panel is Moonframe's
`agent-chat` component: folded tool runs, a composer that sends on Enter and
recalls earlier prompts, `/` commands, the queue, and mode, model and effort
pickers. `herdr-acp` is found on PATH or inside Sheprd.app; set `program` in
`app/providers/chat/provider.toml` to use another.

**The agent folder.** The agent works in `<archive>/agent/`, rewritten at each
launch (or by `moonmail agent setup`):

| File | For |
| --- | --- |
| `AGENTS.md`, `CLAUDE.md` | How to work, and every tool, from the tool table |
| `moonmail` | The CLI bound to this archive |
| `.mcp.json`, `.claude/settings.json` | Claude Code: the MCP server; read tools allowed, write tools ask |
| `opencode.json` | OpenCode's MCP server |
| `.gemini/settings.json` | Gemini CLI's MCP server (it asks before each call) |
| `.codex/config.toml` | Codex's MCP server, once Codex trusts the folder |

pi has no MCP client; it reads `AGENTS.md` and runs `./moonmail agent` in its
shell.

**Tools.** `moonmail agent help` lists them; `moonmail agent tools` prints
their JSON Schemas. Highlights:

- Mail: `search`, `message`, `thread`, `correspondence`, `set_flag`,
  `set_keyword`, `move`, `copy`, `mark_thread`.
- Organizing: `rules`, `rule_preview`, `rule_save`, `rule_apply`,
  `rule_delete`, `save_search`, folder create, rename and delete.
- Writing: `create_draft` (new, reply or forward; opens in the composer),
  `update_draft`, `send_draft` (waits for your Send), `delete_draft`, `outbox`, `request_status`.
- The window: `show_message`, `show_search`, `open_draft`, `sync`,
  `app_state` (what the window shows) and `app_action`, which does what a
  click does: moving around and selecting, filing and tagging, composing and
  editing drafts, rules, folders and sync (`compose`, `draft`, `folder`,
  `filter`, `layout`, `rule_save`...). It takes an allow-list. Actions that
  open a file picker (attach, save, import), change accounts, credentials,
  identities or settings, open links, delete permanently, or send stay your
  own clicks. The send card lists every attached file with its size.
- Accounts: `accounts`, `add_account` (browser sign-in).

**Agent CLI.** `moonmail agent TOOL --param value` prints one JSON document. It
runs beside the open app without its lock, as a second SQLite client using the
same store methods as the UI.

```sh
moonmail agent search --query 'from:clara is:unread' --limit 5
moonmail agent create_draft --reply-to 42 --body 'Thursday works.'
moonmail agent update_draft --id DRAFT --append 'See you then.'
moonmail agent send_draft --id DRAFT
moonmail agent app_action --action filter --args '{"value":"unread"}'
moonmail agent activity
```

**MCP for outside agents.** `moonmail mcp` serves the same tools over stdio
(JSON-RPC, MCP 2024-11-05 through 2025-06-18). Tools that only look carry
`readOnlyHint`; clients ask before the others.

```sh
claude mcp add moonmail -- moonmail mcp           # Claude Code
moonmail agent setup                              # prints the server command
```

For OpenCode, add the server to `opencode.json`:
`"mcp": { "moonmail": { "type": "local", "command": ["moonmail", "mcp"] } }`.

**Log and live updates.** Every tool call is logged in the archive's
`activity` table with its source (`cli` or `mcp`), tool, whether it writes,
and its outcome; see the panel's log or `moonmail agent activity`. The app
polls SQLite's `PRAGMA data_version` on its 250 ms tick, which moves only when
another connection commits. On a change it refreshes the list, reader and open
composer. A new write shows `Agent: …` in the status bar, starts syncing added
accounts, and uploads queued flag, keyword and move changes. Window tools
(`show_*`, `open_draft`, `sync`, `app_state`, `app_action`) are requests in
`agent_requests` that the open app answers within a tick; without the app
they fail after 10 seconds.

**Limits.**
- Asking before writes other than sending is the agent's job. Moonmail marks
  the tools and configures Claude Code to ask, but an agent run with
  permissions bypassed changes mail without asking. pi asks for nothing.
- Search reads the index the app last built; mail that arrived while the app
  was closed is searchable after the app or `moonmail sync` indexes it.
- A log entry is written after its call finishes, not in the same transaction.
- While you type in a draft the agent is also editing, the last save wins.
- `add_account` supports browser (OAuth) sign-in only; password servers are
  set up in Settings or with `moonmail password`.

## See a msgvault archive

Moonmail finds a [msgvault](https://github.com/wesm/msgvault) archive the way
msgvault does: `$MSGVAULT_HOME`, else `~/.msgvault`, with `[data] data_dir` in
its `config.toml`. When you open Moonmail, each msgvault source that holds
email becomes an account named **msgvault** followed by its address. Chats and
other non-email sources are left out.

A background worker indexes each message into Moonmail's archive, newest
first, and shows its progress in the status bar. The original MIME stays in
msgvault: Moonmail stores subjects, addresses, folders and the search index,
and reads a message's original from msgvault's database when you open, export
or reply to it, checking its SHA-256. Copies an earlier version made are
deleted once msgvault returns the same bytes, unless another account uses
them. If msgvault later loses a message's original, the message stays listed
but cannot be opened. Mail that
arrives in msgvault meanwhile is picked up between batches of older mail. A
large archive takes a while the first time: about 30 messages a second, so
roughly 45 minutes for 85,000 messages. Mail that another account, such as
the same mailbox over IMAP or JMAP, downloads keeps its own copy. The import resumes where it stopped after a quit. Run `moonmail msgvault`
to mirror from the command line instead.

Under **Sources**, click an account's name to see only that account's mail, so a mailbox synced both directly and through msgvault does not show twice. The role groups under **Mailboxes** (Inbox, Archive, Sent, Junk, Trash) list each account separately, and **All Messages**, Unread, Flagged and search show every account together.
A message that a msgvault account and another account both hold appears there
once, from the other account. Copies match on Message-ID, sender, subject and
body text, so a different message that reuses a Message-ID hides nothing.

msgvault labels and IMAP folders become mailboxes, and a message without one
appears in **All Mail**. After each msgvault sync, Moonmail follows its folder
changes, read state and deletions. A deleted message leaves every folder; its
original stays in the archive. Moonmail opens msgvault's database read-only and
never writes to it, so moves and folder edits are refused for these accounts.
Marking a message read in Moonmail lasts until msgvault reports a new read
state. Gmail stars, kept by msgvault as the STARRED label, become flags.

To hide a msgvault account, choose **Remove** next to it in **Settings →
Accounts**, or run `moonmail msgvault remove "msgvault ADDRESS"`. Its mail
leaves every view and detection skips it from then on; the originals stay in
the archive. **Find msgvault Accounts** in Settings, or `moonmail msgvault
restore`, adds removed accounts again. Set `MOONMAIL_MSGVAULT=0` to turn
detection off entirely.

## Share a live Maildir with Mutt and mbsync

1. Run your existing mbsync channel to populate its local Maildir. For example, if the channel is named `work`, run `mbsync work`. Use a local filesystem with stable inode numbers and atomic exclusive rename support.
2. In Moonmail, choose **File → Connect Live Maildir…** and select the Maildir or the directory containing that account’s Maildirs. Its folders appear in the sidebar under **Maildir** followed by the selected path. Moonmail remembers the connection across launches.
3. Open the same mailbox in Mutt, for example `mutt -f ~/Mail/work/INBOX` if that directory contains `cur` and `new`. Deliver, move or expunge mail in Mutt or through mbsync. Moonmail scans on launch and two seconds after each background pass. Mutt may need a mailbox check or sync to publish its edits.
4. Mark a message read, unread or starred in Moonmail. The worker merges that change into the current filename, preserves other flag letters and the opaque comma suffix, and moves changed files from `new` into `cur`. The reader’s mark-as-read preference applies here too. Queued edits survive quitting the app. Run mbsync on your usual schedule to exchange those flags with the server.

The account reads published regular files in `new` and `cur`, skips `tmp` and symlinks, and supports nested folders and Maildir++ names such as `.Lists.Rust`. Filenames must be UTF-8 and use the standard unique name with an optional `:2,` suffix. The message size limit is 64 MiB. Remote login, sending, folder operations, and translating IMAP keywords belong to your other mail tools in this workflow.

Each delivery has its own identity, even when two deliveries have identical bytes. An unambiguous rename on the same filesystem preserves that identity. For a copy followed by an unlink within a scan interval, Moonmail can also recognize an unambiguous matching filename stem and identical bytes. A new inode and a new name together are treated as a new delivery. Expunged messages leave live views while their original bytes stay in the archive.

Maildir files are expected to be immutable after publication and clients must use unique delivery names. Moonmail compares file metadata before opening bodies and rechecks directory metadata before retiring missing entries. If a scan encounters an unreadable or partial mailbox, a changing directory, or conflicting filenames, the worker retries. A missing or replaced account root leaves the previous inventory available. Scans run while the app is open. The network Sync and Stop Sync controls apply to server connections.

## Local data and import

Default archive: `~/Library/Application Support/moonmail/`.
Demo archive: `~/Library/Application Support/moonmail-demo/`.
Set `MOONMAIL_DATA_DIR` to override the archive path. One process owns each archive;
close the GUI before using CLI commands against the same archive.

```sh
just import /path/to/Maildir
just import /path/to/mailbox.mbox
just import /path/to/eml-directory  # recursively read .eml; source files stay untouched
just run status
just reindex
MOONMAIL_DATA_DIR=/path/to/archive just run
```

Back up the complete local archive while Moonmail is closed. The command refuses
an existing destination and writes a SHA-256 manifest last; an incomplete backup
without that manifest cannot be restored. Restore into a **new** directory so an
existing archive is never overwritten:

```sh
cargo run --locked -p moonmail-app -- backup /path/to/new-backup
cargo run --locked -p moonmail-app -- restore /path/to/new-backup /path/to/restored-archive
MOONMAIL_DATA_DIR=/path/to/restored-archive just run
```

The backup includes archive metadata, message and attachment blobs, account
settings, preferences, and the rebuildable search index. It does not contain
Keychain credentials, which must be reconnected on the restored machine. Originals
still held by a linked msgvault database remain in that external database and must
be backed up separately. Backups are not encrypted by Moonmail; use encrypted
storage or a separate encryption tool to protect them.

Use **File → Import Mail File…** or **Import Mail Folder…** to copy a snapshot
in the background. Choose a destination archive outside the source tree. Import
commits one message at a time, up to 64 MiB each. After an error, fix the source
copy and retry. Identical bytes share a local message across mailboxes.

- **Maildir.** Select a Maildir (its own messages land in `Imported`) or its
  enclosing directory. Paths such as `Work/Projects/2025/{cur,new}` retain all
  three folder names. Under a Maildir, `.Lists.Rust` maps to `Lists/Rust` and
  mbsync's `..Lists.Rust` maps to `INBOX/Lists/Rust`. The importer copies
  regular, non-hidden files in `cur` and `new` byte for byte and reads seen
  and flagged from the standard `:2,` filename suffix. It skips `tmp`, symlinks,
  and Maildir state files. Custom mbsync delimiters and flag mappings require
  conversion before import.
- **EML.** Individual and recursively discovered `.eml` files retain their
  original bytes. Loose EML files in an ordinary directory tree share the
  `Imported` mailbox.
- **mbox.** Select an extensionless Unix spool directly. Folder imports discover
  `.mbox`, `.mbx`, and `*.mbox/mbox`. Without a top-level `Content-Length`,
  an unquoted line beginning with `From ` separates records. The reader removes
  one level of mboxrd body quoting and one trailing empty framing line, if
  present. Older mboxo files can be ambiguous when a body already contained
  quoted From lines. With a decimal `Content-Length`, the reader copies exactly
  that many body bytes, including literal From lines and any stored quoting.
  Invalid lengths or framing stop the import. EML and mbox imports start as read.

Reimport picks up additions and refreshes Maildir flags. The archive keeps old
mailbox memberships after a source move or deletion, including folders that an
earlier import flattened.
For a consistent snapshot, import a stationary copy of the source.

- `archive.sqlite3`: authoritative metadata, bodies, flags, drafts, outbox, journal.
- `messages/<prefix>/<sha256>.eml`: immutable original bytes, verified on read.
- `attachments/<prefix>/<sha256>.bin`: immutable draft-file copies, verified on send.
- `search.sqlite3`: rebuildable SQLite FTS5 projection.
- `account.json`: ordered account registry and server configuration, no tokens/passwords.
  Legacy single-account files are read as-is and migrate atomically on the next write.
- Temporary reader files: sanitized local HTML, removed on normal shutdown.

Back up the **whole archive**, with the app closed. Local mail is not encrypted by
Moonmail; use the operating system's disk encryption as appropriate. Removing an
account connection retains local mail. Expunged/old UIDVALIDITY occurrences leave
live views; original bytes remain in the archive.

## Current limits

- Composition: recipient suggestions read the newest 20,000 messages and not
  macOS Contacts. Markdown is the only rich-text mode; there is no WYSIWYG editor.
  Redirect keeps the original From, so strict DMARC domains can be refused.
- A menu shortcut changed while a `just run` build reloads its modules works at
  once, but the menu shows its old key until the app restarts.
- Up to 32 accounts per archive; macOS Keychain persistence only. Google browser sign-in uses a packaged or imported client. Microsoft uses an imported desktop client. No POP3/EWS support.
- Sync fixes the UID upper bound at SELECT. Full inventories use UID SEARCH and
  fetch metadata for up to 700 existing UIDs per command. With CONDSTORE, matching
  UIDVALIDITY, UIDNEXT and HIGHESTMODSEQ skip the inventory. Changed mailboxes use
  CHANGEDSINCE for old flags and fetch metadata for arrivals. QRESYNC reports
  expunged UIDs directly. Plain CONDSTORE checks UID membership with SEARCH.
  SEARCH holds the UID list in memory, and the IMAP library buffers each command
  response. No million-message or live-account performance measurement is available.
- Sync stages metadata on disk and applies each completed inventory atomically.
  Body downloads batch up to 32 UIDs and 8 MiB of reported sizes. Larger messages
  up to 64 MiB download individually. A missing body or interrupted download keeps
  the mailbox eligible for a full retry. Completed downloads survive cancellation.
- **Settings → Synchronization** chooses manual, 1, 5, 15 (default), or 30-minute
  checks while the app is open. Transport failures reconnect with 30-second
  exponential backoff capped at 15 minutes. Authentication, TLS, storage and
  incomplete-sync errors pause the affected account until explicit Sync. Manual
  mode preserves existing manual preferences and disables IDLE and periodic reads.
  Edits still wake the worker to upload and reconcile. Stop Sync pauses those
  uploads too and stays paused across restarts until you choose Sync. Scheduled sync never submits queued messages.
- Remote message moves use native `MOVE` or the verified UIDPLUS fallback described
  above. Move preflight probes only the target UID, checks UIDVALIDITY,
  and rejects stale identities. The operation history shows at most 100 records
  with unresolved work first, plus a total unresolved count. Trash moves do not
  permanently expunge messages. Uncertain moves are not automatically repeated
  when synchronization reconnects.
- **Stop Sync** pauses automatic work and requests cancellation between blocking commands. An in-flight
  command or credential acquisition must return first; a remote mutation's
  outcome is recorded before stopping. Completed downloads and pending intent
  survive restart. Messages above 64 MiB are skipped with an explicit incomplete
  result, rather than claiming the account is up to date. Downloads commit
  individually and resume by durable remote identity. Metadata list pages contain
  at most 75 messages.
- New downloads retain both the Date header and server INTERNALDATE. Missing or
  malformed Date headers fall back to INTERNALDATE for sorting, never download
  time. The reader labels source/received time separately. Older archives retain
  their original sort dates with unknown date provenance rather than inventing it.
- Search includes Cc addresses and sender display names. Indexed term matches
  stream from one committed projection snapshot into disk-backed temporary sets.
  Boolean conditions and live metadata filters apply before sorting, threading
  and pagination; there is no global hit cap. Text sets are reused until the query
  or index changes, while mailbox/flag/date conditions remain live. Preparing a broad search still
  scans all its hits on the provider worker; background cancellation is not yet
  implemented. Existing archives replay the search journal once for these fields.
- Correspondence matches sender/recipient pairs in either direction, excludes
  Junk/Trash roles (with a name fallback only when no role is configured), and
  pages complete related history in 50-row pages with a separately pinned anchor.
  Subject/date sorting applies to the whole result before pagination. First/Next
  work for both Correspondence and Reply Thread; selecting a related message
  retains the original anchor. Restart at First to include newer arrivals.
  Reply threading uses account-scoped reference components. The main threaded
  listing groups visible parent/child branches on each page with
  First / Next 100 controls for complete matching history. Folder, flag and search
  scopes apply to every child page. Grouped
  queries compute ranks over matching metadata; they are not yet benchmarked on
  million-message archives.
- Plain-text composition, forwarding, configured identities/signatures, and
  IMAP-synchronized drafts; rich-text composition is not implemented. Raw MIME attachments
  are preserved. Self-exclusion recognizes the account and explicitly configured
  aliases. Restart draft pagination after edits to include newly promoted rows.
- Attachment inspection uses the `mailparse` adapter on demand (64 MiB raw input,
  at most 256 outer MIME nodes visited). Opening a message parses its original
  once on the reader thread for headers, files, CID images, attached messages and
  invitations, so very large messages take longer to open. No drag-out from the
  attachment strip, automatic attachment opening or bulk export
  yet. Outgoing files use `application/octet-stream`; servers may impose lower
  message limits. Removing/discarding files leaves unreferenced local blobs;
  garbage collection is not implemented yet.
- The reader opens the formatted alternative when available and falls back to plain text.
  Local stylesheet rules and inline styles preserve headings, table colors, card borders,
  shadows and padding. Stylesheet matching is limited to messages up to 256 KiB of HTML.
  Larger messages still use inline styles. External stylesheets are disabled.
  `<table border>` keeps its cell borders (border width up to 8), and links are
  drawn as links even though they open only from **Links…**.
  Both backends sanitize HTML with Ammonia. WebKit also enforces a restrictive CSP. Scripts, forms, navigation,
  and external stylesheets are blocked. Remote images are off by default.
  **Load images** allows downloads for the selected email until you leave it.
  In **Settings → Reading & Lists**, choose automatic loading for eligible mail or
  only for messages marked Not Junk. Messages marked Junk, in Junk or Trash, or in
  the reporting folder always block remote images. Fetching an image can reveal
  your IP address and read time to the sender.
  Both renderers receive locally decoded PNGs. Downloads use public HTTP(S) image
  sources on standard ports, omit cookies and referrers, and skip private networks.
  Moonmail checks the first 512 KiB of HTML for up to 16 distinct image sources.
  **Links…** lists explicit HTTP(S) targets for
  opening in the system browser (100 links, first 512 KiB per alternative).
  Local CID PNG/JPEG/GIF/WebP images are decoded to static PNG when the message opens; duplicate
  or missing CIDs are not guessed. Limits: 16 images, 2 MiB per input/output,
  8 MiB combined PNG output, 4096×4096 dimensions, 32 MiB decoder allocation.
  Plain text remains selectable in the same stable webview.
- No automatic SMTP retries. **Server settings → Sent messages** chooses provider-managed
  copies (the Gmail default) or IMAP APPEND (other presets). For Fastmail SMTP, and
  for IMAP APPEND accounts whose message has a tracked Message-ID, Moonmail verifies
  and files missing copies. After SMTP acceptance, Moonmail looks for the
  Message-ID in the live Sent folder, files the frozen message if absent, and
  checks the server again. This also runs when background Sync is paused.
  The lookup tries `SEARCH HEADER Message-ID` first. Some servers, including
  Stalwart 0.15.5, return nothing for that search although the header is there,
  so Moonmail then reads the copy at the UIDPLUS APPENDUID it just received, or
  the Message-ID headers of the newest 500 Sent messages, and compares them
  exactly. A copy older than those 500 on such a server is not found; an earlier
  filing attempt is still never repeated, so this can only leave an entry
  unverified, not file a duplicate. Before a first filing, a missed older
  provider copy could lead to a second copy in Sent.
  Sync checks pending and filed copies once per run and reports a copy that is not
  visible yet in Outbox, not as a Sync failure.
  Outbox shows **Submitted** until a Sent copy is verified. For an older accepted
  message use **Check and file Sent copy**, or `moonmail verify-sent OUTBOX_ID`.
  Both operate only on the sender’s IMAP mailbox. Recipient delivery is separate. APPEND uses the
  configured, unambiguous Sent role; Sync first or assign the role in Move & folders.
  Copy intent is durable before SMTP. Pending copies resume on Sync; a lost APPEND
  reply or interrupted copy becomes **unknown** and never appends automatically again.
  Outbox retains accepted messages, exact submitted bytes, and copy status. After successful Sync, new Outbox entries
  show whether a unique matching Message-ID exists in the account's configured
  Sent folder. **Show Sent copy** opens that message. Missing/ambiguous matches
  never resubmit SMTP; observation does not prove delivery to recipients.
  Older entries without tracked IDs remain explicitly untracked.

## Architecture and replaceable implementations

| Crate | Responsibility |
| --- | --- |
| `moonmail-core` | Backend-neutral MIME, blob, repository and search contracts |
| `moonmail-mime` | `mail-parser` and `mailparse` owned extraction adapters |
| `moonmail-store` | SQLite metadata, SHA-256 blobs, journal, flags, drafts/outbox |
| `moonmail-search` | SQLite FTS5, atomic batches, WAL/FULL durable commits |
| `moonmail-network` | Incoming/submission/credential traits, rust-imap, SMTP, OAuth |
| `moonmail-crypto` | S/MIME (Security framework) and OpenPGP (`gpg --batch`) behind `Verifier`/`Opener`/`Signer`/`Encryptor` |
| `moonmail-app` | CLI, connection-owning workers, bounded snapshots, Luau UI |
| `moonmail-bench` | Generic synthetic comparisons and conformance fixtures |

IMAP is pinned to **`=3.0.0-alpha.15`**, as selected. Moonframe is pinned to upstream
revision **`f8a69f7cc5fe6708ab3f57022995946ba7b93e92`**, which includes merged mod-window
title-bar support. The temporary sibling-checkout overrides have been removed;
builds no longer depend on an unrecorded local Moonframe worktree.
SQLite is aligned with Moonframe at `rusqlite 0.40.2` to avoid duplicate native linkage.

Adapters preserve typed errors and use static dispatch. Navigation queries keep
bodies separate and use date/ID keyset pagination. Metadata ingestion journals
search changes in the same transaction; the indexer acknowledges them only after
the separate search transaction commits. Interrupted replay is idempotent.

FTS uses `unicode61 remove_diacritics 1`; subject weight 10, sender 4, other fields
1. Literal queries cannot inject FTS syntax. Both MIME adapters normalize decoded
CRLF to LF and retain actual plain/HTML alternatives; raw bytes remain exact.

## Development and benchmarks

Install Taplo and `nightly-2026-06-20` with rustfmt for formatting; builds use the
pinned stable compiler.

```sh
just format
just ci                    # rustfmt/Taplo, Clippy, workspace tests
just bench-check           # exercise all workloads once; no timing claims
just bench-reader          # native GPUI vs WebKit, macOS
just bench                 # Criterion comparisons
just bench mime-owned
just bench index-batch
just bench search-warm
```

The macOS reader benchmark selects messages from a temporary SQLite archive. It
uses a 720 × 480 point reader, real GPUI text shaping and offscreen GPU drawing,
and a persistent offscreen WKWebView. Each sample adds provider selection time
to the time to obtain a rendered snapshot. It excludes application launch, Luau
event delivery, display refresh, benchmark IPC and PNG encoding. It times
one warm-up round and 20 measured rounds per backend and message, alternating
backend order. The app crate is optimized at level 3 using the development
profile. Raw microsecond samples and synthetic screenshots are written under
`target/reader-bench/`. A loopback listener checks for unexpected image requests.

Warm timings pooled across three runs on an Apple M1 Ultra (macOS 27.0.1),
60 samples per cell, in milliseconds:

| Synthetic message | Native p50 / p95 | WebKit p50 / p95 |
| --- | ---: | ---: |
| Plain text | 5.42 / 10.69 | 7.95 / 42.01 |
| Styled receipt | 6.16 / 10.73 | 10.40 / 27.23 |
| 60-section newsletter | 11.24 / 19.36 | 10.24 / 57.60 |

For visual layout checks on macOS, use `just screenshot` or
`just screenshot target/screenshots/compose.png compose` (also `settings`,
`outbox`, `threads`, and `feedback`). These launch the real app with isolated synthetic data and export its
GPUI scene, then exit. **Native WebKit reader surfaces are excluded** from that
export and need separate visual checking. Headless checks validate UI trees,
not the final layout; inspect screenshots for clipping and collapsed rows.
The `settings` capture mounts the actual Settings body at its default window
size; `threads` captures an expanded group.
`fonts`, `accounts`, `add-account`, and `providers` capture the font browser and
account setup states. Font previews use native WebKit and are omitted from GPUI
captures, like the message reader.
`organize` and `operations` capture folder/role controls and synthetic queued,
failed, and uncertain move records.
Mail workflow captures synchronously prepare real provider state before rendering
the frozen snapshot, avoiding the native capture timer's startup race. `forward`,
`links`, and `images` cover forwarding and reader controls. Generated sanitized
reader HTML is saved alongside each image. Verify the actual CID rendering with:

```sh
just screenshot target/screenshots/reader-images.png images
swift scripts/check_reader.swift target/screenshots/reader-images.html_url.html target/screenshots/reader-webkit.png
```

The WebKit check loads the generated synthetic page, verifies its decoded local
image and absence of active elements/navigation, and exports the WebKit surface.
`compose` mounts the actual composer view at its native window's default size,
with populated To/Cc/Bcc fields, quoted text, and attached files;
`drafts` captures multiple independently saved messages. `attachments` imports a
synthetic nested-MIME fixture and captures its decoded file inventory.

The generic harness compares identical owned MIME extraction and compatible
search semantics, checking parity outside timed loops. Durable disk commits and
non-durable in-memory runs are separate. Corpus/setup work is outside timings.
Results in `target/criterion/` are synthetic, not real-account or million-message
performance measurements. Reopen tests are not power-loss durability tests.
