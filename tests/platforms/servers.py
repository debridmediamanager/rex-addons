"""Use the operator's native runtimes with test-only state and generated media."""

import json
import secrets
import sys
from pathlib import Path

from support import eventually, make_film

NATIVE = Path(__file__).resolve().parents[2] / "native"
sys.path.insert(0, str(NATIVE))
from rex_native import Media


class Server(Media):
    def __init__(self, path, cache, emby=False, film=None, library=None):
        self.film = film or make_film(path / "movies")
        if emby:
            self.film.with_suffix(".nfo").write_text(
                "<movie><title>Orbit from NFO</title><plot>The paper observatory</plot><year>2024</year></movie>"
            )
        kind = "emby" if emby else "jellyfin"
        entry = json.loads((NATIVE / "servers.json").read_text())[kind]
        entry["libraries"] = {
            "Lab": {"type": "movies", "path": str(library or self.film.parent)}
        }
        super().__init__(path / "native", kind, "lab", cache, entry)
        self.password = secrets.token_hex(18)
        self.headers = {
            "Authorization": 'MediaBrowser Client="AddonLab", Device="Isolated", DeviceId="lab", Version="1.0"'
        }

    def start(self):
        super().start(self.password)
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
            90,
        )
