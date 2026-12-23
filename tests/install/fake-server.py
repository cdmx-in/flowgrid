#!/usr/bin/env python3
"""A stand-in for the install endpoints of a MillGate server, for testing runner.sh alone: no
MillGate, no database. It renders the real template with the address it is told to claim, serves
one archive and its checksum list (the wrong checksum in mode `badsum`), and writes each request
it gets to a log, so that a test can see what the script did or did not ask for.

usage: fake-server.py PORT CLAIMED_ADDRESS MODE ARCHIVE TEMPLATE LOG
(MODE: good; badsum, a wrong checksum; dup, the archive listed twice; slash, a name with a slash)
"""
import hashlib
import http.server
import os
import sys

PORT, CLAIMED, MODE, ARCHIVE, TEMPLATE, LOG = sys.argv[1:7]
NAME = os.path.basename(ARCHIVE)
body = open(ARCHIVE, "rb").read()
sha = hashlib.sha256(body).hexdigest()
if MODE == "badsum":
    sha = "0" * 64
listed = f"{sha}  {NAME}\n"
if MODE == "dup":
    listed = listed * 2
if MODE == "slash":
    listed = f"{sha}  ../{NAME}\n"
script = open(TEMPLATE).read().replace("@MILLGATE_SERVER@", CLAIMED)


class Fake(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        with open(LOG, "a") as log:
            log.write(self.path + "\n")
        routes = {
            "/install/runner.sh": script.encode(),
            "/install/SHA256SUMS": listed.encode(),
            f"/install/packages/{NAME}": body,
        }
        answer = routes.get(self.path)
        self.send_response(200 if answer is not None else 404)
        self.send_header("Content-Length", str(len(answer or b"")))
        self.end_headers()
        self.wfile.write(answer or b"")


http.server.ThreadingHTTPServer(("127.0.0.1", int(PORT)), Fake).serve_forever()
