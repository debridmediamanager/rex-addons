"""An isolated libtorrent seed, local tracker and single-item Stremio addon."""

import hashlib
import io
import json
import socket
import struct
import tarfile
import time
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

import libtorrent as lt

film = next(Path("/movies").glob("*.mkv"))
data = film.read_bytes()
piece = 65536
info = {
    b"name": film.name.encode(),
    b"length": len(data),
    b"piece length": piece,
    b"pieces": b"".join(
        hashlib.sha1(data[i : i + piece]).digest() for i in range(0, len(data), piece)
    ),
}
digest = hashlib.sha1(lt.bencode(info)).hexdigest()
addr = socket.gethostbyname(socket.gethostname())
announce = "http://" + addr + ":8080/announce"
session = lt.session(
    {
        "listen_interfaces": addr + ":49172",
        "enable_dht": False,
        "enable_lsd": False,
        "enable_natpmp": False,
        "enable_upnp": False,
        "enable_outgoing_utp": False,
        "enable_incoming_utp": False,
        "allow_multiple_connections_per_ip": True,
    }
)
handle = session.add_torrent(
    {"ti": lt.torrent_info(lt.bencode({b"info": info})), "save_path": "/movies"}
)
while not handle.is_seed():
    time.sleep(0.1)


archives = {}
seven = film.parent / "film.7z"
if seven.exists():
    archives["7zip"] = seven.read_bytes()

buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as archive:
    archive.writestr(film.name, data)
archives["zip"] = buf.getvalue()
for fmt, mode in [("tar", "w"), ("tgz", "w:gz")]:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode=mode) as archive:
        entry = tarfile.TarInfo(film.name)
        entry.size = len(data)
        archive.addfile(entry, io.BytesIO(data))
    archives[fmt] = buf.getvalue()


class Addon(BaseHTTPRequestHandler):
    announces = 0

    def log_message(self, *_):
        pass

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/nested.rar":
            reply = (film.parent / "nested.rar").read_bytes()
        elif path == "/redirect":
            self.send_response(302)
            self.send_header("Location", "/archive.zip")
            self.end_headers()
            return
        elif path == "/oversized":
            self.send_response(200)
            self.send_header("Content-Length", str(1024**3))
            self.end_headers()
            return
        elif path.startswith("/archive."):
            reply = archives[path.split(".")[-1]]
        elif path == "/catalog/movie/archive.json":
            reply = {
                "metas": [
                    {"id": "local-" + k, "name": k, "type": "movie"} for k in archives
                ]
            }
        elif (
            path.startswith("/stream/movie/local-")
            and path != "/stream/movie/local-orbit.json"
        ):
            fmt = path.split("-")[-1].split(".")[0]
            reply = {
                "streams": [
                    {
                        fmt + "Urls": [["http://seed:8080/archive." + fmt]],
                        "fileIdx": 0,
                    }
                ]
            }
        elif path == "/manifest.json":
            reply = {
                "id": "local.rust",
                "name": "Local Film",
                "version": "1.0.0",
                "types": ["movie"],
                "resources": ["catalog", "stream"],
                "catalogs": [
                    {"type": "movie", "id": "local"},
                    {"type": "movie", "id": "archive"},
                ],
            }
        elif path == "/catalog/movie/local.json":
            reply = {"metas": [{"id": "local-orbit", "name": "Orbit", "type": "movie"}]}
        elif path == "/stream/movie/local-orbit.json":
            reply = {
                "streams": [{"infoHash": digest, "fileIdx": 0, "sources": [announce]}]
            }
        elif path == "/seed":
            reply = {
                "announces": Addon.announces,
                "uploaded": handle.status().total_payload_upload,
                "hash": digest,
                "size": len(data),
            }
        elif path == "/announce":
            Addon.announces += 1
            reply = lt.bencode(
                {
                    b"interval": 15,
                    b"peers": socket.inet_aton(addr)
                    + struct.pack(">H", session.listen_port()),
                }
            )
        else:
            return self.send_error(404)
        body = reply if isinstance(reply, bytes) else json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("", 8080), Addon).serve_forever()
