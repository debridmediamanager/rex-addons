#!/usr/bin/env python3
"""Operator-only native addon provisioning for Linux. Requires a local Docker Engine."""

import argparse
import contextlib
import fcntl
import hashlib
import io
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

IMAGES = {
    "jellyfin": "jellyfin/jellyfin@sha256:fea863d0cd9ec445985d9c75fc6ed64e38a1d2766cf0c250a33d553f4fc1b771",
    "emby": "emby/embyserver@sha256:3aafff933d3f28d23ed0bc201022abe71c0aa80deb17177566c726b9bbc686c6",
}
CATALOGS = {
    "official": (
        "https://raw.githubusercontent.com/Silo-Server/silo-plugins/826917fd77725594747889dda1460b4f27d84323/manifest.json",
        "121baabe6d9e5a18718cfec69a7aa18c039f70b40b7fdb2f49ce4abe2a1c8764",
    ),
    "community": (
        "https://raw.githubusercontent.com/Silo-Community/silo-plugins/558c7f55b74a8a8ef1907ae44e15c69994a8a242/manifest.json",
        "4ca44e25a02e6f4e3007cec0bf5504dd5d5b0a689a7d958a741e1263070cd940",
    ),
}
LIMIT = 256 * 1024 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def name(value):
    require(
        isinstance(value, str)
        and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,80}", value),
        "Invalid name",
    )
    return value


def private(path):
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    s = path.lstat()
    require(
        stat.S_ISDIR(s.st_mode) and not s.st_mode & 0o077 and s.st_uid == os.getuid(),
        "Use a private state directory owned by this user (0700)",
    )


def write(path, data, mode=0o600):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(data)
        os.fchmod(tmp.fileno(), mode)
    os.replace(tmp.name, path)


def https(url):
    p = urlsplit(url)
    require(
        p.scheme == "https" and p.hostname and not p.username and not p.password,
        "Expected HTTPS artifact URL",
    )
    return url


class Redirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return super().redirect_request(req, fp, code, msg, headers, https(newurl))


def package(cache, url, digest):
    require(re.fullmatch("[a-f0-9]{64}", digest), "A SHA-256 pin is required")
    cache.mkdir(parents=True, exist_ok=True)
    path = cache / digest
    if path.exists():
        require(path.stat().st_size <= LIMIT, "Cached artifact too large")
        data = path.read_bytes()
    else:
        with build_opener(Redirect).open(
            Request(https(url), headers={"User-Agent": "rex-native/1.0"}), timeout=90
        ) as r:
            data = r.read(LIMIT + 1)
    require(
        len(data) <= LIMIT and hashlib.sha256(data).hexdigest() == digest,
        "Artifact size or SHA-256 mismatch",
    )
    if not path.exists():
        write(path, data)
    return data


def catalog(cache, source):
    if isinstance(source, str):
        require(source in CATALOGS, "Unknown catalog")
        url, digest = CATALOGS[source]
    else:
        url, digest = source["url"], source["sha256"]
    return json.loads(package(cache, url, digest))["plugins"]


# Linux glibc image that runs every pinned Silo catalog binary (see the
# catalogs test). Sandboxed plugins get only their binary, state and sockets.
SILO_IMAGE = (
    "rust@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6"
)
DIGEST = r"(?:[a-z0-9][a-z0-9._/:-]*@)?sha256:[0-9a-f]{64}"


def silo(cache, root, entry):
    require(
        not {"trusted", "sandbox"} & entry.get("worker", {}).keys(),
        "Set trusted or image on the Silo entry, not in worker",
    )
    trusted = entry.get("trusted", False)
    require(type(trusted) is bool, "trusted must be a boolean")
    plugin = name(entry["plugin"])
    version = name(entry["version"])
    matches = [
        p
        for p in catalog(cache, entry["catalog"])
        if p["manifest"]["plugin_id"] == plugin and p["manifest"]["version"] == version
    ]
    require(len(matches) == 1, "Silo package missing or ambiguous")
    row = matches[0]
    require(row["manifest"]["silo_api_version"] == "v1", "Unsupported Silo API")
    arch = {"x86_64": "amd64", "aarch64": "arm64"}[platform.machine()]
    binary = row["binaries"]["linux/" + arch]
    digest = binary["checksum"]
    data = package(cache, binary["url"], digest)
    path = root / "bin" / digest
    path.parent.mkdir(parents=True, exist_ok=True)
    write(path, data, 0o500)
    worker = {
        **entry.get("worker", {}),
        "kind": "silo",
        "plugin": plugin,
        "version": version,
        "sha256": digest,
        "binary": str(path),
    }
    if trusted:
        # Legacy direct execution with the worker's own permissions.
        require(
            "image" not in entry and not entry.get("online"),
            "A trusted Silo program runs without a sandbox",
        )
        worker["trusted"] = True
        return worker
    image = entry.get("image", SILO_IMAGE)
    require(re.fullmatch(DIGEST, image), "Pin the Silo sandbox image by digest")
    # The worker never pulls, so a missing image fails closed at launch.
    try:
        docker("image", "inspect", "--format", "{{.Id}}", image)
    except subprocess.CalledProcessError:
        docker("pull", image)
    worker["sandbox"] = {"image": image, "network": "none"}
    return worker


def unpack(data, folder):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        require(
            len(entries) <= 4096 and sum(e.file_size for e in entries) <= LIMIT,
            "Oversized plugin archive",
        )
        for info in entries:
            parts = info.filename.rstrip("/").split("/")
            require(
                all(
                    p not in ("", ".", "..") and "\\" not in p and ":" not in p
                    for p in parts
                )
                and not stat.S_ISLNK(info.external_attr >> 16),
                "Unsafe plugin archive member",
            )
            if info.is_dir():
                continue
            dest = folder.joinpath(*parts)
            dest.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(info) as src, dest.open("xb") as f:
                shutil.copyfileobj(src, f)
    require(any(folder.rglob("*.dll")), "Plugin archive contains no .NET assembly")


def install(cache, plugins, spec):
    for folder, item in spec.items():
        dest = plugins / name(folder)
        data = package(cache, item["url"], item["sha256"])
        if dest.exists():
            if dest.is_dir():
                require(
                    (dest / ".rex-pin").read_text() == item["sha256"],
                    "Use a fresh instance for a different plugin version",
                )
            else:
                require(
                    dest.read_bytes() == data, "Existing DLL has a different digest"
                )
            continue
        if folder.lower().endswith(".dll"):
            write(dest, data)
        else:
            with tempfile.TemporaryDirectory(dir=plugins.parent) as tmp:
                stage = Path(tmp) / "plugin"
                unpack(data, stage)
                (stage / ".rex-pin").write_text(item["sha256"])
                stage.rename(dest)


class Direct(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def request(url, headers, body=None, method=None):
    data = None if body is None else json.dumps(body).encode()
    req = Request(
        url,
        data=data,
        headers={
            **headers,
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
        method=method,
    )
    with build_opener(ProxyHandler({}), Direct).open(req, timeout=30) as reply:
        result = reply.read(16 * 1024 * 1024 + 1)
        require(len(result) <= 16 * 1024 * 1024, "Oversized API response")
        return json.loads(result) if result else None


def docker(*args):
    return subprocess.check_output(["docker", *args], text=True, timeout=300).strip()


class Runtime:
    def __init__(self, root, kind, instance, online=False):
        self.root = root
        self.kind = kind
        self.name = (
            "rex-native-"
            + hashlib.sha256(str(root.resolve()).encode()).hexdigest()[:16]
        )
        self.instance = instance
        self.online = online
        self.container = None
        self.network = None

    def start(self, image, flags, port, command=()):
        require(
            re.fullmatch(r"(?:[a-zA-Z0-9._:/-]+@)?sha256:[0-9a-f]{64}", image),
            "Pin the Docker image by digest",
        )
        self.network = docker(
            "network", "create", *(() if self.online else ("--internal",)), self.name
        )
        self.container = docker(
            "run",
            "-d",
            "--name",
            self.name,
            "--network",
            self.name,
            "--security-opt=no-new-privileges",
            "--pids-limit=1024",
            *flags,
            image,
            *command,
        )
        ip = docker(
            "inspect",
            "-f",
            "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
            self.container,
        )
        require(ip, "Missing Docker bridge address")
        self.url = f"http://{ip}:{port}"

    def close(self):
        try:
            if self.container:
                try:
                    docker("stop", "--timeout", "15", self.container)
                finally:
                    docker("rm", "-fv", self.container)
                self.container = None
        finally:
            if self.network:
                docker("network", "rm", self.network)
                self.network = None


def mount(path, destination, ro=True):
    path = path.resolve(strict=True)
    require(
        ":" not in str(path) and "," not in str(path), "Unsupported bind mount name"
    )
    return [
        "--mount",
        f"type=bind,src={path},dst={destination}" + (",readonly" if ro else ""),
    ]


def wait(probe, retry=(502, 503, 504)):
    until = time.monotonic() + 240
    while True:
        try:
            return probe()
        except (URLError, ConnectionError, TimeoutError) as err:
            if isinstance(err, HTTPError) and err.code not in retry:
                raise
            if time.monotonic() > until:
                raise
            time.sleep(0.5)


class Media(Runtime):
    def __init__(self, root, kind, instance, cache, entry):
        super().__init__(root, kind, instance, entry.get("online", False))
        self.emby = kind == "emby"
        self.config = root / "config"
        self.cache = cache
        self.entry = entry
        self.headers = {
            "Authorization": f'MediaBrowser Client="rex-native", Device="Linux", DeviceId="{self.name}", Version="1.0"'
        }

    def api(self, path, body=None):
        return request(self.url + path, self.headers, body)

    def await_scan(self):
        # A refresh is asynchronous. Let the server publish the task before
        # counting two consecutive idle observations.
        idle = 0
        deadline = time.monotonic() + 1800
        while time.monotonic() < deadline:
            time.sleep(2)
            scans = [
                t
                for t in self.api("/ScheduledTasks")
                if t.get("Key") == "RefreshLibrary"
            ]
            require(len(scans) == 1, "Library scan task missing")
            task = scans[0]
            result = task.get("LastExecutionResult") or {}
            idle = (
                idle + 1
                if task.get("State") == "Idle" and result.get("Status") == "Completed"
                else 0
            )
            if idle == 2:
                return
        raise TimeoutError("Library scan did not finish")

    def start(self, password):
        require(
            password and len(password) >= 12,
            "Supply a password of at least 12 characters",
        )
        spec = self.entry
        self.headers.pop("X-Emby-Token", None)
        self.headers["Authorization"] = self.headers["Authorization"].split(", Token=")[
            0
        ]
        plugins = self.config / "plugins"
        plugins.mkdir(parents=True, exist_ok=True)
        install(self.cache, plugins, spec.get("packages", {}))
        uid, gid = str(os.getuid()), str(os.getgid())
        flags = (
            ["-e", "UID=" + uid, "-e", "GID=" + gid, "-e", "GIDLIST=" + gid]
            if self.emby
            else ["--user", uid + ":" + gid]
        )
        flags += mount(self.config, "/config", False)
        libraries = spec.get("libraries", {})
        for key, lib in libraries.items():
            src = Path(lib["path"])
            require(
                src.is_absolute()
                and src.is_dir()
                and not src.resolve().is_relative_to(self.root.resolve())
                and not self.root.resolve().is_relative_to(src.resolve()),
                "Use an absolute media directory separate from the server state",
            )
            flags += mount(src, "/media/" + name(key))
        super().start(spec.get("image", IMAGES[self.kind]), flags, 8096)
        if self.emby:
            self.url += "/emby"
        # Public info can report an incomplete wizard during a normal restart.
        # Only a new installation may ever enter the setup workflow.
        initialized = self.root / "initialized"
        if not initialized.exists():
            # Jellyfin answers public identity while the startup API is still unavailable.
            wait(lambda: self.api("/Startup/User"), (500, 502, 503, 504))
            self.api(
                "/Startup/Configuration",
                {
                    "UICulture": "en-US",
                    "MetadataCountryCode": "US",
                    "PreferredMetadataLanguage": "en",
                },
            )
            self.api("/Startup/User", {"Name": "Operator", "Password": password})
            self.api(
                "/Startup/RemoteAccess",
                {"EnableRemoteAccess": False, "EnableAutomaticPortMapping": False},
            )
            self.api("/Startup/Complete", {})
            write(initialized, self.kind.encode())
        require(initialized.read_text() == self.kind, "Server type changed")
        # Emby can return 500 before its user database is ready on restart.
        # Probe without credentials. Never retry a failed login (401/403).
        wait(lambda: self.api("/Users/Public"), (500, 502, 503, 504))
        auth = wait(
            lambda: self.api(
                "/Users/AuthenticateByName", {"Username": "Operator", "Pw": password}
            )
        )
        self.user = auth["User"]["Id"]
        self.token = auth["AccessToken"]
        if self.emby:
            self.headers["X-Emby-Token"] = self.token
        else:
            self.headers["Authorization"] += f', Token="{self.token}"'
        loaded = {
            x["Name"]: x["Version"]
            for x in self.api("/Plugins")
            if x.get("Status", "Active") == "Active"
        }
        require(
            spec.get("expect", {}).items() <= loaded.items(),
            "Required plugin missing or inactive",
        )
        if libraries:
            existing = {x["Name"]: x for x in self.api("/Library/VirtualFolders")}
            for key, lib in libraries.items():
                target = "/media/" + key
                if key in existing:
                    require(
                        existing[key]["Locations"] == [target],
                        "Existing library has different paths",
                    )
                    continue
                params = urlencode(
                    {
                        "name": key,
                        "collectionType": lib["type"],
                        "refreshLibrary": "true",
                    }
                )
                options = {
                    "PathInfos": [{"Path": target}],
                    "EnableRealtimeMonitor": False,
                    "EnableInternetProviders": self.online,
                }
                if not self.online and lib["type"] == "movies":
                    options["TypeOptions"] = [
                        {"Type": "Movie", "MetadataFetchers": [], "ImageFetchers": []}
                    ]
                self.api(
                    "/Library/VirtualFolders?" + params, {"LibraryOptions": options}
                )
            self.api("/Library/Refresh", {})
        return {
            **spec.get("worker", {}),
            "kind": self.kind,
            "url": self.url,
            "token": self.token,
        }


RUST_IMAGE = (
    "rust@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6"
)
STREAM_SERVER = (
    "https://github.com/stremio-native/stream-server/releases/download/v0.1.8/stream-server-linux-amd64",
    "ae3c767ca0d2e9cdf3815df6ac2d714639df99090faba706376f80813490c5a6",
)


class Archives(Runtime):
    def start(self, spec, cache):
        self.root.mkdir(parents=True, exist_ok=True)
        private(self.root / "archives")
        self.origins = origins = spec["origins"]
        quota = spec["quotaBytes"]
        require(type(quota) is int and quota > 0, "Set quotaBytes")
        require(
            isinstance(origins, list)
            and origins
            and all(
                isinstance(s, str) and re.fullmatch(r"https?://[A-Za-z0-9.:-]+", s)
                for s in origins
            ),
            "Supply exact archive origins",
        )
        flags = [
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--cap-drop=ALL",
            "--read-only",
            "--security-opt=no-new-privileges",
            "--pids-limit=64",
            "--memory=128m",
            "-e",
            "ORIGINS=" + json.dumps(origins),
            "-e",
            "QUOTA=" + str(quota),
            *mount(self.root / "archives", "/archives", False),
            *mount(Path(__file__).with_name("archives.py"), "/archives.py"),
        ]
        super().start(spec["image"], flags, 11471, ["python3", "-B", "/archives.py"])
        wait(lambda: request(self.url + "/health", {}))


class Engine(Runtime):
    def start(self, spec, cache):
        native = self.kind == "stream-server"
        self.root.mkdir(parents=True, exist_ok=True)
        if native and "binary" not in spec:
            require(
                platform.machine() == "x86_64",
                "Provide a pinned binary for this architecture",
            )
            binary = self.root / "engine"
            write(binary, package(cache, *STREAM_SERVER), 0o500)
        else:
            binary = Path(spec["binary"]).resolve(strict=True)
            require(
                hashlib.sha256(binary.read_bytes()).hexdigest() == spec["sha256"],
                "Engine digest mismatch",
            )
        state = self.root / "data"
        private(state)
        (state / "tmp").mkdir(exist_ok=True)

        args = [
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--cap-drop=ALL",
            "--read-only",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,size=64m",
            "-e",
            "HOME=/state",
            "-e",
            "APP_PATH=/state",
            "-e",
            "TMPDIR=/state/tmp",
            "--workdir",
            "/state",
            "--entrypoint",
            "/engine",
        ]
        args += mount(binary, "/engine") + mount(state, "/state", False)
        super().start(
            spec["image"]
            if native
            else spec.get(
                "image",
                RUST_IMAGE,
            ),
            args,
            11470,
            ["--no-tray"] if native else ["--multi-user"],
        )
        wait(lambda: request(self.url + "/settings", {}))


def silo_network(stack, root):
    net = "rex-silo-" + hashlib.sha256(str(root.resolve()).encode()).hexdigest()[:16]
    docker("network", "create", net)

    def remove():
        # An abruptly killed worker can leave its container attached.
        for c in docker("ps", "-aq", "--filter", "network=" + net).split():
            docker("rm", "-f", c)
        docker("network", "rm", net)

    stack.callback(remove)
    return net


def stop_process(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(20)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def launch(stack, argv, extra=None):
    env = {k: os.environ[k] for k in ("PATH", "LANG", "HOME") if k in os.environ}
    proc = subprocess.Popen(argv, env={**env, **(extra or {})})
    stack.callback(stop_process, proc)
    return proc


def setup(stack, config, state, cache):
    entries = dict(config.get("installations", {}))
    services = {}
    for key, spec in config.get("native", {}).items():
        name(key)
        require(key not in entries, "Duplicate installation")
        kind = spec["kind"]
        root = state / ("instance-" + key)
        private(root)
        if kind == "silo":
            entries[key] = entry = silo(cache, root, spec)
            online = spec.get("online", False)
            require(isinstance(online, bool), "online must be a boolean")
            if online:
                # A dedicated bridge instead of none. It reaches the internet and
                # the LAN, including rex, so restrict egress separately.
                net = silo_network(stack, root)
                entry["sandbox"]["network"] = net
            continue
        require(isinstance(spec.get("online", False), bool), "online must be a boolean")
        if kind in ("stremio-runtime", "stream-server", "archives"):
            cls = Archives if kind == "archives" else Engine
            service = cls(root, kind, key, spec.get("online", False))
            stack.callback(service.close)
            service.start(spec, cache)
        else:
            require(kind in IMAGES, "Unknown native runtime")
            for lib in spec.get("libraries", {}).values():
                path = Path(lib["path"]).resolve()
                require(
                    not path.is_relative_to(state) and not state.is_relative_to(path),
                    "Never share supervisor state as media",
                )
            service = Media(root, kind, key, cache, spec)
            stack.callback(service.close)
            entries[key] = service.start(
                os.environ.get(
                    spec.get("passwordEnv", "REX_NATIVE_" + key.upper() + "_PASSWORD")
                )
            )
        services[key] = service
        print(key, service.url, flush=True)
    rex = config.get("rex", {})
    return {"rex": rex if rex.get("token") else {}, "installations": entries}, services


def bundle(config, state, services):
    # A separate host directory prevents overriding an existing installation.
    bundled = state / "bundled"
    bundled.mkdir(exist_ok=True)
    imports = config.get("imports", {})
    require(
        {p.name for p in bundled.iterdir()} <= imports.keys(),
        "Remove old bundled imports only in a fresh host directory",
    )
    for addon, options in imports.items():
        service = services[options["instance"]]
        expected = (
            ("stremio-runtime", "stream-server", "archives")
            if addon == "stremio"
            else (addon,)
        )
        require(
            addon in ("jellyfin", "emby", "stremio") and service.kind in expected,
            "Wrong import runtime",
        )
        repo = Path(__file__).resolve().parents[1]
        source = (repo if addon == "emby" else repo / "community") / "addons" / addon
        require(
            (source / "manifest.json").is_file(),
            "Initialize the community submodule for this import",
        )
        dest = bundled / addon
        dest.mkdir(exist_ok=True)
        for file in ("manifest.json", "main.js"):
            write(dest / file, (source / file).read_bytes())
        if addon == "stremio":
            settings = dict(options["settings"])
            if service.kind != "archives":
                settings["streaming_server"] = service.url
            archives = (
                services[options["archives"]] if "archives" in options else service
            )
            if archives.kind == "archives":
                settings.update(
                    archive_server=archives.url, archive_origins=archives.origins
                )
            else:
                require("archives" not in options, "Wrong archive service")
        else:
            service.await_scan()
            libs = options["libraries"]
            require(
                isinstance(libs, list)
                and libs
                and set(libs) <= service.entry["libraries"].keys(),
                "Choose explicit libraries",
            )
            settings = {
                "libraries": libs,
                "server": service.url,
                "token": service.token,
            }
        path = state / "host" / "addons" / addon
        path.mkdir(parents=True, exist_ok=True)
        for file in ("manifest.json", "main.js"):
            write(path / file, (source / file).read_bytes())
        write(path / "config.json", json.dumps(settings).encode())
    return bundled


def supervise(args, config, state):
    with contextlib.ExitStack() as stack:
        worker, services = setup(stack, config, state, state / "cache")
        spec = state / "worker.json"
        write(spec, json.dumps(worker).encode())
        stack.callback(spec.unlink, missing_ok=True)
        children = [
            launch(stack, [args.worker, "-config", spec, "-data", state / "worker"])
        ]
        socket = state / "worker" / "worker.sock"
        if args.host:
            token = os.environ.get("REX_ADDONS_TOKEN")
            require(token, "Set REX_ADDONS_TOKEN")
            bundled = bundle(config, state, services)
            env = {"REX_PLATFORMS_SOCKET": str(socket), "REX_ADDONS_TOKEN": token}
            if os.environ.get("REX_FEED_TOKEN"):
                env["REX_FEED_TOKEN"] = os.environ["REX_FEED_TOKEN"]
            children.append(
                launch(
                    stack,
                    [
                        args.host,
                        "--listen",
                        "127.0.0.1:" + str(args.port),
                        "--data",
                        state / "host",
                        "--rex",
                        config.get("rex", {}).get("url", "http://127.0.0.1:32400"),
                        "--bundled",
                        bundled,
                        "--ffprobe",
                        shutil.which("ffprobe") or "ffprobe",
                    ],
                    env,
                )
            )
        print("Worker socket", socket, flush=True)
        while True:
            time.sleep(2)
            require(all(p.poll() is None for p in children), "Host or worker stopped")
            if services:
                ids = [s.container for s in services.values()]
                health = docker(
                    "inspect",
                    "--format",
                    "{{.State.Running}}",
                    *ids,
                )
                require(health.splitlines() == ["true"] * len(ids), "Runtime stopped")


def main():
    import signal

    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--catalog", choices=CATALOGS)
    parser.add_argument("--config", type=Path)
    parser.add_argument("--worker", default="rex-platforms")
    parser.add_argument("--host")
    parser.add_argument("--port", default=32410, type=int)
    args = parser.parse_args()
    require(
        sys.platform == "linux" and os.getuid() != 0,
        "Run on Linux as a non-root operator",
    )
    state = args.state.resolve()
    private(state)
    with (state / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.catalog:
            for row in catalog(state / "cache", args.catalog):
                m = row["manifest"]
                print(
                    m["plugin_id"],
                    m["version"],
                    ", ".join(c["type"] for c in m["capabilities"]),
                )
            return
        require(
            args.config and not args.config.stat().st_mode & 0o077,
            "Set --config to a private 0600 file",
        )
        config = json.loads(args.config.read_text())
        require(
            args.host or not config.get("imports"), "Managed imports require --host"
        )

        def shutdown(*_):
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            raise KeyboardInterrupt

        signal.signal(signal.SIGTERM, shutdown)
        supervise(args, config, state)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
    except (
        KeyError,
        ValueError,
        OSError,
        subprocess.SubprocessError,
        zipfile.BadZipFile,
    ) as exc:
        # Keep upstream bodies, secret URLs, transport headers and passwords out of logs.
        print(
            "Native startup failed",
            str(exc) if type(exc) is ValueError else type(exc).__name__,
            file=sys.stderr,
        )
        sys.exit(1)
