# Local Files helper

The helper serves videos, subtitles and artwork from your computer or NAS. It needs only read
access to the folders you choose. The [Local Files addon](../addons/local-files/README.md)
connects to it and sends your movies and episodes to rex.

## Start the helper

### Desktop and NAS packages

[Releases](https://github.com/debridmediamanager/rex-addons/releases) lists published Local Files packages. Choose the ZIP for your operating system and CPU. Check its SHA-256 digest before extracting it. The [installation guide](INSTALL.md) covers Windows, macOS, Linux, password files and upgrades. If your platform has no published package, use Compose or build from source.

### Docker Compose on Linux

Use this option on a Linux NAS or computer running Docker Engine with the Docker Compose plugin. Run rex-addons on the same host, either directly or with host networking. The helper has its own internal bridge. It publishes no port on the LAN. For a separate addon host, use the native helper below.

1. In a checkout of [rex-addons](https://github.com/debridmediamanager/rex-addons), open `local-files/`. Choose a non-root account that can read the videos. Both directories must exist and contain videos. For just one directory, remove the other bind mount and the matching flag and path from `command` in [compose.yaml](compose.yaml).
2. Pick a random password of at least 24 printable ASCII characters without spaces. Store it as a single line in a secret file outside the checkout and media folders. The file must be owned by the account running the helper with mode `0600`. Set the three paths below for your system.

```bash
export MEDIA_UID="$(id -u)" MEDIA_GID="$(id -g)"
export MOVIES_DIR=/media/Movies SHOWS_DIR=/media/TV
export LOCAL_TOKEN_FILE="$HOME/.config/rex/local-files.token"
docker compose up -d --build
```

3. [Connect the addon](#connect-the-addon) to `http://10.221.42.2:32411` with that same password. If this subnet is already in use, change the subnet, container address and listen address together and use the new address in the addon. The helper accepts a private IPv4 address or a Tailscale IPv4 address. The addon blocks loopback.

Compose mounts both media directories and the helper filesystem read-only. It supplies the password as a secret file. Keep the container paths and host folders stable during upgrades to preserve file IDs. To upgrade, update the checkout and repeat step 2 with the same settings. After changing a mount or rotating the password, add `--force-recreate` to the Compose command. Update the addon password too if it changed.

### Native build

Use a machine with Go 1.25 or newer. From a checkout of [rex-addons](https://github.com/debridmediamanager/rex-addons), build the helper once.

```sh
cd local-files
go build -o rex-local-files .
```

Generate a random password of at least 24 printable ASCII characters without spaces in your password manager. Use it for both the helper and the addon. In Bash, paste it at the prompt. Replace the example address with the file server's LAN or Tailscale IPv4 address and the paths with your folders.

```bash
read -rsp 'Local Files token: ' REX_LOCAL_TOKEN
export REX_LOCAL_TOKEN
./rex-local-files -listen 192.168.1.20:32411 -movies /media/Movies -shows /media/TV
```

For a service, you can set `REX_LOCAL_TOKEN_FILE` to a password file readable only by the service account instead of setting `REX_LOCAL_TOKEN`. Supply only one.

Leave it running. The helper prints its address and video count. It needs read access only. Use a trusted network or Tailscale, since the connection uses HTTP. Keep the port private. Even on the same machine, use its network address because the addon sandbox blocks localhost.

## Connect the addon

Continue with [Local Files setup](../addons/local-files/README.md#connect-the-addon).
Keep this helper running while you use the addon.

## Organize your files

Repeat any folder flag for separate disks. Pick non-overlapping folders.

| Flag | Example inside the folder | Result |
|---|---|---|
| `-movies` | `Sintel (2010) {imdb-tt1727587}.mkv` | One movie. Even numbered videos in this folder are movies. |
| `-shows` | `Example/Season 02/S02E03 - The Visit.mp4` | The Visit in season 2 of Example. Unnumbered videos appear in the sync warnings. |
| `-folder` | `Example.2x03.mp4` and `Summer Trip.mov` | A numbered episode and a movie. |

- Season zero is for specials. For `S01E02E03` and `S01E02-E03`, rex lists the file on the first episode.
- Add an IMDb or TMDB ID like `{tmdb-45745}` to a movie filename or its parent folder. For TV, use the **show’s** ID on its folder or before the episode number. Without IDs, the addon uses local names and numbers. Use **Fix Match** in Plex to identify the title. The addon sends no filenames to a search service.
- Put `poster.jpg` in a movie or show folder. A video can have its own picture, like `Sintel (2010)-poster.jpg` beside `Sintel (2010).mp4`, or an episode’s `-thumb.jpg`. JPEG, PNG and WebP work. Plex metadata takes precedence when a title is matched.
- The helper walks subfolders, skips dotfiles, hidden dot directories, symbolic links, empty files and the `System Volume Information` and `$RECYCLE.BIN` folders at the top of a Windows drive (and any other folder there that Windows keeps closed), and serves indexed videos and associated artwork and subtitles by ID.

### External subtitles

Use helper 1.1 and Local Files addon 1.1 with rex-addons 0.15 or later. Check the helper with `--version`. If the latest ZIP is still 1.0, use Compose or build from source. Helper 1.0 continues to serve video with embedded tracks.

Put a nonempty SRT, ASS or SSA file up to 4 MiB beside its video. Copy the full video name including any year and quality, replacing the extension. Keep the same capitalization. After a scan, open the player’s subtitle menu to choose a track.

| Beside `Night.1080p.mkv` | Track |
|---|---|
| `Night.1080p.srt` | Unlabelled |
| `Night.1080p.en.sdh.srt` | English SDH |
| `Night.1080p.de.forced.ass` | German forced |
| `Night.1080p.hi.srt` | Hindi |

Use a two- or three-letter language code before optional `.forced` and `.sdh` flags. After a language, `.hi` also marks hearing-impaired captions. If filenames overlap, the longest matching video name wins. Two videos with the same stem in one folder share the matching files. WebVTT is outside the feed’s sidecar formats.

After renaming, editing or removing a subtitle, choose **Sync now**. Removing the last one clears that video’s external files. Embedded tracks stay available.

## Changes and failures

The host probes each new file once. A change to size or modification time gives a video a new ID and a fresh probe. Ordinary single-link files on Unix keep their ID when renamed within the same root. On other platforms and for hard links the path contributes to the ID, so a rename can lose watch history.

Deleting a title in Plex hides it in the addon. The file stays on disk. A successful scan drops missing files from the feed, subject to [the host's removal guard](../README.md#good-to-know).

If any root is missing, unreadable or has no videos, the scan fails and the last catalog stays in place. Check the helper log and reconnect the drive. Use `-allow-empty` only if you intend to include empty folders. If a second scan finds changes during a paged sync, run **Sync now** after the files settle.

## Test

Run `go test -race ./...` here and `cargo test --locked` in the parent directory with its community submodule initialized. For playback, set `REX_BIN`, `REX_ADDONS_BIN` and `LOCAL_FILES_BIN` to the three executable paths and `LOCAL_FILES_IP` to the test host’s private IPv4 address. Run `python3 ../tests/e2e-local-files.py` with FFmpeg and ffprobe on PATH. The test starts isolated processes on ports 32171–32173, creates disposable videos and reads them through rex.

To test the Compose build with a non-root Docker account, set `REX_BIN` and `REX_ADDONS_BIN` and run `python3 ../tests/e2e-local-files.py --compose`. This uses the private bridge defined in `compose.yaml` and temporary media folders. Leave its subnet free for the test.

## Build release packages

From this directory use Python 3 and Go 1.27.4. Run `python3 package.py dist` with a new output directory. The six unsigned ZIPs include the helper, license and install guide. The same source and toolchain produce the same `SHA256SUMS`.

The Local Files packages workflow tests the helper on Linux, macOS and Windows. A manual run builds and compares the archives twice. A tag such as `local-files/v1.1.0` must match the helper version in `main.go` and also stages a draft. Verify the downloaded binaries on each supported operating system before publishing. Report emulation and cross-builds separately.
