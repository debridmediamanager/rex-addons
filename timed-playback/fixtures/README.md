# Fixture sources

The two frame lists come from the first 64 MiB of the [Kodi Wiki samples](https://kodi.wiki/view/Samples) with TrueHD Atmos audio. The file names identify the linked samples. The hashes below cover the captured prefixes only.

| ID | Sample | SHA-256 |
| --- | --- | --- |
| TPJn0CxT | HDR10+ Profile B, sample 12 | 0508239f044d50eae7029814447e1db19c31dc53ef5fa7204227bab9d6ed6b70 |
| 2ew0DApT | Hybrid HDR10/Dolby Vision, sample 14 | 2d3bf11dc7be2778c092a971d89911cf085cbe109008f0532908c0ef90eade96 |

Only frame metadata is included. Extract it with FFprobe 8.1.3.

    ffprobe -v quiet -select_streams a:0 -read_intervals "%+#6" -show_frames -show_entries frame=pts_time,nb_samples -of json sample.mkv

The Kodi manifest fixture records the major version from version.txt and the addon and ABI lines in addons/xbmc.python/addon.xml. The edlPath field records whether EdlParserFactory.cpp checks the edlpath property. [Kodi PR 29550](https://github.com/xbmc/xbmc/pull/29550/files) added the check and bumped the Python API together. Compare [its first parent](https://github.com/xbmc/xbmc/tree/c2aeabca694ef0cafcaeef021f1dac37271c247c) with [the merge](https://github.com/xbmc/xbmc/commit/80d63c51b9d423501edd455560e5d8f66cdb89ec) and [the December nightly](https://github.com/xbmc/xbmc/tree/d1c9a259).
