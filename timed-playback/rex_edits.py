#!/usr/bin/env python3
"""Edit locally, then explicitly publish the reviewed observations to rex."""

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.error
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PLUGIN = HERE / "plugin.video.rextimed"
sys.path.insert(0, str(PLUGIN))
from edits import cue, parse_clock, phrases, stage, warnings
from timing import CATEGORIES, edl, fetch, plan, request, validate


def read(path):
    return Path(path).read_text(encoding="utf-8-sig")


def save(path, text):
    with path.open("x", encoding="utf-8") as f:
        f.write(text)


def run(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    cmd = parser.add_subparsers(dest="action", required=True)
    cmd.add_parser("tracks").add_argument("key")
    cmd.add_parser("get").add_argument("target")
    cmd.add_parser("package")
    for action in ("add", "remove", "import", "publish", "export", "clean"):
        sub = cmd.add_parser(action)
        sub.add_argument("sheet")
        if action == "add":
            sub.add_argument("category", choices=sorted(CATEGORIES))
            sub.add_argument("start")
            sub.add_argument("end")
        if action == "remove":
            sub.add_argument("number", type=int, help="1-based position in ranges")
        if action == "import":
            sub.add_argument(
                "format", choices=("srt", "edl", "words", "aniskip", "skipdb", "jellyfin")
            )
            sub.add_argument("file")
            sub.add_argument("--words")
        if action == "clean":
            sub.add_argument("policy")
            sub.add_argument("destination")
        if action == "export":
            sub.add_argument("policy")
            sub.add_argument("prefix")
            sub.add_argument("--captions")
            sub.add_argument("--words")
    args = parser.parse_args(argv)
    if args.action == "package":
        with zipfile.ZipFile(PLUGIN.name + ".zip", "x", zipfile.ZIP_DEFLATED) as z:
            for name in ("addon.xml", "default.py", "timing.py"):
                z.write(PLUGIN / name, PLUGIN.name + "/" + name)
        return
    if args.action in ("get", "publish", "tracks", "clean"):
        base = os.environ["REX_URL"]
        token = os.environ.get("REX_TOKEN", "")
    if args.action == "tracks":
        if not re.fullmatch("[0-9]+", args.key):
            raise ValueError("use a numeric rating key")
        rows = request(base, "/library/metadata/" + args.key, token)["MediaContainer"]["Metadata"]
        for m in rows[0]["Media"]:
            for p in m["Part"]:
                for s in p["Stream"]:
                    if s["streamType"] == 2:
                        print(
                            "{}/{}/{}".format(args.key, p["id"], s["id"]),
                            m.get("videoResolution", ""),
                            p.get("duration", m.get("duration")),
                            s.get("displayTitle", ""),
                            s.get("codec", ""),
                        )
        return
    if args.action == "get":
        data = fetch(base, args.target, token)
    else:
        data = json.loads(read(args.sheet))
        validate(data)
        if args.action == "add":
            data["ranges"].append(
                cue(parse_clock(args.start), parse_clock(args.end), args.category)
            )
            data["ranges"].sort(key=lambda x: x["startMs"])
        if args.action == "remove":
            if not 1 <= args.number <= len(data["ranges"]):
                raise ValueError("no such range")
            data["ranges"].pop(args.number - 1)
        if args.action == "import":
            stage(data, args.file, args.format, phrases(read(args.words)) if args.words else None)
        if args.action == "publish":
            target = "/".join(data[k] for k in ("ratingKey", "partId", "audioStreamId"))
            data = fetch(
                base, target, token, {"revision": data["revision"], "ranges": data["ranges"]}
            )
        if args.action == "clean":
            from clean import render

            render(base, token, data, json.loads(read(args.policy)), args.destination)
            return
        if args.action == "export":
            rules = json.loads(read(args.policy))
            cuts = edl(plan(data, rules))
            captions = warnings(
                data,
                rules,
                read(args.captions) if args.captions else "",
                phrases(read(args.words)) if args.words else None,
            )
            files = [
                (Path(args.prefix + ext), value)
                for ext, value in ((".edl", cuts), (".srt", captions))
            ]
            if any(path.exists() for path, _ in files):
                raise ValueError("use a new prefix to avoid stale sidecars")
            if not cuts and not captions:
                raise ValueError("no matching edits or captions")
            for path, value in files:
                if value:
                    save(path, value)
            return
    validate(data)
    print(json.dumps(data, indent=2))


if __name__ == "__main__":
    try:
        run(sys.argv[1:])
    except urllib.error.HTTPError as error:
        sys.exit(
            f"rex returned HTTP {error.code}"
            + (" – fetch again and review changes" if error.code == 409 else "")
        )
    except (
        subprocess.CalledProcessError,
        ValueError,
        KeyError,
        TypeError,
        IndexError,
        OSError,
        ArithmeticError,
    ) as error:
        sys.exit("Unable to process edits: " + str(error))
