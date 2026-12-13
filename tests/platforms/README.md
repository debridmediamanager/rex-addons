# Real addon tests

Use these cases as reference behavior when adding a new runtime to rex-addons. A native pass shows what the original addon does in its own environment. The `rex.*` cases run the pinned community JavaScript addons with a real rex-addons process and a real rex server. The report labels the current torrent limitation separately. A pass there means the limitation was reproduced.

## Run

Use an isolated Linux amd64 machine with a local Docker Engine, access to container bridge IPs, Python 3.10+, FFmpeg with libx264, ffprobe and outbound HTTPS. Run as a non-root user with Docker access. The Silo tests build Go code in Docker. The full run also needs a rex executable and the community submodule.

From the repository root, build the host and point the harness at both executables.

```sh
git submodule update --init community
cargo build --locked
export REX_BIN=/path/to/rex
export REX_ADDONS_BIN="$PWD/target/debug/rex-addons"
python3 -B tests/platforms/run.py --report /tmp/platform-results.json
```

With no `--suite` argument the runner selects every suite. Repeat the flag to combine suites. For example, run the two media servers and the isolated Silo tests without either rex executable.

```sh
python3 -B tests/platforms/run.py --suite jellyfin --suite emby --suite silo
```

Each case reports its scope, outcome, duration and observations. Failed setup blocks dependent cases. Other suites continue. A failure or blocked case makes the command exit nonzero. Setup, cleanup and build steps have their own results so they can be excluded when counting behaviors. The JSON file is optional.

## What each suite exercises

| Suite | Executed code | Observations required |
| --- | --- | --- |
| `jellyfin` | Jellyfin 12.4.0 with Chapter Segments Provider 5, Subtitle Extract 8 and Reports 20 | Run scheduled jobs. Compare intro and outro ticks to chapters and runtime. Read a timed cue from the extracted SRT. Find the movie and subtitle flag in a report and exclude it from the episode report. |
| `emby` | Emby 4.10.0.40 with bundled Nfo Metadata and Playback Reporting 2.1.0.7 | Verify a title and plot unique to the sidecar. Start, progress and stop an authenticated direct-play session with two verified range reads. Check one new SQLite history row for that movie, viewer, device, client and positive duration. |
| `stremio` | Cinemeta, OpenSubtitles v3 and Public Domain Movies over public HTTPS | Resolve the official addon catalog, search for His Girl Friday, verify the cast and year, map 62 episodes of Breaking Bad, download and check a timed English subtitle and resolve two movie IDs to torrent descriptors. |
| `silo` | [Autoscan Arr 0.1.4](https://github.com/Silo-Server/silo-plugin-autoscan-arr/tree/v0.1.4) and the [SDK callback example](https://github.com/Silo-Server/silo-plugin-sdk/tree/v0.40.0/examples/hello-runtime-host) | Launch separate plugin processes via go-plugin and gRPC. Poll a local Arr history fixture, check both sides of a rename, ignore a grab, replay the cursor and inject a late import in the same second. Run the SDK task before and after broker binding and observe its ping payload. |
| `silo-ebook` | [Ebook Metadata 0.1.5](https://github.com/Silo-Server/silo-plugin-metadata-ebook/tree/v0.1.5) | Configure Open Library, search for Pride and Prejudice and fetch the matching edition by provider ID. |
| `rex-jellyfin` | Community Jellyfin addon with the isolated server | Match the imported ID and title, follow a Plex metadata Part, compare head and tail ranges and every byte of the complete file, then decode video and audio. |
| `rex-stremio` | Community Stremio addon with Public Domain Movies | Verify the two torrent-only catalog IDs land in the host's held list and zero items are published. No torrent client or peer traffic. Update this expectation when torrent playback is supported. |
| `rex-live` | Community IPTV addon with [IPTV Nexus](https://dearbulut.github.io/iptv/stremio/manifest.json) | Import one public channel, tune 24 Horas on channel 500, start its Plex HLS session, read two distinct live segments and decode over 30 frames. |

The Silo host here is a small SDK client. Only the Arr HTTP service is simulated. The callback case uses the upstream SDK example, separately from both released plugins. Emby playback events come from the harness acting as a client. No Plex UI or physical player is involved. These tests establish individual behaviors and leave other capabilities, including Stremio player and library events, for further cases.

## Isolation and repeatability

- Each run generates its own 12-second MKV with a test pattern, tone, chapters and one embedded subtitle. Jellyfin and Emby get separate internal Docker networks, fresh configuration directories, random credentials and read-only media. No host ports are published. The rex processes listen on temporary loopback ports with fresh data and tokens.
- Server and Go images use digest pins. The runner verifies SHA-256 for downloaded plugin archives and binaries on every use. The Go module pins the SDK and dependencies. Downloads and Go caches persist in `~/.cache/rex-addon-tests` or the directory given to `--cache`. Use a private cache. Media, databases and temporary plugin installations are removed at the end.
- Initial downloads need internet access. With warm caches, `jellyfin`, `emby`, `rex-jellyfin` and `silo` use local fixtures. The remaining suites depend on changing public services. Run those separately to diagnose an outage, changed catalog or geographic restriction. No provider keys are needed.
- Add a case with its own stable name and observable result in `run.py`. For a new bridge, keep the native case and add a separate rex assertion against the same input. A manifest, successful process launch or HTTP 200 alone does not establish compatibility.
