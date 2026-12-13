"""An offline Stremio catalog and byte engine for testing delegation.

Run inside an internal Docker network. No peer, archive or provider traffic.
"""

import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

film = Path("/movies/Orbit (2024).mkv")
manifest = {
    "id": "local.lab",
    "types": ["movie"],
    "resources": ["catalog", "stream"],
    "catalogs": [
        {
            "type": "movie",
            "id": "picks",
            "extra": [{"name": "search", "isRequired": True}, {"name": "skip"}],
        }
    ],
}
digest = "1" * 40


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if self.path != "/resolve":
            return self.send_error(404)
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if request != {
            "streams": [
                {
                    "zipUrls": [["https://example.invalid/fixture.zip", 123]],
                    "fileIdx": 0,
                }
            ]
        }:
            return self.send_error(400)
        self.reply(
            {"streams": [{"url": "http://" + self.headers["Host"] + "/archive.mkv"}]}
        )

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/manifest.json":
            return self.reply(manifest)
        if path == "/catalog/movie/picks/search=Test%20Film.json":
            return self.reply({"metas": [{"id": "local-0", "name": "First film"}]})
        if path == "/catalog/movie/picks/search=Test%20Film&skip=1.json":
            return self.reply({"metas": [{"id": "local-1", "name": "Second film"}]})
        if path == "/stream/movie/local-0.json":
            return self.reply({"streams": [{"infoHash": digest, "fileIdx": 0}]})
        if path == "/stream/movie/local-1.json":
            return self.reply(
                {
                    "streams": [
                        {
                            "zipUrls": [["https://example.invalid/fixture.zip", 123]],
                            "fileIdx": 0,
                        }
                    ]
                }
            )
        if path not in ["/" + digest + "/0", "/archive.mkv"]:
            return self.send_error(404)
        size = film.stat().st_size
        start, end = 0, size - 1
        if "Range" in self.headers:
            first, last = self.headers["Range"].removeprefix("bytes=").split("-")
            start = int(first)
            end = min(int(last or end), end)
            if start > end:
                return self.send_error(416)
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        else:
            self.send_response(200)
        self.send_header("Content-Type", "video/x-matroska")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        if self.command == "GET":
            with film.open("rb") as f:
                f.seek(start)
                self.wfile.write(f.read(end - start + 1))

    do_HEAD = do_GET


if __name__ == "__main__":
    ThreadingHTTPServer(("", 8080), Handler).serve_forever()
