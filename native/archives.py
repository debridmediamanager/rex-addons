"""Extract one regular file and serve byte ranges from an isolated archive cache."""

import contextlib
import hashlib
import json
import os
import re
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Lock
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, build_opener

import libarchive
from libarchive.exception import ArchiveError

EXTENSIONS = {
    "/" + k + "/create": ext
    for k, ext in [
        ("zip", "zip"),
        ("rar", "rar"),
        ("tar", "tar"),
        ("tgz", "tgz"),
        ("7zip", "7z"),
    ]
}


class Direct(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def stage(root, url, origins, suffix, quota, index=None, filters=()):
    parsed = urlsplit(url)
    if (
        parsed.scheme not in ("https", "http")
        or not parsed.hostname
        or "@" in parsed.netloc
        or "\\" in url
        or parsed.scheme + "://" + parsed.netloc not in origins
    ):
        raise ValueError
    request = [url, suffix, index, filters]
    key = hashlib.sha256(json.dumps(request).encode()).hexdigest()
    path = root / key
    if path.is_file():
        return key
    remaining = quota - sum(p.stat().st_size for p in root.rglob("*") if p.is_file())
    if remaining <= 0:
        raise ValueError
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        target = Path(tmp) / "download"
        with (
            build_opener(ProxyHandler({}), Direct).open(url, timeout=25) as source,
            target.open("xb") as dest,
        ):
            if source.status != 200:
                raise ValueError
            total = source.headers.get("Content-Length")
            if total and int(total) > remaining:
                raise ValueError
            while chunk := source.read(256 * 1024):
                remaining -= len(chunk)
                if remaining < 0:
                    raise ValueError
                dest.write(chunk)
            if total and int(total) != dest.tell():
                raise ValueError
        with libarchive.file_reader(str(target)) as archive:
            files = []
            for entry in archive:
                if entry.isdir:
                    continue
                if (
                    not entry.isfile
                    or entry.linkpath
                    or not isinstance(entry.pathname, str)
                    or len(files) >= 4096
                ):
                    raise ValueError
                files.append((entry.pathname, entry.size))
        if index is None:
            index = max(
                (
                    i
                    for i, (name, _) in enumerate(files)
                    if all(f.lower() in name.lower() for f in filters)
                ),
                key=lambda i: files[i][1],
            )
        if type(index) is not int or index < 0 or index >= len(files):
            raise ValueError
        _, size = files[index]
        if not 0 < size <= remaining:
            raise ValueError
        extracted = Path(tmp) / "payload"
        with libarchive.file_reader(str(target)) as archive:
            for i, entry in enumerate(e for e in archive if not e.isdir):
                if i != index:
                    continue
                with extracted.open("xb") as out:
                    for block in entry.get_blocks():
                        if out.tell() + len(block) > size:
                            raise ValueError
                        out.write(block)
                    if out.tell() != size:
                        raise ValueError
                break
        extracted.rename(path)
    return key


ROOT = Path("/archives")
writer = Lock()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def setup(self):
        super().setup()
        self.connection.settimeout(30)

    def do_GET(self):
        if self.path == "/health":
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"{}")
            return
        match = re.fullmatch(
            r"/(?:zip|7zip|tar|tgz|rar)/stream[?]key=([a-f0-9]{64})", self.path
        )
        if not match or not (path := ROOT / match[1]).is_file():
            self.send_error(404)
            return
        size = path.stat().st_size
        start, end = 0, size - 1
        value = self.headers.get("Range")
        if value is not None:
            part = re.fullmatch(r"bytes=([0-9]{0,20})-([0-9]{0,20})", value)
            if part and (part[1] or part[2]):
                if part[1]:
                    start = int(part[1])
                    if part[2]:
                        end = min(end, int(part[2]))
                else:
                    start = max(0, size - int(part[2]))
            else:
                start = size
            if start > end:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.end_headers()
                return
        self.send_response(206 if value else 200)
        if value:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Accept-Ranges", "bytes")
        self.end_headers()
        if self.command == "HEAD":
            return
        # Players routinely close a probe before the complete response.
        with (
            contextlib.suppress(ConnectionError, TimeoutError),
            path.open("rb") as file,
        ):
            file.seek(start)
            while file.tell() <= end:
                data = file.read(min(256 * 1024, end + 1 - file.tell()))
                if not data:
                    break
                self.wfile.write(data)

    do_HEAD = do_GET

    def do_POST(self):
        try:
            ext = EXTENSIONS[self.path]
            size = int(self.headers["Content-Length"])
            if not 0 < size <= 65536:
                raise ValueError
            doc = json.loads(self.rfile.read(size))
            if not isinstance(doc["urls"], list) or len(doc["urls"]) != 1:
                raise ValueError
            filters = doc.get("fileMustInclude", [])
            if not isinstance(filters, list) or not all(
                isinstance(s, str) for s in filters
            ):
                raise ValueError
            with writer:
                key = stage(
                    ROOT,
                    doc["urls"][0],
                    json.loads(os.environ["ORIGINS"]),
                    ext,
                    int(os.environ["QUOTA"]),
                    doc.get("fileIdx"),
                    filters,
                )
            body = json.dumps({"key": key}).encode()
        except (ValueError, TypeError, KeyError, AttributeError, OSError, ArchiveError):
            self.send_error(400)
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    os.umask(0o077)
    # Serialize downloads so the aggregate quota is enforced across sessions.
    ThreadingHTTPServer(("0.0.0.0", 11471), Handler).serve_forever()
