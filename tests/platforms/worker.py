"""Cross the authenticated rex-addons API and the real platform worker."""

import hashlib
import json
import os
import secrets
import sqlite3
import time
from contextlib import ExitStack, closing, contextmanager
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


def timeline(root, server, journal=False):
    if journal:
        secret = secrets.token_hex(32)
        grant(root, [], secret, ["events"])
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

        if journal:
            data = json.loads(
                read(
                    rex + "/library/metadata/" + key,
                    headers={**h, "Accept": "application/json"},
                )
            )
            section = str(data["MediaContainer"]["Metadata"][0]["librarySectionID"])
            grant(root, [section], secret, ["events"])
            for link in links.values():
                link["watch"]["journalToken"] = secret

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

        def start():
            return worker(root, api, links, {"url": rex, "token": h["X-Plex-Token"]})

        before = len(history())
        with ExitStack() as stack:
            stack.enter_context(start())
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
                if journal and n == 2:
                    stack.close()
                    for value in ("paused", "playing", "stopped"):
                        beat(value, 5300)
                    stack.enter_context(start())
                elif not journal or n < 2:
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

            if journal:
                for n, action in enumerate(["watched", "unwatched"]):
                    read(
                        rex
                        + "/:/"
                        + ("scrobble" if n == 0 else "unscrobble")
                        + "?key="
                        + key
                        + "&identifier=com.plexapp.plugins.library",
                        headers=h,
                    )
                    eventually(lambda n=n: len(events) > 7 + n, 6)
                    check(
                        events[7 + n][0] == "library"
                        and events[7 + n][3]["action"] == [action],
                        "Missing explicit watched action",
                    )

            def saved():
                rows = history()[before:]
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
                "library_events": 4 if journal else 2,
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
            # The scan fixture listens on host loopback: legacy direct execution.
            trusted=True,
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
        "trusted": True,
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


def sandbox(root, binaries):
    """Run the probe plugin sandboxed and directly, and compare what it reaches."""
    import socket
    import subprocess

    from rex_native import SILO_IMAGE
    from support import command

    try:
        command("docker", "image", "inspect", "--format", "{{.Id}}", SILO_IMAGE)
    except subprocess.CalledProcessError:
        command("docker", "pull", SILO_IMAGE, timeout=600)
    root.mkdir(exist_ok=True)
    data = root / "platforms"
    probe = binaries / "probe"
    digest = hashlib.sha256(probe.read_bytes()).hexdigest()
    listener = socket.create_server(("0.0.0.0", 0))
    port = listener.getsockname()[1]
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect(("192.0.2.1", 9))  # selects the LAN address, sends nothing
        lan = s.getsockname()[0]
    dial = [f"127.0.0.1:{port}", f"{lan}:{port}"]
    secret = data / "run-neighbor" / "secret"
    hidden = (root / "worker.json", data, data / "worker.sock", secret, probe)
    paths = [str(p) for p in (*hidden, data / "neighbor.json", data / ".state-key")]
    configure = {
        "config": [
            {"key": "paths", "value": {"items": paths}},
            {"key": "dial", "value": {"items": dial}},
        ]
    }

    def entry(**extra):
        return {
            "kind": "silo",
            "binary": str(probe),
            "sha256": digest,
            "plugin": "rex.test.sandbox-probe",
            "version": "0.1.0",
            "allow": ["manifest", "ScheduledTask.Run", "events", "restart"],
            "callbacks": ["PublishEvent"],
            "configure": configure,
            **extra,
        }

    isolated = {"image": SILO_IMAGE}
    installs = {
        "probe": entry(sandbox=isolated),
        "neighbor": entry(sandbox=isolated),
        "direct": entry(trusted=True),
        "tampered": entry(sandbox=isolated, sha256="0" * 64),
        "unpulled": entry(sandbox={"image": "sha256:" + "0" * 64}),
    }

    def container(id):
        tag = hashlib.sha256(f"{data}\0{id}".encode()).hexdigest()
        return "rex-silo-" + tag[:16]

    def inspect(id):
        try:
            return json.loads(command("docker", "inspect", container(id)))[0]
        except subprocess.CalledProcessError:
            return None

    def observe(id):
        api.call(id, "ScheduledTask.Run")
        rows = [e["payload"] for e in api.call(id, "events") if e["name"] == "probe"]
        check(rows, "No callback from " + id)
        return rows[-1], len(rows)

    with listener, manager(root) as api, worker(root, api, installs):
        expect_code(502, lambda: api.call("tampered", "manifest"))
        expect_code(502, lambda: api.call("unpulled", "manifest"))
        check(inspect("tampered") is None, "Started a container for a bad digest")
        observe("neighbor")
        secret.write_text("neighbor state")
        seen, _ = observe("probe")
        control, _ = observe("direct")
        # The control proves each probe can detect what the sandbox hides.
        check(
            control["visible"][str(root / "worker.json")]
            and control["visible"][str(secret)]
            and control["reached"][dial[0]]
            and len(control["interfaces"]) > 1,
            "Direct probe cannot see the worker; the comparison proves nothing",
        )
        check(not any(seen["visible"].values()), "Sandbox exposes host paths")
        check(not any(seen["reached"].values()), "Sandbox reached a host port")
        check(seen["interfaces"] == ["lo"], "Sandbox has a network interface")
        check(
            seen["writable"]
            == {
                "/silo/state": True,
                "/silo/sockets": True,
                "/": False,
                "/etc": False,
                "/silo": False,
            },
            "Unexpected writable paths",
        )
        status = seen["status"]
        check(
            seen["home"] == "/silo/state"
            and seen["uid"] == os.getuid()
            and status["NoNewPrivs"] == "1"
            and int(status["CapEff"], 16) == 0
            and int(status["CapBnd"], 16) == 0,
            "Sandbox privileges",
        )
        check(
            not any(k.startswith(("REX_", "DOCKER_")) for k in seen["env"]),
            "Worker environment leaked",
        )
        info = inspect("probe")
        host = info["HostConfig"]
        mounts = {m["Destination"]: m for m in info["Mounts"]}
        check(
            host["NetworkMode"] == "none"
            and "ALL" in host["CapDrop"]
            and "no-new-privileges" in host["SecurityOpt"]
            and host["ReadonlyRootfs"]
            and not host["Privileged"]
            and info["Config"]["User"] == f"{os.getuid()}:{os.getgid()}"
            and mounts.keys() == {"/silo/plugin", "/silo/state", "/silo/sockets"}
            and all(m["Type"] == "bind" for m in mounts.values())
            and not mounts["/silo/plugin"]["RW"]
            and mounts["/silo/state"]["Source"] == str(data / "run-probe")
            and not any("docker.sock" in m["Source"] for m in mounts.values()),
            "Unexpected container configuration",
        )
        # The broker keeps working across a relaunch of the container.
        first = info["Id"]
        api.call("probe", "restart")
        _, count = observe("probe")
        check(count == 2, "Callback lost across restart")
        check(inspect("probe")["Id"] != first, "Old container kept")
    eventually(lambda: inspect("probe") is None and inspect("neighbor") is None, 20)
    return {
        "interfaces": seen["interfaces"],
        "hidden_paths": len(seen["visible"]),
        "blocked_ports": len(dial),
        "cap_eff": status["CapEff"],
    }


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


def grant(root, sections, token, permissions, viewer="1"):
    root.mkdir(exist_ok=True, parents=True)
    file = root / "grants.json"
    entries = {
        "lab": {
            "sections": sections,
            "viewers": [viewer],
            "permissions": permissions,
            "tokenSha256": hashlib.sha256(token.encode()).hexdigest(),
        }
    }
    temp = root / "grants.new"
    temp.write_text(json.dumps(entries))
    temp.chmod(0o600)
    temp.replace(file)


def scanner(root, server, cache, extensions=False):
    from servers import Server

    import native

    if extensions:
        secret = secrets.token_hex(32)
        grant(root, ["999"], secret, ["media", "markers"])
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
        if extensions:
            grant(root, [str(library)], secret, ["media", "markers"])
            link.update(
                markers={"jellyfin": "scanner", "mount": "/media/Lab", "token": secret}
            )
            link["allow"] += ["importMarkers", "withdrawMarkers"]
        links = {
            "movies": link,
            "full": {**link, "quotaBytes": 1},
            "denied": {**link, "libraries": ["99999"]},
        }
        with ExitStack() as stack:
            auth = {"url": rex, "token": h["X-Plex-Token"]}
            stack.enter_context(worker(root, api, links, auth))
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
            scanner = Server(
                root / "scanner",
                cache,
                film=path,
                library=path.parent.parent if extensions else None,
            )
            try:
                scanner.start()
                native.plugins(scanner)
                segments = native.segments(scanner)
                result = native.extract(scanner)
                if extensions:

                    def markers():
                        response = json.loads(
                            read(
                                rex
                                + "/library/metadata/"
                                + key["ratingKey"]
                                + "?includeMarkers=1",
                                headers={**h, "Accept": "application/json"},
                            )
                        )
                        return [
                            (m["type"], m["startTimeOffset"], m["endTimeOffset"])
                            for m in response["MediaContainer"]["Metadata"][0].get(
                                "Marker", []
                            )
                        ]

                    # The restarted worker must match the scan to the original staged revision.
                    before = markers()
                    links["scanner"] = {
                        "kind": "jellyfin",
                        "url": scanner.url,
                        "token": scanner.token,
                        "allow": ["readSegments"],
                    }
                    stack.close()
                    stack.enter_context(worker(root, api, links, auth))
                    payload = {**key, "item": scanner.item["Id"]}
                    check(not before, "Unexpected markers before grant")
                    result = api.call("movies", "importMarkers", **payload)
                    actual = markers()
                    check(
                        ("intro", 0, 3000) in actual
                        and any(
                            t == "credits" and start == 9000 for t, start, _ in actual
                        ),
                        "Wrong projected markers",
                    )
                    api.call("movies", "withdrawMarkers", **key)
                    check(markers() == before, "Failed withdrawal")
                    api.call("movies", "importMarkers", **payload)
                    grant(root, ["99999"], secret, ["media", "markers"])
                    check(markers() == before, "Contribution survived revocation")
                    return {
                        "markers": actual,
                        "published": len(result["markers"]),
                        "withdrawn": True,
                        "revoked": True,
                    }
                return {
                    "bytes": path.stat().st_size,
                    "segments": segments,
                    "cues": result["cues"],
                }
            finally:
                scanner.close()
