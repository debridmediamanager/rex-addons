// Channels: live TV channels made from rex's own library.
//
// The addon reads the library (`library`, rex's GET /rex/feed/{source}/library), decides what
// airs when on each channel, and pushes each channel to rex as a live channel whose guide names
// the rows it plays (rex's docs/feed-api.md, "Channels from the library"). rex plays it: a tune
// starts the programme on air at the moment it is on. Nothing here reads a file.
//
// A schedule, once in the guide, stays: each sync keeps what it planned before (in storage) and
// plans on to 48 hours ahead. A channel whose definition changed is planned again from the
// programme after the one on air; a programme whose row is gone, from that programme on.

const AHEAD = 48 * 3600;
const BEHIND = 3 * 3600;
// A programme shorter than this is no programme (a trailer, a bumper): it is filler.
const SHORTEST = 5 * 60;
const ADULT = new Set(["R", "NC-17", "TV-MA", "X", "XXX", "18", "R18", "TV-18"]);
const KIDS = new Set(["G", "TV-Y", "TV-Y7", "TV-Y7-FV", "TV-G", "U", "0", "6"]);
const EARLY_MORNING = 6;
const STATE = "schedule:";

// ---- the library ------------------------------------------------------------------------

async function readLibrary() {
  const films = [];
  const shows = [];
  const clips = [];
  for (const section of await library.sections()) {
    let after;
    do {
      const page = await library.items(section.id, after);
      for (const item of page.items || []) {
        const base = {
          key: String(item.ratingKey), title: item.title || "", year: item.year, summary: item.summary || "",
          genres: item.genres || [], collections: item.collections || [], rating: item.contentRating || "",
          library: section.title || "", seconds: Math.floor((item.durationMs || 0) / 1000),
        };
        if (item.type === "movie" && base.seconds > 0) {
          (base.seconds >= SHORTEST ? films : clips).push(base);
        } else if (item.type === "show") {
          const episodes = (item.episodes || [])
            .map((episode) => ({
              key: String(episode.ratingKey), title: episode.title || "", season: episode.season || 0, episode: episode.episode || 0,
              summary: episode.summary || "", rating: episode.contentRating || base.rating,
              seconds: Math.floor((episode.durationMs || 0) / 1000),
            }))
            .filter((episode) => episode.seconds > 0);
          if (episodes.length) shows.push({ ...base, episodes });
        }
      }
      after = page.next;
    } while (after);
  }
  return { films, shows, clips };
}

// ---- channel definitions ----------------------------------------------------------------

const list = (text) => text.split(",").map((part) => part.trim()).filter(Boolean);
const lower = (names) => names.map((name) => name.toLowerCase());

/** One line of "My channels": `20 Cartoons: genres=Animation; order=block 2`. */
function parseLine(line, defaults) {
  const match = /^\s*([0-9][0-9A-Za-z._-]*)\s+([^:]+):(.*)$/.exec(line);
  if (!match) throw new Error(`"${line}": start with a number and a name, then a colon`);
  const channel = { number: match[1], title: match[2].trim(), ...defaults, own: true };
  for (const part of match[3].split(";").map((part) => part.trim()).filter(Boolean)) {
    const at = part.indexOf("=");
    if (at < 1) throw new Error(`"${line}": "${part}" is not key=value`);
    const key = part.slice(0, at).trim().toLowerCase();
    const value = part.slice(at + 1).trim();
    switch (key) {
      case "library": case "libraries": channel.libraries = lower(list(value)); break;
      case "genres": case "genre": channel.genres = lower(list(value)); break;
      case "shows": case "show": channel.shows = lower(list(value)); break;
      case "movies": case "films": channel.movies = lower(list(value)); break;
      case "collections": case "collection": channel.collections = lower(list(value)); break;
      case "ratings": case "rating": channel.ratings = list(value).map((rating) => rating.toUpperCase()); break;
      case "years": {
        const years = /^(\d{4})\s*(?:-\s*(\d{4}))?$/.exec(value);
        if (!years) throw new Error(`"${line}": years is a year or a range, such as 1980-1989`);
        channel.years = [Number(years[1]), Number(years[2] || years[1])];
        break;
      }
      case "order": {
        const order = /^(shuffle|cycle|block)(?:\s+(\d+))?$/i.exec(value);
        if (!order) throw new Error(`"${line}": order is shuffle, cycle or block N`);
        channel.order = order[1].toLowerCase();
        channel.block = Math.max(1, Number(order[2] || 3));
        break;
      }
      case "slot": channel.slot = Math.max(0, Number(value) || 0); break;
      case "filler": channel.filler = value; break;
      case "late": channel.late = value; break;
      case "daily": channel.daily = list(value).map((entry) => {
        const daily = /^(\d{1,2}):(\d{2})\s+(.+)$/.exec(entry);
        if (!daily) throw new Error(`"${line}": daily is a time and a show, such as 20:00 Firefly`);
        return { minute: Number(daily[1]) * 60 + Number(daily[2]), show: daily[3].trim().toLowerCase() };
      }); break;
      default: throw new Error(`"${line}": no key "${key}"`);
    }
  }
  return channel;
}

/** The titles a channel may play: films, and shows with their episodes. */
function poolOf(channel, lib) {
  const any = (wanted, names) => !wanted || lower(names).some((name) => wanted.includes(name));
  const fits = (title) =>
    (!channel.libraries || channel.libraries.includes(title.library.toLowerCase())) &&
    any(channel.genres, title.genres) && any(channel.collections, title.collections) &&
    (!channel.ratings || channel.ratings.includes(title.rating.toUpperCase())) &&
    (!channel.years || (title.year >= channel.years[0] && title.year <= channel.years[1]));
  const named = channel.shows || channel.movies;
  const films = lib.films.filter((film) => named ? (channel.movies || []).includes(film.title.toLowerCase()) && fits(film) : fits(film));
  const shows = lib.shows.filter((show) => named ? (channel.shows || []).includes(show.title.toLowerCase()) && fits(show) : fits(show));
  return { films, shows };
}

/** Channels by genre, the biggest first, and Kids. */
function autoChannels(lib, count, defaults) {
  const tally = (titles, suffix, kind) => {
    const counts = new Map();
    for (const title of titles) for (const genre of title.genres) counts.set(genre, (counts.get(genre) || 0) + 1);
    return [...counts].filter(([, n]) => n >= (kind === "movie" ? 5 : 2))
      .map(([genre, n]) => ({ title: `${genre} ${suffix}`, genres: [genre.toLowerCase()], weight: kind === "movie" ? n : n * 4, kind }));
  };
  const found = [...tally(lib.films, "Movies", "movie"), ...tally(lib.shows, "Shows", "show")]
    .sort((a, b) => b.weight - a.weight || a.title.localeCompare(b.title));
  const kids = [...lib.films, ...lib.shows].filter((title) => KIDS.has(title.rating.toUpperCase())).length;
  const made = [];
  if (kids >= 3) made.push({ title: "Kids", ratings: [...KIDS], order: "block", block: 2 });
  for (const pick of found) {
    if (made.length >= count) break;
    made.push({ title: pick.title, genres: pick.genres, only: pick.kind, ...(pick.kind === "movie" ? { order: "shuffle" } : { order: "block", block: 2 }) });
  }
  return made.slice(0, count).map((channel) => ({ ...defaults, ...channel, own: false }));
}

// ---- time ---------------------------------------------------------------------------------

function offsetSeconds(config) {
  const text = String(config.utc_offset || "").trim();
  if (!text) return -new Date().getTimezoneOffset() * 60;
  const match = /^([+-]?)(\d{1,2})(?::?(\d{2}))?$/.exec(text);
  if (!match) throw new Error(`Time zone: "${text}" is not hours from UTC, such as +1 or -5`);
  const seconds = Number(match[2]) * 3600 + Number(match[3] || 0) * 60;
  return match[1] === "-" ? -seconds : seconds;
}

/** Minutes past local midnight of an epoch second. */
const minuteOfDay = (at, offset) => Math.floor((((at + offset) % 86400) + 86400) % 86400 / 60);

function lateWindow(text) {
  if (!text) return null;
  const match = /^(\d{1,2}):(\d{2})$/.exec(String(text).trim());
  if (!match) throw new Error(`"${text}" is not a time such as 21:00`);
  return Number(match[1]) * 60 + Number(match[2]);
}

/** Whether an adult title may air at `at`: from the late hour to 06:00. */
function adultAllowed(at, late, offset) {
  if (late === null) return true;
  const minute = minuteOfDay(at, offset);
  return late <= EARLY_MORNING * 60 ? minute >= late && minute < EARLY_MORNING * 60 : minute >= late || minute < EARLY_MORNING * 60;
}

// ---- choosing what airs -------------------------------------------------------------------

/** A seeded generator, so one sync's choices are the next one's too. */
function random(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function seedOf(text) {
  let hash = 2166136261;
  for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 16777619);
  return hash >>> 0;
}

/** A programme of a film or an episode. */
function programme(title, episode, show) {
  if (episode) {
    return { key: episode.key, seconds: episode.seconds, rating: episode.rating, entry: {
      title: episode.title || `Episode ${episode.episode}`, type: "episode", show: show.title, season: episode.season,
      episode: episode.episode, summary: episode.summary, categories: show.genres } };
  }
  return { key: title.key, seconds: title.seconds, rating: title.rating, entry: {
    title: title.title, type: "movie", summary: title.summary, categories: title.genres } };
}

/** The next episode of a show, in order, from where the channel left it. */
function nextEpisode(show, state) {
  const at = (state.cursor[show.key] || 0) % show.episodes.length;
  state.cursor[show.key] = at + 1;
  return show.episodes[at];
}

/** What a channel plays next, by its order. `state` carries on from sync to sync. */
function choose(channel, pool, state, next) {
  const titles = [...pool.films.map((film) => ({ film })), ...pool.shows.map((show) => ({ show }))];
  if (!titles.length) return null;
  if (state.block && state.block.left > 0) {
    const show = pool.shows.find((show) => show.key === state.block.show);
    if (show) {
      state.block.left -= 1;
      return programme(null, nextEpisode(show, state), show);
    }
  }
  let pick;
  if (channel.order === "cycle") {
    pick = titles[(state.turn || 0) % titles.length];
    state.turn = (state.turn || 0) + 1;
  } else {
    // Not the title just played, where there is another.
    for (let tries = 0; tries < 8; tries++) {
      pick = titles[Math.floor(next() * titles.length)];
      const key = pick.film ? pick.film.key : pick.show.key;
      if (titles.length < 2 || !state.recent.includes(key)) break;
    }
  }
  const key = pick.film ? pick.film.key : pick.show.key;
  state.recent = [key, ...state.recent].slice(0, Math.min(5, titles.length - 1));
  if (pick.film) return programme(pick.film);
  const show = pick.show;
  if (channel.order === "shuffle") {
    return programme(null, show.episodes[Math.floor(next() * show.episodes.length)], show);
  }
  if (channel.order === "block") state.block = { show: show.key, left: channel.block - 1 };
  return programme(null, nextEpisode(show, state), show);
}

/** Clips from the filler pool that fill `seconds`, the last cut to fit. */
function fill(seconds, clips, next) {
  const play = [];
  let left = seconds;
  for (let guard = 0; left >= 1 && clips.length && guard < 200; guard++) {
    let clip;
    for (let tries = 0; tries < 12; tries++) {
      clip = clips[Math.floor(next() * clips.length)];
      if (clip.seconds <= left) break;
    }
    const length = Math.min(clip.seconds, left);
    play.push(length < clip.seconds ? { item: clip.key, duration: length } : { item: clip.key });
    left -= length;
  }
  return play;
}

/** The channel's next daily slot at or after `at`, with its show. */
function nextDaily(channel, pool, at, offset) {
  let best = null;
  for (const daily of channel.daily || []) {
    const show = pool.dailyShows.find((show) => show.title.toLowerCase() === daily.show);
    if (!show) continue;
    const midnight = at - minuteOfDay(at, offset) * 60 - ((at + offset) % 60 + 60) % 60;
    let when = midnight + daily.minute * 60;
    if (when < at) when += 86400;
    if (!best || when < best.when) best = { when, show };
  }
  return best;
}

/** Plans the channel from `state.end` to `until`, appending to `state.guide`. */
function plan(channel, pool, clips, state, until, offset) {
  const next = random(seedOf(`${channel.number}:${state.end}:${state.draws || 0}`));
  const late = lateWindow(channel.late);
  const slot = (channel.slot || 0) * 60;
  let guard = 0;
  while (state.end < until && guard++ < 5000) {
    // Where the order stood before the next programme, to go back to if it is planned again.
    if (!state.mark) state.mark = markOf(state);
    state.draws = (state.draws || 0) + 1;
    const at = state.end;
    const daily = nextDaily(channel, pool, at, offset);
    let chosen;
    if (daily && daily.when <= at) {
      chosen = programme(null, nextEpisode(daily.show, state), daily.show);
    } else {
      let longest = null;
      for (let tries = 0; tries < 20; tries++) {
        const candidate = choose(channel, pool, state, next);
        if (!candidate) break;
        if (ADULT.has(candidate.rating.toUpperCase()) && !adultAllowed(at, late, offset)) continue;
        // A programme that would run into a daily slot is passed over for one that fits; if none
        // does, one is cut to end on the slot, as a broadcast is for a fixed time.
        if (daily && at + candidate.seconds > daily.when) {
          longest = longest || candidate;
          continue;
        }
        chosen = candidate;
        break;
      }
      if (!chosen && longest && daily.when - at >= SHORTEST) {
        chosen = { ...longest, seconds: daily.when - at, cut: true };
      }
    }
    if (!chosen) {
      // Nothing fits before the next daily slot, or nothing may air now: the time to then, or
      // half an hour, is filler (or black, with none).
      const gap = daily && daily.when > at ? daily.when - at : 1800;
      const play = fill(gap, clips, next);
      if (play.length) {
        state.guide.push({ start: at, end: at + gap, title: daily ? `Coming up: ${daily.show.title}` : channel.title, type: "movie", play,
                           _undo: undoOf(state) });
      }
      state.end = at + gap;
      continue;
    }
    let end = at + chosen.seconds;
    const play = [chosen.cut ? { item: chosen.key, duration: chosen.seconds } : { item: chosen.key }];
    if (slot && clips.length) {
      let slotEnd = Math.ceil(end / slot) * slot;
      if (daily && slotEnd > daily.when && daily.when >= end) slotEnd = daily.when;
      play.push(...fill(slotEnd - end, clips, next));
      end = slotEnd;
    }
    const { entry } = chosen;
    const kept = { start: at, end, ...entry };
    if (!kept.summary) delete kept.summary;
    if (!kept.categories || !kept.categories.length) delete kept.categories;
    if (play.length === 1 && !chosen.cut) kept.item = chosen.key; else kept.play = play;
    const firstAiring = !state.aired[chosen.key];
    if (!firstAiring) kept.previously_shown = true;
    state.aired[chosen.key] = 1;
    kept._undo = undoOf(state, firstAiring ? chosen.key : null);
    state.guide.push(kept);
    state.end = end;
  }
}

/** The order's state before a programme: what a replan starts again from. */
function markOf(state) {
  return { turn: state.turn, block: state.block ? { ...state.block } : null, recent: [...state.recent],
           draws: state.draws || 0, cursor: { ...state.cursor } };
}

/** What undoes a programme just planned: the order as it stood before it, and only the episode
 *  places it moved (`null`: none before), so a stored guide stays small. */
function undoOf(state, aired) {
  const { cursor, ...mark } = state.mark;
  const moved = {};
  for (const key of Object.keys(state.cursor)) if (cursor[key] !== state.cursor[key]) moved[key] = key in cursor ? cursor[key] : null;
  state.mark = null;
  return { ...mark, cursor: moved, aired };
}

/** Keeps the first `count` programmes of the guide and puts the order back to where it stood
 *  after the last of them, as if the rest had never been planned. */
function truncate(state, count) {
  const dropped = state.guide.slice(count);
  state.guide = state.guide.slice(0, count);
  state.mark = null;
  if (dropped.length && dropped[0]._undo) {
    const { turn, block, recent, draws } = dropped[0]._undo;
    Object.assign(state, { turn, block, recent, draws });
    // Latest first, so each episode place ends where the first dropped programme found it.
    for (const entry of [...dropped].reverse()) {
      const undo = entry._undo || { cursor: {} };
      for (const [key, at] of Object.entries(undo.cursor)) if (at === null) delete state.cursor[key]; else state.cursor[key] = at;
      if (undo.aired) delete state.aired[undo.aired];
    }
  }
  state.end = state.guide.length ? state.guide[state.guide.length - 1].end : 0;
}

// ---- the sync -----------------------------------------------------------------------------

function keysOf(entry) {
  return entry.play ? entry.play.map((part) => part.item) : [entry.item];
}

export default {
  async items(ctx) {
    const config = ctx.config;
    const offset = offsetSeconds(config);
    lateWindow(config.late);
    const lib = await readLibrary();
    if (!lib.films.length && !lib.shows.length) throw new Error("the library has no films or episodes to make channels from yet");
    const defaults = { order: "shuffle", block: 3, slot: Number(config.slot) || 0, filler: config.filler || "", late: config.late || "" };
    const warnings = [];
    const channels = [];
    for (const line of config.channels || []) {
      try {
        channels.push(parseLine(line, defaults));
      } catch (error) {
        warnings.push(String(error.message || error));
      }
    }
    if (config.auto) {
      const taken = new Set(channels.map((channel) => channel.number));
      let number = 1;
      for (const channel of autoChannels(lib, Math.max(0, Number(config.auto_count) || 0), defaults)) {
        while (taken.has(String(number))) number++;
        channels.push({ ...channel, number: String(number) });
        taken.add(String(number++));
      }
    }
    const now = Math.floor(Date.now() / 1000);
    const known = new Set([...lib.films.map((film) => film.key), ...lib.clips.map((clip) => clip.key),
                           ...lib.shows.flatMap((show) => show.episodes.map((episode) => episode.key))]);
    const items = [];
    const kept = new Set();
    for (const channel of channels) {
      const pool = poolOf(channel, lib);
      if (channel.only === "movie") pool.shows = [];
      if (channel.only === "show") pool.films = [];
      pool.dailyShows = lib.shows;
      if (!pool.films.length && !pool.shows.length && !(channel.daily || []).length) {
        warnings.push(`${channel.number} ${channel.title}: nothing in the library fits it`);
        continue;
      }
      const filler = String(channel.filler || "").toLowerCase();
      const clips = filler ? [...lib.clips, ...lib.films].filter((title) =>
        title.collections.some((name) => name.toLowerCase() === filler) || title.library.toLowerCase() === filler) : [];
      if (filler && !clips.length) warnings.push(`${channel.number} ${channel.title}: no collection or library called ${channel.filler}`);
      const definition = JSON.stringify({ ...channel, title: undefined });
      const stored = storage.get(STATE + channel.number);
      let state = stored && stored.definition === definition ? stored : null;
      if (stored && !state) {
        // Changed: what is on air stays, the rest is planned again.
        state = { ...stored, definition };
        truncate(state, state.guide.filter((entry) => entry.start <= now).length);
      }
      if (!state) state = { definition, guide: [], end: now, cursor: {}, recent: [], aired: {} };
      // A row gone from the library: the guide is planned again from its programme on.
      const gone = state.guide.findIndex((entry) => entry.end > now && keysOf(entry).some((key) => !known.has(key)));
      if (gone >= 0) truncate(state, gone);
      state.guide = state.guide.filter((entry) => entry.end > now - BEHIND);
      if (state.end < now) state.end = now;
      plan(channel, pool, clips, state, now + AHEAD, offset);
      // Only the newest keys of what aired are needed for "previously shown".
      const aired = Object.keys(state.aired);
      if (aired.length > 5000) state.aired = Object.fromEntries(aired.slice(-2500).map((key) => [key, 1]));
      storage.set(STATE + channel.number, state);
      kept.add(STATE + channel.number);
      if (!state.guide.length) continue;
      items.push({
        id: `channel-${channel.number}`,
        path: `channels/${channel.number} ${channel.title.replace(/[\\/]/g, " ")}.m3u8`,
        display: { title: channel.title, summary: `Channel ${channel.number}, made from your library by the Channels addon.` },
        // rex describes a channel from the library itself; this marks it as probed for the host.
        media_info: { format: { format_name: "hls" }, streams: [] },
        channel: { number: channel.number, title: channel.title, guide: state.guide.map(({ _undo, ...entry }) => entry) },
      });
    }
    for (const key of storage.keys(STATE)) if (!kept.has(key)) storage.delete(key);
    if (!items.length) throw new Error(warnings[0] || "no channel has anything to play");
    return { items, warnings };
  },

  open() {
    throw new Error("a channel is played by rex from your library, not opened");
  },
};
