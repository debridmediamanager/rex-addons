"""Common primitives for real plugin exercises. No shared server credentials."""

import hashlib
import json
import subprocess
import time
from urllib.error import URLError
from urllib.request import Request, urlopen


def command(*args, timeout=90):
    return subprocess.check_output(args, timeout=timeout, text=True).strip()


def request(url, body=None, headers=None, *, method=None, timeout=20):
    headers = dict(headers or {})
    headers.setdefault("User-Agent", "rex-addon-tests/1.0")
    if isinstance(body, dict):
        headers["Content-Type"] = "application/json"
        body = json.dumps(body).encode()
    return urlopen(
        Request(url, data=body, headers=headers, method=method), timeout=timeout
    )


def read(url, *args, **kwargs):
    with request(url, *args, **kwargs) as response:
        return response.read()


def eventually(fn, timeout=45):
    deadline = time.monotonic() + timeout
    error = None
    while time.monotonic() < deadline:
        try:
            result = fn()
            if result:
                return result
        except (URLError, TimeoutError, ConnectionError) as exc:
            error = exc
        time.sleep(0.5)
    raise TimeoutError(f"{fn.__name__} did not become ready") from error


def artifact(cache, url, sha):
    cache.mkdir(parents=True, exist_ok=True)
    file = cache / sha
    data = file.read_bytes() if file.exists() else read(url, timeout=90)
    if hashlib.sha256(data).hexdigest() != sha:
        raise AssertionError(f"Checksum mismatch for {url}")
    if not file.exists():
        file.write_bytes(data)
    return data


def make_film(folder):
    folder.mkdir()
    (folder / "test.srt").write_text(
        "1\n00:00:01,000 --> 00:00:04,500\nThe violet lighthouse\n"
    )
    (folder / "chapters.txt").write_text(
        ";FFMETADATA1\n"
        + "".join(
            f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={end}\ntitle={title}\n"
            for start, end, title in [
                (0, 3000, "Opening"),
                (3000, 9000, "Story"),
                (9000, 12000, "Credits"),
            ]
        )
    )
    film = folder / "Orbit (2024).mkv"
    command(
        "ffmpeg",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=s=480x270:r=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=660",
        "-i",
        folder / "test.srt",
        "-i",
        folder / "chapters.txt",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-map_chapters",
        "3",
        "-c:v",
        "libx264",
        "-threads",
        "1",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-c:s",
        "srt",
        "-metadata:s:s:0",
        "language=eng",
        "-t",
        "12",
        film,
    )
    (folder / "test.srt").unlink()
    (folder / "chapters.txt").unlink()
    return film


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def verify_range(url, headers, film, start):
    end = start + 2047
    with request(url, headers={**headers, "Range": f"bytes={start}-{end}"}) as response:
        check(response.status == 206, "Range request did not return 206")
        check(
            response.headers["Content-Range"]
            == f"bytes {start}-{end}/{film.stat().st_size}",
            "Incorrect range boundaries",
        )
        with film.open("rb") as source:
            source.seek(start)
            check(
                response.read(2049) == source.read(2048),
                "Returned bytes differ from the original movie",
            )
