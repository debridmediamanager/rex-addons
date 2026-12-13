# Platform plugins

For ordinary imports, install [Emby](../addons/emby/README.md), [Jellyfin](https://github.com/debridmediamanager/rex-community-addons/tree/main/addons/jellyfin) or [Stremio](https://github.com/debridmediamanager/rex-community-addons/tree/main/addons/stremio) in rex-addons. The Stremio addon can use a separate streaming server or resolver for streams that have no direct HTTP link. Connecting an engine can start transfers during probing. Use only material you have permission to access.

The optional Linux **rex-platforms** worker adds a local operations panel and an authenticated API. Use it to query public addons, run installed Silo programs, invoke plugins through Jellyfin or Emby and send playback events from rex. It runs separately from the JavaScript addons. The two configurations are independent.

For automatic installation on a dedicated Linux machine, see [Run native plugins](../native/README.md). It can start this worker and the host together. Direct worker configuration still works with existing servers.

## Try a catalog search

Save this as `platforms.json` in a private directory. The installation name `cinema` is local. It determines the state file and API path. Give each account a different name.

```json
{
  "installations": {
    "cinema": {
      "kind": "stremio",
      "url": "https://v3-cinemeta.strem.io/manifest.json",
      "allow": ["manifest", "catalog", "meta"]
    }
  }
}
```

With Go 1.27 and a built rex-addons host, run the following from the repository root with the config in the current directory. Keep both data and config outside version control.

```sh
chmod 600 platforms.json
(cd platforms && go build -mod=readonly -o ../rex-platforms .)
./rex-platforms -config platforms.json -data ./private-worker
```

In a second terminal, set a private `REX_ADDONS_TOKEN` in the environment. Start the host from the same directory with your usual arguments and the socket path.

```sh
REX_PLATFORMS_SOCKET="$PWD/private-worker/worker.sock" ./target/release/rex-addons
```

Open [Settings](http://127.0.0.1:32410/), enter the host token, expand **Platform plugins**, choose **catalog** and run the operation with the following arguments.

```json
{"type":"movie","id":"top","extra":{"search":"His Girl Friday"}}
```

The results contain catalog metadata. To add titles to Plex, configure the separate Stremio addon. Use **Clear result** before sharing your screen. Results may include private URLs, account information or plugin configuration. Restart the worker after config changes, then use **Refresh installations**.

### Docker

The Linux image includes the worker. Merge these settings into the [Compose example](../README.md#in-docker-on-linux). Create `private-worker` with mode 0700 and `platforms.json` with mode 0600, both owned by UID 1000. Supply the management token through your environment. This worker has no Docker access and cannot sandbox Silo programs. Mount only binaries you trust read-only, use their absolute container paths and mark them `"trusted": true`. Never mount the Docker socket into it.

```yaml
services:
  rex-addons:
    image: ghcr.io/debridmediamanager/rex-addons:0.17.0
    network_mode: host
    environment:
      REX_ADDONS_TOKEN: ${REX_ADDONS_TOKEN:?set the management token}
      REX_PLATFORMS_SOCKET: /worker/worker.sock
    volumes:
      - ./rex-addons:/data
      - ./private-worker:/worker:ro
  rex-platforms:
    image: ghcr.io/debridmediamanager/rex-addons:0.17.0
    user: "1000:1000"
    network_mode: host
    entrypoint: ["/usr/local/bin/rex-platforms"]
    command: ["-config", "/etc/platforms.json", "-data", "/worker"]
    volumes:
      - ./private-worker:/worker
      - ./platforms.json:/etc/platforms.json:ro
```

**Trust boundary.** Anyone with the management token and local API access, or access to the worker socket, can run all granted operations. Use a private account and separate worker environments for different trust levels. A sandboxed Silo program (see [Silo](#silo)) sees only its own binary, state and sockets. A program marked `trusted` can read files and contact services available to the worker's OS user. Digest verification, a clean environment and broker permissions do not sandbox it. Keep the socket, credentials, state and backups private.

## Operations

The [management API](api.md#the-api) lists installations at `GET /api/platforms`. Submit `{"op":"catalog","args":{"type":"movie","id":"top"}}` to `POST /api/platforms/cinema`. The directory lists operation grants, job counts, playback subscriptions, callback names and the SDK method list. The operator controls the grants in the file. The settings page never edits them.

- **Stremio** uses the full configured manifest URL. Grant individual `manifest`, `catalog`, `addon_catalog`, `meta`, `stream`, `subtitles`, `player` and `library` operations. The manifest must also declare the requested resource. Supply type, ID and optional string-valued extras. For player events include action, currentTime and duration in extra. For library events use libraryAdd, libraryRemove, watched or unwatched. For watched and unwatched, pass optional `videoIDs` alongside extra. Batches of 100 run in order. An error may follow earlier successful batches. For older JSON-RPC endpoints, use kind `stremio-legacy` with the RPC URL and grant manifest, catalog, meta, stream or subtitles.
- **Jellyfin and Emby** load .NET plugins on their original server. Install and configure them there. Set kind to `jellyfin` or `emby`, url to the API base (include `/emby` for Emby), and token to a dedicated credential. Each grant names one literal method and path, such as `GET /Plugins`, `GET /Reports/Items` or `POST /ScheduledTasks/Running/<actual-task-id>`. Supply a string map in `query` and optional JSON in `body`, or base64 in `data` with `contentType`. Non-JSON replies use the same binary representation. A grant covers **all** arguments accepted by that route. Avoid privileged or destructive operations. Native dashboards, in-process hooks and filesystem access stay on that server.
- **Jobs** run after their first interval. Set `"jobs":[{"op":"manifest","args":{},"seconds":3600}]` within an installation. The interval must be 10 seconds to 30 days. A job discards the result and records success or failure. Grant `events` to inspect the last 100 records including callback and playback events. Schedule only operations safe to repeat.
- **Limits** include a 1 MiB JSON request, 10 MiB upstream HTTP reply, 16 MiB worker envelope and 55-second call context. HTTP redirects are refused. Configure final URLs. A timeout does not establish whether an upstream mutation completed. Check the upstream state before trying again.

## Playback reporting

Use a top-level `rex` connection with a token allowed to read sessions. Each subscription selects one exact rex user ID and one upstream installation. That account will receive viewing data. Get consent first. This example connects to the same Emby server as the Emby addon and uses an Emby user token.

```json
{
  "rex": {"url":"http://127.0.0.1:32400","token":"REPLACE_WITH_REX_TOKEN"},
  "installations": {
    "history": {
      "kind":"emby",
      "url":"http://192.168.1.20:8096/emby",
      "token":"REPLACE_WITH_EMBY_USER_TOKEN",
      "allow":["events","POST /Sessions/Playing","POST /Sessions/Playing/Progress","POST /Sessions/Playing/Stopped"],
      "watch":{"user":"1","source":"addon-emby"}
    }
  }
}
```

For Jellyfin use `addon-jellyfin` and its matching connection. Automatic mapping needs a single matching version and part in the feed. Keep server assignments consistent. Alternatively use explicit rex rating keys, e.g. `"watch":{"user":"1","items":{"42":{"type":"movie","id":"tt0032599"}}}` for a Stremio addon that declares `player`. For Silo grant `EventConsumer.HandleEvent` and use explicit mappings for `rex.playback.*` events. For media servers use their item ID and optional `mediaSource`.

The worker polls sessions every second, ignores sessions already open at startup and stops at the last observed position. Short transitions can be missed. Failures are recorded without retry. A byte probe alone produces no event. Library additions and watched changes are separate, explicit operations.

Instead of polling, an installation can read rex's extension journal: add `"journalToken"` to its `watch`, holding the token whose SHA-256 the rex operator put in `REX_EXTENSION_GRANTS` with the `events` permission for this viewer and section. Give each installation its own grant. The first read starts at the journal's end, so nothing earlier is replayed. The worker keeps its position in its private state and continues from it after a restart. Events of other viewers are skipped. `resume` and `seek` are sent as the receivers' existing `start` or `pause`, and a Stremio installation with the separate `library` permission receives explicit `watched` and `unwatched` actions. Other destinations receive playback only. Silo receives the journal's event id as `eventId`. Each delivery is booked before it is sent and never retried. A failure is recorded as `failed` when nothing left the worker, otherwise as `uncertain`, as is a delivery interrupted by a restart. A rejected token or an unreachable rex is recorded as a `journal` event, and the worker keeps trying the journal without falling back to polling. If rex no longer has the stored position, the worker records the gap and starts again at the end.

## Silo

Install an executable for the worker's CPU and record its SHA-256 from a verified release. Add an installation like this one, replacing the path and digest. Every Silo installation states how it runs: with `sandbox` or with `"trusted": true`. The worker refuses one with neither.

```json
{
  "kind":"silo", "plugin":"silo.autoscan.arr", "version":"0.1.4",
  "binary":"/opt/plugins/autoscan-arr", "sha256":"REPLACE_WITH_64_HEX_DIGITS",
  "sandbox":{"image":"rust@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6"},
  "configure":{}, "allow":["manifest","poll","ack","restart","events"]
}
```

**Sandbox.** The worker starts each sandboxed installation as its own Docker container, as the worker's non-root user with no capabilities, `no-new-privileges`, a read-only root, private IPC and limits of 512 MiB and 256 processes. The container receives only three mounts: the executable read-only, the installation's `run-<name>` state directory as `HOME` and a private socket directory for go-plugin and its callback broker. It does not get the worker config, other installations, rex, the Docker socket or the worker's environment. `network` defaults to `none`, which also cuts it off from rex and the LAN. Set an existing Docker network name only for a plugin that must reach a service, and restrict that network's egress separately. A bridge network can reach the host and the LAN. `memoryMB` and `pids` override the limits.

Pin `image` by digest. The worker never pulls it, so run `docker pull` with the same reference first. The example image runs all pinned catalog programs. The worker user needs access to a local Docker Engine. A Docker user can have root-equivalent access, so keep the worker account private. The worker refuses to sandbox as root. It never falls back to direct execution: a missing CLI or image, a digest mismatch or a plugin that advertises anything but a socket in its private directory returns 502. Plugins built against a go-plugin release without `PLUGIN_UNIX_SOCKET_DIR` support cannot run sandboxed. With `"trusted": true` and no `sandbox`, the worker runs the program directly with its own permissions, as before.

The first operation starts the program over go-plugin gRPC. The worker checks its identity and API v1, binds selected broker callbacks and sends the optional Configure request. Grant each [SDK v0.40.0](https://github.com/Silo-Server/silo-plugin-sdk/tree/v0.40.0) capability as `Service.Method`, e.g. `MetadataProvider.Search`. Arguments and results use protobuf JSON. A method appearing in `siloMethods` means the worker knows its schema. A plugin must still implement it. Use `restart` to stop and relaunch the plugin.

For scans call `poll` with `{"key":"films","request":{"capabilityId":"arr","connection":{"baseUrl":"http://arr:7878","apiKey":"REPLACE"}}}`. Process the batch before calling `ack` with the same key, the returned version and `batch.nextMarker` as `marker`. A stale version gets 409. Save a backup of the private directory including `.state-key` to preserve encrypted cursors, config overrides, state and event history.

Grant broker calls separately in `callbacks`, using method names such as `ReadInstanceState`, `WriteInstanceState` or `PublishEvent`. Configuration updates apply on relaunch. Use an acyclic list of installation names in `peers` for cross-plugin delivery. Receiving peers must grant `EventConsumer.HandleEvent` or `HttpRoutes.Handle`. Catalog callbacks require the top-level rex connection and explicit rex section IDs in `libraries`. They expose movie and TV summaries. Image and direct playback links are temporary and loopback-only. Restricted sessions requiring watermarking or seek enforcement are refused. No public webhook listener, native dashboard or general-purpose remote sharing service is started.

See [the integration tests](../tests/platforms/README.md) for executable examples and the subset verified with upstream plugins.

## Give a scanner a local movie

Use an installation of kind `projection` when a plugin needs a seekable file on disk. Set the top-level rex connection as for playback reporting. This example allows movie files from section 3 and reserves at most 50 GiB for completed copies in this installation.

```json
{
  "kind":"projection", "libraries":["3"], "quotaBytes":53687091200,
  "allow":["list","stage","status","cancel","events"]
}
```

1. Name the installation `scanner`. Run `list` with `{"query":"Orbit","offset":0}`. Each page lists up to 100 movie or episode parts with a known size and supported video container.
2. Run `stage` with both IDs from the result, e.g. `{"ratingKey":"100000","part":"1000000"}`. This authorizes a full download. One copy runs at a time per installation, with a six-hour deadline. Use `status` to check for `ready`, `failed` or `cancelled`. Use `cancel` to interrupt an active copy. The current status resets at worker restart. Use `events` for prior outcomes.
3. Mount **only** `private-worker/media-scanner` read-only into a dedicated Jellyfin or Emby scanner running under the same numeric UID. Create a movies library there and scan it. Each complete folder contains the original file and a movie.nfo with rex's title, plot and available year. Keep the scanner library outside any import back into rex to avoid a loop.

The worker refuses unknown sections or mismatched IDs, missing or different content lengths, overwrites and copies exceeding quota. It never schedules a copy. Existing copies stay on disk even if a grant is revoked. Remove them manually when finished. An abrupt process kill can leave an unfinished `.copy-*` directory outside the media mount. Check free disk space before copying again. Keep each trust group in a separate worker directory.

### Publish scan results

For a scanner with read-only access to `media-scanner` at `/media/Lab`, give a Jellyfin installation named `analysis` the `readSegments` permission. Add these settings to the projection installation before staging a new copy.

```json
{
  "kind": "projection", "libraries": ["3"], "quotaBytes": 53687091200,
  "allow": ["list", "stage", "status", "importMarkers", "withdrawMarkers"],
  "markers": {"jellyfin": "analysis", "mount": "/media/Lab", "token": "<extension token>"}
}
```

Create a separate grant in rex with `media` and `markers` for section 3. Keep the token in the private worker configuration. The worker still uses its top-level rex connection for the library listing and byte copy. It checks the media revision before and after the copy and saves a receipt in the staged folder. This mode lists only single-Part primary versions. TV sections list the episodes, and the scanner sees each episode as an independent video with movie NFO metadata.

After Jellyfin scans the copy, call `importMarkers` with `{"ratingKey":"100000","part":"1000000","item":"<Jellyfin item ID>"}`. The worker matches the scanner path and saved revision, converts Intro and Outro ticks to milliseconds, and replaces this installation's set. An empty scan leaves existing results alone. Call `withdrawMarkers` with the same rating key and Part before deleting the copy. Removing the grant hides the contribution immediately. A changed file needs a fresh scan. Use a fresh projection directory or remove the old completed copy first.
