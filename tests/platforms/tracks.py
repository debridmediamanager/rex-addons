"""Stremio supplies a track to an unrelated source. All media bytes are generated."""

import json
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from urllib.parse import urlencode

import bridge
import stremio
from support import check, command, eventually, read


@contextmanager
def source(root, rex):
    path = root / "lab.mp4"
    command(
        "ffmpeg",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=480x270:rate=15",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=340",
        "-t",
        "120",
        "-c:v",
        "libx264",
        "-threads",
        "1",
        "-preset",
        "ultrafast",
        "-crf",
        "35",
        "-c:a",
        "aac",
        "-movflags",
        "+faststart",
        path,
    )
    data = path.read_bytes()
    info = json.loads(
        command(
            "ffprobe",
            "-v",
            "error",
            "-of",
            "json",
            "-show_streams",
            "-show_format",
            path,
        )
    )

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path not in ("/film.mp4", "/pilot.mp4"):
                return self.send_error(404)
            start, end = 0, len(data) - 1
            r = self.headers.get("Range")
            if r:
                a, b = r.removeprefix("bytes=").split("-")
                start = int(a) if a else len(data) - int(b)
                if a and b:
                    end = min(int(b), end)
                if start < 0 or start > end:
                    return self.send_error(416)
            self.send_response(206 if r else 200)
            if r:
                self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Accept-Ranges", "bytes")
            self.end_headers()
            if self.command == "GET":
                try:
                    self.wfile.write(data[start : end + 1])
                except (ConnectionResetError, BrokenPipeError):
                    pass

        do_HEAD = do_GET

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            read(
                rex + "/rex/sources/lab",
                {"url": f"http://127.0.0.1:{server.server_port}", "mount": "/lab"},
                method="PUT",
            )
            items = []
            for id, imdb, title in [
                ("film", "tt0032599", "His Girl Friday"),
                ("pilot", "tt0903747", "Pilot"),
            ]:
                row = {
                    "id": id,
                    "name": title,
                    "release": id,
                    "kind": "movie",
                    "path": id + ".mp4",
                    "file": "/lab/" + id + ".mp4",
                    "size": len(data),
                    "ids": {"imdb": imdb},
                    "media_info": info,
                    "display": {"title": title},
                }
                if id == "pilot":
                    row.update(kind="episode", season=1, episode=1)
                    row["display"]["show"] = {"title": "Breaking Bad"}
                items.append(row)
            read(rex + "/rex/feed/lab/items", {"items": items})
            listing = json.loads(read(rex + "/rex/feed/lab/items"))["items"]
            keys = {item["id"]: str(item["ratingKey"]) for item in listing}
            check(set(keys) == {"film", "pilot"}, "Feed did not publish both items")
            yield keys
        finally:
            server.shutdown()


def tracks(root):
    config = {"addons": [stremio.SUBS + "manifest.json"], "subtitles": True}
    with (
        bridge.synced(root, "stremio", config, worker=True) as (
            rex,
            h,
            items,
            _,
            version,
            api,
            token,
        ),
        source(root, rex) as keys,
    ):
        check(not items, "Subtitle provider imported media")
        headers = {**h, "Accept": "application/json"}

        def metadata(key):
            return json.loads(read(rex + "/library/metadata/" + key, headers=headers))[
                "MediaContainer"
            ]["Metadata"][0]["Media"][0]

        def find(key):
            url = rex + "/library/metadata/" + key + "/subtitles?language=en"
            streams = json.loads(read(url, headers=headers))["MediaContainer"].get(
                "Stream", []
            )
            return [
                x
                for x in streams
                if x.get("providerTitle", "").startswith("Stremio · ")
            ]

        evidence = {"version": version}
        for name, key in keys.items():
            media = metadata(key)
            rows = find(key)
            check(rows, "No Stremio subtitle for " + name)
            selected = rows[0]
            args = {
                "key": selected["key"],
                "codec": selected["codec"],
                "language": "eng",
                "hearingImpaired": 0,
                "forced": 0,
                "providerTitle": selected["providerTitle"],
                "mediaItemID": media["id"],
            }
            read(
                rex + "/library/metadata/" + key + "/subtitles?" + urlencode(args),
                b"",
                headers,
                method="PUT",
            )

            def saved(key=key):
                return next(
                    (
                        s["key"]
                        for s in metadata(key)["Part"][0]["Stream"]
                        if s["streamType"] == 3 and s.get("key")
                    ),
                    None,
                )

            track = eventually(saved, 40)
            body = read(rex + track, headers=h)
            check(body.count(b" --> ") > 100, "No timed cues")
            check(
                b"hildy" in body.lower()
                if name == "film"
                else b"walter" in body.lower(),
                "Unexpected track",
            )
            query = {
                "path": "/library/metadata/" + key,
                "mediaIndex": 0,
                "partIndex": 0,
                "hasMDE": 1,
                "directPlay": 1,
                "subtitles": "sidecar",
                "protocol": "dash",
                "X-Plex-Session-Identifier": "tracks-" + key,
                "X-Plex-Product": "Plex Web",
                "X-Plex-Platform": "Chrome",
            }
            read(
                rex + "/video/:/transcode/universal/decision?" + urlencode(query),
                headers=h,
            )
            start = rex + "/subtitles/:/transcode/universal/start?"
            query.update(protocol="http", copyts=1)
            ass = read(start + urlencode(query), headers=h)
            check(ass.count(b"Dialogue:") > 100, "Missing direct play cues")
            query.update(offset=66)
            check(read(start + urlencode(query), headers=h) == ass, "Seek lost cues")
            evidence[name] = {
                "directPlayCues": ass.count(b"Dialogue:"),
                "provider": selected["providerTitle"],
                "cues": body.count(b" --> "),
            }
        read(
            api + "/addons/stremio/config",
            {**config, "subtitles": False},
            {"Authorization": "Bearer " + token},
            method="PUT",
        )
        for key in keys.values():
            check(not find(key), "Disabled provider returned candidates")
            part = metadata(key)["Part"][0]
            check(
                len(read(rex + part["key"], headers={**h, "Range": "bytes=0-31"}))
                == 32,
                "Original media unavailable",
            )
        check(read(rex + track, headers=h) == body, "Previously selected track lost")
        return evidence
