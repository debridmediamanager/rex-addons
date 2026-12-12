#!/usr/bin/env python3
"""Exercise the actual helper, QuickJS addon, ffprobe and rex's Plex endpoints on a test host."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
IP = os.environ["LOCAL_FILES_IP"]
REX = "http://127.0.0.1:" + os.getenv("REX_PORT", "32171")
HOST = "http://127.0.0.1:" + os.getenv("HOST_PORT", "32172")
SERVER = IP + ":" + os.getenv("LOCAL_FILES_PORT", "32173")
API = HOST + "/api/addons/local-files"
TOKEN = secrets.token_hex(24)
PLEX = {"X-Plex-Token": secrets.token_hex(24), "Accept": "application/json"}
client = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def request(url, headers=None, method="GET", body=None):
    req = urllib.request.Request(url, headers=headers or {}, method=method,
                                 data=json.dumps(body).encode() if body is not None else None)
    with client.open(req, timeout=15) as response:
        return response.read()


def plex(path):
    return json.loads(request(REX + path, PLEX))["MediaContainer"]


def wait(check):
    for _ in range(240):
        try:
            if value := check():
                return value
        except urllib.error.URLError:
            pass
        time.sleep(0.25)
    raise AssertionError("timed out waiting for " + check.__name__)


def synced(error=False):
    def done():
        status = json.loads(request(API))
        if status["state"] == "syncing":
            return False
        if error:
            assert "mounts" in status["error"], status["error"]
        else:
            assert status["state"] == "idle" and status["last_sync"], status["error"]
            assert status["held"] == 0, status["held"]
        return status
    return wait(done)


def start(stack, *args, **env):
    process = subprocess.Popen(args, env={**os.environ, **env})
    stack.callback(process.wait)
    stack.callback(process.terminate)
    return process


def verify_part(item, original):
    part = item["Media"][0]["Part"][0]
    url = REX + part["key"]
    assert request(url, {**PLEX, "Range": "bytes=87-302"}) == original.read_bytes()[87:303]
    data = request(url, PLEX)
    assert data == original.read_bytes()
    subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", "pipe:0", "-f", "null", "-"],
                   input=data, check=True)


def run(work, stack):
    movies = work / "movies"
    shows = work / "shows"
    movies.mkdir()
    season = shows / "The Example" / "Season 02"
    season.mkdir(parents=True)
    film = movies / "Amélie & Co #1 (2001).1080p.mp4"
    episode = season / "S02E03-E04 - The Visit.mp4"
    clip = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=24"]
    subprocess.run(clip + ["-t", "2", "-c:v", "mpeg4", "-movflags", "+faststart", str(film)], check=True)
    shutil.copyfile(film, episode)
    shutil.copyfile(film, shows / "unnumbered.mp4")
    shutil.copyfile(film, shows / "The.Example.2x05.Return.mp4")
    poster = movies / "poster.jpg"
    subprocess.run(clip + ["-frames:v", "1", "-threads", "1", str(poster)], check=True)

    bundle = work / "bundle"
    shutil.copytree(ROOT / "addons/local-files", bundle / "local-files")
    start(stack, os.environ["LOCAL_FILES_BIN"], "-listen", SERVER, "-movies", movies,
          "-shows", shows, REX_LOCAL_TOKEN=TOKEN)
    auth = {"Authorization": "Bearer " + TOKEN}
    listing = json.loads(wait(lambda: request("http://" + SERVER + "/v1/list", auth)))
    assert len(listing["files"]) == 4
    start(stack, os.environ["REX_BIN"], "--port", REX.split(":")[-1], "--catalog", work / "rex.db",
          "--no-state", "--gdm", "off", "--token", PLEX["X-Plex-Token"],
          REX_DIRECT_URL="off", REX_PLEXTV_URL="http://127.0.0.1:9", REX_TRANSCODER="off",
          REX_ARTWORK_ANALYSIS="off")
    wait(lambda: request(REX + "/identity"))
    start(stack, os.environ["REX_ADDONS_BIN"], "--listen", HOST.split("//")[1], "--rex", REX,
          "--data", work / "data", "--bundled", bundle, "--ffprobe", shutil.which("ffprobe"))
    wait(lambda: request(API))
    saved = request(API + "/config", method="PUT", body={"server": SERVER, "token": TOKEN})
    assert TOKEN.encode() not in saved
    status = synced()
    assert status["items"] == 3 and status["warnings"]["count"] == 1, status["warnings"]
    assert TOKEN.encode() not in request(API + "/log")
    sections = {s["title"]: s["key"] for s in plex("/library/sections")["Directory"]}

    def titles(section):
        return plex("/library/sections/" + sections[section] + "/all")["Metadata"]

    movie, = titles("Local Movies")
    assert movie["title"] == "Amélie & Co #1" and movie["year"] == 2001, movie["title"]
    show, = titles("Local TV Shows")
    assert show["title"] == "The Example", show["title"]
    leaves = plex("/library/metadata/" + show["ratingKey"] + "/allLeaves")["Metadata"]
    episodes = {(e["parentIndex"], e["index"]): e for e in leaves}
    assert sorted(episodes) == [(2, 3), (2, 5)], sorted(episodes)
    assert episodes[2, 3]["title"] == "The Visit", episodes[2, 3]["title"]
    verify_part(movie, film)
    verify_part(episodes[2, 3], episode)
    art = next(row["poster"] for row in listing["files"] if row["mode"] == "movies")
    assert request(HOST + "/bytes/local-files/.artwork/" + art) == poster.read_bytes()
    print("PASS libraries, titles, season, episodes, warnings, artwork, seeking and decoded playback")

    movies.rename(work / "offline")
    request(API + "/sync", method="POST")
    synced(error=True)
    assert titles("Local Movies")[0]["ratingKey"] == movie["ratingKey"]
    verify_part(episodes[2, 3], episode)
    (work / "offline").rename(movies)
    (shows / "The.Example.2x05.Return.mp4").unlink()
    shutil.copyfile(film, movies / "Second.mp4")
    request(API + "/sync", method="POST")
    assert synced()["items"] == 3
    assert {m["title"] for m in titles("Local Movies")} == {"Amélie & Co #1", "Second"}
    leaves = plex("/library/metadata/" + show["ratingKey"] + "/allLeaves")["Metadata"]
    assert [e["index"] for e in leaves if not e.get("deletedAt")] == [3]
    assert film.exists()
    print("PASS disconnected drive keeps catalog, recovery, additions and removals")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as processes:
        run(Path(tmp), processes)
