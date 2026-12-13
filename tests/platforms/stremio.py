"""Read-only public Stremio cases. Never connect to peers."""

import json
import re
from urllib.parse import urlparse

from support import check, read

CINEMETA = "https://v3-cinemeta.strem.io/"
PUBLIC = "https://caching.stremio.net/publicdomainmovies.now.sh/"
SUBS = "https://opensubtitles-v3.strem.io/"


def fetch(url):
    return json.loads(read(url))


def discover():
    entries = fetch(CINEMETA + "addon_catalog/all/official.json")["addons"]
    found = {a["manifest"]["id"]: a["transportUrl"] for a in entries}
    versions = {}
    for id, base in [
        ("com.linvo.cinemeta", CINEMETA),
        ("org.stremio.pubdomainmovies", PUBLIC),
        ("org.stremio.opensubtitlesv3", SUBS),
    ]:
        check(found[id] == base + "manifest.json", "Unexpected official link for " + id)
        manifest = fetch(found[id])
        check(manifest["id"] == id, "Addon ID mismatch")
        versions[id] = manifest["version"]
    return versions


def movie():
    results = fetch(CINEMETA + "catalog/movie/top/search=His%20Girl%20Friday.json")[
        "metas"
    ]
    hit = next(m for m in results if m["id"] == "tt0032599")
    meta = fetch(CINEMETA + "meta/movie/" + hit["id"] + ".json")["meta"]
    check(
        hit["name"] == meta["name"] == "His Girl Friday"
        and str(meta["year"]) == "1940"
        and "Cary Grant" in meta["cast"],
        "Search and metadata disagree",
    )
    return {"id": hit["id"], "year": meta["year"]}


def series():
    meta = fetch(CINEMETA + "meta/series/tt0903747.json")["meta"]
    episodes = {
        (v["season"], v["episode"]): v for v in meta["videos"] if v["season"] > 0
    }
    check(
        len(episodes) == 62
        and episodes[1, 1]["id"] == "tt0903747:1:1"
        and episodes[5, 16]["name"] == "Felina",
        "Missing or misnumbered episodes",
    )
    return {"id": meta["id"], "episodes": len(episodes)}


def subtitles():
    subs = fetch(SUBS + "subtitles/movie/tt0032599.json")["subtitles"]
    eng = next(s for s in subs if s["lang"] == "eng")
    url = urlparse(eng["url"])
    check(
        url.scheme == "https" and url.hostname.endswith(".strem.io"),
        "Unexpected subtitle origin",
    )
    body = read(eng["url"])
    cues = len(re.findall(rb"\d\d:\d\d:\d\d,\d{3} --> \d\d:\d\d:\d\d,\d{3}", body))
    check(
        cues > 500 and b"hildy" in body.lower(),
        "Downloaded subtitle lacks expected timing or dialogue",
    )
    return {"language": "eng", "cues": cues}


def torrents():
    movies = fetch(PUBLIC + "catalog/movie/publicdomainmovies.json")["metas"]
    ids = [m["id"] for m in movies[:2]]
    check(len(set(ids)) == 2, "Expected two distinct catalog films")
    for id in ids:
        streams = fetch(PUBLIC + "stream/movie/" + id + ".json")["streams"]
        check(
            streams
            and all(
                re.fullmatch("[0-9a-fA-F]{40}", s["infoHash"])
                and s["fileIdx"] >= 0
                and not s.get("url")
                for s in streams
            ),
            "Expected torrent-only streams",
        )
    return {"ids": ids}
