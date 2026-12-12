# Posters for rex

Use the local rex-addons settings page to change the poster everyone sees in Plex.
It works across sources, including titles already in the library. You need the
rex-addons **host** at version 0.13.0 or later. Refreshing an addon repository
alone won't update the host.

## Enable the editor

1. Set two environment variables on the rex-addons process. Give `REX_ADDONS_TOKEN`
   a private management password, keeping your existing one if you have one. Set
   `REX_POSTERS_TOKEN` to the **server owner's** Plex token from the `token` field
   of rex's `claim_state.json`. This is a separate credential from `REX_FEED_TOKEN`.
   A shared viewer cannot change posters. Keep the owner token private.
2. Choose an optional image provider below. Start rex-addons with its usual
   `--rex` and `--data` settings. Keep the data directory between restarts.
3. Open [Posters](http://127.0.0.1:32410/posters) on that machine. On a remote
   host, use `ssh -L 32410:127.0.0.1:32410 <host>` first. Enter the **management
   password** if asked. The editor uses the settings page's saved login if present.
   A password entered directly on the Posters page lasts until you leave the page.

In the [Docker Compose example](../README.md#in-docker-on-linux), pass the variables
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

Generation sends the provider your style, the title and available year, genre and
synopsis. **Use base artwork as a reference** also sends the underlying image,
including any upload you selected. Generation can incur charges, even for
previews. Uploads and badges work with both provider variables unset.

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

## Apply a style to several titles

Choose a library, collection or show's seasons. Search filters the selection
across all pages. Open **Apply a style to this selection** and choose an action.

- **Refresh badges** reuses each managed poster's clean base and saved layout.
  It reads current metadata without asking the AI provider again.
- **Add badges** uses existing artwork with the current layout.
- **Generate missing artwork** only fills empty poster slots.
- **Generate a matching set** uses one style for every eligible title.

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
management bearer token. Only this machine can use them.

| Route | Request |
|---|---|
| `browse` | `{}` lists libraries and the configured AI provider. Pass a string `section` ID with optional `collections: true`, or a `collection` or `show` ID. Pass `next` back as `start` until null. |
| `item` | A string `id` returns the metadata, base64 `current`, `base`, `original`, saved `layout`, protection state and `revision`. |
| `generate` | `id`, `style`, optional numeric `variant` and base64 `reference`. Returns a base64 `image` and `cached`. Leaves rex unchanged. |
| `apply` | `id`, `expected` revision, base64 clean `base` and finished `image`, optional `layout`. Only send `replace: true` after confirming a protected replacement. |
| `restore` | `id` and `expected` revision of a managed poster. A stale revision returns HTTP 409. |

For a disposable integration test, run `REX_BIN=/path/to/rex REX_ADDONS_BIN=/path/to/rex-addons python3 tests/e2e-posters.py`
with FFmpeg installed. It starts isolated processes on ports 32981 and 32982
(overridable with `REX_PORT` and `HOST_PORT`) and a local image API fixture.
