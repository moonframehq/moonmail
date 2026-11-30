"""Seed the disposable Benchmark10k IMAP folder on a synthetic test server."""
import argparse
import email.message
import email.policy
import email.utils
import getpass
import imaplib
import ssl

args = argparse.ArgumentParser(description=__doc__)
args.add_argument("--host", default="localhost")
args.add_argument("--port", type=int, default=2993)
args.add_argument("--user", required=True)
args.add_argument("--ca", required=True)
options = args.parse_args()
box = "Benchmark10k"
ctx = ssl.create_default_context(cafile=options.ca)
im = imaplib.IMAP4_SSL(options.host, options.port, ssl_context=ctx)
im.login(options.user, getpass.getpass("Fixture password: "))


def checked(result):
    status, data = result
    if status != "OK":
        raise RuntimeError(f"Fixture returned {status}")
    return data


if im.select(box)[0] != "OK":
    checked(im.create(box))
checked(im.subscribe(box))
n = int(checked(im.select(box))[0])
for i in range(n, 10000):
    m = email.message.EmailMessage(policy=email.policy.SMTP)
    typ = (
        ["plain", "html", "attachment"][i % 3]
        if i >= 9940
        else ("html" if i % 4 == 0 else "plain")
    )
    m["Subject"] = f"Bench {i:05} {typ}"
    m["Message-ID"] = f"<bench-{i}@example.test>"
    m["From"] = f"sender{i%31}@example.test"
    m["To"] = "alice@stal.test"
    stamp = 1760000000 + i * 60
    m["Date"] = email.utils.formatdate(stamp, usegmt=True)
    if i % 5 and i < 9940:
        m["References"] = f"<bench-{i-i%5}@example.test>"
    m.set_content((f"Message {i:05}. " + "abcdef " * (1 + i % 20) + "\n") * 8)
    if typ == "html":
        m.add_alternative(
            f"<h1>HTML message {i}</h1><p>" + "content " * 40 + "</p>", subtype="html"
        )
    if typ == "attachment":
        m.add_attachment(
            bytes([i % 256]) * 850000,
            maintype="application",
            subtype="octet-stream",
            filename=f"sample{i}.bin",
        )
    checked(
        im.append(
            box,
            None if i % 9 == 0 else r"(\Seen)",
            imaplib.Time2Internaldate(stamp),
            m.as_bytes(),
        )
    )
    if i % 500 == 0:
        print(i, flush=True)
print(int(checked(im.select(box))[0]), flush=True)
im.logout()
