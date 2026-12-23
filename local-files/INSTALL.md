# Local Files helper

Use this helper with the Local Files 1.1 addon and rex-addons 0.15 or later. The helper uses the v1 file API. You need ffprobe on the addon host.

1. Choose the ZIP for your operating system and processor. Choose `amd64` for Intel and AMD x64 computers or `arm64` for Apple Silicon and other 64-bit ARM computers. These builds are unsigned.
2. Compare the ZIP's SHA-256 digest with the entry in `SHA256SUMS` from the same release. Use `sha256sum` on Linux, `shasum -a 256` on macOS or `Get-FileHash -Algorithm SHA256` in PowerShell. Extract it to a new folder. Open a terminal there.
3. Choose a trusted private network. The helper uses HTTP. Replace the example IPv4 address with this computer's LAN or Tailscale address. Keep the port private. The addon blocks localhost.
4. Save a random password of at least 24 printable ASCII characters without spaces in a password manager. Supply it as a single line in a file outside the video folders and installation directory. Limit access to the account running the helper. Replace the examples with the path to that file and your video folders.

## Linux and macOS

```sh
./rex-local-files --version
export REX_LOCAL_TOKEN_FILE="$HOME/.config/rex/local-files.token"
./rex-local-files -listen 192.168.1.20:32411 -movies "/media/Movies" -shows "/media/TV"
```

## Windows PowerShell

```powershell
.\rex-local-files.exe --version
$env:REX_LOCAL_TOKEN_FILE = Join-Path $HOME "local-files.token"
.\rex-local-files.exe -listen 192.168.1.20:32411 -movies "D:\Movies" -shows "D:\TV"
```

## Connect and upgrade

For a whole drive other than the one Windows runs from, write `-shows E:\` without quotes. Omit the flag and path for a library you do not have. Keep the helper running. In rex-addons install **Local Files**, then enter the helper address including the port and the same password in **Settings**. Save and check **Local Movies** and **Local TV Shows** in Plex.

To upgrade, verify and extract the new package into another folder. Stop the old helper and start the new one with the same paths, address and password file. Check its version and choose **Sync now**. Unchanged files on the same filesystem under the same root keep their IDs. Keep the old binary until playback and seeking work.

For external subtitles put a file such as `Night.en.sdh.srt` next to `Night.mkv` and select **Sync now**. SRT, ASS and SSA files up to 4 MiB work.

[Folder naming, recovery and advanced settings](https://github.com/debridmediamanager/rex-addons/tree/main/local-files)
