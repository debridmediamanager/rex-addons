#!/usr/bin/env python3
"""Exercise the actual helper, QuickJS addon, ffprobe and rex's Plex endpoints on a test host."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
COMPOSE = "--compose" in sys.argv
IP = "10.221.42.2" if COMPOSE else os.environ["LOCAL_FILES_IP"]
REX = "http://127.0.0.1:" + os.getenv("REX_PORT", "32171")
HOST = "http://127.0.0.1:" + os.getenv("HOST_PORT", "32172")
SERVER = IP + ":" + ("32411" if COMPOSE else os.getenv("LOCAL_FILES_PORT", "32173"))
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


def helper(stack, movies, shows):
    if not COMPOSE:
        start(stack, os.environ["LOCAL_FILES_BIN"], "-listen", SERVER, "-movies", movies,
              "-shows", shows, REX_LOCAL_TOKEN=TOKEN)
        return None

    assert os.getuid() != 0, "use a non-root account with Docker access"
    project = "local-test-" + secrets.token_hex(6)
    secret = movies.parent / "secret"
    secret.touch(mode=0o600)
    secret.write_text(TOKEN + "\n")
    env = dict(os.environ, LOCAL_TOKEN_FILE=str(secret), MOVIES_DIR=str(movies), SHOWS_DIR=str(shows),
               MEDIA_UID=str(os.getuid()), MEDIA_GID=str(os.getgid()))

    def compose(*args):
        return subprocess.check_output(["docker", "compose", "-p", project, "-f",
                                        ROOT / "local-files/compose.yaml", *args], env=env)

    stack.callback(compose, "down", "--volumes", "--rmi", "local")
    compose("up", "--detach", "--build")
    cid = compose("ps", "--all", "--quiet", "local-files").decode().strip()
    info, = json.loads(subprocess.check_output(["docker", "inspect", cid]))
    assert TOKEN not in json.dumps(info)
    assert info["HostConfig"]["ReadonlyRootfs"] and not info["HostConfig"]["PortBindings"]
    assert info["Config"]["User"].split(":")[0] == str(os.getuid())
    mounts = {m["Destination"]: m for m in info["Mounts"]}
    assert all(not mounts[path]["RW"] for path in ["/movies", "/shows", "/run/secrets/local_token"])
    return compose


def sidecars(movies, titles):
    # Generate a real Matroska with embedded Spanish. Distinct English and
    # German caption widths let us check which text made it into the pixels.
    film = movies / "Night.mkv"
    neighbor = movies / "Nightfall.mkv"
    embedded = movies.parent / "embedded.srt"
    en = movies / "Night.en.sdh.srt"
    de = movies / "Night.de.forced.srt"
    other = movies / "Nightfall.fr.srt"

    def write(path, text):
        path.write_text(f"1\n00:00:00,000 --> 00:00:11,900\n{text}\n\n", encoding="utf-8")

    write(embedded, "Hola")
    write(en, "Welcome home everyone")
    de.write_text("1\n00:00:05,000 --> 00:00:11,900\nJa\n\n", encoding="utf-8")
    write(other, "Salut")
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=black:s=640x360:r=24:d=12",
                    "-f", "lavfi", "-i", "sine=d=12", "-i", embedded, "-map", "0", "-map", "1",
                    "-map", "2", "-metadata:s:s:0", "language=spa", "-c:s", "srt", "-c:v", "libx264",
                    "-threads", "2", "-preset", "ultrafast", "-g", "24", "-c:a", "aac", film], check=True)
    shutil.copyfile(film, neighbor)

    ass = movies / "Nightfall.ja.ass"
    subprocess.run(["ffmpeg", "-v", "error", "-i", other, "-c:s", "ass", ass], check=True)
    (movies / "Nightfall.nl.vtt").write_text("WEBVTT\n\n", encoding="utf-8")

    def sync():
        request(API + "/sync", method="POST")
        assert synced()["items"] == 5

    sync()
    keys = {m["title"]: m["ratingKey"] for m in titles("Local Movies")}

    def part(title="Night"):
        return plex("/library/metadata/" + keys[title])["Metadata"][0]["Media"][0]["Part"][0]

    def tracks(title="Night"):
        return {s.get("languageCode"): s for s in part(title)["Stream"] if s["streamType"] == 3}

    initial = tracks()
    assert set(initial) == {"spa", "eng", "deu"}, initial
    assert "key" not in initial["spa"] and initial["deu"]["forced"] and initial["eng"]["hearingImpaired"]
    for track, path in [(initial["deu"], de), (initial["eng"], en)]:
        assert request(REX + track["key"], PLEX).strip() == path.read_bytes().strip()
    neighbor_tracks = tracks("Nightfall")
    assert set(neighbor_tracks) == {"spa", "fra", "jpn"}, neighbor_tracks
    assert neighbor_tracks["jpn"]["codec"] == "ass"
    assert b"Salut" in request(REX + neighbor_tracks["jpn"]["key"], PLEX)
    movie_id = part()["id"]

    def choose(lang):
        request(REX + f"/library/parts/{movie_id}?subtitleStreamID={initial[lang]['id']}&allParts=1", PLEX, "PUT")
        assert tracks()[lang]["selected"]

    def play(lang, offset):
        choose(lang)
        session = secrets.token_hex(10)
        base = REX + "/video/:/transcode/universal/"
        query = urllib.parse.urlencode({"path": "/library/metadata/" + keys["Night"], "session": session,
            "mediaIndex": 0, "partIndex": 0, "protocol": "hls", "directPlay": 0, "directStream": 0,
            "subtitles": "burn", "offset": offset, "X-Plex-Product": "Plex Web",
            "X-Plex-Platform": "Chrome", "X-Plex-Client-Identifier": "local-files-test"})
        request(base + "decision?" + query, PLEX)
        try:
            request(base + "start.m3u8?" + query, PLEX)
            folder = base + f"session/{session}/base/"
            playlist = request(folder + "index.m3u8", PLEX).decode()
            segments = [line for line in playlist.splitlines() if line and not line.startswith("#")]
            durations = [float(line.split(":")[1].split(",")[0]) for line in playlist.splitlines()
                         if line.startswith("#EXTINF:")]
            index = next(i for i in range(len(segments)) if sum(durations[:i]) >= offset)
            assert (index > 0) == (offset > 0)
            data = request(folder + "header", PLEX) if "#EXT-X-MAP" in playlist else b""
            data += request(folder + segments[index], PLEX)
            gray = subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", "pipe:0", "-ss", "0.5",
                                   "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"],
                                  input=data, stdout=subprocess.PIPE, check=True).stdout
            assert len(gray) == 640 * 360
            return sum(c > 150 for c in gray)
        finally:
            request(base + "stop?session=" + session, PLEX)

    assert play("deu", 0) == 0
    assert play("eng", 0) > 2 * play("deu", 6) > 0
    choose("eng")
    changed = movies / "Night.it.forced.srt"
    de.rename(changed)
    sync()
    assert set(tracks()) == {"spa", "eng", "ita"} and tracks()["ita"]["forced"]
    assert tracks()["eng"]["selected"] and tracks()["eng"]["id"] == initial["eng"]["id"]
    changed.unlink()
    sync()
    assert set(tracks()) == {"spa", "eng"} and tracks()["eng"]["selected"]
    assert tracks()["eng"]["id"] == initial["eng"]["id"] and part()["id"] == movie_id
    assert tracks("Nightfall") == neighbor_tracks
    assert play("eng", 6) > 0
    write(en, "Welcome home everybody")
    sync()
    assert b"everybody" in request(REX + tracks()["eng"]["key"], PLEX)
    en.unlink()
    sync()
    assert set(tracks()) == {"spa"} and tracks("Nightfall") == neighbor_tracks
    print("PASS embedded and external tracks, ASS, SRT, forced, SDH, switch, HLS seek, rename, edit, remove and preferences")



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
    compose = helper(stack, movies, shows)
    auth = {"Authorization": "Bearer " + TOKEN}
    listing = json.loads(wait(lambda: request("http://" + SERVER + "/v1/list", auth)))
    assert len(listing["files"]) == 4
    url = "http://" + SERVER + "/v1/file/" + listing["files"][0]["id"]
    for headers, method, code in [({}, "GET", 401), (auth, "DELETE", 405)]:
        try:
            request(url, headers, method=method)
            raise AssertionError("unexpected file access")
        except urllib.error.HTTPError as error:
            assert error.code == code
    assert film.exists()
    start(stack, os.environ["REX_BIN"], "--port", REX.split(":")[-1], "--catalog", work / "rex.db",
          "--no-state", "--gdm", "off", "--token", PLEX["X-Plex-Token"],
          REX_DIRECT_URL="off", REX_PLEXTV_URL="http://127.0.0.1:9", REX_TRANSCODER=shutil.which("ffmpeg"),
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

    if compose:
        for action in [("restart",), ("up", "--detach", "--force-recreate")]:
            compose(*action)
            assert json.loads(wait(lambda: request("http://" + SERVER + "/v1/list", auth))) == listing
            request(API + "/sync", method="POST")
            synced()
            assert titles("Local Movies")[0]["ratingKey"] == movie["ratingKey"]
            verify_part(movie, film)
        assert TOKEN.encode() not in compose("logs")
        print("PASS private bridge, secret, read-only mounts, restart and replacement")

    # Move the contents off the mounted root. Renaming a bind source leaves
    # the original directory mounted inside the running container.
    disconnected = film if compose else movies
    disconnected.rename(work / "offline")
    request(API + "/sync", method="POST")
    synced(error=True)
    assert titles("Local Movies")[0]["ratingKey"] == movie["ratingKey"]
    verify_part(episodes[2, 3], episode)
    (work / "offline").rename(disconnected)
    (shows / "The.Example.2x05.Return.mp4").unlink()
    shutil.copyfile(film, movies / "Second.mp4")
    request(API + "/sync", method="POST")
    assert synced()["items"] == 3
    assert {m["title"] for m in titles("Local Movies")} == {"Amélie & Co #1", "Second"}
    leaves = plex("/library/metadata/" + show["ratingKey"] + "/allLeaves")["Metadata"]
    assert [e["index"] for e in leaves if not e.get("deletedAt")] == [3]
    assert film.exists()
    print("PASS disconnected drive keeps catalog, recovery, additions and removals")
    sidecars(movies, titles)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as processes:
        run(Path(tmp), processes)
