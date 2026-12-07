# The YouTube addon's exports

The [YouTube addon](https://github.com/debridmediamanager/rex-community-addons/blob/main/addons/youtube/main.js) lets other addons call its functions
(`"exports": ["findSong", "songAudio", "playVideo", "playlistVideos"]`; the last two from YouTube 1.3.0), with the person's YouTube sign-in. The
[Spotify addon](https://github.com/debridmediamanager/rex-community-addons/blob/main/addons/spotify/main.js) plays its songs with them. How calling another addon
works: [Calling another addon](writing-addons.md#calling-another-addon).

```json
"host": "0.5",
"requires": ["youtube"]
```

| Function | What it does |
|---|---|
| `findSong({title, artists, album, duration_ms, isrc})` | A recording of the song on YouTube, or `null`: `{video_id, title, channel, duration_ms, kind, score, via, size, bitrate, mime, sample_rate, channels}`. `kind` is `song` for YouTube Music's own recording, `video` for an upload; the length, size and rates are its AAC file's, from one player call. A search and one or two player calls; ask for each song once and keep the answer |
| `songAudio(video_id)` | Its AAC file to play now: `{url, mime, bitrate, duration_ms, size}`, a plain file read with `Range`, its link good for six hours. One player call |
| `playVideo(video_id)` | What a video plays from now, for your `open()`: YouTube's 360p file (`{url}`) where it has one, else its H.264 picture and AAC sound as an HLS presentation (`{playlist, playlists}`) up to 1080p. One player call |
| `playVideo(video_id, {quality: "best"})` | From YouTube 1.3.1: the best picture and sound up to the person's **Highest quality** setting, as the YouTube addon plays its own videos; the 360p file only when that setting is 360. Probe what it returns with `ffprobe()` and send that probe: rex keeps the first probe of a title, so a title probed as 360p and then played as HLS describes the wrong file |
| `playlistVideos(playlist_id, count)` | The first `count` videos of a public playlist, in its order |

`songAudio()`'s link is on `*.googlevideo.com`. Your `open()` may return it only when that is in
**your** `hosts`, which is why the Spotify addon lists it.
