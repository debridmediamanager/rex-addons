"""Run one or more independent native and rex compatibility suites."""

import argparse
import json
import os
import signal
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError

import bridge
import silo_runner
import stremio
import worker
from servers import Server

import native

SUITES = (
    "jellyfin",
    "emby",
    "stremio",
    "silo",
    "silo-ebook",
    "rex-jellyfin",
    "rex-emby",
    "platforms",
    "platforms-public",
    "platforms-silo",
    "platforms-sandbox",
    "rex-stremio",
    "rex-live",
    "rex-engines",
)


class Report:
    def __init__(self):
        self.rows = []

    def case(self, name, fn, *args):
        start = time.monotonic()
        row = {"case": name}
        if name.endswith((".setup", ".cleanup", ".build")):
            row["scope"] = "infrastructure"
        elif name == "rex.stremio-held":
            row["scope"] = "known limitation"
        elif name.startswith("rex."):
            row["scope"] = "rex integration"
        elif name == "silo.sdk-callback":
            row["scope"] = "SDK example"
        else:
            row["scope"] = "native addon"
        try:
            result = fn(*args)
            row.update(status="pass", evidence=result)
        except Exception as error:  # noqa: BLE001 - record each case and continue
            # Avoid leaking command arguments, auth headers or server responses.
            detail = type(error).__name__
            if isinstance(
                error,
                (AssertionError, TimeoutError, HTTPError, KeyError, FileNotFoundError),
            ):
                detail += " " + str(error)
            if isinstance(error, subprocess.CalledProcessError):
                detail += f" {error.cmd[0]} exited {error.returncode}"
                if error.stdout and name.startswith("silo."):
                    detail += " " + error.stdout[:800]
            row.update(status="fail", error=detail)
            result = None
        row["seconds"] = round(time.monotonic() - start, 2)
        print(
            row["status"].upper(),
            name,
            "(" + row["scope"] + ")",
            row.get("error", ""),
            flush=True,
        )
        self.rows.append(row)
        return result

    def blocked(self, names, cause):
        for name in names:
            self.rows.append({"case": name, "status": "blocked", "dependency": cause})
            print("BLOCKED", name, cause, flush=True)


def media(report, root, cache, platform, cases):
    server = None

    def start():
        nonlocal server
        directory = root / platform
        directory.mkdir()
        server = Server(directory, cache, emby=platform == "emby")
        server.start()
        return {
            "server": server.api("/System/Info")["Version"],
            "plugins": native.plugins(server),
        }

    setup = platform + ".setup"
    try:
        if report.case(setup, start):
            for name, fn in cases.items():
                report.case(name, fn, server)
        else:
            report.blocked(cases, setup)
    finally:
        if server:
            report.case(platform + ".cleanup", server.close)


def run(report, root, cache, suites):
    case = report.case
    jelly = {}
    if "jellyfin" in suites:
        jelly.update(
            {
                "jellyfin.segments": native.segments,
                "jellyfin.subtitle": native.extract,
                "jellyfin.reports": native.reports,
            }
        )
    if "rex-jellyfin" in suites:
        jelly["rex.jellyfin-playback"] = lambda server: bridge.media(
            root / "rex-jellyfin", server
        )
    if "platforms" in suites:
        jelly["rex.jellyfin-plugin-api"] = lambda server: worker.jellyfin(
            root / "jf-api", server
        )
    if jelly:
        media(report, root, cache, "jellyfin", jelly)
    emby = {}
    if "emby" in suites:
        emby.update({"emby.nfo": native.nfo, "emby.playback-history": native.playback})
    if "rex-emby" in suites:
        emby["rex.emby-playback"] = lambda server: bridge.media(
            root / "rex-emby", server
        )
    if "platforms" in suites:
        emby["rex.playback-events"] = lambda server: worker.timeline(
            root / "activity", server
        )
        emby["rex.scanner-copy"] = lambda server: worker.scanner(
            root / "scanner", server, cache
        )
    if "extensions" in suites:
        import tracks

        case("rex.stremio-tracks", tracks.tracks, root / "tracks")
        emby["rex.journal"] = lambda server: worker.timeline(
            root / "journal", server, journal=True
        )
        emby["rex.scanner-markers"] = lambda server: worker.scanner(
            root / "markers", server, cache, extensions=True
        )
    if emby:
        media(report, root, cache, "emby", emby)
    if "stremio" in suites:
        case("stremio.discovery", stremio.discover)
        case("stremio.movie-search", stremio.movie)
        case("stremio.episodes", stremio.series)
        case("stremio.subtitles", stremio.subtitles)
    if {"stremio", "rex-stremio"} & suites:
        movies = case("stremio.torrent-descriptors", stremio.torrents)
        if "rex-stremio" in suites:
            if movies:
                case(
                    "rex.stremio-held",
                    bridge.stremio,
                    root / "rex-stremio",
                    stremio.PUBLIC + "manifest.json",
                    movies["ids"],
                )
            else:
                report.blocked(["rex.stremio-held"], "stremio.torrent-descriptors")
    if "catalogs" in suites:
        import runtime

        case("rex.silo-catalogs", runtime.catalogs, root / "catalogs", cache)
    if "managed" in suites:
        import runtime

        case("rex.managed", runtime.managed, root / "managed", cache)
    if "archives" in suites:
        import runtime

        case("rex.archives", runtime.archives, root / "archives", cache)
    if "stream-server" in suites:
        import runtime

        case("rex.stream-server", runtime.stream_server, root / "stream-server", cache)
    if "rust-engine" in suites:
        import runtime

        case("rex.rust-engine", runtime.exercise, root / "rust", cache)
    if "rex-engines" in suites:
        case("rex.stremio-engines", bridge.engines, root / "engines")
    if "rex-live" in suites:
        case("rex.stremio-live-tv", bridge.live_tv, root / "rex-live")
    go = {}
    if "silo" in suites:
        go.update(
            {
                "silo.history": ("autoscan-arr", "TestAutoscan"),
                "silo.sdk-callback": ("hello", "TestCallback"),
            }
        )
    if "silo-ebook" in suites:
        go["silo.ebook-search"] = ("metadata-ebook", "TestEbook")
    if "platforms-public" in suites:
        case("rex.stremio-resources", worker.public, root / "public")
    sandbox = "platforms-sandbox" in suites
    if go or "platforms-silo" in suites or sandbox:
        if case("silo.build", silo_runner.prepare, root / "silo", cache):
            if sandbox:
                case(
                    "rex.silo-sandbox", worker.sandbox, root / "sandbox", root / "silo"
                )
            for name, args in go.items():
                case(name, silo_runner.exercise, root / "silo", cache, *args)
            if "platforms-silo" in suites:
                case(
                    "rex.silo-scan-callback",
                    worker.silo,
                    root / "scan",
                    root / "silo",
                    cache,
                )
                case(
                    "rex.silo-ebook", worker.ebook, root / "book", root / "silo", cache
                )
        else:
            report.blocked(go, "silo.build")
            if sandbox:
                report.blocked(["rex.silo-sandbox"], "silo.build")
            if "platforms-silo" in suites:
                report.blocked(
                    ["rex.silo-scan-callback", "rex.silo-ebook"], "silo.build"
                )


def interrupt(*_):
    raise KeyboardInterrupt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--suite",
        choices=(
            *SUITES,
            "extensions",
            "rust-engine",
            "catalogs",
            "archives",
            "managed",
            "stream-server",
        ),
        action="append",
        help="Repeat to combine suites. Catalog and engine tests require separate prerequisites.",
    )
    parser.add_argument(
        "--cache", type=Path, default=Path.home() / ".cache/rex-addon-tests"
    )
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    suites = set(args.suite or SUITES)
    if not args.suite and os.environ.get("STREMIO_RUNTIME_BIN"):
        suites.add("rust-engine")
    signal.signal(signal.SIGTERM, interrupt)
    report = Report()
    started = datetime.now(timezone.utc).isoformat()
    with TemporaryDirectory(prefix="rex-addon-tests-") as work:
        run(report, Path(work).resolve(), args.cache.resolve(), suites)
    passed = sum(r["status"] == "pass" for r in report.rows)
    if args.report:
        args.report.write_text(
            json.dumps(
                {"started": started, "suites": sorted(suites), "results": report.rows},
                indent=2,
            )
            + "\n"
        )
    print(f"{passed}/{len(report.rows)} passed including setup and cleanup")
    return int(passed != len(report.rows))


if __name__ == "__main__":
    sys.exit(main())
