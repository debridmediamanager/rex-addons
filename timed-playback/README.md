# Timed playback for rex

Mark a moment once on the exact file and audio track. Each viewer chooses which categories to mute, skip, show as a warning or leave alone. Use Python 3.10+ and a rex build with [timed segments](https://github.com/debridmediamanager/rex/blob/fa644ab15a58b122982d605cf989aa4c75dfe5fc/docs/timed-segments.md). This standalone tool works with any source. It needs no running rex-addons host.

**Experimental.** Stock Plex clients ignore the ranges. Use exported captions in a compatible player or select the extra audio track on a rendered copy. The Kodi path requires a compatible player. These are viewing aids. An inaccurate range, alternate track, unsupported player or seek may expose the original material.

## Get and edit a sheet

Run in this directory. Set `REX_URL` to your trusted server origin and supply `REX_TOKEN` privately through your environment when required. Use HTTPS for remote access. The CLI sends the token in a header and refuses redirects. Only the owner can publish. Viewers with access to the item can read its ranges.

```sh
export REX_URL=http://192.168.1.25:32400
python3 rex_edits.py tracks 1
# Replace 1/10/1002 with the rating key, Part ID and audio stream ID from tracks.
python3 rex_edits.py get 1/10/1002 > original.json
python3 rex_edits.py add original.json language 0.850 1.350 > draft.json
python3 rex_edits.py add draft.json scare 00:00:03.500 00:00:03.800 > reviewed.json
```

Write each command's output to a **new filename**. Redirecting onto the input truncates it. Times are relative to the start of this Part. Start is included and end excluded. Use seconds with up to three decimals or `HH:MM:SS.mmm`. Review the boundaries against the actual audio. `remove reviewed.json 1` removes the first entry locally. To clear a track, set `ranges` to `[]` on the current sheet and publish.

```sh
python3 rex_edits.py publish reviewed.json > published.json
```

Publishing replaces this track's whole list. On HTTP 409, fetch the new sheet and review both versions before applying changes. A source must signal a file replacement. A silent byte change with identical metadata is undetectable. Keep your own backup.

## Import candidates locally

```sh
python3 rex_edits.py import original.json srt dialogue.srt --words terms.txt > from-captions.json
python3 rex_edits.py import original.json words aligned.json --words terms.txt > from-words.json
python3 rex_edits.py import original.json edl existing.edl > from-edl.json
```

Use one literal word or phrase per line, UTF-8. Matching ignores case. SRT marks the entire matching cue. Aligned Whisper `segments[].words` or WhisperX `word_segments` use seconds for the matched words. Matching can miss speech absent from captions or incorrectly transcribed. No audio or transcript goes to a recognition service. EDL actions 1 and 3 become language and commercial candidates. Other actions fail.

The same import command accepts `jellyfin` media segments with ticks, `aniskip` opening, ending and recap results within 500 ms of this Part's duration, or `skipdb` exact unshifted results. Supply a local JSON response for the matching release and use the exact duration when requesting SkipDB. Its response can omit the queried duration. Check alignment yourself. Imports append observations and leave publication to the owner.

## Choose a viewer policy

```sh
echo '{"language":"mute","commercial":"skip","scare":"warn"}' > viewer.json
python3 rex_edits.py export published.json viewer.json review
python3 rex_edits.py export published.json viewer.json combined --captions dialogue.srt --words terms.txt
```

Each chosen category accepts `mute`, `skip`, `warn` or `ignore`. Omitted categories do nothing. Available categories are **language, violence, nudity, scare, loud, intro, recap, credits, preview, commercial, intermission, highlight, custom**. Skip takes precedence over mute. A mute silences every channel, including music. The EDL uses Kodi actions 1 and 3. Action 3 allows revisiting a skipped interval. The player controls actual timing.

Nonempty exports create `review.edl` and/or `review.srt` with a fresh prefix. SRT warnings begin up to five seconds early and show when to resume. Combined SRT merges overlapping cues and can mask matching text. A subtitle alone has no effect on audio. Open the sidecars with the matching file and track. For Plex, the source can supply a new versioned SRT as an external subtitle. Choose it in the client.

## Make an optional local copy

```sh
echo '{"language":"mute"}' > audio.json
python3 rex_edits.py clean published.json audio.json movie-filtered.mkv
```

Requires FFmpeg and ffprobe on PATH. This downloads the complete Part, needs space for the input and output together and accepts only mute or ignore rules with at least one mute. Use a new local MKV path on a filesystem with hard links. The current published sheet must match before and after the render. The renderer accepts compatible zero-origin Matroska or MP4 with up to eight channels on the chosen track. Before encoding the extra track, FFmpeg fills timestamp gaps with silence or trims overlaps with a 5 ms correction threshold. Some layouts or streams cannot be remuxed. FFmpeg errors abort publication.

The copy retains the original streams. **Select Filtered (FLAC)** to hear the edited track. It decodes the chosen audio and cannot carry Atmos objects or DTS-HD passthrough. Original tracks and captions remain accessible. No server library is changed by this command.

## Kodi video plugin

```sh
python3 rex_edits.py package
```

Install `plugin.video.rextimed.zip` from ZIP on a Kodi 23 build with [EDLPath](https://github.com/xbmc/xbmc/pull/29550). The plugin requires `xbmc.python` 3.1.2 or newer. Earlier Kodi 23 nightlies can ignore the edit list. Open **Video add-ons → rex timed playback → Play a rex Part with edits**. Enter the server origin, then the three IDs separated by slashes. Choose Leave unchanged, Mute all sound or Skip once for each category. At least one action must match. The plugin checks the revision again and passes a temporary EDL alongside the original HTTP stream. It clears older plugin EDLs on the next launch.

This first resolver requires an isolated, trusted server that already permits local token-free playback. Keep authentication enabled on your normal server. The plugin takes no token and rejects multi-audio Parts because a later track switch could reuse the wrong EDL. It cannot verify the output device, synchronize Plex watch state or guarantee that a Kodi build honors the file.

**TrueHD warning.** Kodi 23 alpha d1c9a259 on Android TV loaded both mutes and performed the skip in a 5.1 test. Its software decoder logged lossless check failures during edited playback. Playing the same file with the same rewind and no edits produced none. [Kodi drops audio packets during a mute](https://github.com/xbmc/xbmc/blob/d1c9a25982/xbmc/cores/VideoPlayer/VideoPlayer.cpp#L1928-L1933). Replaying those packet gaps in FFmpeg produced missing or changed samples immediately after a mute. Use the filtered FLAC track if clean resumption matters. [TrueHD passthrough](https://github.com/xbmc/xbmc/issues/27405) and receiver lock still need a hardware test.

## Verification

Run `python3 test_edits.py` for imports, rules, caption handling, overlap checks and a simulated Kodi resolver. Run `python3 test_audio.py` with FFmpeg alone for the maximum edit count and timestamp gaps. Run `python3 test_playback.py` with `REX_CHECKOUT` pointing at the server checkout, `REX_SERVER` at its matching Linux executable and both FFmpeg tools on PATH. The test uses disposable local servers. It replays the opening frame timestamps captured from [Kodi Wiki samples 12 and 14](https://kodi.wiki/view/Samples) against generated tones. The fixtures contain timing data only. It checks generated clips, packet hashes, decoded samples, stale edits and packaging.
