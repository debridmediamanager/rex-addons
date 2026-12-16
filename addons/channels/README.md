# Channels

[All addons](../../README.md#addons-in-this-repository) · [Installation](../../README.md#add-a-repository-install-an-addon)

Live TV channels made from your own library, in Plex's **Live TV** guide. Tune in and a film or
episode is already playing, part way through, as on cable TV; the guide shows what is on now and
next. Nothing is downloaded or copied: rex plays each programme from where it already plays it.

## Set it up

1. Use rex-addons 0.18 or later and a rex from 2026-12-16 or later, with transcoding (the
   Docker image and the release archives bring an FFmpeg). Each channel is converted live, so it
   plays in every Plex app whatever its films are.
2. [Add or refresh this repository](../../README.md#add-a-repository-install-an-addon) and
   install **Channels**. It reads the titles in your libraries, never their files.
3. Open **Live TV** in a Plex app. A channel for each of your biggest genres is there within a
   minute, and **Kids** for titles rated for children. The channels are also a **Channels**
   library, where each one plays live too.

## Edit your channels

With rex-addons 0.19 or later, **Edit channels** on the Channels card of the rex-addons page
opens the channel editor: the guide of what is on now and next, and your channels one by one.
Pick what each plays from your own libraries, genres, collections, ratings, shows and films, with
how many titles fit, then how it airs: in order or shuffled, time slots, filler, daily shows and
the late hour. **Save and update the guide** syncs and shows the new guide. It writes the same
lines as **My channels** below, so either way works.

## Settings

- **Make channels from my genres**, **How many genre channels**: on by default, 8.
- **My channels**: your own, one a line: its number and name, a colon, then what it plays, as
  `key=value` pairs split by `;`.

  ```text
  20 Cartoons: genres=Animation; shows=Animaniacs, Tiny Toons; order=block 2
  21 80s Movies: library=Movies; years=1980-1989; slot=30; filler=Commercials
  22 Evenings: genres=Comedy; daily=20:00 Firefly, 21:00 Frasier
  ```

  | Key | What it does |
  |---|---|
  | `library` | Only these libraries, by name |
  | `genres`, `collections` | Only titles in one of these |
  | `shows`, `movies` | Only these titles, by name (then `genres` and the rest narrow them) |
  | `ratings` | Only these content ratings, such as `G, PG, TV-Y` |
  | `years` | A year or a range, such as `1980-1989` |
  | `order` | `shuffle` (default): any title, a show's episode at random. `cycle`: each title in turn, a show's episodes in order, season after season. `block N`: N episodes of one show in order, then another show |
  | `slot` | Programmes start on the quarter hour (15), half hour (30) or hour (60): filler plays up to the next |
  | `filler` | A collection or library of short clips: adverts, trailers, bumpers |
  | `daily` | A show at a set time every day, its next episode each day, such as `20:00 Firefly` |
  | `late` | The time R, NC-17 and TV-MA titles may start from, until 06:00 |

  A line with a mistake is shown under the addon's last sync and left out; the other channels
  still sync. Your numbers come first; genre channels take the numbers left, from 1.
- **Filler between programmes**, **Programmes start on**: for every channel that doesn't say.
  Time slots need filler; without it programmes run back to back.
- **Adult ratings start at**: empty, so they air any time; with a time such as `21:00`, R, NC-17
  and TV-MA titles only start from then until 06:00, and a channel of only such titles is black
  during the day. A channel's own `late` overrides it.
- **Time zone**: hours from UTC, such as `+1`, for slots, `daily` and `late`. Empty takes the
  time zone of the computer rex-addons runs on.

## Good to know

- A guide, once made, stays: each hourly sync plans on to two days ahead and keeps what is
  already planned. Changing a channel replans it from the programme after the one on now; a
  title that leaves your library, from its programme on.
- Every channel is 720p with stereo sound, letterboxed or pillarboxed to keep each film's
  shape. A programme change can lose up to 2 seconds of its start.
- A shared user who may watch Live TV sees every channel's guide; a programme from a library or
  filter their share leaves out plays as black for them.
- No recording: Live TV shows no Record button, as on a Plex server without Plex Pass.
- Plex Desktop and Plex HTPC reconnect at each programme change.
