#!/usr/bin/env python3
"""The Channels addon end to end: a real rex, a real rex-addons running addons/channels, and a
source of three films. The addon reads rex's library through `library`, pushes a channel whose
guide names the films, and Plex Web's tune of it plays them live: rex converts what the guide
says is on now, its segments 1280x720 H.264 that decode.

    REX=/path/to/rex python3 tests/e2e-channels.py      # needs ffmpeg and ffprobe on PATH; ~1 min

REX is a rex with channels from the library (rex 2026-12-16 or later); rex-addons is this
checkout's target/release/rex-addons (`cargo build --release`).
"""
import functools
import http.server
import json
import os
import shutil
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REX = os.environ.get("REX")
ADDONS = os.path.join(ROOT, "target", "release", "rex-addons")
FFMPEG, FFPROBE = shutil.which("ffmpeg"), shutil.which("ffprobe")
HEADERS = {"Accept": "application/json", "X-Plex-Client-Identifier": "e2e-channels", "X-Plex-Platform": "Chrome",
           "X-Plex-Product": "Plex Web", "X-Plex-Device": "OSX"}
results = []


def check(label, ok, detail=""):
    results.append(bool(ok))
    print("%s %s%s" % ("PASS" if ok else "FAIL", label, "" if ok else "  -- %s" % str(detail)[:400]))
    return ok


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def call(port, method, path, body=None, query=None, timeout=60):
    url = "http://127.0.0.1:%d%s" % (port, path) + ("?" + urllib.parse.urlencode(query) if query else "")
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(url, data=data, method=method, headers=dict(HEADERS, **({"Content-Type": "application/json"} if data else {})))
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()
    except OSError as error:
        return 0, str(error).encode()


def wait(predicate, seconds):
    deadline = time.time() + seconds
    while time.time() < deadline:
        if predicate():
            return True
        time.sleep(0.5)
    return False


class Ranged(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_head(self):
        path = self.translate_path(self.path)
        if not os.path.isfile(path):
            self.send_error(404)
            return None
        size = os.path.getsize(path)
        handle = open(path, "rb")
        first, last = 0, size - 1
        wanted = self.headers.get("Range", "")
        if wanted.startswith("bytes="):
            a, _, b = wanted[6:].partition("-")
            first, last = int(a or 0), min(int(b) if b else size - 1, size - 1)
            handle.seek(first)
            self.send_response(206)
            self.send_header("Content-Range", "bytes %d-%d/%d" % (first, last, size))
        else:
            self.send_response(200)
        self.remaining = last - first + 1
        self.send_header("Content-Length", str(self.remaining))
        self.send_header("Accept-Ranges", "bytes")
        self.end_headers()
        return handle

    def copyfile(self, source, outputfile):
        while self.remaining > 0:
            chunk = source.read(min(65536, self.remaining))
            if not chunk:
                break
            outputfile.write(chunk)
            self.remaining -= len(chunk)


class Quiet(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def handle_error(self, request, client_address):
        pass


def main():
    if not (REX and os.path.exists(REX) and os.path.exists(ADDONS) and FFMPEG and FFPROBE):
        print("SKIP: set REX to a rex binary, build rex-addons (cargo build --release), and put ffmpeg and ffprobe on PATH")
        return 0
    scratch = tempfile.mkdtemp(prefix="e2e-channels-")
    films = os.path.join(scratch, "source", "films")
    os.makedirs(films)
    for name, size, seconds in (("one.mkv", "1920x800", 330), ("two.mp4", "640x480", 330), ("three.mkv", "1280x720", 330)):
        subprocess.run([FFMPEG, "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=%s:r=12" % size, "-f", "lavfi", "-i", "sine=r=48000",
                        "-t", str(seconds), "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", os.path.join(films, name)], check=True)
    source_port = free_port()
    httpd = Quiet(("127.0.0.1", source_port), functools.partial(Ranged, directory=os.path.join(scratch, "source")))
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    rex_port, addons_port = free_port(), free_port()
    catalog = os.path.join(scratch, "catalog.json")
    json.dump({"machineIdentifier": "e2e0000000000000000000000000000000000019", "friendlyName": "e2e-channels",
               "sections": [{"key": "1", "type": "movie", "title": "Movies", "uuid": "0" * 39 + "1"}], "items": []}, open(catalog, "w"))
    env = dict(os.environ, REX_TRANSCODER=FFMPEG, REX_TRANSCODE_HW="none", REX_TRANSCODE_DIR=os.path.join(scratch, "segments"),
               REX_PLEXTV_URL="http://127.0.0.1:9", REX_DIRECT_URL="off", REX_ARTWORK_ANALYSIS="off")
    for name in ("REX_SERVER", "REX_BLOCK", "REX_LIVETV_NOW"):
        env.pop(name, None)
    rex_log = open(os.path.join(scratch, "rex.log"), "w")
    rex = subprocess.Popen([REX, "--port", str(rex_port), "--catalog", catalog, "--assert-claimed", "--no-state", "--gdm", "off"],
                           env=env, stdout=rex_log, stderr=subprocess.STDOUT)
    addons_log = open(os.path.join(scratch, "rex-addons.log"), "w")
    addons = None
    session = None
    try:
        if not check("rex starts", wait(lambda: call(rex_port, "GET", "/identity", timeout=2)[0] == 200, 40)):
            return 1
        call(rex_port, "PUT", "/rex/sources/films", {"url": "http://127.0.0.1:%d" % source_port})
        probe = lambda name: json.loads(subprocess.run([FFPROBE, "-v", "error", "-show_format", "-show_streams", "-of", "json",
                                                        os.path.join(films, name)], capture_output=True, text=True).stdout)
        items = [{"id": name, "path": "films/" + name, "kind": "movie", "display": {"title": name.split(".")[0].title()},
                  "media_info": probe(name)} for name in sorted(os.listdir(films))]
        status, _ = call(rex_port, "POST", "/rex/feed/films/items", {"items": items})
        check("the source pushes three films", status == 200)
        # The addon from this checkout, with one channel of the Movies library in turn.
        data = os.path.join(scratch, "data")
        # --dev takes a folder of addons: this checkout's Channels alone.
        dev = os.path.join(scratch, "dev")
        shutil.copytree(os.path.join(ROOT, "addons", "channels"), os.path.join(dev, "channels"))
        addons = subprocess.Popen([ADDONS, "--listen", "127.0.0.1:%d" % addons_port, "--rex", "http://127.0.0.1:%d" % rex_port,
                                   "--data", data, "--ffprobe", FFPROBE, "--dev", dev],
                                  env=env, stdout=addons_log, stderr=subprocess.STDOUT)
        # Its settings as the app saves them, which starts a sync.
        installed = wait(lambda: call(addons_port, "GET", "/api/addons/channels")[0] == 200, 60)
        status, body = call(addons_port, "PUT", "/api/addons/channels/config",
                            {"auto": False, "channels": ["5 Rex Mix: library=Movies; order=cycle"], "late": ""})
        check("--dev installs the addon and its settings save", installed and status == 200, body[:300])
        lineup = lambda: json.loads(call(rex_port, "GET", "/livetv/dvrs")[1] or b"{}")
        ready = wait(lambda: '"5"' in json.dumps(lineup()), 90)
        if not check("the addon's sync puts channel 5 in rex's Live TV", ready, open(os.path.join(scratch, "rex-addons.log")).read()[-1500:]):
            return 1
        status, body = call(addons_port, "GET", "/api/addons/channels")
        state = json.loads(body) if status == 200 else {}
        check("the addon reports its sync ok, without warnings", state.get("state") == "idle" and not state.get("error") and state.get("warnings", {}).get("count") == 0, body[:400])
        status, body = call(rex_port, "POST", "/livetv/dvrs/2/channels/5/tune")
        tuned = json.loads(body) if status == 200 else {}
        operation = tuned.get("MediaContainer", {}).get("MediaSubscription", [{}])[0].get("MediaGrabOperation", [{}])[0]
        metadata = operation.get("Metadata", {})
        uuid = metadata.get("key", "").rsplit("/", 1)[-1]
        check("Plex Web's tune of channel 5 is on a film of the library (%s)" % metadata.get("title"),
              status == 200 and uuid and metadata.get("title") in ("One", "Two", "Three"), body[:300])
        session = "e2e-channels-%d" % int(time.time())
        query = [("hasMDE", "1"), ("path", "/livetv/sessions/" + uuid), ("mediaIndex", "0"), ("partIndex", "0"), ("protocol", "hls"),
                 ("directPlay", "0"), ("directStream", "1"), ("directStreamAudio", "1"), ("location", "lan"), ("offset", "-1"),
                 ("session", session), ("X-Plex-Session-Identifier", session)]
        status, _ = call(rex_port, "GET", "/video/:/transcode/universal/decision", query=query)
        check("the decision answers", status == 200)
        status, _ = call(rex_port, "GET", "/video/:/transcode/universal/start.m3u8", query=query)
        check("start.m3u8 answers", status == 200)
        base = "/video/:/transcode/universal/session/%s/base/" % session
        names = []
        wait(lambda: len([l for l in (call(rex_port, "GET", base + "index.m3u8")[1] or b"").decode().splitlines() if l and not l.startswith("#")]) >= 4, 40)
        text = call(rex_port, "GET", base + "index.m3u8")[1].decode()
        names = [line for line in text.splitlines() if line and not line.startswith("#")][:3]
        joined = os.path.join(scratch, "played.ts")
        with open(joined, "wb") as handle:
            for name in names:
                handle.write(call(rex_port, "GET", base + name)[1])
        stream = json.loads(subprocess.run([FFPROBE, "-v", "error", "-select_streams", "v:0", "-count_frames", "-show_entries",
                                            "stream=codec_name,width,height,nb_read_frames", "-of", "json", joined],
                                           capture_output=True, text=True).stdout or "{}").get("streams", [{}])[0]
        check("its segments decode: %s" % stream, len(names) == 3 and stream.get("codec_name") == "h264" and stream.get("width") == 1280
              and int(stream.get("nb_read_frames", 0)) > 100, stream)
    finally:
        if session:
            call(rex_port, "GET", "/video/:/transcode/universal/stop", query=[("session", session)])
        for process in (addons, rex):
            if process:
                process.kill()
                process.wait()
        httpd.shutdown()
        if os.environ.get("KEEP"):
            print("scratch kept: %s" % scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    failed = results.count(False)
    print("\n%d/%d passed" % (len(results) - failed, len(results)))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
