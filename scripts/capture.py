"""Capture Moonmail's actual GPUI scene with isolated synthetic data.

Native WebKit surfaces are not included in GPUI's render_to_image output.
This is a layout check, not a complete screenshot of the email reader.
"""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import struct
import tempfile
import time
import zlib


def luau(value):
    """Serialize a JSON provider snapshot as a Luau literal, including UTF-8."""
    if value is None:
        return "nil"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, str):
        return '"' + ''.join(f"\\{byte:03d}" for byte in value.encode()) + '"'
    if isinstance(value, list):
        return "{" + ",".join(luau(item) for item in value) + "}"
    if isinstance(value, dict):
        return "{" + ",".join(f"[{luau(key)}]={luau(item)}" for key, item in value.items()) + "}"
    return str(value)


# A synthetic assistant conversation for the `assistant` view, in the shape
# of the prepared view `agent-chat` draws (moonframe-chat-view).
def picker(id, name, current, choices):
    return {"id": id, "name": name, "send": "mode" if id == "mode" else "setting", "kind": "select",
            "current": current, "current_name": next(c["name"] for c in choices if c["id"] == current), "choices": choices}


ASSISTANT_CHAT = {
    "id": "capture-chat", "status": "live",
    "view": {
        "agent": "Claude", "status": "working", "accepts": True, "read_only": False, "auto_accept": False,
        "hidden": 0, "truncated": False, "permissions": [], "queue": [], "settings": [], "commands": [], "activities": [],
        "mode": picker("mode", "Mode", "default", [{"id": "default", "name": "Ask first"}, {"id": "plan", "name": "Plan"}]),
        "model": picker("model", "Model", "opus", [{"id": "opus", "name": "Opus 5.5"}, {"id": "sonnet", "name": "Sonnet 5.5"}]),
        "usage": {"used": 31200, "size": 200000, "percent": 16, "text": "31.2k / 200k"},
        "rows": [
            {"type": "user", "key": "e1", "text": "What needs a reply from me?", "context": True},
            {"type": "tools", "key": "e2", "title": "Searched mail, read 2 messages", "status": "done", "live": False,
             "count": 3, "failed": 0, "more": 0, "files": [], "items": [
                {"type": "tool", "id": "a", "kind": "search", "title": "search is:unread", "status": "done", "steps": 0, "files": []},
                {"type": "tool", "id": "b", "kind": "read", "title": "message 1", "status": "done", "steps": 0, "files": []},
                {"type": "tool", "id": "c", "kind": "read", "title": "message 4", "status": "done", "steps": 0, "files": []}]},
            {"type": "answer", "key": "e3", "streaming": False, "text": "Two messages wait on you:\n\n- **Clara Jensen** - *A quieter place to work*: asks for your notes before Thursday.\n- **Julian Park** - *Notes from the coast*: wants a yes or no on the trip dates."},
            {"type": "turn", "key": "e4", "end": "done", "duration_ms": 9000, "tokens": 6100, "text": "Worked 9s · 6.1k tokens"},
            {"type": "user", "key": "e5", "text": "Reply to Clara that Thursday works, and send it", "context": True},
            {"type": "tools", "key": "e6", "title": "Drafted a reply, asked to send it", "status": "running", "live": True,
             "count": 2, "failed": 0, "more": 0, "current": "send_draft", "files": [], "items": [
                {"type": "tool", "id": "d", "kind": "edit", "title": "create_draft", "status": "done", "steps": 0, "files": [],
                 "detail": json.dumps({"to": "clara@example.org", "subject": "Thursday design review",
                                       "body": "Thursday works. I will bring my notes and the revised proposal to the meeting."})},
                {"type": "tool", "id": "e", "kind": "other", "title": "send_draft", "status": "running", "steps": 0, "files": []}]},
        ],
    },
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("view", choices=("mail", "security-details", "security-compose", "calendars", "calendars-day", "calendars-week", "calendars-year", "inbox", "scrambled", "list-top", "list-left", "layout-mailmate", "layout-mail", "layout-moonmail", "selection-shift-table", "selection-cmd-card", "selection-all-table", "threads", "thread-warning", "unread-navigation", "correspondence", "search-results", "partitions", "mailbox-chooser", "move-chooser", "copy-chooser", "folders", "tags", "rules", "columns", "column-settings", "export", "compose", "from-menu", "address-pattern-reply", "forward", "drafts", "attachments", "reader-files", "links", "images", "identities", "identity-compose", "settings", "fonts", "junk-settings", "sync-settings", "accounts", "address-pattern-settings", "add-account", "providers", "gmail-setup", "imap-setup", "jmap-setup", "outbox", "outbox-top", "people", "feedback", "assistant", "organize", "operations", "dry-run", "toolbar", "toolbar-custom", "safety-verified", "safety-route", "safety-unsafe", "safety-reader"), default="mail", nargs="?")
    args = parser.parse_args()
    protected_draft = args.view == "security-compose"
    if protected_draft:
        args.view = "compose"
    repo = Path(__file__).resolve().parent.parent
    binary = Path(os.environ.get("MOONMAIL_CAPTURE_BINARY", repo / "target/debug/moonmail"))
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    # The app's history writer can still be finishing as the folder goes.
    with tempfile.TemporaryDirectory(prefix="moonmail-capture-", ignore_cleanup_errors=True) as directory:
        sources = Path(directory)
        root = sources / "archive"
        env = dict(os.environ, MOONMAIL_DEMO="1", MOONMAIL_DATA_DIR=str(root),
                   XDG_CONFIG_HOME=str(root / "config"), XDG_CACHE_HOME=str(root / "cache"),
                   XDG_STATE_HOME=str(root / "state"))
        env.pop("MOONFRAME_CAPTURE", None)
        subprocess.run([binary, "seed-demo"], env=env, check=True, timeout=30)
        if args.view == "inbox":
            (root / "preferences.json").write_text(json.dumps({"reader_renderer": "native"}))
        if args.view == "safety-reader":
            (root / "preferences.json").write_text(json.dumps({"reader_renderer": "native"}))
        if args.view == "toolbar-custom":
            toolbar = ["back", "forward", "separator", "compose", "separator", "reply", "reply_all", "forward_message", "separator", "archive", "junk", "not_junk", "mute", "separator", "flag", "unread"]
            (root / "preferences.json").write_text(json.dumps({"reader_renderer": "native", "toolbar": toolbar}))
        if args.view in ("list-top", "list-left"):
            (root / "preferences.json").write_text(json.dumps({"layout": "mailmate", "list_position": args.view[5:], "reader_renderer": "native"}))
        if args.view == "selection-shift-table":
            (root / "preferences.json").write_text(json.dumps({"layout": "mailmate", "list_position": "top", "reader_renderer": "native"}))
        if args.view == "selection-cmd-card":
            (root / "preferences.json").write_text(json.dumps({"layout": "mail", "list_position": "left", "reader_renderer": "native"}))
        if args.view == "selection-all-table":
            (root / "preferences.json").write_text(json.dumps({"layout": "moonmail", "list_position": "top", "reader_renderer": "native"}))
        if args.view == "security-details":
            fixture = repo / "fixtures/crypto/smime-opaque.eml"
            subprocess.run([binary, "import", fixture], env=env, check=True, timeout=30)
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("UPDATE messages SET date=1900000000 WHERE id=(SELECT MAX(id) FROM messages)")
        if args.view == "thread-warning":
            references = " ".join(f"<ancestor-{n}@example.org>" for n in range(300))
            fixture = sources / "thread-warning.eml"
            fixture.write_text(f"From: Clara <clara@example.org>\nTo: you@example.com\nSubject: Synthetic long reference chain\nMessage-ID: <long-chain@example.org>\nReferences: {references}\n\nOriginal headers remain complete.\n")
            subprocess.run([binary, "import", fixture], env=env, check=True, timeout=30)
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("UPDATE messages SET date=1900000000 WHERE subject='Synthetic long reference chain'")
        if args.view in ("correspondence", "threads", "unread-navigation"):
            fixtures = sources / "related-fixtures"
            fixtures.mkdir()
            for number in range(125 if args.view == "correspondence" else 237):
                (fixtures / f"{number}.eml").write_text(f"From: Clara <clara@example.org>\nTo: you@example.com\nSubject: Synthetic history {number:03d}\nMessage-ID: <history-{number}@example.org>\nReferences: <history-root@example.org>\n\nSynthetic correspondence paging fixture.\n")
            subprocess.run([binary, "import", fixtures], env=env, check=True, timeout=30)
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("UPDATE messages SET date=1900000000+id WHERE subject LIKE 'Synthetic history %'")
                if args.view == "unread-navigation":
                    db.execute("UPDATE occurrences SET seen=1")
                    db.execute("UPDATE occurrences SET seen=0 WHERE message_id=(SELECT id FROM messages WHERE subject LIKE 'Synthetic history %' ORDER BY date,id LIMIT 1 OFFSET 180)")
        if args.view in ("links", "images"):
            def chunk(kind, data):
                return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
            pixels = b"".join(b"\0" + bytes((50, 120, 210)) * 160 for _ in range(80))
            png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 160, 80, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")
            fixture = sources / "reader.eml"
            fixture.write_text('From: Clara <clara@example.org>\nTo: you@example.com\nSubject: Synthetic reader resources\nMIME-Version: 1.0\nContent-Type: multipart/related; boundary=reader\n\n--reader\nContent-Type: text/html; charset=utf-8\n\n<div style="line-height:0"><img src="https://tracker.example/pixel" width="1" height="1" alt="" style="display:block"></div><h2>Review notes</h2><p>See <a href="https://example.org/design">the design notes</a> and <a href="https://example.net/review?week=44&amp;view=summary">review summary</a>.</p><img src="cid:preview@example.org" alt="Synthetic blue preview">\n--reader\nContent-Type: image/png\nContent-ID: <preview@example.org>\nContent-Transfer-Encoding: base64\n\n' + base64.b64encode(png).decode() + '\n--reader--\n')
            subprocess.run([binary, "import", fixture], env=env, check=True, timeout=30)
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("UPDATE messages SET date=(SELECT MAX(date)+1 FROM messages) WHERE subject='Synthetic reader resources'")
        if args.view in ("attachments", "reader-files", "forward"):
            subprocess.run([binary, "import", repo / "crates/moonmail-mime/tests/fixtures/attachments.eml"], env=env, check=True, timeout=30)
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("UPDATE messages SET date=(SELECT MAX(date)+1 FROM messages) WHERE subject='Synthetic attachment review'")
        if args.view in ("threads", "unread-navigation"):
            (root / "preferences.json").write_text(json.dumps({"threaded": True, "mark_read": False}))
        if args.view == "columns":
            (root / "preferences.json").write_text(json.dumps({"threaded": True, "columns": [
                {"field": "date", "width": 156, "visible": True},
                {"field": "subject", "width": 0, "visible": True},
                {"field": "recipients", "width": 220, "visible": True},
                {"field": "sender", "width": 220, "visible": False}]}))
        if args.view in ("compose", "drafts", "from-menu"):
            with sqlite3.connect(root / "archive.sqlite3") as db:
                for number, subject in enumerate(("Thursday's design review", "Notes for the team", "Re: A quieter place to work")):
                    db.execute("INSERT INTO drafts(id,recipients,cc,bcc,account,subject,body,reply_id,updated) VALUES (?,?,?,?,?,?,?,?,?)",
                               (f"visual-check-{number}", '"Clara Chen" <clara@example.org>',
                                '"Design team" <design@example.org>', "private@example.org", "you@example.com", subject,
                                "Hi Clara,\n\nThanks for sending your notes. Let's talk on Thursday.\n\nYou\n\nOn Monday, Clara wrote:\n> A little more space for focused work would help.\n> What do you think?",
                                "parent@example.org" if number == 2 else "", 1804000000000 + number))
                if protected_draft:
                    protection = {"protocol": "openpgp", "sign": True, "encrypt": True}
                    db.execute("UPDATE drafts SET protection_json=? WHERE id='visual-check-2'", (json.dumps(protection),))
                attachments = []
                for number, (name, content) in enumerate((("design-notes.txt", b"Synthetic design notes\n"), ("sample.bin", bytes(range(256))))):
                    digest = hashlib.sha256(content).hexdigest()
                    blob = root / "attachments" / digest[:2] / f"{digest}.bin"
                    blob.parent.mkdir(parents=True, exist_ok=True)
                    blob.write_bytes(content)
                    attachments.append({"id": f"capture-{number}", "name": name, "blob": digest, "bytes": len(content)})
                db.execute("UPDATE drafts SET attachments_json=? WHERE id='visual-check-2'", (json.dumps(attachments),))
        if args.view == "operations":
            with sqlite3.connect(root / "archive.sqlite3") as db:
                destination = db.execute("SELECT id FROM mailboxes WHERE name='Trash'").fetchone()[0]
                messages = db.execute("SELECT o.message_id,o.mailbox_id FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id WHERE b.name='INBOX' LIMIT 3").fetchall()
                for uid, ((message, source), state) in enumerate(zip(messages, ("queued", "unknown", "failed")), 1):
                    db.execute("UPDATE occurrences SET epoch=7,uid=? WHERE message_id=? AND mailbox_id=?", (uid, message, source))
                    detail = {"queued": "Waiting for next Sync", "unknown": "Response lost. Sync and inspect both folders before dismissing.", "failed": "Destination folder disappeared; choose an active folder."}[state]
                    db.execute("INSERT INTO move_operations(message_id,source_id,destination_id,epoch,uid,state,detail) VALUES (?,?,?,7,?,?,?)", (message, source, destination, uid, state, detail))
        if args.view == "dry-run":
            with sqlite3.connect(root / "archive.sqlite3") as db:
                rows = (
                    ("flag:INBOX:7:12:seen:true", "flag", "Mark read", "UID STORE 12 +FLAGS.SILENT (\\Seen) in INBOX", "Thursday design review"),
                    ("move:3", "move", "Move INBOX to Archive", "UID MOVE 14 \"Archive\" from INBOX", "Notes from the coast"),
                    ("keyword:5", "keyword", "Add keyword $label1", "UID STORE 9 +FLAGS.SILENT ($label1) in INBOX", "A quieter place to work"),
                    ("folder:2", "folder", "Create folder", "CREATE \"Projects/2027\"", "Projects/2027"),
                    ("delete:4", "delete", "Delete permanently from Trash", "UID STORE 3 +FLAGS.SILENT (\\Deleted); UID EXPUNGE 3 in Trash", "Old newsletter"),
                    ("send:1", "send", "Send to clara@example.org", "Submit from <you@example.com> to <clara@example.org>", "Lunch on Friday"),
                )
                for number, (key, kind, action, command, target) in enumerate(rows):
                    db.execute("INSERT INTO dry_run(account,key,kind,action,command,target,first_at,last_at) VALUES ('you@example.com',?,?,?,?,?,?,?)", (key, kind, action, command, target, 1793700000 + number * 60, 1793700000 + number * 600))
        if args.view == "tags":
            with sqlite3.connect(root / "archive.sqlite3") as db:
                message, mailbox = db.execute("SELECT o.message_id,o.mailbox_id FROM occurrences o JOIN messages m ON m.id=o.message_id ORDER BY m.date DESC,m.id DESC LIMIT 1").fetchone()
                db.execute("UPDATE occurrences SET epoch=7,uid=1 WHERE message_id=? AND mailbox_id=?", (message, mailbox))
                db.execute("INSERT INTO keyword_operations(mailbox_id,epoch,uid,keyword,value,state,detail) VALUES (?,7,1,'$label1',1,'blocked','Server does not permit this permanent keyword')", (mailbox,))
                db.execute("INSERT INTO occurrence_keywords VALUES (?,?,'$label1')", (mailbox, message))
        if args.view in ("outbox", "outbox-top"):
            (root / "preferences.json").write_text(json.dumps({"reader_renderer": "native", "list_position": "top" if args.view == "outbox-top" else "left"}))
            with sqlite3.connect(root / "archive.sqlite3") as db:
                for number, (state, detail) in enumerate((("cancelled", "Returned to drafts"), ("sent", "Accepted by SMTP server"), ("unknown", "Connection lost after submission began. Check Sent before composing a replacement."), ("failed", "Connection failed before submission; an explicit retry is available."), ("queued", "Waiting for an explicit Send"))):
                    subjects = ["Revised timeline", "Lunch on Friday", "Travel receipts", "Workshop materials", "Thursday design review"]
                    draft = {"id": f"outbox-capture-{number}", "account": "you@example.com", "recipients": "Clara <clara@example.org>", "subject": subjects[number], "body": "Hi Clara,\n\nThursday works for me. I’ll bring the revised drawings to our design review.\n\nSee you then,\nAlex", "attachments": []}
                    raw = (f"From: Alex <you@example.com>\r\nTo: {draft['recipients']}\r\nSubject: {draft['subject']}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n" + draft["body"]).encode()
                    digest = hashlib.sha256(raw).hexdigest()
                    blob = root / "messages" / digest[:2] / f"{digest}.eml"
                    blob.parent.mkdir(exist_ok=True, parents=True)
                    blob.write_bytes(raw)
                    db.execute("INSERT INTO outbox(draft_id,account,blob,sender,recipients,subject,state,detail,created,draft_json) VALUES (?,?,?,?,?,?,?,?,?,?)", (draft["id"], draft["account"], digest, draft["account"], json.dumps(["clara@example.org"]), draft["subject"], state, detail, 1793700000 + number * 900, json.dumps(draft)))
                message, mailbox, rfc_id = db.execute("SELECT m.id,b.id,m.rfc_id FROM messages m JOIN occurrences o ON o.message_id=m.id JOIN mailboxes b ON b.id=o.mailbox_id WHERE b.account='you@example.com' AND b.name='Sent' LIMIT 1").fetchone()
                db.execute("UPDATE occurrences SET uid=1,epoch=7 WHERE message_id=? AND mailbox_id=?", (message, mailbox))
                db.execute("UPDATE outbox SET rfc_id=? WHERE state='sent'", (rfc_id,))
                db.execute("UPDATE outbox SET rfc_id='missing@moonmail.local' WHERE state='unknown'")
        if args.view in ("identities", "identity-compose"):
            with sqlite3.connect(root / "archive.sqlite3") as db:
                db.execute("INSERT INTO identities VALUES (?,?,?,?,?,?,?)", ("work", "you@example.com", "You · Design", "design@example.org", "replies@example.org", "You\nDesign team\nexample.org", 1))
                db.execute("INSERT INTO identities VALUES (?,?,?,?,?,?,?)", ("personal", "you@example.com", "You", "you@example.com", "", "You", 0))
        overlay = root / "overlay"
        overlay.mkdir()
        source = (repo / "crates/moonmail-app/app/main.luau").read_text()
        marker = 'pane = "mail", rich ='
        if source.count(marker) != 1:
            raise RuntimeError("Update the capture harness for the shell's initial view")
        settings_views = ("settings", "fonts", "junk-settings", "sync-settings", "column-settings", "accounts", "address-pattern-settings", "add-account", "providers", "gmail-setup", "imap-setup", "jmap-setup")
        pane = "settings" if args.view in settings_views else "mail" if args.view in ("inbox", "security-details", "feedback", "assistant", "scrambled", "list-top", "list-left", "layout-mailmate", "layout-mail", "layout-moonmail", "selection-shift-table", "selection-cmd-card", "selection-all-table", "threads", "thread-warning", "unread-navigation", "images", "correspondence", "search-results", "columns", "toolbar-custom", "safety-reader") else "compose" if args.view in ("forward", "identity-compose") else args.view
        if args.view.startswith("calendars"):
            pane = "calendars"
            folder = root / "Calendars"
            folder.mkdir(exist_ok=True)
            # Two published files exercise source colors and overlapping all-day bars.
            for filename in ("studio.ics", "observatory.ics"):
                shutil.copyfile(repo / "fixtures/caldav" / filename, folder / filename)
        if args.view in ("inbox", "safety-reader"):
            subprocess.run([binary, "capture-snapshot", args.view], env=env, check=True, stdout=subprocess.DEVNULL)
        if args.view in ("inbox", "safety-reader", "outbox", "outbox-top"):
            pane = "mail" if args.view in ("inbox", "safety-reader") else "outbox"
            open_action = "inbox" if args.view in ("inbox", "safety-reader") else "outbox_open"
            ready = "msg.value.rows" if args.view in ("inbox", "safety-reader") else "msg.value.outbox"
            # Drive the same open action as the sidebar so the native reader
            # gets its document in the process that renders the capture.
            source = source.replace("return mod {", 'return mod { subscribe = { "provider/mail" },', 1)
            source = source.replace("update = function(state, msg)", """update = function(state, msg)
                if type(msg) == "table" and msg.topic == "provider/mail" and not state.opened_mailbox and #(READY or {}) > 0 then
                    state.opened_mailbox = true
                    return state, { { to = "provider:mail", msg = { action = "OPEN_ACTION" } } }
                end""".replace("READY", ready).replace("OPEN_ACTION", open_action), 1)
        if args.view in settings_views:
            source = source.replace("width = 1500, height = 940", "width = 980, height = 740")
            source = source.replace("local mail = app.mail or {}", 'local mail = app.mail or {}\n\t\tif state.pane == "settings" then return ui.mount "settings" end', 1)
            settings = (repo / "crates/moonmail-app/app/mods/settings/main.luau").read_text()
            if args.view == "fonts":
                settings = settings.replace('page = "appearance", values', 'page = "fonts", values', 1)
                settings = settings.replace('local mail = msg.value or {}', '''local mail = msg.value or {}
                if not state.capture_fonts then
                    state.capture_fonts = true
                    return open_fonts(state)
                end''', 1)
            elif args.view == "junk-settings":
                with sqlite3.connect(root / "archive.sqlite3") as db:
                    db.execute("UPDATE spamsieve_settings SET enabled=1")
                settings = settings.replace('page = "appearance", values', 'page = "junk", values', 1)
            elif args.view == "sync-settings":
                settings = settings.replace('page = "appearance", values', 'page = "sync", values', 1)
            elif args.view == "column-settings":
                settings = settings.replace('page = "appearance", values', 'page = "reading", values', 1)
                snapshot = json.loads(subprocess.check_output([binary, "capture-snapshot", "mail"], env=env, text=True, timeout=30))
                settings = settings.replace("local mail = app.mail or {}", "local mail = " + luau(snapshot), 1)
            elif args.view != "settings":
                settings = settings.replace('page = "appearance", values', 'page = "account", values', 1)
                snapshot = json.loads(subprocess.check_output([binary, "capture-snapshot", args.view], env=env, text=True, timeout=30))
                settings = settings.replace("local mail = app.mail or {}", "local mail = " + luau(snapshot), 1)
                if args.view in ("gmail-setup", "imap-setup", "jmap-setup"):
                    provider = "google" if args.view == "gmail-setup" else "other"
                    email = "you@gmail.com" if provider == "google" else "you@example.org"
                    setup = 'state.add_account = true; state.email = ' + luau(email) + '; state.account_presets = mail.account_presets; choose_provider(state, ' + luau(provider) + ')'
                    if args.view == "jmap-setup":
                        setup += '; state.server_config.transport = "jmap"; state.server_config.jmap_auth = "basic"; state.server_config.jmap_url = "mail.example.org"'
                    settings = settings.replace("local v = state.values", setup + "\n\t\tlocal v = state.values", 1)
                if args.view == "address-pattern-settings":
                    acct = snapshot["account_details"][0]
                    details = (
                        "state.details_account = " + luau(acct["email"])
                        + "; state.details_name = " + luau(acct["name"])
                        + "; state.details_label = " + luau(acct["label"])
                        + "; state.details_address_pattern = " + luau(acct["address_pattern"])
                    )
                    settings = settings.replace("local v = state.values", details + "\n\t\tlocal v = state.values", 1)
                if args.view in ("add-account", "providers"):
                    settings = settings.replace('add_account = false, provider_list = false', 'add_account = true, provider_list = ' + ('true' if args.view == 'providers' else 'false'), 1)
            mod = overlay / "mods/settings"
            mod.mkdir(parents=True)
            (mod / "main.luau").write_text(settings)
            shutil.copytree(repo / "crates/moonmail-app/app/mods/settings/icons", mod / "icons")
        if args.view not in settings_views and args.view not in ("feedback", "inbox", "safety-reader", "outbox", "outbox-top"):
            snapshot = json.loads(subprocess.check_output([binary, "capture-snapshot", args.view], env=env, text=True, timeout=30))
            if args.view == "assistant":
                snapshot.setdefault("agent", {})["approvals"] = [{
                    "id": 1, "digest": "capture", "draft": "capture-draft", "subject": "Re: A quieter place to work",
                    "from": "you@example.com", "to": "\"Clara Jensen\" <clara@example.org>", "cc": "", "bcc": "", "attachments": 0,
                    "body": "Thanks Clara, Thursday works. I'll bring my notes.\n\nOn Tue, 03 Nov 2026, Clara Jensen wrote:\n> I wanted to send you a few notes before the week gets away from us.",
                    "truncated": False,
                }]
                snapshot["agent"]["activity"] = [
                    {"id": 1, "at": 0, "source": "mcp", "tool": "search", "writes": False, "ok": True, "summary": "search {\"query\":\"is:unread\"}"},
                    {"id": 2, "at": 0, "source": "mcp", "tool": "create_draft", "writes": True, "ok": True, "summary": "Drafted “Re: A quieter place to work”"},
                ]
            if args.view in ("compose", "forward", "identity-compose", "from-menu", "address-pattern-reply"):
                # Render the real composer mod at its own native window size,
                # rather than stretching it inside the main mailbox shell.
                source = (repo / "crates/moonmail-app/app/mods/mail-composer/main.luau").read_text()
                source = source.replace('min_size = { width = 620, height = 520 }, ', '', 1)
                marker = None
            if args.view in ("safety-verified", "safety-route", "safety-unsafe"):
                source = (repo / "crates/moonmail-app/app/mods/message-safety/main.luau").read_text()
                source = source.replace('min_size = { width = 520, height = 480 }, ', '', 1)
                if args.view == "safety-route":
                    source = source.replace('tab = "overview"', 'tab = "route"', 1)
                marker = None
            source = source.replace("local mail = app.mail or {}", "local mail = " + luau(snapshot), 1)
            if args.view in ("from-menu", "address-pattern-reply"):
                index = 2 if args.view == "address-pattern-reply" else 1
                source = source.replace("local window = composer {", f"state.from_open = true; state.from_index = {index}\n\t\tlocal window = composer {{", 1)
            if args.view == "search-results":
                source = source.replace('query = "", email = "",', 'query = ' + luau(snapshot["search"]) + ', email = "",', 1)
            if args.view in ("mailbox-chooser", "move-chooser", "copy-chooser"):
                source = source.replace('query = "", email = "",', 'query = "", email = "", chooser_query = "Projects", chooser_index = 2,', 1)
            if args.view == "identities":
                source = source.replace('query = "", email = "",', 'query = "", email = "", identity_edit = ' + luau(snapshot["identities"][0]) + ',', 1)
            if args.view == "tags":
                source = source.replace('query = "", email = "",', 'query = "", email = "", tag_keyword = "project-work", tag_label = "Work projects",', 1)
            if args.view == "rules":
                source = source.replace('query = "", email = "",', 'query = "", email = "", rule_edit = ' + luau(snapshot["keyword_rules"][0]) + ',', 1)
            for kind in ("html_url", "plain_url"):
                reader = root / f"capture-{kind}.html"
                if reader.exists():
                    shutil.copyfile(reader, output.with_suffix(f".{kind}.html"))
        if args.view == "assistant":
            opened = "agent_open = if previous then previous.agent_open == true else false"
            if source.count(opened) != 1:
                raise RuntimeError("Update the capture harness for the assistant toggle")
            source = source.replace(opened, "agent_open = true", 1)
            agent = (repo / "crates/moonmail-app/app/mods/mail-agent/main.luau").read_text()
            replacements = {
                "local mail = app.mail or {}": "local mail = " + luau(snapshot),
                "suggestions = SUGGESTIONS,": "suggestions = SUGGESTIONS, view = " + luau(ASSISTANT_CHAT) + ",",
            }
            for before, after in replacements.items():
                if agent.count(before) != 1:
                    raise RuntimeError("Update the capture harness for the assistant mod")
                agent = agent.replace(before, after, 1)
            (overlay / "mods/mail-agent").mkdir(parents=True)
            (overlay / "mods/mail-agent/main.luau").write_text(agent)
        (overlay / "main.luau").write_text(source.replace(marker, f'pane = "{pane}", rich =', 1) if marker else source)
        if args.view == "feedback":
            metadata = json.loads(subprocess.check_output(
                ["cargo", "metadata", "--locked", "--format-version=1"], cwd=repo, text=True))
            package = next(p for p in metadata["packages"] if p["name"] == "moonframe")
            builtin = Path(package["manifest_path"]).parents[2] / "app/mods/feedback/main.luau"
            feedback = builtin.read_text()
            initial = "\t\t\topen = false,"
            if feedback.count(initial) != 1:
                raise RuntimeError("Update the capture harness for Moonframe's feedback state")
            mod = overlay / "mods/feedback"
            mod.mkdir(parents=True)
            (mod / "main.luau").write_text(feedback.replace(initial, "\t\t\topen = true,", 1))
        env["MOONFRAME_CAPTURE"] = str(output)
        # The capture window can exit while its history subprocess is still
        # writing the temporary Git store. Let that process finish before cleanup.
        with subprocess.Popen([binary, "--background", "--user", overlay], env=env, start_new_session=True) as app:
            try:
                status = app.wait(timeout=60)
            except subprocess.TimeoutExpired:
                app.kill()
                raise
            if status:
                raise subprocess.CalledProcessError(status, app.args)
            deadline = time.monotonic() + 60
            while True:
                try:
                    os.killpg(app.pid, 0)
                except ProcessLookupError:
                    break
                if time.monotonic() >= deadline:
                    raise TimeoutError("Capture helpers did not finish")
                time.sleep(0.1)
    if not output.is_file():
        raise RuntimeError("No capture produced; build with --features capture")
    print(f"GPUI layout capture: {output} (native WebKit surface excluded)")


if __name__ == "__main__":
    main()
