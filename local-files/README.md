# Local Files

Play videos from a computer or NAS in **Local Movies** and **Local TV Shows** in Plex. The helper runs on the machine with the files. The [addon](../addons/local-files) runs in rex-addons and tells rex about the movies and episodes. The two can run on the same machine.

## Start the helper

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

Leave it running. The helper prints its address and video count. It needs read access only. Use a trusted network or Tailscale, since the connection uses HTTP. Keep the port private. Even on the same machine, use its network address because the addon sandbox blocks localhost.

## Connect the addon

1. Use rex-addons 0.12 or newer with ffprobe enabled. The Docker image includes ffprobe.
2. Add or refresh `https://github.com/debridmediamanager/rex-addons` in the app and install **Local Files**. On a computer with the default rex-addons address, you can install it with the commands below.
3. Open **Local Files → Settings**. Enter the helper address, including the port, and paste the password into **Access token**. Choose **Save**.
4. Open **Local Movies** or **Local TV Shows** in Plex. The first sync probes each video. Check **Sync now** after adding a file or wait five minutes.

```sh
curl -fsS -X POST http://127.0.0.1:32410/api/repos \
  -d '{"url":"https://github.com/debridmediamanager/rex-addons"}'
curl -fsS -X POST http://127.0.0.1:32410/api/addons \
  -d '{"repo":"github-com-debridmediamanager-rex-addons","addon":"local-files"}'
```

The desktop [settings page](http://127.0.0.1:32410/) edits installed addons. If the host requires an API token, [authenticate both requests](../docs/api.md). That token belongs to rex-addons and is separate from the Local Files password.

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
- The helper walks subfolders, skips dotfiles, hidden dot directories, symbolic links and empty files, and serves indexed video and associated artwork by ID. Embedded subtitles travel with the video. External subtitle files are currently ignored.

## Changes and failures

The host probes each new file once. A change to size or modification time gives a video a new ID and a fresh probe. Ordinary single-link files on Unix keep their ID when renamed within the same root. On other platforms and for hard links the path contributes to the ID, so a rename can lose watch history.

Deleting a title in Plex hides it in the addon. The file stays on disk. A successful scan drops missing files from the feed, subject to [the host's removal guard](../README.md#good-to-know).

If any root is missing, unreadable or has no videos, the scan fails and the last catalog stays in place. Check the helper log and reconnect the drive. Use `-allow-empty` only if you intend to include empty folders. If a second scan finds changes during a paged sync, run **Sync now** after the files settle.

## Test

Run `go test -race ./...` here and `cargo test --locked` in the parent directory with its community submodule initialized. For playback, set `REX_BIN`, `REX_ADDONS_BIN` and `LOCAL_FILES_BIN` to the three executable paths and `LOCAL_FILES_IP` to the test host’s private IPv4 address. Run `python3 ../tests/e2e-local-files.py` with FFmpeg and ffprobe on PATH. The test starts isolated processes on ports 32171–32173, creates disposable videos and reads them through rex.
