# Emby

Bring selected Emby movies and shows into rex. Emby runs its own metadata plugins, reads the files and serves original bytes. rex-addons needs network access to Emby. It does not need a mount or a native plugin worker.

1. On the [local settings page](http://127.0.0.1:32410/), add the official repository `https://github.com/debridmediamanager/rex-addons` if missing and install **Emby**.
2. Enter the server URL including the API base, for example `http://192.168.1.20:8096/emby`. Use a network address reachable from the host. The JavaScript sandbox blocks loopback. Use HTTPS outside a trusted private network. Supply a private Emby access token with access to the selected media.
3. Enter at least one library by exact name or numeric ID. Use IDs for duplicate names. Save and sync. Check **Emby Movies** and **Emby Shows** in Plex. The addon refreshes every six hours.

**Sharing** applies to everyone with access to the corresponding rex libraries. The Emby credential supplies the same access for every viewer. Review rex sharing before importing. A changed server address creates new item identities.

For movies and shows with provider IDs, rex looks up the corresponding Plex metadata. Otherwise the addon supplies Emby's title, summary and available primary art, using the first media version. Episodes need series, season and episode information in Emby. Originals must support direct reads. The addon never asks Emby to transcode.

To send playback to an Emby user or query a plugin, see [platform plugins](../../docs/platforms.md). Playback reporting is off by default.
