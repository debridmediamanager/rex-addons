# Local Files

[All addons](../../README.md#addons-in-this-repository) · [Installation](../../README.md#add-a-repository-install-an-addon)

Play videos from a computer or NAS in **Local Movies** and **Local TV Shows** in Plex.
A read-only helper runs on the computer with the videos. The addon runs in rex-addons.
They can run on the same machine.

## Start the helper

1. Follow the [helper instructions](../../local-files/README.md#start-the-helper) on the machine with the videos.
2. Keep the helper running. Note its LAN or Tailscale address and the access token you chose.
   Use the network address even if both programs run on the same machine. The addon blocks localhost.

## Connect the addon

1. Use rex-addons 0.12 or later with ffprobe enabled. External subtitles need 0.15 or later. The Docker image includes ffprobe.
2. [Add or refresh this repository](../../README.md#add-a-repository-install-an-addon) and install **Local Files**.
3. Open **Local Files → Settings**. In **Local Files server**, enter the helper address
   including its port, for example `http://192.168.1.20:32411`.
4. Paste the helper's `REX_LOCAL_TOKEN` into **Access token** and choose **Save**.
5. Open **Local Movies** or **Local TV Shows** in Plex. The first sync checks each video.
   After adding files, select **Sync now** or wait five minutes.

<details>
<summary>Show Local Files settings on a computer (example address)</summary>

![Local Files server address and access token fields](../../docs/images/local-files.png)

</details>

## Install from a terminal

If you run rex-addons on a computer, run these commands on that computer.
Skip the first command if you already added the repository.

```sh
curl -fsS -X POST http://127.0.0.1:32410/api/repos \
  -d '{"url":"https://github.com/debridmediamanager/rex-addons"}'
curl -fsS -X POST http://127.0.0.1:32410/api/addons \
  -d '{"repo":"github-com-debridmediamanager-rex-addons","addon":"local-files"}'
```

The desktop [settings page](http://127.0.0.1:32410/) edits installed addons. If the host requires an API token, [authenticate both requests](../../docs/api.md#the-api). That token belongs to rex-addons and is separate from the Local Files password.

## Organize your files

Use `-movies` for films, `-shows` for numbered episodes or `-folder` for a mix.
For example, `Example/Season 02/S02E03 - The Visit.mp4` appears as episode 3 of season 2.
Helper 1.1 adds [external subtitles](../../local-files/README.md#external-subtitles). Put `Night.en.srt` beside `Night.mkv` and choose **Sync now**.
See [folder flags, title matching and artwork](../../local-files/README.md#organize-your-files).

## Changes and failures

If a drive goes offline, the last catalog stays in place. Reconnect the drive and
select **Sync now**. See [scan failures and file changes](../../local-files/README.md#changes-and-failures)
for details on empty folders, renamed files and watch history.
