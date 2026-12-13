# Real addon tests

Use these cases as reference behavior when adding a new runtime to rex-addons. A native pass shows what the original addon does in its own environment. The `rex.*` cases cross a running rex-addons host. Playback tests also run rex. The worker-only operations use the management API. The known limitation case checks behavior with no engine configured.

## Run

Use an isolated Linux amd64 machine with a local Docker Engine, access to container bridge IPs, Python 3.10+, FFmpeg with libx264, ffprobe and outbound HTTPS. Run as a non-root user with Docker access. The Silo tests build Go code in Docker. The full run also needs a rex executable and the community submodule. Build the production worker with Go 1.27 for the `platforms` suites.

From the repository root, build the host and point the harness at all three executables.

```sh
git submodule update --init community
cargo build --locked
(cd platforms && go test -mod=readonly ./... && go build -mod=readonly -o ../rex-platforms .)
export REX_PLATFORMS_BIN="$PWD/rex-platforms"
export REX_BIN=/path/to/rex
export REX_ADDONS_BIN="$PWD/target/debug/rex-addons"
python3 -B tests/platforms/run.py --report /tmp/platform-results.json
```

With no `--suite` argument the runner selects the baseline suites below and adds `rust-engine` if `STREMIO_RUNTIME_BIN` is set. Repeat the flag to combine suites. For example, run the two media servers and the isolated Silo tests without either rex executable.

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
| `rex-stremio` | Community Stremio addon with Public Domain Movies | Verify the two torrent-only catalog IDs land in the host's held list and zero items are published. No torrent client or peer traffic. |
| `rex-live` | Community IPTV addon with [IPTV Nexus](https://dearbulut.github.io/iptv/stremio/manifest.json) | Import one public channel, tune 24 Horas on channel 500, start its Plex HLS session, read two distinct live segments and decode over 30 frames. |
| `rex-emby` | Official Emby addon | Import a film with NFO data, compare the complete file and byte ranges through rex and decode the result. |
| `rex-engines` | Community Stremio addon with an isolated test server | Page a filtered catalog and play real media through torrent and ZIP delegation. The engine is a protocol fixture. No peer traffic or archive extraction. |
| `platforms` | Jellyfin and Emby through the worker | Run the segment task and read segments and reports. Drive a rex playback timeline into Emby Playback Reporting and an isolated Stremio event receiver, checking user isolation and library batches. Copy a rex movie from Emby with explicit library and quota grants, compare every byte and run Jellyfin segment and subtitle plugins on the copy. |
| `platforms-public` | Public Stremio services through the worker | Read Cinemeta, OpenSubtitles and Public Domain Movies through the authenticated host. |
| `platforms-sandbox` | A probe plugin built from [`silo/probe`](silo/probe/main.go) through the worker | Run the probe sandboxed and as a trusted control. The control must see the worker config, a neighbor's state and a loopback listener. The sandboxed probe must see none of them, have only `lo`, no capabilities, `no-new-privileges` and writes only in its state and socket directories, and still deliver its result through the callback broker before and after restart. Inspect the live container's mounts, network and security options. Refuse a wrong digest and a missing image, and remove containers when the worker stops. |
| `platforms-silo` | Silo SDK example, Autoscan Arr and Ebook Metadata through the worker | Check callback delivery across restart, digest rejection, operation grants, durable scan acknowledgements and a live Open Library lookup. |

The native Silo cases use a separate reference client. Both paths use a local Arr service fixture. Native Emby history uses a test client. The worker test derives events from sessions observed in rex. No physical player is involved.

## Isolation and repeatability

- Each run generates its own 12-second MKV with a test pattern, tone, chapters and one embedded subtitle. Jellyfin and Emby get separate internal Docker networks, fresh configuration directories, random credentials and read-only media. No host ports are published. The rex processes listen on temporary loopback ports with fresh data and tokens.
- Server and Go images use digest pins. The runner verifies SHA-256 for downloaded plugin archives and binaries on every use. The Go module pins the SDK and dependencies. Downloads and Go caches persist in `~/.cache/rex-addon-tests` or the directory given to `--cache`. Use a private cache. Media, databases and temporary plugin installations are removed at the end.
- Initial downloads need internet access. With warm caches, `jellyfin`, `emby`, `rex-jellyfin`, `rex-emby`, `platforms`, `rex-engines` and `silo` use local fixtures. The remaining suites depend on changing public services. Run those separately to diagnose an outage, changed catalog or geographic restriction. No provider keys are needed.
- Add a case with its own stable name and observable result in `run.py`. For a new bridge, keep the native case and add a separate rex assertion against the same input. A manifest, successful process launch or HTTP 200 alone does not establish compatibility.

## Extended native tests

Use the same three binaries as above. Run the following tests explicitly. The managed test provisions Emby twice with the same state and generated credentials, checks Playback Reporting through the authenticated platform API, reads rex bytes on both runs and verifies cleanup. The catalog test executes all 18 pinned Linux amd64 programs in separate network-disabled containers. It verifies SDK identities and reads LDAP and OIDC SVG assets and missing routes. This does not exercise login or every method.

```sh
python3 -B -m unittest discover -s tests/platforms -p test_native.py
python3 -B tests/platforms/run.py --suite managed --suite catalogs
```

For engine tests, install `7z` and build the two images from [the supervisor guide](../../native/README.md). Build the alternative engine in a separate directory if testing both. The locked source build used the same Rust image as the engine container with a writable Cargo cache, a non-root user and `CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked -j2`.

```sh
export STREMIO_SERVER_IMAGE="$(docker image inspect -f '{{.Id}}' rex-stream)"
export ARCHIVE_IMAGE="$(docker image inspect -f '{{.Id}}' rex-archives)"
# Set this to your build of Loukious/stremio-runtime at 98d6588a42806755d09e313f8c99607010f0125c.
export STREMIO_RUNTIME_BIN=/absolute/path/to/target/debug/stremio-runtime
python3 -B tests/platforms/run.py --suite stream-server --suite rust-engine --suite archives
```

Each torrent suite creates a generated film, a local Stremio addon and a tracker with one libtorrent seed. The test verifies an internal-only Docker network, a zero initial upload count, the complete returned movie, first and last byte ranges through rex and an actual peer payload transfer. The seed has DHT, local discovery and port mapping disabled. No public swarm is involved. The archive suite runs the separate libarchive helper. It checks full movies and seeks for ZIP, TAR, TGZ and 7z, a nested text member from a pinned [RAR fixture](https://github.com/markokr/rarfile/tree/d2f7df6fc843dae356fd6b0a85971dc36fd6e757/test/files), origin denial, redirect refusal and quota rejection. It does not claim that upstream streaming servers can read these archives themselves.

## Cross-source checks

Run `python3 -B tests/platforms/run.py --suite extensions` against a rex build with the extension API. The suite uses temporary grant files, a generated video, and test-only accounts.

- Search and apply OpenSubtitles v3 through the Stremio addon to a film and an episode supplied by an unrelated feed. Check the provider name and downloaded dialogue, turn off the provider, verify that new searches omit it, and read the selected track and original video again.
- Stop the worker during playback, submit a paused seek, resume and stop, then restart it. Compare Stremio player and library actions with the Emby Playback Reporting database. Check for duplicate sessions and another viewer's events.
- Use Jellyfin's Chapter Segments Provider on an exact staged copy. Verify the intro and credits in rex, withdraw them, import again and revoke the grant.

The `platforms-sandbox` suite checks an isolated Silo program against the same program in explicit trusted mode. The `catalogs` suite runs all pinned binaries in their individual network-disabled containers. An SDK identity check alone establishes no other plugin behavior.
