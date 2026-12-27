"""Serves the add-on in this folder, and shares its film as a torrent, to this computer only.

The add-on is plain files. The torrent has a single person who shares it, and that is this program
as well: a tracker that knows nobody else, and as much of BitTorrent as it takes to hand out the
description of the torrent and then the film, piece by piece.
"""

import hashlib
import http.server
import re
import socketserver
import struct
import threading
from functools import partial
from pathlib import Path

HERE = Path(__file__).resolve().parent
WEB, PEER = 7700, 7701
FILM = (HERE / "film.mkv").read_bytes()
PIECE = 16 * 1024


def bencode(value):
    if isinstance(value, int):
        return b"i%de" % value
    if isinstance(value, bytes):
        return b"%d:%s" % (len(value), value)
    return b"d%se" % b"".join(bencode(key) + bencode(value[key]) for key in sorted(value))


PIECES = [FILM[start : start + PIECE] for start in range(0, len(FILM), PIECE)]
INFO = bencode(
    {
        b"length": len(FILM),
        b"name": b"A.test.film.360p.mkv",
        b"piece length": PIECE,
        b"pieces": b"".join(hashlib.sha1(piece).digest() for piece in PIECES),
    }
)
HASH = hashlib.sha1(INFO).digest()


class Web(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if not self.path.startswith("/announce"):
            return super().do_GET()
        peers = bytes([127, 0, 0, 1]) + struct.pack(">H", PEER)
        answer = bencode({b"interval": 60, b"peers": peers})
        self.send_response(200)
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)


class Peer(socketserver.StreamRequestHandler):
    def handle(self):
        hello = self.rfile.read(68)
        if hello[28:48] != HASH:
            return
        extended = b"\0\0\0\0\0\x10\0\0"
        self.wfile.write(b"\x13BitTorrent protocol" + extended + HASH + b"-TRY-" + b"0" * 15)
        self.say(20, b"\0" + bencode({b"m": {b"ut_metadata": 1}, b"metadata_size": len(INFO)}))
        everything = (1 << len(PIECES)) - 1 << -len(PIECES) % 8
        self.say(5, everything.to_bytes((len(PIECES) + 7) // 8, "big"))
        self.say(1)
        theirs = 0
        while length := self.rfile.read(4):
            message = self.rfile.read(int.from_bytes(length, "big"))
            if message[:2] == b"\x14\0":
                # Under which number they want to get the description.
                theirs = int(re.search(rb"11:ut_metadatai(\d+)e", message)[1])
            elif message[:2] == b"\x14\1":
                number = int(re.search(rb"5:piecei(\d+)e", message)[1])
                part = INFO[number * 16384 :][:16384]
                head = {b"msg_type": 1, b"piece": number, b"total_size": len(INFO)}
                self.say(20, bytes([theirs]) + bencode(head) + part)
            elif message[:1] == b"\6":
                index, start, size = struct.unpack(">III", message[1:])
                self.say(7, message[1:9] + PIECES[index][start : start + size])

    def say(self, kind, content=b""):
        self.wfile.write(struct.pack(">IB", len(content) + 1, kind) + content)


print("sharing", HASH.hex(), flush=True)
socketserver.ThreadingTCPServer.allow_reuse_address = True
peer = socketserver.ThreadingTCPServer(("127.0.0.1", PEER), Peer)
threading.Thread(target=peer.serve_forever, daemon=True).start()
web = http.server.ThreadingHTTPServer(("127.0.0.1", WEB), partial(Web, directory=str(HERE)))
web.serve_forever()
