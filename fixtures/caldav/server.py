"""Loopback-only, in-memory CalDAV scheduling fixture. Prints its URL when ready."""
import base64
from http.server import BaseHTTPRequestHandler, HTTPServer
import sys
from xml.etree import ElementTree as ET
from xml.sax.saxutils import escape

USERS = {"alice@example.test", "bob@example.test"}
DAV = "{DAV:}"
CAL = "{urn:ietf:params:xml:ns:caldav}"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, body="", **headers):
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        for key, value in headers.items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(data)

    def user(self):
        for email in USERS:
            auth = base64.b64encode((email + ":fixture").encode()).decode()
            if self.headers.get("Authorization") == "Basic " + auth:
                return email
        self.reply(401)
        return None

    def body(self):
        size = int(self.headers.get("Content-Length", "0"))
        if not 0 <= size <= 1024 * 1024:
            raise ValueError("fixture body limit")
        return self.rfile.read(size).decode()

    def response(self, path, props):
        return (f"<D:response><D:href>{escape(path)}</D:href><D:propstat>"
                f"<D:prop>{props}</D:prop><D:status>HTTP/1.1 200 OK</D:status>"
                "</D:propstat></D:response>")

    def multi(self, responses):
        self.reply(207, '<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">'
                   + "".join(responses) + "</D:multistatus>")

    def do_PROPFIND(self):
        email = self.user()
        if not email:
            return
        props = ET.fromstring(self.body()).find(DAV + "prop")
        home = f"/homes/{email}/"
        principal = f"/principals/{email}"
        if self.path == "/" and props.find(DAV + "current-user-principal") is not None:
            info = f"<D:current-user-principal><D:href>{principal}</D:href></D:current-user-principal>"
        elif self.path == principal and props.find(CAL + "calendar-home-set") is not None:
            info = f"<C:calendar-home-set><D:href>{home}</D:href></C:calendar-home-set>"
        elif self.path == home and self.headers.get("Depth") == "1":
            return self.multi([self.response(home + "work/", "<D:resourcetype><C:calendar/></D:resourcetype><D:displayname>Work</D:displayname>")])
        else:
            return self.reply(404)
        self.multi([self.response(self.path, info)])

    def collection(self):
        email = self.user()
        if email and self.path.startswith(f"/homes/{email}/work/"):
            return email
        if email:
            self.reply(403)
        return None

    def do_OPTIONS(self):
        if self.collection():
            self.reply(200, DAV="1, calendar-access, calendar-auto-schedule")

    def do_REPORT(self):
        email = self.collection()
        if not email:
            return
        query = ET.fromstring(self.body())
        span = query.find(".//" + CAL + "time-range")
        if query.tag != CAL + "calendar-query" or span is None:
            return self.reply(400)
        result = []
        for name, (version, data) in self.server.events[email].items():
            start = next(line[8:] for line in data.splitlines() if line.startswith("DTSTART:"))
            if span.get("start") <= start < span.get("end"):
                props = f'<D:getetag>"{version}"</D:getetag><C:calendar-data>{escape(data)}</C:calendar-data>'
                result.append(self.response(self.path + name, props))
        self.multi(result)

    def do_GET(self):
        email = self.collection()
        if email:
            obj = self.server.events[email].get(self.path.split("/")[-1])
            if not obj:
                return self.reply(404)
            if self.headers.get("If-Match") != f'"{obj[0]}"':
                return self.reply(412)
            self.reply(200, obj[1])

    def do_PUT(self):
        email = self.collection()
        if not email:
            return
        name = self.path.split("/")[-1]
        data = self.body()
        old = self.server.events[email].get(name)
        if old:
            if self.headers.get("If-Match") != f'"{old[0]}"':
                return self.reply(412)
            if f"PARTSTAT=ACCEPTED:mailto:{email}" not in data:
                return self.reply(400)
        elif self.headers.get("If-None-Match") != "*" or f"ORGANIZER:mailto:{email}" not in data:
            return self.reply(400)
        recipients = [u for u in USERS if f"mailto:{u}" in data]
        if len(recipients) != 2:
            return self.reply(400)
        for user in recipients:
            self.server.events[user][name] = (old[0] + 1 if old else 1, data)
        self.reply(204 if old else 201)


if __name__ == "__main__":
    server = HTTPServer(("127.0.0.1", int(sys.argv[1]) if len(sys.argv) > 1 else 0), Handler)
    server.events = {user: {} for user in USERS}
    print(f"http://127.0.0.1:{server.server_port}/", flush=True)
    server.serve_forever()
