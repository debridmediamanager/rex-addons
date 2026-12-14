import contextlib
import importlib.util
import io
import json
import random
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path
from unittest.mock import MagicMock, patch

import rex_edits  # isort: skip

from edits import convert, cue, phrases, stage, warnings
from timing import edl, plan, validate


class Edits(unittest.TestCase):
    def setUp(self):
        self.data = {
            "durationMs": 9000,
            "ranges": [cue(1500, 1700, "language"), cue(6000, 8100, "scare")],
        }
        self.words = phrases("curse\nbad word")
        self.captions = "1\r\n00:00:00,800 --> 00:00:02,000\r\nCURSE!\r\n\r\n2\r\n00:00:02,100 --> 00:00:03,000\r\ncurses"
        self.rules = {"language": "mute", "scare": "warn"}

    def test_reject_indirect_media(self):
        from clean import demuxer

        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "fake.mkv"
            file.write_bytes(b"#EXTM3U\n#EXTINF:10\nfile:///example")
            with self.assertRaises(ValueError):
                demuxer(file)

    def test_phrase_spans_caption_lines(self):
        caption = "00:00:00,800 --> 00:00:02,000\nBAD\nword!"
        self.assertIn("[…]!", warnings(self.data, {}, caption, self.words))

    def test_srt(self):
        self.assertEqual(
            list(convert(self.captions, "srt", self.words)), [cue(800, 2000, "language")]
        )
        merged = warnings(self.data, self.rules, self.captions, self.words)
        self.assertIn("00:00:01,000 --> 00:00:02,000\n[…]!", merged)
        self.assertIn("[Warning · resume at 00:00:08,100]", merged)
        self.assertIn("curses", merged)
        self.assertNotIn("CURSE", merged)
        self.assertEqual(warnings(self.data, {}), "")

    def test_word_alignment(self):
        words = [
            {"word": "bad", "start": 1.01, "end": 1.3},
            {"word": "word!", "start": 1.4, "end": 1.78},
        ]
        for data in ({"word_segments": words}, {"segments": [{"words": words}]}):
            self.assertEqual(
                list(convert(json.dumps(data), "words", self.words)), [cue(1010, 1780, "language")]
            )

    def test_edl(self):
        rows = list(convert("00:00:01.100 2.350 1\n4 5 3", "edl"))
        self.assertEqual(
            edl(plan(dict(self.data, ranges=rows), {"language": "mute", "commercial": "skip"})),
            "1.100 2.350 1\n4.000 5.000 3\n",
        )
        for value in ("0 1 0", "1 2 2", "0:70:00.010 8 1", "1.0123 3 1"):
            with self.assertRaises(ValueError):
                list(convert(value, "edl"))

    def test_external(self):
        data = {
            "segments": {"intro": {"start_ms": 1, "end_ms": 8, "match": "exact"}, "recap": None}
        }
        self.assertEqual(list(convert(json.dumps(data), "skipdb")), [cue(1, 8, "intro")])
        for kind in ("shifted", "agnostic", "out-of-range"):
            data["segments"]["intro"]["match"] = kind
            with self.assertRaises(ValueError):
                list(convert(json.dumps(data), "skipdb"))
        blob = {"Items": [{"Type": "Outro", "StartTicks": 10000, "EndTicks": 50000}]}
        self.assertEqual(list(convert(json.dumps(blob), "jellyfin")), [cue(1, 5, "credits")])
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "source.json"
            row = {
                "skipType": "op",
                "interval": {"startTime": 0.5, "endTime": 1.12},
                "episodeLength": 1443.984,
            }
            file.write_text(json.dumps({"results": [row]}))
            with self.assertRaises(ValueError):
                stage(self.data, file, "aniskip")
            row["episodeLength"] = 9.0
            file.write_text(json.dumps({"results": [row]}))
            stage(self.data, file, "aniskip")
            self.assertEqual(self.data["ranges"][0], cue(500, 1120, "intro"))

    def test_editor(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "sheet"
            file.write_text(json.dumps(self.data))
            with contextlib.redirect_stdout(io.StringIO()) as out:
                rex_edits.run(["remove", str(file), "1"])
            self.assertEqual(json.loads(out.getvalue())["ranges"], self.data["ranges"][1:])
            with self.assertRaises(ValueError):
                rex_edits.run(["remove", str(file), "0"])

    def test_profiles_and_invalid(self):
        self.assertEqual(plan(self.data, {}), [])
        self.assertEqual(plan(self.data, self.rules), [(1500, 1700, "mute")])
        self.assertEqual(plan(self.data, {"scare": "skip"}), [(6000, 8100, "skip")])
        for rules in ({"typo": "mute"}, {"scare": "execute"}, []):
            with self.assertRaises(ValueError):
                plan(self.data, rules)
        for start, end in ((1.2, 3), (True, 2), (-1, 500), (5, 5), (100, 9001)):
            with self.assertRaises(ValueError):
                validate(dict(self.data, ranges=[cue(start, end, "language")]))

    def test_all_boundaries(self):
        # Exhaustively compare every millisecond of each random timeline to a simple oracle.
        rng = random.Random(378)
        for _ in range(250):
            rows = [
                cue(*sorted(rng.sample(range(101), 2)), rng.choice(["language", "scare", "loud"]))
                for _ in range(rng.randrange(1, 25))
            ]
            rules = {"scare": "skip", "language": "mute"}
            actual = [None] * 100
            for a, b, action in plan({"durationMs": 100, "ranges": rows}, rules):
                self.assertFalse(any(actual[a:b]))
                actual[a:b] = [action] * (b - a)
            for i in range(100):
                active = {r["category"] for r in rows if r["startMs"] <= i < r["endMs"]}
                self.assertEqual(
                    actual[i],
                    "skip" if "scare" in active else "mute" if "language" in active else None,
                )

    def test_kodi_edl_dependency(self):
        # Captured version.txt and addons/xbmc.python/addon.xml fields from xbmc/xbmc.
        # EdlParserFactory.cpp first checks the edlpath property at PR 29550.
        def version(value):
            return tuple(map(int, value.split(".")))

        addon = ET.parse(rex_edits.PLUGIN / "addon.xml")
        dependency = addon.find("./requires/import[@addon='xbmc.python']")
        required = version(dependency.attrib["version"])
        fixture = rex_edits.HERE / "fixtures" / "kodi-edlpath.json"
        for build in json.loads(fixture.read_text()):
            with self.subTest(revision=build["revision"]):
                self.assertEqual(build["version"], "VERSION_MAJOR 23")
                api = ET.fromstring("".join(build["manifest"]) + "</addon>")
                abi = api.find("backwards-compatibility").attrib["abi"]
                compatible = version(abi) <= required <= version(api.attrib["version"])
                self.assertEqual(compatible, build["edlPath"])

    def test_kodi_contract(self):
        modules = {name: MagicMock() for name in ("xbmc", "xbmcgui", "xbmcplugin", "xbmcvfs")}
        with patch.dict(sys.modules, modules), tempfile.TemporaryDirectory() as tmp:
            spec = importlib.util.spec_from_file_location("plugin", rex_edits.PLUGIN / "default.py")
            plugin = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(plugin)
            modules["xbmc"].getInfoLabel.return_value = "23.0"
            modules["xbmcvfs"].translatePath.return_value = tmp
            dialog = modules["xbmcgui"].Dialog.return_value
            dialog.input.side_effect = ["http://localhost:32400", "1/10/102"]
            dialog.select.side_effect = [1, 2]
            part = {
                "id": 10,
                "key": "/library/parts/10/1/file.mkv",
                "Stream": [{"id": 102, "streamType": 2}],
            }
            plugin.request = MagicMock(
                return_value={"MediaContainer": {"Metadata": [{"Media": [{"Part": [part]}]}]}}
            )
            plugin.fetch = MagicMock(return_value=dict(self.data, revision="v1"))
            plugin.run(["plugin://plugin.video.rextimed", "3", "?play=1"])
            item = modules["xbmcgui"].ListItem.return_value
            modules["xbmcplugin"].setResolvedUrl.assert_called_once_with(3, True, item)
            name, path = item.setProperty.call_args.args
            self.assertEqual(name, "EDLPath")
            self.assertEqual(Path(path).read_text(), "1.500 1.700 1\n6.000 8.100 3\n")
            with self.assertRaises(ValueError):
                plugin.resolve("http://localhost", "1/10/102", self.rules, "v2")
            part["Stream"].append({"id": 103, "streamType": 2})
            with self.assertRaises(ValueError):
                plugin.resolve("http://localhost", "1/10/102", self.rules, "v1")


if __name__ == "__main__":
    unittest.main()
