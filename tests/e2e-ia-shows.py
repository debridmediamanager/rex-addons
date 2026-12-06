#!/usr/bin/env python3
"""Steps of tests/e2e-ia-shows.sh: waits for a sync and reads what rex shows through the Plex API.

    python3 tests/e2e-ia-shows.py synced <version> | films | upgraded | wrestle | play
"""
import json
import os
import subprocess
import sys
import time
import urllib.request

REX, TOKEN, API, FFMPEG, WORK = (os.environ[name] for name in ("REX", "TOKEN", "API", "FFMPEG", "WORK"))
failed = []


def check(what, ok, detail=""):
    print("  %s %s%s" % ("ok  " if ok else "FAIL", what, ": " + str(detail) if detail != "" else ""))
    if not ok:
        failed.append(what)


def get(url, headers=None):
    request = urllib.request.Request(url, headers=headers or {})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.loads(response.read())


def plex(path):
    return get(REX + path, {"X-Plex-Token": TOKEN, "Accept": "application/json"})["MediaContainer"]


def status():
    return [addon for addon in get(API + "/status")["addons"] if addon["id"] == "internet-archive"][0]


def synced(version):
    """Waits for a sync of this version that ended after the last one this script saw."""
    mark = os.path.join(WORK, "last_sync")
    before = int(open(mark).read()) if os.path.exists(mark) else 0
    for _ in range(360):
        addon = status()
        if addon["state"] == "error":
            check("sync", False, addon["error"])
            return
        if addon["version"] == version and addon["state"] == "idle" and (addon["last_sync"] or 0) > before:
            open(mark, "w").write(str(addon["last_sync"]))
            print("  synced %s: %d in rex, %d held, warnings %s" % (version, addon["items"], addon["held"], addon["warnings"]))
            check("nothing held", addon["held"] == 0, addon["held"])
            return
        time.sleep(5)
    check("a sync within 30 minutes", False, status())


def feed():
    items = get(REX + "/rex/feed/addon-internet-archive/items")["items"]
    return {item["id"]: item for item in items if not item.get("deleted")}


def sections():
    return {section["type"]: section for section in plex("/library/sections").get("Directory", [])}


def shows():
    """Each show of the TV library: {title: {season index: {episode index: episode}}}."""
    section = sections().get("show")
    if not section:
        return {}
    found = {}
    for show in plex("/library/sections/%s/all" % section["key"]).get("Metadata", []):
        seasons = {}
        for episode in plex("/library/metadata/%s/allLeaves" % show["ratingKey"]).get("Metadata", []):
            seasons.setdefault(episode["parentIndex"], {})[episode["index"]] = episode
        found[show["title"]] = seasons
    return found


def films():
    ids = sorted(feed())
    check("two films in rex", ids == ["ia-Dragnet1951", "ia-superstars11087"], ids)
    movies = sections().get("movie")
    titles = sorted(film["title"] for film in plex("/library/sections/%s/all" % movies["key"]).get("Metadata", [])) if movies else []
    check("both in the movie library", len(titles) == 2, titles)
    check("no show yet", not shows())


def summary(found):
    for title, seasons in sorted(found.items()):
        print("  %s: %s" % (title, ", ".join("S%s x%d" % (season, len(episodes)) for season, episodes in sorted(seasons.items()))))


def upgraded():
    ids = feed()
    check("the films left rex", "ia-Dragnet1951" not in ids and len(ids) == 57, len(ids))
    movies = sections().get("movie")
    listed = plex("/library/sections/%s/all" % movies["key"]).get("Metadata", []) if movies else []
    # A title a snapshot leaves out goes to the library's trash, as a missing file does in Plex:
    # shown unavailable until the trash is emptied.
    left = [film["title"] for film in listed if not film.get("deletedAt")]
    check("no film left in the movie library but in its trash", not left, left)
    print("    in the trash: %s" % [film["title"] for film in listed if film.get("deletedAt")])
    found = shows()
    summary(found)
    dragnet = found.get("Dragnet (1951)", {})
    check("Dragnet in eight seasons", sorted(dragnet) == [1, 2, 3, 4, 5, 6, 7, 8], sorted(dragnet))
    check("56 episodes of Dragnet", sum(len(episodes) for episodes in dragnet.values()) == 56)
    first = dragnet.get(1, {}).get(1, {})
    check("S01E01 is The Human Bomb", first.get("title") == "The Human Bomb", first.get("title"))
    check("S08E04 is The Big Oskar", dragnet.get(8, {}).get(4, {}).get("title") == "The Big Oskar")
    superstars = found.get("WWF Superstars", {})
    check("the broadcast is WWF Superstars 1987 E110", list(superstars) == [1987] and 110 in superstars[1987], {season: sorted(episodes) for season, episodes in superstars.items()})


def wrestle():
    picks = [
        "https://archive.org/details/Dragnet1951",
        "https://archive.org/details/superstars11087",
        "https://archive.org/details/wwf-superstars-january-5-1997",
        "https://archive.org/details/wwf-superstars-s1",
        "https://archive.org/details/nwa.-wcw-.worldwide_complete",
        "https://archive.org/details/sep.-1995",
        "Prime Time Wrestling: https://archive.org/details/Prime-Time-Wrestling-Sept-1989",
    ]
    request = urllib.request.Request(API + "/addons/internet-archive/config", data=json.dumps({"count": 0, "picks": picks}).encode(), method="PUT")
    urllib.request.urlopen(request, timeout=60).read()
    synced(status()["version"])
    found = shows()
    summary(found)
    superstars = found.get("WWF Superstars", {})
    check("WWF Superstars: a season of S01E01 files and two broadcasts", sorted(superstars) == [1, 1987, 1997] and len(superstars[1]) == 17, sorted(superstars))
    check("its 1997 broadcast is E105", 105 in superstars.get(1997, {}))
    nwa = found.get("NWA Worldwide", {}).get(1990, {})
    check("NWA Worldwide 1990: 30 broadcasts", len(nwa) == 30, len(nwa))
    halves = nwa.get(728, {}).get("Media", [{}])[0].get("Part", [])
    check("its July 28 broadcast is one episode in two parts", len(halves) == 2, len(halves))
    nitro = found.get("WCW Monday Nitro Chasing That W", {})
    check("September 1995 of Nitro", sorted(nitro.get(1995, {})) == [904, 911, 918, 925], sorted(nitro.get(1995, {})))
    prime = found.get("Prime Time Wrestling", {})
    check("Prime Time Wrestling, named, numbered 1 to 4", sorted(prime.get(1, {})) == [1, 2, 3, 4], sorted(prime.get(1, {})))
    # Everything rex shows plays from one of the addon's ids.
    check("rex shows 56 + 2 + 17 + 31 + 4 + 4 files", len(feed()) == 114, len(feed()))


def play():
    found = shows()
    for what, episode in [
        ("Dragnet S01E01", found["Dragnet (1951)"][1][1]),
        ("NWA Worldwide 1990-01-06", found["NWA Worldwide"][1990][106]),
        ("WWF Superstars 1987-01-10", found["WWF Superstars"][1987][110]),
    ]:
        part = episode["Media"][0]["Part"][0]
        url = "%s%s?X-Plex-Token=%s" % (REX, part["key"], TOKEN)
        run = subprocess.run([FFMPEG, "-nostdin", "-hide_banner", "-v", "error", "-i", url, "-t", "20", "-map", "0:v:0", "-map", "0:a:0?", "-f", "null", "-"],
                             capture_output=True, text=True, timeout=600)
        check("%s plays: 20 s decoded through rex" % what, run.returncode == 0 and not run.stderr.strip(), run.stderr.strip()[-300:])
        probe = subprocess.run([FFMPEG.replace("ffmpeg", "ffprobe"), "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", url], capture_output=True, text=True, timeout=300)
        print("    %s: %s s, rex says %s ms" % (part["key"], probe.stdout.strip(), episode.get("duration")))


steps = {"films": films, "upgraded": upgraded, "wrestle": wrestle, "play": play}
if sys.argv[1] == "synced":
    synced(sys.argv[2])
else:
    steps[sys.argv[1]]()
sys.exit(1 if failed else 0)
