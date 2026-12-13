"""Kodi resolver. No viewer secrets in plugin URLs or stream headers."""

import re
import sys
import uuid
from pathlib import Path

import xbmc
import xbmcgui
import xbmcplugin
import xbmcvfs
from timing import edl, fetch, plan, request


def resolve(base, target, rules, revision):
    sheet = fetch(base, target)
    if sheet["revision"] != revision:
        raise ValueError("the file or edits changed, reopen playback")
    key, part, audio = target.split("/")
    metadata = request(base, "/library/metadata/" + key)["MediaContainer"]["Metadata"]
    parts = [p for m in metadata[0]["Media"] for p in m["Part"] if str(p["id"]) == part]
    if len(parts) != 1:
        raise ValueError("ambiguous Part")
    tracks = [str(s["id"]) for s in parts[0]["Stream"] if s["streamType"] == 2]
    # Kodi loads the EDL once. A later local track switch cannot rebind the map.
    if tracks != [audio]:
        raise ValueError("choose a single-audio file")
    path = parts[0]["key"]
    if not re.fullmatch(r"/library/parts/" + part + r"/(?:[0-9]+/)?file\.[A-Za-z0-9]+", path):
        raise ValueError("unexpected part URL")
    edits = edl(plan(sheet, rules))
    if not edits:
        raise ValueError("no matching edits")
    return base.rstrip("/") + path, edits


def run(argv):
    handle = int(argv[1])
    dialog = xbmcgui.Dialog()
    if not argv[2]:
        item = xbmcgui.ListItem(label="Play a rex Part with edits")
        item.setProperty("IsPlayable", "true")
        xbmcplugin.addDirectoryItem(handle, argv[0] + "?play=1", item, False)
        xbmcplugin.endOfDirectory(handle)
        return
    try:
        version = re.match(r"\d+", xbmc.getInfoLabel("System.BuildVersion"))
        if not version or int(version.group()) < 23:
            raise ValueError("Kodi 23 with EDLPath is required")
        base = dialog.input("rex address including http:// and port").strip()
        target = dialog.input("Rating key / Part ID / audio stream ID").strip()
        if not base or not target:
            raise ValueError("playback cancelled")
        sheet = fetch(base, target)
        categories = sorted({r["category"] for r in sheet["ranges"]})
        if not categories:
            raise ValueError("no published edits")
        rules = {}
        for category in categories:
            choice = dialog.select(category, ["Leave unchanged", "Mute all sound", "Skip once"])
            if choice < 0:
                raise ValueError("playback cancelled")
            rules[category] = ("ignore", "mute", "skip")[choice]
        url, edits = resolve(base, target, rules, sheet["revision"])
        folder = Path(xbmcvfs.translatePath("special://temp/plugin.video.rextimed/"))
        folder.mkdir(parents=True, exist_ok=True)
        for previous in folder.glob("*.edl"):
            if re.fullmatch("[0-9a-f]{32}", previous.stem):
                previous.unlink()
        local = folder / (uuid.uuid4().hex + ".edl")
        local.write_text(edits, encoding="ascii")
        item = xbmcgui.ListItem(path=url)
        item.setProperty("EDLPath", str(local))
        xbmcplugin.setResolvedUrl(handle, True, item)
    except (ValueError, KeyError, TypeError, IndexError, OSError) as exc:
        dialog.ok("rex timed playback", str(exc))
        xbmcplugin.setResolvedUrl(handle, False, xbmcgui.ListItem())


if __name__ == "__main__":
    run(sys.argv)
