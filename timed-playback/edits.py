"""Import local timing evidence and render editable warning subtitles."""

import json
import re
from decimal import Decimal
from pathlib import Path

from timing import plan, validate


def cue(a, b, category):
    return {"startMs": a, "endMs": b, "category": category}


def milliseconds(value):
    t = Decimal(str(value))
    if not t.is_finite() or not 0 <= t <= 10**8:
        raise ValueError("invalid timestamp")
    return round(t * 1000)


def parse_clock(text):
    text = text.strip()
    if re.fullmatch(r"\d+(?:\.\d{1,3})?", text):
        return milliseconds(text)
    if not re.fullmatch(r"\d+:[0-5]\d:[0-5]\d[.,]\d{3}", text):
        raise ValueError("expected seconds or HH:MM:SS.mmm")
    h, m, s = text.replace(",", ".").split(":")
    return (int(h) * 60 + int(m)) * 60000 + milliseconds(s)


def subtitles(text):
    for block in re.split(r"\n[ \t]*\n+", text.replace("\r\n", "\n").strip()):
        lines = block.splitlines()
        if lines and lines[0].strip().isdigit():
            lines.pop(0)
        if len(lines) < 2:
            raise ValueError("invalid SRT block")
        start, end = map(parse_clock, lines[0].split("-->"))
        if end <= start:
            raise ValueError("invalid SRT duration")
        yield start, end, "\n".join(lines[1:])


def phrases(text):
    terms = [t.strip() for t in text.splitlines() if t.strip()]
    if not terms:
        raise ValueError("empty word list")
    patterns = [
        r"\s+".join(map(re.escape, term.split())) for term in sorted(terms, key=len, reverse=True)
    ]
    return re.compile(r"(?<!\w)(?:" + "|".join(patterns) + r")(?!\w)", re.IGNORECASE)


def convert(text, kind, pattern=None):
    if kind == "edl":
        for line in text.splitlines():
            if line.strip() and not line.startswith("##"):
                start, end, code = line.split()
                if code not in ("1", "3"):
                    raise ValueError(
                        "only mute (1) and revisitable commercial skip (3) are supported"
                    )
                yield cue(
                    parse_clock(start),
                    parse_clock(end),
                    "language" if code == "1" else "commercial",
                )
        return
    if kind in ("srt", "words"):
        if not pattern:
            raise ValueError("provide a word list")
        if kind == "srt":
            for a, b, line in subtitles(text):
                if pattern.search(re.sub(r"<[^>]*>", "", line).replace("\n", " ")):
                    yield cue(a, b, "language")
        else:
            doc = json.loads(text)
            words = doc.get("word_segments")
            if words is None:
                words = [w for s in doc["segments"] for w in s["words"]]
            if not words:
                raise ValueError("no aligned words")
            spans = []
            offset = 0
            pieces = []
            for word in words:
                token = word["word"].strip()
                spans.append((offset, offset + len(token), word))
                pieces.append(token)
                offset += len(token) + 1
            index = 0
            for match in pattern.finditer(" ".join(pieces)):
                while spans[index][1] <= match.start():
                    index += 1
                last = index
                while spans[last][1] < match.end():
                    last += 1
                yield cue(
                    milliseconds(spans[index][2]["start"]),
                    milliseconds(spans[last][2]["end"]),
                    "language",
                )
        return
    doc = json.loads(text)
    if kind == "skipdb":
        for key, row in doc["segments"].items():
            if row is None:
                continue
            if row["match"] != "exact" or row.get("adjusted") or row.get("offset_ms", 0) != 0:
                raise ValueError("SkipDB duration is not exact")
            yield cue(row["start_ms"], row["end_ms"], "credits" if key == "outro" else key)
    elif kind == "aniskip":
        for row in doc["results"]:
            interval = row["interval"]
            category = {"op": "intro", "ed": "credits", "recap": "recap"}[row["skipType"]]
            yield cue(
                milliseconds(interval["startTime"]), milliseconds(interval["endTime"]), category
            )
    elif kind == "jellyfin":
        for row in doc["Items"]:
            kind = row["Type"].lower()
            yield cue(
                row["StartTicks"] // 10000,
                row["EndTicks"] // 10000,
                "credits" if kind == "outro" else kind,
            )
    else:
        raise ValueError("unsupported format")


def stage(data, path, kind, pattern=None):
    text = Path(path).read_text(encoding="utf-8-sig")
    if kind == "aniskip" and any(
        abs(milliseconds(r["episodeLength"]) - data["durationMs"]) > 500
        for r in json.loads(text)["results"]
    ):
        raise ValueError("AniSkip source length differs by more than half a second")
    ranges = list(convert(text, kind, pattern))
    if not ranges:
        raise ValueError("no matches, leaving the edit list intact")
    data["ranges"] = sorted(data["ranges"] + ranges, key=lambda x: x["startMs"])
    validate(data)


def clock(ms):
    minutes, s = divmod(ms, 60000)
    return f"{minutes // 60:02}:{minutes % 60:02}:{s // 1000:02},{s % 1000:03}"


def warnings(data, rules, captions="", pattern=None):
    plan(data, rules)
    events = {}

    def add(a, b, line):
        if a >= b or b > data["durationMs"]:
            raise ValueError("caption outside Part")
        events.setdefault(a, []).append((1, line))
        events.setdefault(b, []).append((-1, line))

    for a, b, line in subtitles(captions) if captions.strip() else ():
        if pattern:
            line = pattern.sub("[…]", re.sub(r"<[^>]*>", "", line))
        add(a, b, line)
    for r in data["ranges"]:
        if rules.get(r["category"]) == "warn":
            a, b = r["startMs"], r["endMs"]
            add(max(0, a - 5000), min(b, max(a, 1000)), f"[Warning · resume at {clock(b)}]")
    active = {}
    out = []
    last = 0
    for at in sorted(events):
        if active:
            out.append(
                f"{len(out) + 1}\n{clock(last)} --> {clock(at)}\n" + "\n".join(active) + "\n\n"
            )
        for delta, line in events[at]:
            active[line] = active.get(line, 0) + delta
            if not active[line]:
                del active[line]
        last = at
    return "".join(out)
