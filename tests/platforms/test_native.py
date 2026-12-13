"""Local input validation for the operator supervisor."""

import io
import json
import stat
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import servers

import rex_native as native  # isort: skip


class Validation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.entries = json.loads((servers.NATIVE / "servers.json").read_text())

    def test_artifacts(self):
        for url in [
            "http://example.org/plugin",
            "https://user:pass@example.org/file",
            "file:///tmp/test",
        ]:
            with self.assertRaises(ValueError):
                native.https(url)
        digest = "a" * 64
        (self.root / digest).write_bytes(b"edited")
        with self.assertRaises(ValueError):
            native.package(self.root, "https://example.org", digest)

    def test_archive(self):
        for member in [
            "../bad.dll",
            "/bad.dll",
            "folder/../bad.dll",
            "..\\bad.dll",
            "C:/bad.dll",
            "symlink.dll",
            "missing.txt",
        ]:
            buf = io.BytesIO()
            with zipfile.ZipFile(buf, "w") as archive:
                entry = zipfile.ZipInfo(member)
                if member == "symlink.dll":
                    entry.external_attr = stat.S_IFLNK << 16
                archive.writestr(entry, b"payload")
            with self.assertRaises(ValueError):
                native.unpack(buf.getvalue(), self.root / "stage")
            self.assertFalse((self.root / "bad.dll").exists())

    def test_bad_image(self):
        service = native.Runtime(self.root, "emby", "server")
        with patch.object(native, "docker") as docker, self.assertRaises(ValueError):
            service.start("unpinned:latest", [], 8096)
        docker.assert_not_called()

    def test_state_and_media_separation(self):
        self.root.chmod(0o755)
        with self.assertRaises(ValueError):
            native.private(self.root)
        self.root.chmod(0o700)
        spec = self.entries["emby"]
        spec["libraries"] = {"Lab": {"type": "movies", "path": str(self.root)}}
        with self.assertRaises(ValueError):
            native.setup(
                None, {"native": {"server": spec}}, self.root, self.root / "cache"
            )

    def test_untrusted_catalog(self):
        with (
            patch.object(native, "catalog", return_value=[]),
            self.assertRaises(ValueError),
        ):
            native.silo(
                self.root,
                self.root,
                {"plugin": "silo.test", "catalog": "official", "version": "0.0.0"},
            )

    def test_silo_sandbox(self):
        digest = "b" * 64
        row = {
            "manifest": {
                "plugin_id": "silo.test",
                "version": "1.0.0",
                "silo_api_version": "v1",
            },
            "binaries": {
                "linux/amd64": {"url": "https://example.org/p", "checksum": digest},
                "linux/arm64": {"url": "https://example.org/p", "checksum": digest},
            },
        }
        base = {"plugin": "silo.test", "version": "1.0.0", "catalog": "official"}
        calls = []

        def docker(*args):
            calls.append(args)
            if args[:2] == ("image", "inspect"):
                raise native.subprocess.CalledProcessError(1, "docker")
            return ""

        def run(entry):
            calls.clear()
            with (
                patch.object(native, "catalog", return_value=[row]),
                patch.object(native, "package", return_value=b"plugin"),
                patch.object(native, "docker", side_effect=docker),
            ):
                return native.silo(self.root, self.root, entry)

        # Isolated by default, without networking, and the image is pulled by
        # digest at setup because the worker never pulls.
        entry = run({**base, "worker": {"allow": ["manifest"]}})
        self.assertEqual(
            entry["sandbox"], {"image": native.SILO_IMAGE, "network": "none"}
        )
        self.assertNotIn("trusted", entry)
        self.assertIn(("pull", native.SILO_IMAGE), calls)
        # Direct execution needs an explicit opt-in and never touches Docker.
        entry = run({**base, "trusted": True})
        self.assertTrue(entry["trusted"])
        self.assertNotIn("sandbox", entry)
        self.assertEqual(calls, [])
        for bad in [
            {**base, "image": "rust:latest"},
            {**base, "trusted": "yes"},
            {**base, "trusted": True, "image": native.SILO_IMAGE},
            {**base, "trusted": True, "online": True},
            {**base, "worker": {"trusted": True}},
            {**base, "worker": {"sandbox": {"image": native.SILO_IMAGE}}},
        ]:
            with self.assertRaises(ValueError):
                run(bad)
            self.assertNotIn(("pull", "rust:latest"), calls)

    def test_import_mismatch(self):
        service = native.Runtime(self.root, "emby", "server")
        with self.assertRaises(ValueError):
            native.bundle(
                {"imports": {"jellyfin": {"instance": "server"}}},
                self.root,
                {"server": service},
            )
