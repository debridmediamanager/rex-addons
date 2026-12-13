import secrets
import sqlite3
import time
from contextlib import closing
from urllib.parse import urlencode

from support import check, eventually, verify_range


def plugins(server):
    loaded = {
        x["Name"]: x["Version"]
        for x in server.api("/Plugins")
        if x.get("Status", "Active") == "Active"
    }
    expected = (
        {"Playback Reporting": "2.1.0.7", "Nfo Metadata": "1.0.86.0"}
        if server.emby
        else {
            "Reports": "20.0.0.0",
            "Chapter Segments Provider": "5.0.0.0",
            "Subtitle Extract": "8.0.0.0",
        }
    )
    check(
        loaded.items() >= expected.items(),
        "Expected plugin versions are missing or inactive",
    )
    return expected


def run_task(server, key):
    def task():
        return next(t for t in server.api("/ScheduledTasks") if t.get("Key") == key)

    before = eventually(lambda: t if (t := task())["State"] == "Idle" else None)
    server.api("/ScheduledTasks/Running/" + before["Id"], {})

    def finished():
        t = task()
        result = t.get("LastExecutionResult")
        if (
            t["State"] == "Idle"
            and result
            and result != before.get("LastExecutionResult")
        ):
            check(result["Status"] == "Completed", key + " failed")
            return True

    eventually(finished)


def segments(server):
    run_task(server, "TaskExtractMediaSegments")
    rows = server.api("/MediaSegments/" + server.item["Id"])["Items"]
    spans = {row["Type"]: [row["StartTicks"], row["EndTicks"]] for row in rows}
    check(
        len(rows) == 2
        and spans
        == {"Intro": [0, 30000000], "Outro": [90000000, server.item["RunTimeTicks"]]},
        "Incorrect chapter boundaries",
    )
    return spans


def extract(server):
    run_task(server, "ExtractSubtitles")
    files = list((server.config / "data/subtitles").rglob("*.srt"))
    check(len(files) == 1, "Expected one extracted subtitle")
    text = files[0].read_text()
    check(
        "The violet lighthouse" in text
        and "00:00:01," in text
        and "--> 00:00:04," in text,
        "Wrong extracted cue or timing",
    )
    return {"subtitle": files[0].name, "cues": text.count("-->")}


def reports(server):
    path = "/Reports/Items?ReportView=ReportData&DisplayType=Screen&IncludeItemTypes="
    rows = server.api(path + "Movie")["Rows"]
    check(
        len(rows) == 1
        and rows[0]["Id"] == server.item["Id"]
        and rows[0]["HasSubtitles"],
        "Expected the subtitled film in Reports",
    )
    check(any(c["Name"] == "Orbit" for c in rows[0]["Columns"]), "Missing report title")
    check(
        server.api(path + "Episode")["TotalRecordCount"] == 0,
        "Episode filter leaked a movie",
    )
    return {"movies": 1, "episodes": 0}


def nfo(server):
    check(
        server.item["Name"] == "Orbit from NFO"
        and server.item["Overview"] == "The paper observatory",
        "NFO was not applied",
    )
    return {"title": server.item["Name"], "plot": server.item["Overview"]}


def playback(server):
    db = server.config / "data/playback_reporting.db"

    def activity():
        if not db.exists():
            return []
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            return conn.execute(
                "SELECT ItemId,UserId,ItemName,ClientName,DeviceName,PlayDuration FROM PlaybackActivity"
            ).fetchall()

    check(not activity(), "Unexpected pre-existing playback history")
    item = server.item
    media = item["MediaSources"][0]["Id"]
    url = (
        server.url
        + "/Videos/"
        + item["Id"]
        + "/stream?"
        + urlencode({"Static": "true", "MediaSourceId": media})
    )
    body = {
        "ItemId": item["Id"],
        "MediaSourceId": media,
        "CanSeek": True,
        "IsPaused": False,
        "PositionTicks": 0,
        "PlaySessionId": secrets.token_hex(16),
        "PlayMethod": "DirectPlay",
    }
    server.api("/Sessions/Playing", body)
    try:
        verify_range(url, server.headers, server.film, 0)
        time.sleep(2)
        body["PositionTicks"] = 20000000
        server.api("/Sessions/Playing/Progress", body)
        verify_range(
            url, server.headers, server.film, server.film.stat().st_size - 2048
        )
        time.sleep(2)
    finally:
        body["PositionTicks"] = 40000000
        server.api("/Sessions/Playing/Stopped", body)

    def recorded():
        rows = activity()
        if rows and rows[0][-1] > 0:
            return rows

    rows = eventually(recorded, 25)
    check(
        len(rows) == 1
        and rows[0][:-1]
        == (str(item["Id"]), server.user, item["Name"], "AddonLab", "Isolated"),
        "Wrong history attribution",
    )
    return {"history_rows": len(rows), "played_seconds": rows[0][-1], "ranges": 2}
