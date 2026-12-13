# Run native plugins with rex-addons

Use this optional Linux supervisor on a dedicated machine or VM. It runs the original Jellyfin and Emby servers, installs selected Silo binaries for [rex-platforms](../docs/platforms.md) and can start a Stremio streaming server and an archive service. Each native server has an independent database, configuration and network. The supervisor can also start a dedicated rex-addons process that imports libraries into an existing rex.

**Only install trusted code.** Silo executables run in their own network-disabled containers unless marked `trusted`. A trusted one runs with the worker user's permissions, including access that user has to Docker. The managed JS imports receive server administrator tokens. A Docker user may have root-equivalent access. Keep the supervisor, Docker, the native server addresses and the management API private. Never mount a Docker socket into an addon. Treat state, logs and backups as sensitive.

## Try a native server

Use Linux with a local Docker Engine, access to container bridge IPs, Python 3.10+, jq, Rust, Go 1.27 and ffprobe. Use a non-root account. From a recursive checkout, run these commands against a local rex. Choose an unused port and a fresh private directory. Do not have a second host publish the same addon ID to that rex.

```sh
git submodule update --init community
cargo build --locked
(cd platforms && go build -mod=readonly -o ../rex-platforms .)
umask 077
dir="$HOME/.local/state/rex-native"
mkdir -p "$dir"
jq '{native: {emby: .emby}, rex: {url:"http://127.0.0.1:32400"}}' native/servers.json > "$dir/setup.json"
```

Set `REX_NATIVE_EMBY_PASSWORD` to a new persistent administrator password of at least 12 characters. Set `REX_ADDONS_TOKEN` to an independent private management token and, if required by rex, supply `REX_FEED_TOKEN`. Use a secret manager or hidden shell input. Start the operator process in the foreground.

```sh
python3 -B native/rex_native.py --state "$dir/run" --config "$dir/setup.json" \
  --worker "$PWD/rex-platforms" --host "$PWD/target/debug/rex-addons" --port 32410
```

Open the host's **Platform plugins** panel with the management token. Select `emby` and run `GET /Plugins`. Check for Playback Reporting. Use the printed server address from the Linux machine to sign in as `Operator` and access native settings. Stop with Ctrl+C or SIGTERM. Restart with the same state and credentials. The manager listens on loopback. Omitting `--host` starts just the worker and native services. Connect a separately managed host to the printed socket with `REX_PLATFORMS_SOCKET`. Managed imports require `--host`.

## Import movies

For an initial installation, generate the config below instead of the previous jq command. Replace the media path with a readable absolute directory. Use `jellyfin` in place of `emby` throughout and set `REX_NATIVE_JELLYFIN_PASSWORD` to try Jellyfin. You can include both services in the same file with separate entries.

```sh
jq '{native:{emby:(.emby + {libraries:{Films:{path:"/srv/films",type:"movies"}}})},
     imports:{emby:{instance:"emby",libraries:["Films"]}},
     rex:{url:"http://127.0.0.1:32400"}}' native/servers.json > "$dir/setup.json"
```

The supervisor mounts media read-only, creates libraries, requests a refresh and waits up to 30 minutes for the library scan before starting imports. The native server owns identification. The existing JS addons deliver supported movies and shows to rex. Native plugin pages and login prompts remain in the native server. A private bridge IP can change after restart, which can change source IDs in addons that scope IDs by address.

## Select packages and permissions

- [servers.json](servers.json) contains tested packages and operations. A `packages` key ending in `.dll` installs one assembly. Other keys name folders for ZIP packages. Use HTTPS and a SHA-256 pin. `expect` checks active plugin names and versions at startup. The default server images are pinned in [rex_native.py](rex_native.py). An explicit `image` must be immutable. Package pins cover installation artifacts. A running server can modify its own files. Use fresh state for version changes, removals or a different server type. Back up state before changes.
- Each `native` key names a distinct installation. The password variable defaults to `REX_NATIVE_<UPPERCASE_KEY>_PASSWORD`. Override its name with `passwordEnv`. Top-level `installations` accepts existing worker entries. The optional `worker` object on a server or Silo program supplies [operation grants, jobs, callbacks or watch settings](../docs/platforms.md). A worker that queries rex also needs the private `rex.token`. Keep the config mode 0600 and state 0700.
- The worker config is generated on each run and removed on orderly shutdown. Managed imports replace that host's addon code and settings on startup. The supervisor never removes a server database or cached media. An abrupt kill can leave a private Docker network, a container or sensitive state behind. Inspect resources associated with that instance before restarting.
- Each Docker network defaults to internal only. Set `online: true` only for an instance that needs external access. Restrict its egress and disk usage separately. An online engine may contact trackers, peers, update services or internal addresses and may upload data. Library sync can initiate transfers. Use authorized content only.

## Silo

List the pinned catalogs using `python3 native/rex_native.py --state "$dir/run" --catalog official` or `--catalog community` while the supervisor is stopped. Select the exact Linux binary by plugin ID and version. The worker verifies its digest and SDK identity. An operator-supplied catalog takes the form `{"url":"https://…","sha256":"…"}`. For example, add this entry under `native` to inspect the LDAP manifest and invoke allowed HTTP routes.

```json
"ldap": {
  "kind": "silo", "catalog": "official",
  "plugin": "silo.auth.ldap", "version": "0.2.0",
  "worker": {"allow": ["manifest", "HttpRoutes.Handle"]}
}
```

Review all routes a plugin exposes before granting `HttpRoutes.Handle`. A manifest alone grants no operations. Native authentication providers do not change Plex authentication.

Each Silo entry runs [sandboxed](../docs/platforms.md#silo) by default: its own container with only the binary, its state and its sockets, and no network. The supervisor pulls the pinned default image at startup. An explicit `image` must be pinned by digest. Set `online: true` for a program that must reach a service. It then gets a dedicated Docker bridge network, which can reach the internet, the LAN and rex, so restrict its egress separately. Set `trusted: true` instead to run a program directly as the worker user, without a container.

## Stremio engines

Build only the images you use. Supply the actual image IDs from Docker as the `image` values below. The base images are pinned. The package manager uses the distribution's available packages at build time.

```sh
docker build -t rex-stream -f native/stream-server.Dockerfile native
docker build -t rex-archives -f native/archives.Dockerfile native
docker image inspect -f '{{.Id}}' rex-stream rex-archives
```

Merge the following into the supervisor configuration. Replace the example URLs and image IDs. Enable network access only after applying egress limits. For archives alone, select `"instance":"unpack"` and omit the torrent service and the `archives` reference.

```json
{
  "native": {
    "torrent": {"kind":"stream-server","image":"sha256:…","online":true},
    "unpack": {"kind":"archives","image":"sha256:…","online":true,
               "origins":["https://files.example"],"quotaBytes":10737418240}
  },
  "imports": {
    "stremio": {"instance":"torrent","archives":"unpack",
                "settings":{"addons":["https://example.org/manifest.json"],"limit":5}}
  }
}
```

The Linux amd64 preset downloads [Stream Server v0.1.8](https://github.com/stremio-native/stream-server/releases/tag/v0.1.8) and verifies its SHA-256. A local `binary` and `sha256` pair can override it. The alternative `kind: "stremio-runtime"` takes an operator-built [Loukious executable](https://github.com/Loukious/stremio-runtime/tree/98d6588a42806755d09e313f8c99607010f0125c) with an absolute `binary` path and `sha256`. See [the harness](../tests/platforms/README.md) for the tested build. No third-party engines are bundled. Review upstream licensing and dependencies for your deployment.

The archive service rejects redirects and origins outside its list. It accepts a single archive volume and selects one regular file by zero-based index or the largest matching filename using case-insensitive substrings. The quota covers cached files plus the current download and extraction. Use a dedicated filesystem to limit total disk consumption. The service caches results by URL and selection until manually cleared while stopped. Use immutable URLs. Split, encrypted and unsupported archive variants can fail. The [test matrix](../tests/platforms/README.md) distinguishes movie playback from small member extraction.
