"""Create a separate local Matroska copy with an extra muted FLAC track."""

import json
import re
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

from timing import NoRedirect, fetch, plan, request


def demuxer(source):
    # A local download may be a playlist with references to other local files.
    # Restrict both tools to the two formats this renderer understands.
    with source.open("rb") as stream:
        magic = stream.read(12)
    if magic.startswith(b"\x1a\x45\xdf\xa3"):
        return ["-f", "matroska"]
    if magic[4:8] == b"ftyp":
        return ["-f", "mov", "-enable_drefs", "0"]
    raise ValueError("expected Matroska or MP4")


def mute_filter(intervals):
    """Balanced search through the sorted, disjoint intervals from plan()."""

    def expression(lo, hi):
        if lo == hi:
            return "val(ch)"
        mid = (lo + hi) // 2
        a, b, _ = intervals[mid]
        left = expression(lo, mid)
        right = expression(mid + 1, hi)
        return f"if(lt(t,{a / 1000:.3f}),{left},if(lt(t,{b / 1000:.3f}),0,{right}))"

    # Materialize timestamp gaps before FLAC groups many short audio frames
    # into a packet. Keep the 1 ms timestamp rounding in Matroska below the
    # correction threshold. async=1 fills or trims without stretching audio.
    return (
        "aresample=async=1:first_pts=0:min_hard_comp=0.005,"
        + f"aeval='{expression(0, len(intervals))}':c=same"
    )


def render(base, token, sheet, rules, destination):
    target = "/".join(sheet[k] for k in ("ratingKey", "partId", "audioStreamId"))
    live = fetch(base, target, token)
    if live != sheet:
        raise ValueError("use a fresh published sheet")
    intervals = plan(sheet, rules)
    if not intervals or any(mode != "mute" for _, _, mode in intervals) or "warn" in rules.values():
        raise ValueError("clean supports mute rules only")
    output = Path(destination)
    if output.suffix.lower() != ".mkv" or output.exists():
        raise ValueError("choose a new .mkv path")
    meta = request(base, "/library/metadata/" + sheet["ratingKey"], token)["MediaContainer"][
        "Metadata"
    ]
    (part,) = [
        p for media in meta[0]["Media"] for p in media["Part"] if str(p["id"]) == sheet["partId"]
    ]
    if not re.fullmatch(
        r"/library/parts/" + sheet["partId"] + r"/(?:[0-9]+/)?file\.[A-Za-z0-9]+", part["key"]
    ):
        raise ValueError("expected a direct file")
    ordinal = sheet["audioOrdinal"]
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        source = Path(tmp) / "part"
        result = Path(tmp) / "output.mkv"
        headers = {"X-Plex-Token": token} if token else {}
        req = urllib.request.Request(base.rstrip("/") + part["key"], headers=headers)
        with (
            urllib.request.build_opener(NoRedirect).open(req, timeout=60) as response,
            source.open("wb") as stream,
        ):
            shutil.copyfileobj(response, stream)
        if source.stat().st_size != int(part["size"]):
            raise ValueError("incomplete or changed source")
        fmt = demuxer(source)
        probe = json.loads(
            subprocess.check_output(
                [
                    "ffprobe",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-show_streams",
                    "-show_format",
                    "-of",
                    "json",
                    *fmt,
                    str(source),
                ]
            )
        )
        tracks = [s for s in probe["streams"] if s["codec_type"] == "audio"]
        track = tracks[ordinal]
        if (
            track["index"] != sheet["audioIndex"]
            or not 1 <= track["channels"] <= 8
            or abs(float(track["start_time"])) > 0.001
            or abs(float(probe["format"]["duration"]) * 1000 - sheet["durationMs"]) > 100
            or abs(float(probe["format"].get("start_time", 0))) > 0.001
            or not any(
                fmt in probe["format"]["format_name"].split(",") for fmt in ("matroska", "mp4")
            )
        ):
            raise ValueError("unsupported format, timing or audio layout")
        # Sample-time evaluation avoids rounding a word to a compressed audio packet.
        # Branch lazily by the nearest boundary instead of testing every
        # interval for every sample of every channel.
        filters = mute_filter(intervals)
        extra = f"a:{len(tracks)}"
        subprocess.run(
            [
                "ffmpeg",
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-xerror",
                *fmt,
                "-i",
                str(source),
                "-map",
                "0",
                "-map",
                f"0:a:{ordinal}",
                "-c",
                "copy",
                "-filter:" + extra,
                filters,
                "-c:" + extra,
                "flac",
                "-metadata:s:" + extra,
                "title=Filtered (FLAC)",
                "-disposition:" + extra,
                "0",
                str(result),
            ],
            check=True,
        )
        if fetch(base, target, token) != live:
            raise ValueError("source or edits changed during rendering")
        # Same-filesystem, no-replace publication only after a successful conversion.
        output.hardlink_to(result)
