"""Run with REX_CHECKOUT and REX_SERVER pointing at a matching rex build."""

import contextlib
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import urllib.request
import zipfile
from pathlib import Path

import rex_edits

sys.path.insert(0, str(Path(os.environ["REX_CHECKOUT"]) / "tests"))
import test_native_transcode as t
from timing import fetch


def run(*args):
    return subprocess.check_output([sys.executable, str(rex_edits.HERE / "rex_edits.py"), *args])


def ffmpeg(*args):
    return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", *args])


def payload(path, stream):
    hashes = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            stream[2:],
            "-show_packets",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            "packet=data_hash",
            "-of",
            "csv",
            path,
        ]
    )
    assert b"SHA256:" in hashes
    return hashes


def samples(path, ordinal):
    return ffmpeg(
        "-i", path, "-map", f"0:a:{ordinal}", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"
    )


def exercise(root, codec):
    file = root / (codec + ".mkv")
    dub = codec == "dub"
    extra = (
        [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000:duration=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
        ]
        if dub
        else []
    )
    ffmpeg(
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=160x90:r=24:d=4",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=4",
        *extra,
        "-ac",
        "2",
        "-threads",
        "1",
        "-c:v",
        "libx264",
        "-c:a",
        "flac" if dub else codec,
        "-strict",
        "-2",
        file,
    )
    t.MEDIA[file.name] = str(file)
    row = t.row(
        "1", "Timed playback", file.name, t.probe(str(file))["streams"], file.stat().st_size, 4
    )
    if dub:
        streams = row["Media"][0]["Part"][0]["Stream"]
        streams.append(dict(streams[1], index=2, id=1003, selected=False))
    catalog = root / "catalog.json"
    catalog.write_text(
        json.dumps(
            {
                "machineIdentifier": "0" * 39 + "7",
                "sections": [{"key": "1", "title": "Clips", "type": "movie"}],
                "items": [row],
            }
        )
    )
    with contextlib.ExitStack() as stack:
        source = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), t.Zurg))
        threading.Thread(target=source.serve_forever, daemon=True).start()
        stack.callback(source.shutdown)
        port, process, _ = t.start_server(str(catalog), source.server_port, False, str(root))
        stack.callback(process.wait, timeout=15)
        stack.callback(process.terminate)
        base = os.environ["REX_URL"] = f"http://127.0.0.1:{port}"
        os.environ.pop("REX_TOKEN", None)
        target = run("tracks", "1").decode().splitlines()[-1].split()[0]
        assert target == ("1/10/1003" if dub else "1/10/1002"), target
        sheet = root / "sheet.json"
        sheet.write_bytes(run("get", target))
        sheet.write_bytes(run("add", sheet, "language", "0.850", "1.350"))
        sheet.write_bytes(run("add", sheet, "scare", "3.500", "3.800"))
        sheet.write_bytes(run("publish", sheet))
        assert json.loads(sheet.read_bytes()) == fetch(base, target)
        policy = root / "viewer.json"
        policy.write_text('{"language":"mute","scare":"warn"}')
        prefix = root / "review"
        run("export", sheet, policy, prefix)
        assert prefix.with_suffix(".edl").read_text() == "0.850 1.350 1\n"
        assert "00:00:03,800" in prefix.with_suffix(".srt").read_text()
        uri = base + row["Media"][0]["Part"][0]["key"]
        with urllib.request.urlopen(uri) as response:
            assert response.read() == file.read_bytes()
        policy.write_text('{"language":"mute"}')
        output = root / "clean.mkv"
        run("clean", sheet, policy, output)
        for stream in ("0:v:0", "0:a:0"):
            assert payload(file, stream) == payload(output, stream)
        if dub:
            assert fetch(base, "1/10/1002")["ranges"] == []
            assert payload(file, "0:a:1") == payload(output, "0:a:1")
        pcm, muted = samples(file, int(dub)), samples(output, 1 + int(dub))
        assert len(pcm) == len(muted) and len(pcm) >= 380000
        # Container timestamps can round to milliseconds. Measure both edges.
        start, end = 850 * 96, 1350 * 96
        assert not any(muted[start + 192 : end - 192]) and any(pcm[start:end])
        assert any(muted[start - 960 : start - 192]) and any(muted[end + 192 : end + 960])
        assert all(
            abs(a - b) <= 2
            for a, b in zip(
                memoryview(pcm[: start - 192]).cast("h"), memoryview(muted[: start - 192]).cast("h")
            )
        )
        assert all(
            abs(a - b) <= 2
            for a, b in zip(
                memoryview(pcm[end + 192 :]).cast("h"), memoryview(muted[end + 192 :]).cast("h")
            )
        )
        # Clearing the server sheet leaves an old draft unable to render or republish.
        old = json.loads(sheet.read_bytes())
        fetch(base, target, update={"ranges": [], "revision": old["revision"]})
        stale = root / "stale.mkv"
        try:
            run("clean", sheet, policy, stale)
        except subprocess.CalledProcessError:
            assert not stale.exists()
        else:
            raise AssertionError("rendered obsolete edits")
        print(codec, "direct bytes, EDL, SRT, original video/audio and muted FLAC verified")


def gap_check():
    """Replay the initial TrueHD packet timestamps from two Kodi Wiki samples."""
    from clean import mute_filter

    # ffprobe -select_streams a:0 -read_intervals "%+#6" -show_frames
    # -show_entries frame=pts_time,nb_samples -of json on Samples 12 and 14.
    for sample in ("TPJn0CxT", "2ew0DApT"):
        frames = json.loads((rex_edits.HERE / "fixtures" / f"{sample}.json").read_text())["frames"]
        step = frames[0]["nb_samples"]
        assert all(frame["nb_samples"] == step for frame in frames)
        starts = [round(float(frame["pts_time"]) * 48000) for frame in frames]
        pts = f"N+{starts[-1] - (len(frames) - 1) * step}"
        for index, start in reversed(list(enumerate(starts))):
            pts = f"if(eq(N,{index * step}),{start},{pts})"
        # Each frame carries an audible tone. Continue the recorded clock for
        # enough frames to straddle several 96 ms FLAC packets.
        src = f"sine=frequency=770:sample_rate=48000:duration=0.4,asetnsamples=n={step},asetpts='{pts}'"
        with tempfile.TemporaryDirectory() as work:
            output = Path(work) / "out.mkv"
            ffmpeg(
                "-f",
                "lavfi",
                "-i",
                src,
                "-af",
                mute_filter([(180, 230, "mute")]),
                "-c:a",
                "flac",
                output,
            )
            raw = samples(output, 0)
            assert any(raw[: step * 2])
            assert not any(raw[step * 2 : (starts[1] - 96) * 2]), (
                sample,
                "sound moved into timestamp gap",
            )
            assert any(raw[110 * 96 : 175 * 96]) and not any(raw[182 * 96 : 228 * 96])
            assert any(raw[232 * 96 : 300 * 96])
            print(sample, "initial gap, following tone and mute verified")


def dense_sheet():
    """Exercise all 2,048 edits with alternating muted and audible milliseconds."""
    from clean import mute_filter

    intervals = [(i * 2, i * 2 + 1, "mute") for i in range(2048)]
    raw = ffmpeg(
        "-f",
        "lavfi",
        "-i",
        "aevalsrc=0.25:s=48000:d=4.096",
        "-af",
        mute_filter(intervals),
        "-f",
        "s16le",
        "-",
    )
    assert len(raw) == 4096 * 96
    for i in range(4096):
        assert any(raw[i * 96 + 4 : (i + 1) * 96 - 4]) == bool(i % 2), i
    print("dense sheet: all 2048 mute intervals and gaps verified")


if __name__ == "__main__":
    dense_sheet()
    gap_check()
    with tempfile.TemporaryDirectory() as work:
        for codec in ("flac", "truehd", "dub"):
            root = Path(work) / codec
            root.mkdir()
            exercise(root, codec)
        subprocess.check_call(
            [sys.executable, str(rex_edits.HERE / "rex_edits.py"), "package"], cwd=work
        )
        with zipfile.ZipFile(Path(work) / "plugin.video.rextimed.zip") as z:
            assert z.testzip() is None and len(z.namelist()) == 3
