# rex-addons

Small JavaScript addons that bring things into [rex](https://rex.debridmediamanager.com), and so
into every Plex app: local video files, public domain films from the Internet Archive or anything you write yourself. They run in
[rex for Android](https://notes.debridmediamanager.com/rex/android/), free, and in
[zurg+rex](https://notes.debridmediamanager.com/zurg/guides/android/), a Plex server on your phone for sponsors that also
connects your debrid and Usenet library to rex, or beside rex on a computer. Nothing is downloaded. When you press play, the addon
hands rex a link and rex streams from it.

Addons can also find subtitles for rex, and translate them.

rex-addons is the program that runs them. Each addon runs in its own sandbox: it can only reach
the websites its manifest lists, it gets a memory and time limit, and it can't touch your files.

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

## Add a repository, install an addon

Addons come from **repositories**: any public git repository that holds them, on GitHub, GitLab,
Codeberg or your own server.

1. In the app, add a repository by pasting its address, such as
   `https://github.com/debridmediamanager/rex-addons`. Add `#branch` to the end for a branch
   other than the default one.
2. Pick the addons you want from its list and install them. Their settings show up right after.
3. Titles appear in your Plex apps as each one is checked.

Repositories are checked for updates once a day (or refresh one yourself); an addon with a newer version says so, and installing
it again updates it with your settings kept.

## Addons in this repository

| Addon | What it brings |
|---|---|
| [Local Files](local-files/README.md) | Movies and TV episodes from folders on your computer or NAS. Run the read-only helper there, then enter its address and token in the addon. |
| Internet Archive | Public domain feature films from archive.org: silents, classics, noir, B-movies. No setup, and it comes with the app. You can add films and shows of your own, such as classic TV and wrestling |

### Internet Archive's settings

- **Most downloaded films to include**: how many of the most downloaded public domain feature
  films it brings, 100 unless you change it. They are films from archive.org's Feature Films
  collection marked public domain and dated 1890 to 1977, with anything sexual or sold as
  exploitation left out. 0 brings only your own films.
- **Your own films and shows**: films and shows you pick on archive.org, brought as well. Paste
  each one's link, one per line (commas work too): the address of its page, such as
  `https://archive.org/details/his_girl_friday`, or just its identifier (`his_girl_friday`). A
  download link to one video of an item (`https://archive.org/download/<item>/<file>.mp4`) brings
  that video. Saving starts a sync, and they show in Plex once it ends: on a new install the first
  sync can take about 10 minutes.

A film you pick may be from any year and needn't be in Feature Films, be marked public domain or
pass the filter above: you chose it. It must only exist on archive.org, be a film (archive.org calls
it a movies item) and have a video file to play; an item of several videos plays its best one. One
that isn't, or that archive.org has taken down, is left out, and the app shows why with the
addon's last sync. When archive.org doesn't answer for one, it is tried again five minutes later,
and what it brought before stays meanwhile. An item whose list of files is over 16 MB (tens of
thousands of files) is more than an addon may read: it is left out, and looked at again a week
later. A film or show you deleted in a Plex app comes back when you take it out of your list, save,
put it back and save again; nothing else brings it back. With 0 most downloaded films and none of your own that can play, the sync fails
saying so, and the films from before stay.

#### Shows

An item you pick is a show when its videos are episodes, and each of its videos then goes to your
TV library as an episode, under the show's name:

- **Numbered**: names like `Dragnet (1951) - S01E01 - The Human Bomb.mp4` (also `S01Ep01`,
  `BonanzaS02e02`, `1x01`, `Episode 12`, `Ep 314`) put each on its season and number, titled with
  what follows the number. So `https://archive.org/details/Dragnet1951` brings Dragnet (1951) in
  eight seasons. A season (`Wild Kratts Season 1_S01E01`) or a file's index in its folder
  (`01. Total Drama Island - Episode 1`) is not part of the show's name.
- **Dated**, as most TV wrestling on archive.org is: names like `WCW.Pro.Wrestling.01.06.96.mp4`,
  `1997-01-06.mp4` or `SEP. 04, 1995.mp4` make a season of each year, each episode numbered by its
  month and day (January 6 is episode 106, December 29 episode 1229) and titled with its air date.
  A broadcast keeps its number whatever else you add. A date like `01.06.96` is month first, unless
  one of the item's dates can only be day first (`23-10-21`), or the item files its dates in
  folders by year that only year first agrees with (`2009/09.10.30` is October 30, 2009).
- **One episode an item**, such as `https://archive.org/details/superstars11087` (WWF Superstars
  1-10-1987): an item of one video whose title or file name numbers or dates it is that episode of
  the show its title names without the date. It joins the other episodes of that show, from any
  item: items of one show are one show in Plex when they give it the same name (capitals, spaces
  and punctuation aside).
- An item that holds several shows, each named in its files (`1999-01-04 WWF RAW is WAR.mp4`,
  `1999-01-03 Sunday Night HeAT.mp4`), is each of those shows. A file whose name no other file
  shares, such as a pay-per-view, goes on the item's biggest show.
- A broadcast in two files of one folder that each say which part they are (`...(1).mp4`,
  `...(2).mp4`, `Part One`, `Part 2`) is one episode in two parts, played one after the other.
  Other files on one number, such as an alternative ending or a copy in another folder, are
  versions of that episode.

The show's name is what the files say, in the item title's spelling when it is the same name, else
the item's title without its years and dates. To give a show your own name, to put items in one show
whose names differ, or to make a show of an item that isn't numbered (four videos of Prime Time
Wrestling called `01` to `04`, which would otherwise play as one film), start the line with the
name and a colon:

```
WWF Superstars: https://archive.org/details/superstars11087
WWF Superstars: https://archive.org/details/wwf-superstars-january-5-1997
Prime Time Wrestling: https://archive.org/details/Prime-Time-Wrestling-Sept-1989
Kolchak: The Night Stalker: https://archive.org/details/KolchakTheNightStalker
```

The name ends at the last colon before the first link, so it may hold colons of its own. Every
link on that line, separated by spaces, goes to that show (commas would split the line). Videos
with no number or date are numbered 1, 2, 3 in the order you first list the items and, within an
item, of their file names: as season 1 in a show with none numbered, else in its Specials (season
0). Each keeps its number from then on, whatever you add, move or take out.

A show's item is read again each day, so episodes added to it on archive.org arrive. An episode
keeps its place, and its watch history, whatever archive.org adds: it is named after the file its
uploader gave, not the MP4 archive.org makes of it (which is what plays). At most 12,000 episodes
are synced, all your shows together, as more don't fit in the memory an addon has; the app says so
when some are left out. archive.org doesn't say which show an item is in TMDB or
IMDb, so Plex shows these with archive.org's names and pictures; to have Plex name them, use
**Fix Match** on the show in a Plex app.

A pick that was one film before version 1.3.0 becomes its episodes at the first sync after the
update: the episodes come into your TV library, and the film goes to the movie library's trash,
shown as unavailable until you empty the trash in a Plex app. A single broadcast that was a film
keeps its place in Plex and moves to its show.

On a computer, rex-addons' own [settings page](docs/api.md#the-settings-page-get-) at
`http://127.0.0.1:32410/` edits these too.

More addons, for your Stremio addons' catalogs, your YouTube playlists and your Spotify library, are
in [rex-community-addons](https://github.com/debridmediamanager/rex-community-addons): add that
repository in the app.

## Running it yourself

Next to rex, with ffprobe (part of FFmpeg) installed:

```bash
cargo build --release
target/release/rex-addons --data ~/rex-addons --ffprobe "$(command -v ffprobe)"
curl -X POST http://127.0.0.1:32410/api/repos -d '{"url": "https://github.com/debridmediamanager/rex-community-addons"}'
curl -X POST http://127.0.0.1:32410/api/addons -d '{"repo": "github-com-debridmediamanager-rex-community-addons", "addon": "stremio"}'
curl -X PUT http://127.0.0.1:32410/api/addons/stremio/config \
  -d '{"addons": ["https://v3-cinemeta.strem.io/manifest.json", "<your stream addon'"'"'s manifest link>"]}'
```

Or open `http://127.0.0.1:32410/` in a browser on the same computer: a settings page lists your
addons, syncs them, updates them and changes their settings, with no commands.

It talks to rex at `http://127.0.0.1:32400` unless you give `--rex`. rex shows nothing it hasn't
been told the format of, so every title is checked once with ffprobe.

### In Docker, on Linux

`ghcr.io/debridmediamanager/rex-addons` (amd64 and arm64) carries ffprobe and the Internet Archive
addon, and keeps everything it writes in `/data`. Run it beside [rex's image](https://github.com/debridmediamanager/rex/blob/main/docs/setup.md#docker),
both on the host's network:

```yaml
services:
  rex:
    image: ghcr.io/debridmediamanager/rex:0.6.0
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

rex-addons runs as user 1000 and makes the `/data` folder its own on start, so a new folder
Docker creates works. Started with `--user`, it runs as that user, whose folder `/data` must be. The Internet Archive films come into rex on the
first start. The settings page and the API answer only this machine: open
`http://127.0.0.1:32410/` on the Docker host itself, or through an SSH tunnel
(`ssh -L 32410:127.0.0.1:32410 <host>`). With rex on another port, give both flags:
`command: ["--listen", "127.0.0.1:32410", "--rex", "http://127.0.0.1:32500"]`.

With rex in a container of its own on the same Docker network, rather than both on the host's,
tell rex where to find rex-addons (both names are the containers'):
`command: ["--listen", "0.0.0.0:32410", "--advertise", "http://rex-addons:32410", "--rex", "http://rex:32400"]`.
The settings page then answers only inside the rex-addons container.

## Good to know

- Each addon is its own source in rex (`addon-<id>`). Removing an addon removes its titles from rex.
- Removing a repository keeps the addons you installed from it; they just get no more updates.
- Deleting a title in a Plex app hides it; the addon won't bring it back unless you restore its
  deleted titles in the app.
- If a sync would take away more than half of an addon's titles, rex keeps them all and the addon
  shows an error. That guards against a website having a bad day. If you meant it, sync with force.
  Changing an addon's settings does that for you. If the addon still leaves exactly the same titles
  out a refresh later, rex-addons takes it as meant and moves them to rex's trash then (never for an
  addon of live channels, whose removals rex deletes).

The tests read rex-community-addons' addons from the `community` submodule: clone with
`--recurse-submodules`, or run `git submodule update --init`, before `cargo test`.

Writing your own addon, and making a repository of them: [docs/writing-addons.md](docs/writing-addons.md).
The app's API: [docs/api.md](docs/api.md).

## License

MIT
