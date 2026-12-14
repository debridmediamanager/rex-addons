"""Pure playback planning. No account data, provider calls or wall-clock timers."""

import json
import re
import urllib.parse
import urllib.request

CATEGORIES = frozenset(
    [
        "language",
        "violence",
        "nudity",
        "scare",
        "loud",
        "intro",
        "recap",
        "credits",
        "preview",
        "commercial",
        "intermission",
        "highlight",
        "custom",
    ]
)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise ValueError("unexpected redirect from rex")


def request(base, path, token="", body=None):
    url = urllib.parse.urlsplit(base)
    if (
        url.scheme not in ("http", "https")
        or not url.hostname
        or url.username is not None
        or url.query
        or url.fragment
        or url.path.strip("/")
    ):
        raise ValueError("expected rex HTTP(S) origin")
    headers = {"Accept": "application/json", "Content-Type": "application/json"}
    if token:
        headers["X-Plex-Token"] = token
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        base.rstrip("/") + path, headers=headers, data=data, method="PUT" if data else "GET"
    )
    with urllib.request.build_opener(NoRedirect).open(req, timeout=15) as response:
        return json.loads(response.read(4 << 20))


def fetch(base, target, token="", update=None):
    if not re.fullmatch(r"[0-9]+/[0-9]+/[0-9]+", target):
        raise ValueError("expected ratingKey/partId/audioStreamId")
    data = request(base, "/rex/segments/" + target, token, update)
    if "/".join(data[k] for k in ("ratingKey", "partId", "audioStreamId")) != target:
        raise ValueError("incorrect playback target")
    validate(data)
    return data


def validate(data):
    duration = data["durationMs"]
    if (
        type(duration) is not int
        or duration < 1
        or not isinstance(data["ranges"], list)
        or len(data["ranges"]) > 2048
    ):
        raise ValueError("invalid duration or too many ranges")
    for item in data["ranges"]:
        if not isinstance(item, dict) or set(item) != {"category", "startMs", "endMs"}:
            raise ValueError("invalid segment fields")
        start, end = item["startMs"], item["endMs"]
        if (
            type(start) is not int
            or type(end) is not int
            or not 0 <= start < end <= duration
            or item["category"] not in CATEGORIES
        ):
            raise ValueError("invalid category or time outside this Part")


def plan(data, rules):
    """Sweep half-open intervals. Skip wins over mute. Preserve unedited gaps."""
    validate(data)
    if (
        not isinstance(rules, dict)
        or not set(rules) <= CATEGORIES
        or not all(action in ("mute", "skip", "warn", "ignore") for action in rules.values())
    ):
        raise ValueError("expected category to mute, skip, warn or ignore")
    edges = {}
    for item in data["ranges"]:
        action = rules.get(item["category"])
        if action in ("mute", "skip"):
            edges.setdefault(item["startMs"], []).append((action, 1))
            edges.setdefault(item["endMs"], []).append((action, -1))
    result = []
    counts = {"mute": 0, "skip": 0}
    last = 0
    for at, changes in sorted(edges.items()):
        action = "skip" if counts["skip"] else "mute" if counts["mute"] else None
        if action:
            if result and result[-1][1:] == (last, action):
                result[-1] = (result[-1][0], at, action)
            else:
                result.append((last, at, action))
        for kind, delta in changes:
            counts[kind] += delta
        last = at
    return result


def edl(intervals):
    # Kodi action 3 permits rewinding a skipped segment. Action 0 changes runtime.
    return "".join(
        f"{a / 1000:.3f} {b / 1000:.3f} {1 if mode == 'mute' else 3}\n" for a, b, mode in intervals
    )
