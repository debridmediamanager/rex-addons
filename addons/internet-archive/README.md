# Internet Archive

[All addons](../../README.md#addons-in-this-repository) · [Installation](../../README.md#add-a-repository-install-an-addon)

Watch public domain films or add movies and TV shows from [archive.org](https://archive.org).
The Android apps and Docker image include this addon. The first sync can take about ten minutes.

## Choose films and shows

1. Open **Internet Archive → Settings** in the app or on the
   [computer running rex-addons](http://127.0.0.1:32410/).
2. Set **Most downloaded films to include**. The default is 100. Choose **0** for your own picks only.
3. In **Your own films and shows**, paste one link or identifier per line. For example, try
   a film and a series.

   ```text
   https://archive.org/details/Night.Of.The.Living.Dead_1080p
   https://archive.org/details/Dragnet1951
   ```

4. Choose **Save** to start a sync. Open your movie or TV library in Plex when it finishes.

<img src="../../docs/images/internet-archive.png" width="640" alt="Internet Archive settings with the automatic list set to zero and Night of the Living Dead added by link">

You can also separate entries with commas, use just the identifier (`Night.Of.The.Living.Dead_1080p`)
or link directly to a video (`https://archive.org/download/<item>/<file>.mp4`).
A direct video link selects that file.

## Which films appear

The automatic list takes the most downloaded films from the Feature Films collection
marked public domain and dated 1890–1977. It excludes sexual content and exploitation films.

Your own picks can be from any year or collection. They need a playable video in an
archive.org item of type `movies`. The addon picks the best video for a film with
several files. For items with episodes, see [Shows](#shows).

![His Girl Friday from the Internet Archive in Plex Web, with the Play button and video details](../../docs/images/internet-archive-plex.webp)

## Shows

The addon recognizes episodes from the file or item names and puts them in your TV library.

- **Numbered episodes** use names like `Dragnet (1951) - S01E01 - The Human Bomb.mp4`.
  It also recognizes `S01Ep01`, `BonanzaS02e02`, `1x01`, `Episode 12` and `Ep 314`.
  The text after the number becomes the episode title. The Dragnet example above
  spans eight seasons. Season labels and file indexes are removed from the show name.
- **Dated episodes** use the year as the season and the month and day as the episode
  number. January 6 is episode 106 and December 29 is 1229. Examples include
  `WCW.Pro.Wrestling.01.06.96.mp4`, `1997-01-06.mp4` and `SEP. 04, 1995.mp4`.
  The addon reads `01.06.96` as month first unless another date in the item establishes
  day first, or a dated folder establishes year first.
- **Single broadcasts** join the same show across items if their titles or filenames
  include an episode number or date. The addon ignores differences in capitalization,
  spaces and punctuation when grouping episodes.
- **Several shows in one item** split into separate shows based on the filenames.
  An unmatched file, such as a one-off event, joins the show with the most episodes.
- **Multipart episodes** in one folder with suffixes like `(1)`, `(2)`, `Part One` and
  `Part 2` play in sequence. Other files with the same episode number appear as versions.

## Name a show or combine items

The addon uses the show name from the files, matching the item title's spelling when possible.
Otherwise it uses the item title without years and dates. To override the name, combine
items or turn unnumbered videos into a series, put a name and a colon before the link.

```text
WWF Superstars: https://archive.org/details/superstars11087
WWF Superstars: https://archive.org/details/wwf-superstars-january-5-1997
Prime Time Wrestling: https://archive.org/details/Prime-Time-Wrestling-Sept-1989
Kolchak: The Night Stalker: https://archive.org/details/KolchakTheNightStalker
```

The last colon before the first link ends the name. You can group several links on a
line with spaces. A comma starts a new entry.

Videos without numbers or dates get consecutive numbers in the order you first list
the items, then by filename within each item. They go into season 1 if no episodes
have numbers, or **Specials** (season 0) otherwise. Numbers stay fixed when you reorder
or remove items.

## Updates and matching

The addon checks shows daily. It uses the original filename to keep an episode's place
and watch history even when archive.org creates a new MP4 for playback.
The limit is 12,000 episodes across all shows. The app reports any it leaves out.

Plex uses the names and pictures from archive.org. Use **Fix Match** in Plex to match a
show to Plex metadata.

If you upgrade from before 1.3.0, an item previously shown as one movie can become
episodes on the first sync. The old movie appears as unavailable until you empty
the movie library's trash. A single broadcast keeps its place as it moves to its show.

## If a title is missing

- Check the last sync for removed items and files the addon could not play.
- If archive.org fails to respond, the addon keeps the previous titles and tries again
  five minutes later. It skips file lists larger than 16 MB and retries them a week later.
- If the automatic count is zero and none of your picks can play, the sync fails
  and your previous films stay in Plex.
- To restore a pick deleted in Plex, remove it from your list, save, then add it back and save again.
