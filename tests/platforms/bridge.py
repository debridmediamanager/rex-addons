"""Only these cases make assertions against rex itself."""

import json
import os
import secrets
import shutil
import socket
import subprocess
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlencode
from xml.etree import ElementTree

from support import check, command, eventually, read, verify_range


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return str(sock.getsockname()[1])


@contextmanager
def process(root, binary, *args, api_token=None, live=False):
    env = {k: os.environ[k] for k in ("PATH", "LANG") if k in os.environ}
    env.update(
        HOME=str(root),
        REX_DIRECT_URL="off",
        REX_PLEXTV_URL="http://127.0.0.1:9",
        REX_TRANSCODER=shutil.which("ffmpeg") if live else "off",
        REX_ARTWORK_ANALYSIS="off",
    )
    if api_token:
        env["REX_ADDONS_TOKEN"] = api_token
    with (root / (binary + ".log")).open("wb") as log:
        proc = subprocess.Popen(
            [Path(os.environ[binary]).resolve(), *args],
            cwd=root,
            env=env,
            stdout=log,
            stderr=log,
        )

        def running():
            check(proc.poll() is None, binary + " exited early")

        try:
            yield running
        finally:
            proc.terminate()
            try:
                proc.wait(5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


@contextmanager
def synced(root, addon, config):
    dest = root / "bundled" / addon
    shutil.copytree(
        Path(__file__).resolve().parents[2] / "community/addons" / addon, dest
    )
    version = json.loads((dest / "manifest.json").read_text())["version"]
    settings = root / "data/addons" / addon
    settings.mkdir(parents=True)
    (settings / "config.json").write_text(json.dumps(config))
    token = secrets.token_hex(16)
    tcp = port()
    rex = "http://127.0.0.1:" + tcp
    with process(
        root,
        "REX_BIN",
        "--port",
        tcp,
        "--host",
        "127.0.0.1",
        "--catalog",
        root / "rex.db",
        "--no-state",
        "--gdm",
        "off",
        "--token",
        token,
        live=addon == "iptv",
    ) as alive:
        eventually(lambda: alive() or read(rex + "/identity"))
        listen = "127.0.0.1:" + port()
        api = "http://" + listen + "/api"
        api_token = secrets.token_hex(16)
        with process(
            root,
            "REX_ADDONS_BIN",
            "--listen",
            listen,
            "--rex",
            rex,
            "--data",
            root / "data",
            "--ffprobe",
            shutil.which("ffprobe"),
            "--bundled",
            root / "bundled",
            api_token=api_token,
        ) as host:

            def feed():
                alive()
                host()
                state = json.loads(
                    read(
                        api + "/status",
                        headers={"Authorization": "Bearer " + api_token},
                    )
                )["addons"]
                if not state:
                    return None
                check(state[0]["state"] != "error", addon + " sync failed")
                if state[0].get("last_sync"):
                    if state[0]["held"]:
                        check(state[0]["items"] == 0, "Mixed held and playable titles")
                        return [], json.loads((settings / "held.json").read_text())
                    items = json.loads(
                        read(rex + "/rex/feed/addon-" + addon + "/items")
                    )["items"]
                    return [i for i in items if not i.get("deleted")], []

            items, held = eventually(feed, 90)
            yield rex, {"X-Plex-Token": token}, items, held, version


def jellyfin(root, server):
    config = {"server": server.url, "token": server.token, "libraries": ["Lab"]}
    with synced(root, "jellyfin", config) as (rex, headers, items, held, version):
        check(
            not held and len(items) == 1 and server.item["Id"] in items[0]["id"],
            "Jellyfin ID lost in feed",
        )
        key = str(items[0]["ratingKey"])
        metadata = ElementTree.fromstring(
            read(rex + "/library/metadata/" + key, headers=headers)
        )
        check(metadata.find(".//Video").get("title") == "Orbit", "rex title mismatch")
        url = rex + metadata.find(".//Part").attrib["key"]
        verify_range(url, headers, server.film, 0)
        verify_range(url, headers, server.film, server.film.stat().st_size - 2048)
        copy = root / "played.mkv"
        copy.write_bytes(read(url, headers=headers))
        check(copy.read_bytes() == server.film.read_bytes(), "Full movie differs")
        command(
            "ffmpeg",
            "-v",
            "error",
            "-xerror",
            "-i",
            copy,
            "-map",
            "0:v:0",
            "-map",
            "0:a:0",
            "-f",
            "null",
            "-",
        )
        return {"addon": version, "ranges": 2, "decoded_bytes": copy.stat().st_size}


def stremio(root, manifest, ids):
    with synced(
        root,
        "stremio",
        {"addons": [manifest], "catalogs": ["movie/publicdomainmovies"], "limit": 2},
    ) as (_, _, items, held, version):
        check(
            not items
            and len(held) == 2
            and {i.split("-")[-1] for i in held} == set(ids),
            "Expected both torrent-only titles to be held",
        )
        return {"addon": version, "held_torrent_ids": ids, "playable": 0}


def live_tv(root):
    config = {
        "live_addons": ["https://dearbulut.github.io/iptv/stremio/manifest.json"],
        "live_catalogs": ["nexus-live"],
        "group": "Public",
        "live_search": "24 Horas",
        "count": 1,
    }
    with synced(root, "iptv", config) as (rex, h, items, held, version):
        check(len(items) == 1 and not held, "Expected one playable TV channel")
        h.update(
            {
                "X-Plex-Client-Identifier": "addonlab",
                "X-Plex-Platform": "Chrome",
                "X-Plex-Product": "Plex Web",
                "X-Plex-Playback-Session-Id": "rexaddontest",
            }
        )
        tune = read(
            rex + "/livetv/dvrs/2/channels/500/tune?X-Plex-Session-Identifier=addonlab",
            b"",
            h,
        )
        video = ElementTree.fromstring(tune).find(".//Video")
        station = video.find("Media").get("channelCallSign")
        check(station == "24 Horas", "Wrong station")
        query = urlencode(
            {
                "path": video.attrib["key"],
                "session": "rexaddontest",
                "protocol": "hls",
                "directPlay": 0,
                "directStream": 1,
                "mediaIndex": 0,
                "partIndex": 0,
                "live": 1,
            }
        )
        base = rex + "/video/:/transcode/universal/"
        master = read(base + "start.m3u8?" + query, headers=h)
        playlist = "session/rexaddontest/base/index.m3u8"
        check(playlist.encode() in master, "Missing HLS session")

        def segments():
            index = read(base + playlist, headers=h)
            check(
                b"#EXTM3U" in index and b"#EXT-X-ENDLIST" not in index,
                "Expected live HLS",
            )
            names = [
                line.split("?")[0]
                for line in index.decode().splitlines()
                if line and not line.startswith("#")
            ]
            if len(names) >= 2:
                return names[:2]

        names = eventually(segments, 45)
        check(len(set(names)) == 2, "Repeated segment")
        movie = root / "live.ts"
        with movie.open("wb") as file:
            for name in names:
                file.write(read(base + "session/rexaddontest/base/" + name, headers=h))
        result = command(
            "ffprobe",
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "json",
            movie,
        )
        frames = int(json.loads(result)["streams"][0]["nb_read_frames"])
        check(frames > 30, "Live segments did not decode")
        return {
            "addon": version,
            "station": station,
            "segments": len(names),
            "decoded_frames": frames,
        }
