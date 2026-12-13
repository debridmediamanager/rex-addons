# Posters for rex

Change the artwork everyone sees in Plex, regardless of which source supplied a
title. Upload artwork, add badges or use an optional AI provider. [Compare the
styles in Plex](#poster-styles-in-plex).

## Install Posters

Use **rex-addons 0.14.0 or later** on a computer. If you used the built-in editor
in 0.13, upgrade the host and install this addon once. Keep the same `--rex`
address, `--data` directory and environment variables to reuse your backups,
layouts and cached artwork. The editor still opens at `/posters`.

1. Set two environment variables on the rex-addons process. Give `REX_ADDONS_TOKEN`
   a private management password, keeping your existing one if you have one. Set
   `REX_POSTERS_TOKEN` to the **server owner's** Plex token from the `token` field
   of rex's `claim_state.json`. This is a separate credential from `REX_FEED_TOKEN`.
   A shared viewer cannot change posters. Keep the owner token private.
2. Choose an optional image provider below. Start rex-addons with its usual
   `--rex` and `--data` settings. Keep the data directory between restarts.
3. Open [Settings](http://127.0.0.1:32410/) on that machine. On a remote host,
   run `ssh -L 32410:127.0.0.1:32410 <host>` first. Enter the **management password**
   when prompted. The settings page keeps this password in the browser.
4. Expand **Install an addon**, click **Add or refresh the official repository**,
   then **Install** beside **Posters**. It requests no websites. The host contacts
   rex and your configured image provider.
5. On the Posters card, use **Settings** to choose a default style, include ratings
   or media badges and set a batch limit. **Save**, then **Open editor**.
   Reopen the editor after changing these defaults.

![The Posters editor showing a 480p badge on His Girl Friday before applying it](../../docs/images/posters/editor.webp)

**Disable** blocks new requests. **Remove** deletes the addon and its settings.
Both leave the artwork in Plex and the backups on disk. Reinstall Posters to
restore an original. An update keeps the addon settings.

## Configure an image provider

In the [Docker Compose example](../../README.md#in-docker-on-linux), pass the variables
from your shell under the `rex-addons` service. Keep the provider line you use or omit both.

```yaml
    environment:
      - REX_ADDONS_TOKEN
      - REX_POSTERS_TOKEN
      - REX_POSTERS_SD_URL
      - REX_POSTERS_OPENAI_KEY
```

| Provider | Setting |
|---|---|
| Local Stable Diffusion | Set `REX_POSTERS_SD_URL` to the root of your AUTOMATIC1111-compatible server, such as `http://127.0.0.1:7860`. It must accept `/sdapi/v1/txt2img` and, for references, `/sdapi/v1/img2img`. This takes precedence when both providers are set. |
| OpenAI | Set `REX_POSTERS_OPENAI_KEY` to your own API key. `REX_POSTERS_MODEL` defaults to `gpt-image-1`. Use a model that supports portrait 1024 × 1536 generation and edits with base64 image responses. [Image API guide](https://developers.openai.com/api/docs/guides/image-generation) |

**Create from description** is the default. It sends the provider your style, the
title and available year, genre and synopsis. **Use preview or upload as reference**
also sends the current clean image. **Restyle original poster** sends the original
image and your style instructions. Generation can incur charges, even for previews.
Uploads and badges work with both provider variables unset.

## Restyle an original poster

1. Select the title and choose **Restyle original poster** under **AI illustration**.
   Check the thumbnail. It shows the image that will go to your provider.
2. Select **Anime**, **Classic Disney**, **Disney 3D** or another preset. Add
   optional directions, or choose **Custom prompt** to write the whole style yourself.
   Try the [paper theatre prompt](#poster-styles-in-plex) below.
3. Click **Generate**. The prompt asks the model to keep the subjects, poses and
   composition recognizable. Results vary by model. The editor adds the title and
   badges separately.
4. Use **New variation** for another take from the same original. **Apply poster**
   saves the chosen result. Future restyles keep starting from the original saved
   before the first edit, even after applying a variation.

For a variation of your last preview instead, choose **Use preview or upload as
reference**. If the title has no original, use that option with an upload or
create artwork from the description.

The 23 presets include hand-drawn and 3D animation, manga, claymation, stained
glass, linocut, film noir, cyberpunk, pixel art and retro sci-fi.

## Poster styles in Plex

These Plex Web screenshots show the same movie before and after three edits.
Each starts from the original *Sintel* poster. Only the Anime version has the
**1080p** and **ENG** badges enabled. Click a screenshot to see it full size.

| Original | Anime |
|---|---|
| [![Original Sintel poster on the Plex movie page](../../docs/images/posters/original.webp)](../../docs/images/posters/original.webp) | [![Anime poster with 1080p and ENG badges in Plex](../../docs/images/posters/anime.webp)](../../docs/images/posters/anime.webp) |
| **Classic Disney** | **Custom prompt · Paper theatre** |
| [![Classic Disney preset with watercolor mountains in Plex](../../docs/images/posters/classic-disney.webp)](../../docs/images/posters/classic-disney.webp) | [![Layered blue paper and gold stars on the Sintel poster in Plex](../../docs/images/posters/paper-theatre.webp)](../../docs/images/posters/paper-theatre.webp) |

For the last poster, choose **Restyle original poster** and **Custom prompt**, then enter

> a moonlit paper theatre with layers of midnight blue paper, gold foil stars and warm light spilling through the windows

<details>
<summary>How we made these examples</summary>

We used OpenAI image generation to restyle the [original poster](https://durian.blender.org/news/movie-poster/)
with the editor’s prompts. A local test provider returned each pre-generated image
to rex-addons 0.13.1. We applied each one in the editor and captured the result
in Plex Web 4.162.1 connected to rex 0.7.0. Your provider may draw it differently.

The **Anime** preset uses “Japanese anime film, crisp ink contours, cel shadows,
luminous painted skies”. **Classic Disney** uses “classic Disney fairy-tale
animation, expressive hand-drawn characters, flowing lines, soft watercolor
backgrounds”. The editor inserts the preset or custom prompt in place of `{style}`.

> Restyle the supplied poster as {style}. Keep its composition, subjects, faces, poses, costumes, framing and setting recognizable. Remove lettering, credits, badges and logos. Portrait 2:3. Leave space below for the title.

</details>

*Sintel* artwork © copyright Blender Foundation | [durian.blender.org](https://durian.blender.org/)
([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)). The three restyles are AI adaptations.

## Edit one poster

Pick a movie or show, or choose **Browse seasons** on a show. Search narrows
the title list. Start with the current artwork, choose **Upload** for a JPEG,
PNG or WebP up to 8 MiB, or choose a style and click **Generate**. **New
variation** requests a fresh image. **Generate** reuses an existing image for
the same provider, prompt and reference when available.

The editor crops to a 2:3 frame and draws the title and badges separately.
It uses the ratings and source labels rex supplies. Resolution, dynamic range,
Atmos, languages, subtitles and edition depend on what rex knows about the
available versions. Use **Extra badges** to add your own labels. Avoid running
another overlay tool on the same posters.

**Show current** compares your preview to rex. **Apply poster** uploads the
1000 × 1500 JPEG. A manual selection needs confirmation. If someone changed
the poster while you were editing, load it again. **Saved base** starts over
from the clean image. **Restore original** puts the previous image bytes back
as an upload or clears a previously empty slot. It does not roll back metadata
or delete old uploads from the Plex artwork picker.

To revisit an earlier upload in Plex Web, open the movie, click the pencil and
choose **Poster**. Here the first row shows the original, Anime and Classic Disney.

![Plex Web’s Edit Sintel dialog with the Poster tab selected and three previous uploads](../../docs/images/posters/picker.webp)

## Apply a style to several titles

Choose a library, collection or show's seasons. Search filters the selection
across all pages. Open **Apply a style to this selection** and choose an action.

- **Refresh badges** reuses each managed poster's clean base and saved layout.
  It reads current metadata without asking the AI provider again.
- **Add badges** uses existing artwork with the current layout.
- **Generate missing artwork** only fills empty poster slots, using descriptions.
- **Generate a matching set** uses one style for every eligible title.
  In **Restyle original poster** mode each title uses its own original and titles
  without one are skipped. The preview reference option uses each title’s saved
  base, never a single preview shared across the collection.

Review the count and limit before confirming. Batches skip manual picks and
uploads, and stop on error. The limit defaults to five and allows up to 100
changes or generation attempts. **Stop** finishes the current title. Keep this
tab open. Missing artwork and badge refresh can check again every 30 minutes
until you stop or reach the same cumulative limit. Closing the tab ends
scheduling. An in-flight request may still complete.

The host saves backups and clean bases under `--data` in `posters/`. Back up
that directory with rex. The `.image` files cache AI previews on disk until
removed. Removing those files while rex-addons is stopped leaves the restore
records intact. Protect the directory as private library data.

## Management API

All five routes take JSON by POST under `/api/posters/` with the usual
management bearer token. Only this machine can use them. The optional `addon`
field chooses an installed poster editor and defaults to `posters`. An absent
editor returns 404 and a disabled editor returns 409. An editor alone has no
media feed or scheduled sync.

| Route | Request |
|---|---|
| `browse` | `{}` lists libraries, the configured AI provider and the addon’s `editor` options. Pass a string `section` ID with optional `collections: true`, or a `collection` or `show` ID. Pass `next` back as `start` until null. |
| `item` | A string `id` returns the metadata, base64 `current`, `base`, `original`, saved `layout`, the addon’s `overlay`, protection state and `revision`. |
| `generate` | `id`, `style`, optional numeric `variant` and base64 `reference`. Set `restyle: true` with a reference to preserve composition. Returns a base64 `image` and `cached`. Leaves rex unchanged. |
| `apply` | `id`, `expected` revision, base64 clean `base` and finished `image`, optional `layout`. Only send `replace: true` after confirming a protected replacement. |
| `restore` | `id` and `expected` revision of a managed poster. A stale revision returns HTTP 409. |

For a disposable integration test, run `REX_BIN=/path/to/rex REX_ADDONS_BIN=/path/to/rex-addons python3 tests/e2e-posters.py`
with FFmpeg installed. It starts isolated processes on ports 32981 and 32982
(overridable with `REX_PORT` and `HOST_PORT`) and a local image API fixture.
