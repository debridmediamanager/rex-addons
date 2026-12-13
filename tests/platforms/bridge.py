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
def process(root, binary, *args, api_token=None, live=False, socket_path=None):
    env = {k: os.environ[k] for k in ("PATH", "LANG") if k in os.environ}
    env.update(
        HOME=str(root),
        REX_DIRECT_URL="off",
        REX_PLEXTV_URL="http://127.0.0.1:9",
        REX_TRANSCODER=shutil.which("ffmpeg") if live else "off",
        REX_ARTWORK_ANALYSIS="off",
    )
    if binary == "REX_BIN" and (root / "grants.json").is_file():
        env["REX_EXTENSION_GRANTS"] = str(root / "grants.json")
    if socket_path:
        env["REX_PLATFORMS_SOCKET"] = str(socket_path)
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
def synced(root, addon, config, worker=False):
    dest = root / "bundled" / addon
    repo = Path(__file__).resolve().parents[2]
    base = repo if addon == "emby" else repo / "community"
    shutil.copytree(base / "addons" / addon, dest)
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
            socket_path=root / "platforms/worker.sock" if worker else None,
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
                    ).get("items", [])
                    return [i for i in items if not i.get("deleted")], []

            items, held = eventually(feed, 90)
            info = rex, {"X-Plex-Token": token}, items, held, version
            yield (*info, api, api_token) if worker else info


def media(root, server):
    addon = "emby" if server.emby else "jellyfin"
    config = {"server": server.url, "token": server.token, "libraries": ["Lab"]}
    with synced(root, addon, config) as (rex, headers, items, held, version):
        check(
            not held
            and len(items) == 1
            and items[0]["id"].split(":")[1] == server.item["Id"],
            "Source ID lost in feed",
        )
        key = str(items[0]["ratingKey"])
        metadata = ElementTree.fromstring(
            read(rex + "/library/metadata/" + key, headers=headers)
        )
        check(
            metadata.find(".//Video").get("title") == server.item["Name"],
            "rex title mismatch",
        )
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


def engines(root):
    from support import make_film

    root.mkdir()
    film = make_film(root / "movies")
    name = "addon-lab-" + secrets.token_hex(6)
    image = (
        "python@sha256:f6a589d43c42b9e7f7dc67a12d37132491f362859a5d750607710cc56da3bc72"
    )
    command("docker", "network", "create", "--internal", name)
    try:
        command(
            "docker",
            "run",
            "-d",
            "--name",
            name,
            "--network",
            name,
            "--read-only",
            "--cap-drop=ALL",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "-v",
            f"{film.parent}:/movies:ro",
            "-v",
            f"{Path(__file__).with_name('engine.py').resolve()}:/engine.py:ro",
            image,
            "python",
            "-B",
            "/engine.py",
            timeout=240,
        )
        try:
            ip = command(
                "docker",
                "inspect",
                "-f",
                "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
                name,
            )
            base = f"http://{ip}:8080"
            eventually(lambda: read(base + "/manifest.json"))
            config = {
                "addons": [base + "/manifest.json"],
                "streaming_server": base,
                "resolver": base + "/resolve",
                "filters": ["movie/picks search=Test Film"],
                "pages": 2,
                "limit": 2,
            }
            with synced(root / "stack", "stremio", config) as (
                rex,
                h,
                items,
                held,
                version,
            ):
                check(not held and len(items) == 2, "Expected both delegated streams")
                for i in items:
                    xml = ElementTree.fromstring(
                        read(
                            rex + "/library/metadata/" + str(i["ratingKey"]), headers=h
                        )
                    )
                    url = rex + xml.find(".//Part").get("key")
                    verify_range(url, h, film, 0)
                    verify_range(url, h, film, film.stat().st_size - 2048)
                return {"addon": version, "delegated": len(items), "ranges": 4}
        finally:
            command("docker", "rm", "-fv", name)
    finally:
        command("docker", "network", "rm", name)
