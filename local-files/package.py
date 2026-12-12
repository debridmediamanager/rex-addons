#!/usr/bin/env python3
"""Build a release into a new directory. No signing or publishing."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent
VERSION = re.search(r'^const version = "(\d+\.\d+\.\d+)"$', (ROOT / "main.go").read_text(), re.M)[1]
TARGETS = {"linux": "linux", "macos": "darwin", "windows": "windows"}


def package(output, platform, arch):
    name = "rex-local-files" + (".exe" if platform == "windows" else "")
    target = output / f"rex-local-files-{VERSION}-{platform}-{arch}.zip"
    env = dict(os.environ, GOOS=TARGETS[platform], GOARCH=arch, CGO_ENABLED="0",
               GOWORK="off", GOFLAGS="", GOAMD64="v1", GOARM64="v8.0")
    with tempfile.TemporaryDirectory() as work:
        binary = Path(work) / name
        subprocess.run(["go", "build", "-buildvcs=false", "-trimpath", "-ldflags=-s -w",
                        "-o", binary, "."], check=True, env=env, cwd=ROOT)
        # Fixed timestamps, permissions and uncompressed bytes keep the archives
        # identical across clean checkouts and different zlib versions.
        with ZipFile(target, "x") as archive:
            for path, mode in [(binary, 0o755), (ROOT / "INSTALL.md", 0o644), (ROOT.parent / "LICENSE", 0o644)]:
                entry = ZipInfo(path.name)
                entry.create_system = 3
                entry.external_attr = (0o100000 | mode) << 16
                archive.writestr(entry, path.read_bytes())
    return f"{hashlib.sha256(target.read_bytes()).hexdigest()}  {target.name}\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--tag", default=f"local-files/v{VERSION}")
    args = parser.parse_args()
    if args.tag != f"local-files/v{VERSION}":
        parser.error("release tag must match the helper version")
    args.output.mkdir()
    lines = [package(args.output, system, cpu) for system in TARGETS for cpu in ("amd64", "arm64")]
    (args.output / "SHA256SUMS").write_bytes("".join(lines).encode("ascii"))
