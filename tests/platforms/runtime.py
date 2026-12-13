"""Exercise supervised servers, Silo packages, private torrents and archives."""

import hashlib
import io
import json
import os
import zipfile
from pathlib import Path
from xml.etree import ElementTree

import bridge
import servers
from support import artifact, check, command, eventually, make_film, read, verify_range

RUST = "rust@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6"
WHEEL = "https://files.pythonhosted.org/packages/ed/79/72b8c40f67eb8b9c690a149fb92b665ef44d6d552bb99a6e1b6beedf6e56/libtorrent-2.1.3-cp311-cp311-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"
SHA = "c16aa6344533d272d9a04ebee8e6f1956e72c66b80f5ae29eac4262227566ebf"


def archives(root, cache):
    return exercise(root, cache, True)


def stream_server(root, cache):
    return exercise(root, cache, native=True)


def exercise(root, cache, archive=False, native=False):
    from rex_native import STREAM_SERVER, Archives, Engine

    root.mkdir()
    film = make_film(root / "movies")
    if archive:
        command("7z", "a", "-mx=1", "-mmt=1", film.parent / "film.7z", film)
        (film.parent / "nested.rar").write_bytes(
            artifact(
                cache,
                "https://raw.githubusercontent.com/markokr/rarfile/d2f7df6fc843dae356fd6b0a85971dc36fd6e757/test/files/rar3-subdirs.rar",
                "d3d4bd8c90b22fa01c11f460589499de06f9d28e076ec3762eea738c0903e874",
            )
        )
        service = Archives(root / "state", "archives", "local")
        spec = {
            "image": os.environ["ARCHIVE_IMAGE"],
            "origins": ["http://seed:8080"],
            "quotaBytes": 12 * 1024 * 1024,
        }
    elif native:
        service = Engine(root / "state", "stream-server", "local")
        spec = {"image": os.environ["STREMIO_SERVER_IMAGE"]}
        digest = STREAM_SERVER[1]
    else:
        binary = Path(os.environ["STREMIO_RUNTIME_BIN"]).resolve()
        service = Engine(root / "state", "stremio-runtime", "local")
        digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        spec = {"binary": str(binary), "sha256": digest, "image": RUST}
    with zipfile.ZipFile(io.BytesIO(artifact(cache, WHEEL, SHA))) as wheel:
        wheel.extractall(root / "wheel")
    try:
        service.start(spec, cache)
        check(
            command(
                "docker", "network", "inspect", "-f", "{{.Internal}}", service.network
            )
            == "true",
            "Expected isolated network",
        )
        ip = command(
            "docker",
            "run",
            "-d",
            "--read-only",
            "--cap-drop=ALL",
            "--network",
            service.name,
            "--network-alias",
            "seed",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "-v",
            f"{film.parent}:/movies:ro",
            "-v",
            f"{root}/wheel:/wheel:ro",
            "-e",
            "PYTHONPATH=/wheel",
            "-v",
            f"{Path(__file__).with_name('seed.py').resolve()}:/seed.py:ro",
            RUST,
            "python3",
            "-B",
            "/seed.py",
        )
        try:
            address = command(
                "docker",
                "inspect",
                "-f",
                "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
                ip,
            )
            url = "http://" + address + ":8080"

            def state():
                return json.loads(read(url + "/seed"))

            initial = eventually(state)
            check(initial["uploaded"] == 0, "Unexpected peer")
            cfg = {
                "addons": [url + "/manifest.json"],
                "local_server": url,
                "streaming_server": service.url,
                "catalogs": ["movie/local"],
                "limit": 1,
            }
            if archive:
                from urllib.error import HTTPError

                for invalid in [
                    url + "/archive.zip",
                    "http://seed:8080/redirect",
                    "http://seed:8080/oversized",
                ]:
                    try:
                        read(service.url + "/zip/create", {"urls": [invalid]})
                    except HTTPError as exc:
                        check(exc.code == 400, "Wrong archive rejection")
                    else:
                        raise AssertionError("Unexpected archive acceptance")
                token = json.loads(
                    read(
                        service.url + "/rar/create",
                        {
                            "urls": ["http://seed:8080/nested.rar"],
                            "fileMustInclude": ["long fn"],
                        },
                    )
                )["key"]
                check(
                    read(service.url + "/rar/stream?key=" + token) == b"long fn\n",
                    "Wrong RAR member",
                )
                del cfg["streaming_server"]
                cfg.update(
                    archive_server=service.url,
                    archive_origins=spec["origins"],
                    catalogs=["movie/archive"],
                    limit=4,
                )
            with bridge.synced(root / "stack", "stremio", cfg) as (
                rex,
                h,
                items,
                held,
                version,
            ):
                count = 4 if archive else 1
                check(
                    len(items) == count and not held,
                    f"Missing film. Seed stats {state()}",
                )
                for item in items:
                    xml = ElementTree.fromstring(
                        read(
                            rex + "/library/metadata/" + str(item["ratingKey"]),
                            headers=h,
                        )
                    )
                    link = rex + xml.find(".//Part").get("key")
                    verify_range(link, h, film, 0)
                    verify_range(link, h, film, film.stat().st_size - 2048)
                    check(
                        read(link, headers=h) == film.read_bytes(), "Playback differs"
                    )
                if archive:
                    return {
                        "addon": version,
                        "image": spec["image"],
                        "ranges": 2 * count,
                        "bytes_each": film.stat().st_size,
                        "formats": ["zip", "tar", "tgz", "7zip"],
                        "rar_member_bytes": 8,
                        "denied": ["origin", "redirect", "quota"],
                    }
                sent = eventually(
                    lambda: (
                        s if (s := state()["uploaded"]) >= film.stat().st_size else None
                    )
                )
                return {
                    "addon": version,
                    "engine_sha256": digest,
                    "ranges": 2,
                    "bytes": film.stat().st_size,
                    "peer_upload": sent,
                    "announces": state()["announces"],
                }
        finally:
            command("docker", "rm", "-fv", ip)
    finally:
        service.close()


def catalogs(root, cache):
    """Smoke-test pinned SDK identities in a worker without external networking."""
    import base64

    import worker
    from rex_native import catalog, silo

    root.mkdir()
    packages = root / "packages"
    entries = {}
    for source in ("official", "community"):
        for package in catalog(cache, source):
            m = package["manifest"]
            key = m["plugin_id"]
            spec = {
                "catalog": source,
                "plugin": key,
                "version": m["version"],
                "worker": {"allow": ["manifest", "HttpRoutes.Handle"]},
            }
            entry = silo(cache, packages, spec)
            entry["binary"] = "/packages/bin/" + entry["sha256"]
            entries[key] = entry
    check(len(entries) == 18, "Unexpected catalog count")
    cfg = root / "config.json"
    cfg.write_text(json.dumps({"installations": entries}))
    cfg.chmod(0o600)
    data = root / "platforms"
    data.mkdir(mode=0o700)
    binary = Path(os.environ["REX_PLATFORMS_BIN"]).resolve()
    with worker.manager(root) as api:
        container = command(
            "docker",
            "run",
            "-d",
            "--network",
            "none",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=512",
            "--memory=1g",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,size=64m",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "-v",
            f"{packages}:/packages:ro",
            "-v",
            f"{cfg}:/config.json:ro",
            "-v",
            f"{binary}:/worker:ro",
            "-v",
            f"{data}:/data",
            RUST,
            "/worker",
            "-config",
            "/config.json",
            "-data",
            "/data",
        )
        try:
            eventually(api.listing)
            loaded = {}
            for key, entry in entries.items():
                try:
                    m = api.call(key, "manifest")
                except Exception as exc:
                    raise AssertionError("Manifest failed for " + key) from exc
                check(
                    m["pluginId"] == key and m["version"] == entry["version"],
                    "Wrong SDK identity",
                )
                loaded[key] = m["version"]
            sizes = {}
            for key, path in [
                ("silo.auth.ldap", "/assets/ldap.svg"),
                ("silo.auth.oidc", "/assets/sso.svg"),
            ]:
                result = api.call(key, "HttpRoutes.Handle", method="GET", path=path)
                body = base64.b64decode(result["body"])
                check(
                    result["statusCode"] == 200
                    and b"<svg" in body
                    and b"</svg>" in body,
                    "Missing icon",
                )
                check(
                    api.call(
                        key,
                        "HttpRoutes.Handle",
                        method="GET",
                        path="/assets/missing.svg",
                    )["statusCode"]
                    == 404,
                    "Missing route returned success",
                )
                sizes[key] = len(body)
            return {"loaded": loaded, "svg_bytes": sizes}
        finally:
            command("docker", "rm", "-fv", container)


def managed(root, cache):
    """Two cold launches with the same server state and the actual operator CLI."""
    import secrets
    import subprocess
    import sys

    import worker

    root.mkdir()
    film = make_film(root / "movies")
    state = root / "state"
    state.mkdir(mode=0o700)
    entry = json.loads((servers.NATIVE / "servers.json").read_text())["emby"]
    entry["libraries"] = {"Lab": {"type": "movies", "path": str(film.parent)}}
    entry["worker"]["allow"].append("GET /Items")
    (state / "cache").mkdir()
    for package in entry["packages"].values():
        digest = package["sha256"]
        if (cache / digest).exists():
            (state / "cache" / digest).write_bytes((cache / digest).read_bytes())
    tcp = bridge.port()
    rex = "http://127.0.0.1:" + tcp
    cfg = root / "config.json"
    cfg.write_text(
        json.dumps(
            {
                "rex": {"url": rex},
                "native": {"local": entry},
                "imports": {"emby": {"instance": "local", "libraries": ["Lab"]}},
            }
        )
    )
    cfg.chmod(0o600)
    token = secrets.token_hex(18)
    password = secrets.token_hex(18)
    with bridge.process(
        root,
        "REX_BIN",
        "--port",
        tcp,
        "--host",
        "127.0.0.1",
        "--catalog",
        root / "rex.db",
        "--no-state",
        "--gdm",
        "off",
        "--token",
        token,
    ) as alive:
        eventually(lambda: alive() or read(rex + "/identity"))
        for run in range(2):
            port = bridge.port()
            api_url = "http://127.0.0.1:" + port + "/api"
            api = worker.API(api_url, token)
            with (root / "operator.log").open("ab") as out:
                proc = subprocess.Popen(
                    [
                        sys.executable,
                        "-B",
                        servers.NATIVE / "rex_native.py",
                        "--config",
                        cfg,
                        "--state",
                        state,
                        "--worker",
                        os.environ["REX_PLATFORMS_BIN"],
                        "--host",
                        os.environ["REX_ADDONS_BIN"],
                        "--port",
                        port,
                    ],
                    stdout=out,
                    stderr=out,
                    env={
                        "PATH": os.environ["PATH"],
                        "HOME": os.environ["HOME"],
                        "REX_NATIVE_LOCAL_PASSWORD": password,
                        "REX_ADDONS_TOKEN": token,
                    },
                )
                try:

                    def ready(proc=proc, api=api):
                        check(proc.poll() is None, "Supervisor exited during startup")
                        return api.listing()

                    eventually(ready, 300)
                    plugins = api.call("local", "GET /Plugins")
                    check(
                        any(x["Name"] == "Playback Reporting" for x in plugins),
                        "Missing Emby plugin",
                    )
                    eventually(
                        lambda api=api: api.call(
                            "local",
                            "GET /Items",
                            query={"Recursive": "true", "IncludeItemTypes": "Movie"},
                        )["Items"],
                        120,
                    )

                    def synced():
                        return [
                            x
                            for x in json.loads(
                                read(rex + "/rex/feed/addon-emby/items")
                            ).get("items", [])
                            if not x.get("deleted")
                        ]

                    item = eventually(synced, 90)[0]
                    headers = {"X-Plex-Token": token}
                    xml = ElementTree.fromstring(
                        read(
                            rex + "/library/metadata/" + str(item["ratingKey"]),
                            headers=headers,
                        )
                    )
                    verify_range(rex + xml.find(".//Part").get("key"), headers, film, 0)
                finally:
                    proc.terminate()
                    proc.wait(100)
                check(
                    proc.returncode == 0 and not (state / "worker.json").exists(),
                    "Unclean shutdown",
                )
    return {"launches": 2, "ranges": 2, "plugin": "Playback Reporting"}
