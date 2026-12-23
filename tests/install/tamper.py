#!/usr/bin/env python3
"""A proxy in front of a Flowgrid server that can damage a package on its way, for the test of
the installer's checksum check. `/__tamper/on` and `/__tamper/off` switch it. The list of
checksums is passed through untouched, so only a client that checks can notice.

usage: tamper.py LISTEN_PORT UPSTREAM_PORT
"""
import http.server
import sys
import urllib.error
import urllib.request

LISTEN, UPSTREAM = int(sys.argv[1]), int(sys.argv[2])
state = {"tamper": False}


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        # Registration and the like: passed on as they are.
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        request = urllib.request.Request(f"http://127.0.0.1:{UPSTREAM}{self.path}", data=body, method="POST")
        for name in ("Content-Type", "Origin", "Cookie", "flowgrid-protocol", "Authorization"):
            if self.headers.get(name):
                request.add_header(name, self.headers[name])
        try:
            reply = urllib.request.urlopen(request)
            code, answer = reply.status, reply.read()
        except urllib.error.HTTPError as error:
            code, answer = error.code, error.read()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def do_GET(self):
        if self.path in ("/__tamper/on", "/__tamper/off"):
            state["tamper"] = self.path.endswith("on")
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        try:
            reply = urllib.request.urlopen(f"http://127.0.0.1:{UPSTREAM}{self.path}")
            code, body, headers = reply.status, reply.read(), reply.headers
        except urllib.error.HTTPError as error:
            code, body, headers = error.code, error.read(), error.headers
        if state["tamper"] and self.path.startswith("/install/packages/") and body:
            # One byte, in the middle: the length stays what the server announced.
            middle = len(body) // 2
            body = body[:middle] + bytes([body[middle] ^ 0xFF]) + body[middle + 1:]
        self.send_response(code)
        for name in ("Content-Type", "Content-Disposition", "ETag"):
            if headers.get(name):
                self.send_header(name, headers[name])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


http.server.ThreadingHTTPServer(("127.0.0.1", LISTEN), Proxy).serve_forever()
