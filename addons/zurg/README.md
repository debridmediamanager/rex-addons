# zurg 1.x for rex

The [DMM Compose configurator](https://debridmediamanager.com/rex-zurg) can set
up Real-Debrid, zurg 1.x, this addon and rex together. For zurg 2.x use its
native feed. Running both against the same library can duplicate titles.

## Connect an existing server

Install **zurg 1.x** from the official rex-addons repository. Enter the zurg
server origin, for example `http://192.168.1.20:9999`, and its WebDAV username
and password if enabled. Keep HTTP on a trusted network. For Docker on a
shared bridge, use the service name such as `http://zurg-rd:9999`. The addon
host blocks loopback addresses. The Real-Debrid token belongs only in zurg.

Open `/http/` on the server to check your folder names. Pick one top-level
folder per line, for example `movies` and `shows`. The default `__all__`
covers all torrents. Choose one set of folders so your visibility filters
apply. Save to sync. The addon checks again every ten minutes.

<img src="../../docs/images/zurg.png" width="640" alt="zurg 1.x settings with the movies and shows folders selected on http://192.168.1.20:9999">

The addon reads the zurg 1.x HTTP index and streams selected video files
through rex-addons. No filesystem mount is required. The initial sync may
take time because ffprobe opens new videos. A failed listing stops the sync.
Keep the server and folder names stable to preserve item identities.

In Plex look for **zurg Movies** and **zurg TV Shows**. The addon uses file
names for titles, explicit IMDb IDs when available and episode numbers like
`S01E02` or `1x02`. Unnumbered videos appear as movies. Use Fix Match for
incorrect matches. Nested archive contents, STRM and sidecar files are skipped.
