# rex-addons

Watch public domain films from the Internet Archive or play videos from your computer or NAS in Plex.
rex-addons connects these sources to [rex](https://rex.debridmediamanager.com).
When you press play, rex streams the video from its source.

Use the built-in host in [rex for Android](https://notes.debridmediamanager.com/rex/android/)
or [zurg+rex](https://notes.debridmediamanager.com/zurg/guides/android/). You can also
[run rex-addons on a computer](#running-it-yourself).

[Addons](#addons-in-this-repository) · [Installation](#add-a-repository-install-an-addon) · [Posters](#posters) · [Docker](#in-docker-on-linux) · [Writing addons](#writing-addons)

## Addons in this repository

Select an addon name to browse its files or **Setup** to read its guide.

| Addon | What appears in Plex | Guide |
| --- | --- | --- |
| <a name="internet-archives-settings"></a><a name="shows"></a>[Internet Archive](addons/internet-archive/) | Public domain films, plus movies and shows you pick on archive.org | [Setup](addons/internet-archive/README.md) |
| [Local Files](addons/local-files/) | Movies and TV episodes from folders on your computer or NAS | [Setup](addons/local-files/README.md) |
| [zurg 1.x](addons/zurg/) | Real-Debrid movies and TV episodes from a zurg 1.x server | [Setup](addons/zurg/README.md) |

**Internet Archive** comes with the Android apps and Docker image. **Local Files** needs a
read-only helper on the computer with your videos.

For Plex collections, music, live TV, subtitles and more, browse
[rex-community-addons](https://github.com/debridmediamanager/rex-community-addons#addons-in-this-repository).
Add that repository separately to install its addons.

## Add a repository, install an addon

1. On Android, open **Addons**. Under **Add a repository**, paste this address and press **Add**.

   ```text
   https://github.com/debridmediamanager/rex-addons
   ```

2. Under **Repositories**, select **Addons** next to this repository. Choose **Install** under the addon you want and review the websites it can reach.
3. Open the addon's **Settings** and follow its setup guide above. Titles appear in Plex as rex-addons checks them.

On a computer, use the [installation commands](#running-it-yourself) below.
The [settings page](http://127.0.0.1:32410/) lets you configure installed addons.

<details>
<summary>Other repositories and updates</summary>

Addons can come from any public Git repository, including GitHub, GitLab, Codeberg
or your own server. Append `#branch` to use a branch other than the default.

rex-addons checks repositories once a day. You can also refresh one yourself.
Installing an offered update keeps your settings.

</details>

## Posters

Open **Posters** in the [local settings page](http://127.0.0.1:32410/) to edit movies, shows
and seasons from any source. Start with the current poster, upload your own or generate an
illustration. Restyle the original in anime, classic Disney or your own style. Preview ratings
and format badges, apply a style to a collection or restore the original.
[Enable Posters](docs/posters.md) with the server owner's token on rex-addons 0.13.1
or newer. AI is optional.

![Plex Web showing Sintel with a moonlit paper theatre poster](docs/images/posters/paper-theatre.webp)

[Compare the original, Anime, Classic Disney and this custom prompt in Plex](docs/posters.md#poster-styles-in-plex).
AI adaptation of the *Sintel* poster. © copyright Blender Foundation | [durian.blender.org](https://durian.blender.org/) ([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)).

## Running it yourself

Install Rust and FFmpeg (including `ffprobe`) on the computer running rex.
From the root of this repository, build and start rex-addons.

```bash
cargo build --release --locked
target/release/rex-addons --data ~/rex-addons --ffprobe "$(command -v ffprobe)"
```

Leave it running. The default rex address is `http://127.0.0.1:32400`. Use `--rex` to
set another address. Each new title needs a format check with ffprobe before it appears in Plex.

In another terminal on the same computer, add this repository and install Internet Archive.

```sh
curl -fsS -X POST http://127.0.0.1:32410/api/repos \
  -d '{"url":"https://github.com/debridmediamanager/rex-addons"}'
curl -fsS -X POST http://127.0.0.1:32410/api/addons \
  -d '{"repo":"github-com-debridmediamanager-rex-addons","addon":"internet-archive"}'
```

Open [Settings](http://127.0.0.1:32410/) on that computer to change settings, sync or update
an addon. If you set `REX_ADDONS_TOKEN`, [authenticate both requests](docs/api.md#the-api).

<details>
<summary>Install a community addon on a computer</summary>

For example, install [Watchlist Sync](https://github.com/debridmediamanager/rex-community-addons/tree/main/addons/watchlists)
to turn MDBList, Trakt or Simkl lists into Plex collections. This example needs a version of rex
with the [collections API](https://github.com/debridmediamanager/rex/blob/main/docs/feed-api.md#collections-from-separate-sources), such as 0.7.0.

```sh
curl -fsS -X POST http://127.0.0.1:32410/api/repos \
  -d '{"url":"https://github.com/debridmediamanager/rex-community-addons"}'
curl -fsS -X POST http://127.0.0.1:32410/api/addons \
  -d '{"repo":"github-com-debridmediamanager-rex-community-addons","addon":"watchlists"}'
```

For another addon, replace `watchlists` with its folder name.
For example, use `stremio` and follow the [Stremio setup guide](https://github.com/debridmediamanager/rex-community-addons/tree/main/addons/stremio).

</details>

### In Docker, on Linux

The rex-addons image supports amd64 and arm64. It includes ffprobe and automatically
installs Internet Archive on first start. This Compose example runs rex-addons beside
[rex](https://github.com/debridmediamanager/rex/blob/main/docs/setup.md#docker)
on the host network.

```yaml
services:
  rex:
    image: ghcr.io/debridmediamanager/rex:0.7.0
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./rex:/config
  rex-addons:
    image: ghcr.io/debridmediamanager/rex-addons:0.13.1
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./rex-addons:/data
```

- **Settings and API.** Open [Settings](http://127.0.0.1:32410/) on the Docker host.
  From another computer, first run `ssh -L 32410:127.0.0.1:32410 <host>` in a terminal
  and keep it open.
- **Storage.** rex-addons stores its files in `/data`. By default it takes ownership
  of that directory on startup and runs as user 1000. If you set `--user`, make
  sure that user owns the directory.
- **Different rex port.** Set both `--listen` and `--rex` under the `rex-addons`
  service. For example, if rex listens on port 32500, use the following line.

  ```yaml
  command: ["--listen", "127.0.0.1:32410", "--rex", "http://127.0.0.1:32500"]
  ```

<details>
<summary>Use a shared Docker network</summary>

If both services share a Docker network, use their service names for communication.
Set the following command on `rex-addons`. In this configuration the settings page
is available only inside the rex-addons container.

```yaml
command: ["--listen", "0.0.0.0:32410", "--advertise", "http://rex-addons:32410", "--rex", "http://rex:32400"]
```

</details>

## Good to know

- Each addon runs in its own sandbox with memory and time limits. It can reach only
  hosts its manifest and configuration allow. It has no direct access to your files.
- Each addon has its own source in rex (`addon-<id>`). Removing the addon removes its titles.
- Removing a repository keeps its installed addons. They stop receiving updates.
- Deleting a title in Plex hides it until you restore deleted titles in the app.
- If a sync would remove more than half an addon's titles, rex keeps them and reports an error.
  If you intended the change, force a sync. Changing an addon's settings also forces a sync.
  If the next refresh omits exactly the same titles, rex-addons moves them to the trash.
  Live channels are deleted immediately when removed.

## Writing addons

[Write an addon and publish a repository](docs/writing-addons.md) or
[use the rex-addons API](docs/api.md) to manage addons from an app or script.

The tests use the `community` submodule. Clone with `--recurse-submodules` or run
`git submodule update --init` before `cargo test --locked`.

## License

MIT
