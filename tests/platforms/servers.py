import io
import json
import os
import secrets
import zipfile

from support import artifact, command, eventually, make_film, read

JELLYFIN = "jellyfin/jellyfin@sha256:fea863d0cd9ec445985d9c75fc6ed64e38a1d2766cf0c250a33d553f4fc1b771"
EMBY = "emby/embyserver@sha256:3aafff933d3f28d23ed0bc201022abe71c0aa80deb17177566c726b9bbc686c6"
JF_PLUGINS = {
    "chapter-segments-provider_5.0.0.0": "b8dc37e2f3522495e5a41d1d04d21506840f06d659ffe1189532d70e4aae5337",
    "reports_20.0.0.0": "98375bba5c2dcfc753dfeb73b3f9f495c01acca567c50e7852cb99521a26cc5a",
    "subtitle-extract_8.0.0.0": "ed8868024721c9322bc58c2378f19649921d45d0642d764d726a025356321185",
}


def install(cache, plugins, emby):
    plugins.mkdir(parents=True)
    if emby:
        data = artifact(
            cache,
            "https://embydata.com/admin/service/packageFiles/playback_reporting.dll_2.1.0.7.exe",
            "fc84e5a46af5987d4fc2645fe80ffdd577e0de1022f552dd42f5381808ce6c1b",
        )
        (plugins / "playback_reporting.dll").write_bytes(data)
    else:
        for name, sha in JF_PLUGINS.items():
            package = name.split("_")[0]
            data = artifact(
                cache,
                f"https://repo.jellyfin.org/files/plugin/{package}/{name}.zip",
                sha,
            )
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                archive.extractall(plugins / name)


class Server:
    def __init__(self, path, cache, emby=False, film=None):
        self.emby = emby
        self.config = path / "config"
        self.film = film or make_film(path / "movies")
        if emby:
            self.film.with_suffix(".nfo").write_text(
                "<movie><title>Orbit from NFO</title><plot>The paper observatory</plot><year>2024</year></movie>"
            )
        install(cache, self.config / "plugins", emby)
        self.name = "addon-lab-" + secrets.token_hex(6)
        self.network = False
        self.headers = {
            "Authorization": 'MediaBrowser Client="AddonLab", Device="Isolated", DeviceId="lab", Version="1.0"'
        }

    def start(self):
        uid, gid = str(os.getuid()), str(os.getgid())
        flags = (
            ["-e", "UID=" + uid, "-e", "GID=" + gid, "-e", "GIDLIST=" + gid]
            if self.emby
            else ["--user", uid + ":" + gid]
        )
        command("docker", "network", "create", "--internal", self.name)
        self.network = True
        command(
            "docker",
            "run",
            "-d",
            "--name",
            self.name,
            "--network",
            self.name,
            *flags,
            "-v",
            f"{self.config}:/config",
            "-v",
            f"{self.film.parent}:/movies:ro",
            EMBY if self.emby else JELLYFIN,
            timeout=240,
        )
        ip = command(
            "docker",
            "inspect",
            "-f",
            "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
            self.name,
        )
        self.url = f"http://{ip}:8096" + ("/emby" if self.emby else "")
        eventually(lambda: self.api("/Startup/User"), 90)
        password = secrets.token_hex(12)
        self.api(
            "/Startup/Configuration",
            {
                "UICulture": "en-US",
                "MetadataCountryCode": "US",
                "PreferredMetadataLanguage": "en",
            },
        )
        self.api("/Startup/User", {"Name": "Viewer", "Password": password})
        self.api(
            "/Startup/RemoteAccess",
            {"EnableRemoteAccess": False, "EnableAutomaticPortMapping": False},
        )
        self.api("/Startup/Complete", {})
        auth = self.api(
            "/Users/AuthenticateByName", {"Username": "Viewer", "Pw": password}
        )
        self.user = auth["User"]["Id"]
        self.token = auth["AccessToken"]
        if self.emby:
            self.headers["X-Emby-Token"] = self.token
        else:
            self.headers["Authorization"] += f', Token="{self.token}"'
        self.api(
            "/Library/VirtualFolders?name=Lab&collectionType=movies&refreshLibrary=true",
            {
                "LibraryOptions": {
                    "PathInfos": [{"Path": "/movies"}],
                    "EnableRealtimeMonitor": False,
                    "EnableInternetProviders": False,
                    "TypeOptions": [
                        {"Type": "Movie", "MetadataFetchers": [], "ImageFetchers": []}
                    ],
                }
            },
        )
        self.api("/Library/Refresh", {})
        self.item = eventually(
            lambda: next(
                (
                    a
                    for a in self.api(
                        "/Items?Recursive=true&IncludeItemTypes=Movie&Fields=Path,MediaSources,Overview"
                    )["Items"]
                    if a.get("RunTimeTicks")
                ),
                None,
            ),
            75,
        )

    def api(self, path, body=None):
        data = read(self.url + path, body, self.headers)
        return json.loads(data) if data else None

    def close(self):
        if self.network:
            try:
                command("docker", "rm", "-fv", self.name)
            finally:
                command("docker", "network", "rm", self.name)
