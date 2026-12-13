"""Cross the authenticated rex-addons API and the real platform worker."""

import hashlib
import json
import secrets
import sqlite3
import time
from contextlib import closing, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from urllib.error import HTTPError
from urllib.parse import parse_qs, unquote, urlencode

import bridge
import silo_runner
import stremio
from support import check, eventually, read


class API:
    def __init__(self, url, token):
        self.base = url + "/platforms"
        self.headers = {"Authorization": "Bearer " + token}

    def listing(self):
        return json.loads(read(self.base, headers=self.headers))

    def call(self, installation, op, **args):
        return json.loads(
            read(
                self.base + "/" + installation,
                {"op": op, "args": args},
                self.headers,
                timeout=60,
            )
        )


@contextmanager
def worker(root, api, installs, rex=None):
    config = root / "worker.json"
    config.write_text(json.dumps({"installations": installs, "rex": rex or {}}))
    config.chmod(0o600)
    with bridge.process(
        root, "REX_PLATFORMS_BIN", "-config", config, "-data", root / "platforms"
    ) as alive:
        summary = eventually(lambda: alive() or api.listing(), 10)
        check(
            set(installs) == {x["id"] for x in summary["installations"]},
            "Wrong worker directory",
        )
        check(
            "MetadataProvider.Search" in summary["siloMethods"], "Missing SDK methods"
        )
        yield


@contextmanager
def receiver():
    captured = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path == "/manifest.json":
                value = {
                    "id": "local.events",
                    "resources": ["player", "library"],
                    "types": ["movie", "series"],
                }
            elif self.path.startswith("/api/v3/history?"):
                value = {
                    "page": 1,
                    "pageSize": 200,
                    "totalRecords": 1,
                    "records": [
                        {
                            "id": 11,
                            "date": date,
                            "eventType": "downloadFolderImported",
                            "data": {"importedPath": "/films/Orbit.mkv"},
                        }
                    ],
                }
            else:
                op, kind, key, extra = self.path[1:-5].split("/")
                captured.append((op, kind, unquote(key), parse_qs(extra)))
                value = {}
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())

    date = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 60))
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}", captured
        finally:
            server.shutdown()
            thread.join()


def expect_code(code, fn):
    try:
        fn()
    except HTTPError as error:
        if error.code == code:
            return
        raise
    raise AssertionError(f"Expected HTTP {code}")


def timeline(root, server):
    config = {"server": server.url, "token": server.token, "libraries": ["Lab"]}
    with (
        bridge.synced(root, "emby", config, worker=True) as (
            rex,
            h,
            items,
            _,
            _,
            api_url,
            token,
        ),
        receiver() as (sink, events),
    ):
        api = API(api_url, token)
        key = str(items[0]["ratingKey"])
        links = {
            "history": {
                "kind": "emby",
                "url": server.url,
                "token": server.token,
                "allow": [
                    "GET /Plugins",
                    "events",
                    "POST /Sessions/Playing",
                    "POST /Sessions/Playing/Progress",
                    "POST /Sessions/Playing/Stopped",
                ],
                "watch": {"user": "1", "source": "addon-emby"},
                "jobs": [{"op": "GET /Plugins", "seconds": 10}],
            },
            "sink": {
                "kind": "stremio",
                "url": sink + "/manifest.json",
                "allow": ["player", "library", "events"],
                "watch": {
                    "user": "1",
                    "items": {key: {"type": "movie", "id": "orbit"}},
                },
            },
            "other": {
                "kind": "stremio",
                "url": sink + "/manifest.json",
                "allow": ["player", "events"],
                "watch": {
                    "user": "7",
                    "items": {key: {"type": "movie", "id": "hidden"}},
                },
            },
        }

        def history():
            with closing(
                sqlite3.connect(
                    (server.config / "data/playback_reporting.db").as_uri()
                    + "?mode=ro",
                    uri=True,
                )
            ) as conn:
                return conn.execute(
                    "SELECT PlayDuration FROM PlaybackActivity WHERE ClientName='rex-addons' AND ItemId=? AND UserId=?",
                    (server.item["Id"], server.user),
                ).fetchall()

        def beat(state, ms):
            params = urlencode(
                {
                    "ratingKey": key,
                    "key": "/library/metadata/" + key,
                    "state": state,
                    "time": ms,
                    "duration": 12023,
                    "X-Plex-Client-Identifier": "platform-check",
                    "X-Plex-Session-Identifier": "playback-check",
                }
            )
            read(rex + "/:/timeline?" + params, headers=h)

        with worker(root, api, links, {"url": rex, "token": h["X-Plex-Token"]}):
            expect_code(401, lambda: read(api.base))
            expect_code(403, lambda: api.call("history", "GET /Users"))
            check(
                any(
                    x["Name"] == "Playback Reporting"
                    for x in api.call("history", "GET /Plugins")
                ),
                "Emby plugin not accessible",
            )
            time.sleep(1.5)
            check(not events, "A probe caused a playback event")
            for n, (state, ms, action) in enumerate(
                [
                    ("playing", 500, "start"),
                    ("paused", 1000, "pause"),
                    ("paused", 5300, "pause"),
                    ("playing", 5300, "start"),
                    ("stopped", 5300, "stop"),
                ]
            ):
                beat(state, ms)
                eventually(lambda n=n: len(events) > n, 8)
                op, kind, id, params = events[n]
                check(
                    (op, kind, id, params["action"], params["currentTime"])
                    == ("player", "movie", "orbit", [action], [str(ms)]),
                    "Wrong playback event",
                )
            check(
                not api.call("other", "events"), "Playback leaked to a different viewer"
            )
            check(len(events) == 5, "Duplicate playback")
            api.call(
                "sink",
                "library",
                type="series",
                id="show",
                extra={"action": "watched"},
                videoIDs=[f"show:1:{n}" for n in range(101)],
            )
            check(
                [len(e[3]["videoId"][0].split(",")) for e in events[5:]] == [100, 1],
                "Library split",
            )

            def saved():
                rows = history()
                return rows if rows and rows[0][0] > 0 else None

            rows = eventually(saved, 10)
            check(len(rows) == 1, "Duplicate Emby session")
            job = eventually(
                lambda: next(
                    (e for e in api.call("history", "events") if e["name"] == "job"),
                    None,
                ),
                15,
            )
            check(
                job["payload"] == {"index": 0, "success": True},
                "Scheduled plugin call failed",
            )
            return {
                "job": job["payload"],
                "played_seconds": rows[0][0],
                "player_events": 5,
                "library_events": 2,
            }


def jellyfin(root, server):
    cfg = {"server": server.url, "token": server.token, "libraries": ["Lab"]}
    with bridge.synced(root, "jellyfin", cfg, worker=True) as (
        _,
        _,
        _,
        _,
        _,
        url,
        token,
    ):
        api = API(url, token)
        path = "GET /MediaSegments/" + server.item["Id"]
        with worker(
            root,
            api,
            {
                "lab": {
                    "kind": "jellyfin",
                    "url": server.url,
                    "token": server.token,
                    "allow": [
                        "GET /Reports/Items",
                        "GET /ScheduledTasks",
                        "POST /ScheduledTasks/Running/"
                        + next(
                            t["Id"]
                            for t in server.api("/ScheduledTasks")
                            if t.get("Key") == "TaskExtractMediaSegments"
                        ),
                        path,
                    ],
                }
            },
        ):
            tasks = api.call("lab", "GET /ScheduledTasks")
            task = next(t for t in tasks if t.get("Key") == "TaskExtractMediaSegments")
            api.call("lab", "POST /ScheduledTasks/Running/" + task["Id"], body={})
            rows = eventually(lambda: api.call("lab", path)["Items"])
            check({s["Type"] for s in rows} == {"Intro", "Outro"}, "Missing segments")
            report = api.call(
                "lab",
                "GET /Reports/Items",
                query={
                    "ReportView": "ReportData",
                    "DisplayType": "Screen",
                    "IncludeItemTypes": "Movie",
                },
            )
            check(report["Rows"][0]["Id"] == server.item["Id"], "Missing report row")
            return {"segments": len(rows), "rows": len(report["Rows"])}


@contextmanager
def manager(root):
    root.mkdir(exist_ok=True)
    token = secrets.token_hex(18)
    addr = "127.0.0.1:" + bridge.port()
    with bridge.process(
        root,
        "REX_ADDONS_BIN",
        "--listen",
        addr,
        "--rex",
        "http://127.0.0.1:9",
        "--data",
        root / "host",
        api_token=token,
        socket_path=root / "platforms/worker.sock",
    ):
        yield API("http://" + addr + "/api", token)


def silo(root, binaries, cache):
    silo_runner.install(binaries, cache, "autoscan-arr")

    def plugin(name, id, version, allow, **kwargs):
        path = binaries / name
        return dict(
            kind="silo",
            binary=str(path),
            sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
            plugin=id,
            version=version,
            allow=allow,
            **kwargs,
        )

    example = plugin(
        "hello",
        "example.hello-runtime-host",
        "0.1.0",
        ["manifest", "ScheduledTask.Run", "events", "restart"],
        callbacks=["PublishEvent"],
    )
    scan = plugin(
        "autoscan-arr", "silo.autoscan.arr", "0.1.4", ["poll", "ack"], configure={}
    )
    with manager(root) as api, receiver() as (sink, _):
        installs = {
            "example": example,
            "scan": scan,
            "bad": {**example, "sha256": "0" * 64},
        }
        with worker(root, api, installs):
            expect_code(502, lambda: api.call("bad", "manifest"))
            expect_code(403, lambda: api.call("scan", "MetadataProvider.Search"))
            api.call("example", "ScheduledTask.Run")
            api.call("example", "restart")
            api.call("example", "ScheduledTask.Run")
            events = api.call("example", "events")
            check(
                len(events) == 2
                and all(
                    e["name"] == "ping" and e["payload"]["message"] == "hello"
                    for e in events
                ),
                "Callback lost across plugin restart",
            )
            request = {
                "connection": {"baseUrl": sink, "apiKey": "test"},
                "capabilityId": "arr",
                "marker": time.strftime(
                    "%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() - 3600)
                ),
            }
            result = api.call("scan", "poll", key="test", request=request)
            check(
                result["batch"]["sourcePaths"] == ["/films/Orbit.mkv"],
                "Bad scan result",
            )
            ack = {
                "key": "test",
                "marker": result["batch"]["nextMarker"],
                "version": result["version"],
            }
            api.call("scan", "ack", **ack)
            expect_code(409, lambda: api.call("scan", "ack", **ack))
        with worker(root, api, installs):
            replay = api.call("scan", "poll", key="test", request=request)
            check(
                not replay["batch"].get("sourcePaths") and replay["version"] == 1,
                "Cursor did not survive worker restart",
            )
            check(len(api.call("example", "events")) == 2, "Lost callback history")
        return {"callbacks": len(events), "cursor_version": replay["version"]}


def ebook(root, binaries, cache):
    silo_runner.install(binaries, cache, "metadata-ebook")
    path = binaries / "metadata-ebook"
    book = {
        "kind": "silo",
        "binary": str(path),
        "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        "plugin": "silo.ebook-metadata",
        "version": "0.1.5",
        "allow": ["MetadataProvider.Search", "MetadataProvider.GetMetadata"],
        "configure": {
            "config": [{"key": "enabled_sources", "value": {"value": "openlibrary"}}]
        },
    }
    with manager(root) as api, worker(root, api, {"book": book}):
        rows = api.call(
            "book",
            "MetadataProvider.Search",
            query="Pride and Prejudice",
            itemType="ebook",
        )["results"]
        match = next(b for b in rows if b["title"] == "Pride and Prejudice")
        item = api.call(
            "book",
            "MetadataProvider.GetMetadata",
            providerId=match["providerId"],
            providerIds=match["providerIds"],
            itemType="ebook",
        )["item"]
        check(item["providerId"] == match["providerId"], "Edition changed")
        return {"edition": item["providerId"]}


def public(root):
    cfg = {
        id: {"kind": "stremio", "url": url + "manifest.json", "allow": allow}
        for id, url, allow in [
            (
                "cine",
                stremio.CINEMETA,
                ["catalog", "meta", "addon_catalog", "manifest"],
            ),
            ("subs", stremio.SUBS, ["subtitles"]),
            ("public", stremio.PUBLIC, ["catalog", "stream"]),
        ]
    }
    with manager(root) as api, worker(root, api, cfg):
        api.call("cine", "manifest")
        listings = api.call("cine", "addon_catalog", type="all", id="official")[
            "addons"
        ]
        hits = api.call(
            "cine",
            "catalog",
            type="movie",
            id="top",
            extra={"search": "His Girl Friday"},
        )["metas"]
        film = next(m["id"] for m in hits if m["id"] == "tt0032599")
        detail = api.call("cine", "meta", type="movie", id=film)["meta"]
        check(
            "Cary Grant" in detail["cast"] and len(listings) > 1,
            "Missing Cinemeta results",
        )
        tracks = api.call("subs", "subtitles", type="movie", id=film)["subtitles"]
        check(any(t["lang"] == "eng" for t in tracks), "No English subtitles")
        movies = api.call("public", "catalog", type="movie", id="publicdomainmovies")[
            "metas"
        ]
        stream = api.call("public", "stream", type="movie", id=movies[0]["id"])[
            "streams"
        ][0]
        check(
            len(stream["infoHash"]) == 40 and "fileIdx" in stream,
            "Missing torrent descriptor",
        )
        return {"search": film, "addons": len(listings), "tracks": len(tracks)}


def scanner(root, server, cache):
    from servers import Server

    import native

    config = {"server": server.url, "token": server.token, "libraries": ["Lab"]}
    with bridge.synced(root, "emby", config, worker=True) as (
        rex,
        h,
        items,
        _,
        _,
        url,
        token,
    ):
        api = API(url, token)
        sections = json.loads(
            read(rex + "/library/sections", headers={**h, "Accept": "application/json"})
        )
        library = next(
            x["key"]
            for x in sections["MediaContainer"]["Directory"]
            if x["title"] == "Emby Movies"
        )
        link = {
            "kind": "projection",
            "allow": ["list", "stage", "status", "events"],
            "libraries": [library],
            "quotaBytes": 3_000_000,
        }
        links = {
            "movies": link,
            "full": {**link, "quotaBytes": 1},
            "denied": {**link, "libraries": ["99999"]},
        }
        with worker(root, api, links, {"url": rex, "token": h["X-Plex-Token"]}):
            files = api.call("movies", "list", query="Orbit")["files"]
            check(
                len(files) == 1 and files[0]["ratingKey"] == str(items[0]["ratingKey"]),
                "Rex part missing",
            )
            file = files[0]
            key = {"ratingKey": file["ratingKey"], "part": file["part"]}
            expect_code(403, lambda: api.call("denied", "stage", **key))
            expect_code(403, lambda: api.call("full", "stage", **key))
            api.call("movies", "stage", **key)

            def done():
                state = api.call("movies", "status")["state"]
                return state if state != "copying" else None

            check(eventually(done) == "ready", "Scanner copy failed")
            expect_code(409, lambda: api.call("movies", "stage", **key))
            path = (
                root
                / "platforms"
                / "media-movies"
                / (file["ratingKey"] + "-" + file["part"])
                / "movie.mkv"
            )
            check(path.read_bytes() == server.film.read_bytes(), "Staged bytes differ")
            check(
                "Orbit from NFO" in path.with_suffix(".nfo").read_text(),
                "Missing NFO title",
            )
            scanner = Server(root / "scanner", cache, film=path)
            try:
                scanner.start()
                native.plugins(scanner)
                segments = native.segments(scanner)
                result = native.extract(scanner)
                return {
                    "bytes": path.stat().st_size,
                    "segments": segments,
                    "cues": result["cues"],
                }
            finally:
                scanner.close()
