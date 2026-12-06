// @ts-check
/// <reference path="../../types/rex-addons.d.ts" />
// Public domain feature films from the Internet Archive.
//
// The films are archive.org's Feature Films collection, only those it lists as public domain
// (a public domain mark or CC0) and dated before 1978, the last year a US film could lose its
// copyright by being published without a notice or never renewed. Anything sexual or sold as
// exploitation is left out, so the default list is fine for anyone.
//
// The person may also pick films of their own: archive.org links or identifiers, synced as well as
// the most downloaded ones (or alone, with count 0). They chose them, so nothing above is asked of
// them, the adult filter neither: each must only exist, be a movies item, and have a video to play.

const SEARCH = "https://archive.org/advancedsearch.php";
// The most downloaded list leaves out a subject or a title with one of these words.
const ADULT_SUBJECTS = ["sex", "sexploitation", "nudity", "nudist", "erotic", "stripper", "burlesque", "grindhouse", "exploitation"];
const ADULT_TITLES = ["sex", "nude", "nudist", "naked", "erotic"];
const QUERY = [
  "collection:feature_films",
  "mediatype:movies",
  "licenseurl:*publicdomain*",
  "year:[1890 TO 1977]",
  `NOT subject:(${ADULT_SUBJECTS.join(" OR ")})`,
  `NOT title:(${ADULT_TITLES.join(" OR ")})`,
].join(" AND ");
const MAX_PICKS = 1000;
// What a pick is kept as in storage: raised when what decides a pick changes, so each is looked at again.
const PICK_RULES = 2;
// A pick archive.org failed to answer for is tried again this soon (seconds), not at the next daily sync.
const RETRY_PICKS = 300;

const VIDEO = /\.(mp4|m4v|mkv|webm|ogv|mpeg|mpg|avi|mov)$/i;

function seconds(length) {
  if (!length) return 0;
  const parts = String(length).split(":").map(Number);
  return parts.reduce((total, part) => total * 60 + part, 0) || 0;
}

const playable = (file) => VIDEO.test(file.name) && !/\.(ia|thumbs)\b/i.test(file.name);

// The file an item plays from: its best MP4 (what every Plex app plays as it is), else another
// container. An item of several videos is a feature only when its best one is an hour or more;
// otherwise it is shorts or episodes under one title, and it is left out of the list. A film the
// person picked plays its best video even then.
function choose(files, picked = false) {
  const videos = files.filter(playable);
  const originals = videos.filter((file) => file.source === "original").length;
  const rank = (file) => [
    /\.mp4$/i.test(file.name) ? 3 : /\.(mkv|webm|m4v)$/i.test(file.name) ? 2 : /\.ogv$/i.test(file.name) ? 1 : 0,
    Number(file.height) || 0,
    Number(file.size) || 0,
  ];
  const better = (a, b) => {
    const [x, y] = [rank(a), rank(b)];
    for (let i = 0; i < x.length; i++) if (x[i] !== y[i]) return x[i] > y[i] ? a : b;
    return a;
  };
  const best = videos.reduce((kept, file) => (kept ? better(kept, file) : file), null);
  if (!best) return { skip: "no video file" };
  if (!picked && (originals > 10 || (originals > 1 && seconds(best.length) < 3600))) return { skip: `${originals} videos, not one film` };
  return { file: best.name };
}

async function metadataOf(identifier) {
  const response = await fetch(`https://archive.org/metadata/${encodeURIComponent(identifier)}`);
  if (!response.ok) throw new Error(`archive.org answered ${response.status} for ${identifier}`);
  return await response.json();
}

async function fileOf(identifier) {
  const known = storage.get(`f:${identifier}`);
  if (known) return known;
  const metadata = await metadataOf(identifier);
  if (metadata.is_dark || !Array.isArray(metadata.files)) return { skip: "not available" };
  const chosen = choose(metadata.files);
  storage.set(`f:${identifier}`, chosen);
  return chosen;
}

const decoded = (text) => {
  try {
    return decodeURIComponent(text);
  } catch {
    return "";
  }
};

// What the person typed: archive.org links (/details/, /download/, /embed/ and the like, on
// archive.org or one of its servers) or bare identifiers, separated by lines, commas or spaces.
// A /download/ link to one file of an item picks that file. Each once, in the order typed; what is
// neither is refused.
function picksOf(entries) {
  const picks = [];
  const refused = [];
  const texts = (Array.isArray(entries) ? entries : [entries]).filter((entry) => typeof entry === "string");
  for (const word of texts.flatMap((entry) => entry.split(/[\s,]+/)).filter(Boolean)) {
    const linked = word.match(/^(?:https?:\/\/)?(?:[a-z0-9-]+\.)*archive\.org(?::\d+)?\/(?:(details|download|embed|stream|metadata|serve)\/|\d+\/items\/)([^/?#]+)((?:\/[^/?#]+)*)/i);
    const identifier = decoded(linked ? linked[2] : /^[a-z0-9]/i.test(word) && !word.includes("/") ? word : "");
    if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(identifier)) {
      refused.push(word);
      continue;
    }
    // A file only from a link that names one to download.
    const named = linked && /^(download|serve|\d)/i.test(linked[1] ?? "0") ? linked[3].split("/").filter(Boolean).map(decoded).join("/") : "";
    const pick = named ? { identifier, file: named } : { identifier };
    if (!picks.some((p) => p.identifier === pick.identifier && p.file === pick.file)) picks.push(pick);
  }
  return { picks, refused };
}

function first(value) {
  return Array.isArray(value) ? value[0] : value;
}

// A picked film, from archive.org's metadata of it: what items() needs to list it and open() to
// play it (`key`, its id after `ia-`, and its file), or why it is left out. Only a film to play is
// kept, so a pick left out is looked at again each sync; a failed fetch throws.
async function pickOf({ identifier, file: named }) {
  const asked = named ? `${identifier}/${named}` : identifier;
  const known = storage.get(`m:${asked}`);
  if (known?.rules === PICK_RULES) return known;
  const metadata = await metadataOf(identifier);
  const about = metadata.metadata;
  if (metadata.is_dark) return { skip: "archive.org has taken it down" };
  if (!about || !Array.isArray(metadata.files)) return { skip: "archive.org has no item of that identifier" };
  if (about.mediatype !== "movies") return { skip: `it is ${about.mediatype ? `a ${about.mediatype} item` : "no movies item"}, not a film` };
  const canonical = String(about.identifier || identifier);
  const chosen = choose(metadata.files, true);
  if (chosen.skip) return { skip: chosen.skip };
  let file = chosen.file;
  let part;
  // A link to one video of the item plays that one; a link to anything else plays the item's best.
  const own = named && metadata.files.find((entry) => entry.name === named);
  if (named && !own) return { skip: `archive.org's item has no file ${named}` };
  if (own && playable(own) && own.name !== chosen.file) {
    file = own.name;
    part = text(first(own.title)) || file.split("/").pop().replace(/\.[^.]+$/, "");
  }
  const pick = {
    rules: PICK_RULES,
    key: part ? `${canonical}/${file}` : canonical,
    identifier: canonical,
    file,
    title: (text(first(about.title)) || canonical) + (part ? `: ${part}` : ""),
    year: String(first(about.year) ?? first(about.date) ?? "").match(/^\d{4}/)?.[0],
    description: text(about.description),
    imdb: first(about.imdb),
  };
  storage.set(`m:${asked}`, pick);
  if (pick.key !== asked) storage.set(`m:${pick.key}`, pick);
  return pick;
}

function link(identifier, file) {
  return `https://archive.org/download/${encodeURIComponent(identifier)}/${file.split("/").map(encodeURIComponent).join("/")}`;
}

// Probing a film reads a little of it from archive.org, a second or two each. Past this budget a
// sync stops probing, and rex-addons probes the rest itself, several at once.
const PROBE_BUDGET_MS = 10 * 60 * 1000;

function text(html) {
  const plain = String(Array.isArray(html) ? html.join("\n") : html ?? "")
    .replace(/<br\s*\/?>|<\/p>/gi, "\n")
    .replace(/<[^>]+>/g, "")
    .replace(/&nbsp;/g, " ")
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&")
    .replace(/[ \t]+/g, " ")
    .replace(/\n\s*\n+/g, "\n\n")
    .trim();
  return plain.length > 2000 ? `${plain.slice(0, 1997)}...` : plain;
}

/** @type {Addon} */
export default {
  async items(ctx) {
    const count = Math.max(0, Math.min(1000, Math.floor(Number(ctx.config.count ?? 100)) || 0));
    const { picks, refused } = picksOf(ctx.config.picks ?? []);
    // What the app shows the person, as the sync's warnings, and the log.
    const warnings = [];
    const warn = (line) => {
      console.warn(line);
      warnings.push(line);
    };
    for (const word of refused) warn(`${word}: not an archive.org link or identifier, left out`);
    if (picks.length > MAX_PICKS) warn(`only the first ${MAX_PICKS} of ${picks.length} films picked are synced`);
    picks.splice(MAX_PICKS);

    const items = [];
    const seen = new Set();
    let probeUntil = Date.now() + PROBE_BUDGET_MS;
    const add = async (key, identifier, file, about) => {
      if (seen.has(key)) return;
      seen.add(key);
      const title = text(first(about.title)) || key;
      const year = /^\d{4}$/.test(String(about.year ?? "")) ? String(about.year) : undefined;
      const extension = file.split(".").pop().toLowerCase();
      const name = key === identifier ? identifier : `${identifier} - ${file.split("/").pop().replace(/\.[^.]+$/, "")}`;
      const item = {
        id: `ia-${key}`,
        path: `internet-archive/${identifier}/${name}.${extension}`,
        name: year ? `${title} (${year})` : title,
        display: {
          title,
          summary: text(about.description) || undefined,
          date: year,
          thumb: `https://archive.org/services/img/${identifier}`,
        },
      };
      // archive.org names an IMDb title for a few films: Plex then names and pictures them.
      const imdb = String(about.imdb ?? "").match(/tt\d{5,}/);
      if (imdb) Object.assign(item, { kind: "movie", ids: { imdb: imdb[0] } });
      // rex shows a film once it knows what is in it. A file never changes, so each is probed once.
      let probe = storage.get(`p:${key}`);
      if (!probe && Date.now() < probeUntil) {
        try {
          probe = await ffprobe(link(identifier, file));
          storage.set(`p:${key}`, probe);
        } catch (error) {
          console.warn(`${key}: ${error.message}`);
          // Without ffprobe on this host, none will work: leave them all to rex-addons.
          if (/not available/.test(error.message)) probeUntil = 0;
        }
      }
      if (probe) item.media_info = probe;
      items.push(item);
    };

    // The person's own films first, so they are probed first.
    const kept = new Set();
    const brought = [];
    let failed = false;
    for (const asked of picks) {
      const typed = asked.file ? `${asked.identifier}/${asked.file}` : asked.identifier;
      kept.add(typed);
      let pick;
      try {
        pick = await pickOf(asked);
      } catch (error) {
        warn(`${typed}: ${error.message}; tried again in ${RETRY_PICKS / 60} minutes`);
        failed = true;
        continue;
      }
      if (pick.skip) {
        warn(`${typed}: ${pick.skip}, left out`);
        continue;
      }
      kept.add(pick.key);
      brought.push(pick.key);
      await add(pick.key, pick.identifier, pick.file, pick);
    }

    let docs = [];
    if (count > 0) {
      const query = [
        `q=${encodeURIComponent(QUERY)}`,
        ...["identifier", "title", "year", "description", "imdb"].map((field) => `fl[]=${field}`),
        "sort[]=downloads+desc",
        `rows=${count}`,
        "page=1",
        "output=json",
      ].join("&");
      const response = await fetch(`${SEARCH}?${query}`);
      if (!response.ok) throw new Error(`archive.org search answered ${response.status}`);
      docs = (await response.json()).response?.docs;
      if (!Array.isArray(docs)) throw new Error("archive.org search answered no list");
    }
    let listedPlayable = 0;
    for (const doc of docs) {
      const identifier = doc.identifier;
      kept.add(identifier);
      // Picked as well: listed once, as the pick.
      if (seen.has(identifier)) {
        listedPlayable++;
        continue;
      }
      let chosen;
      try {
        chosen = await fileOf(identifier);
      } catch (error) {
        console.warn(`${identifier}: ${error.message}`);
        continue;
      }
      if (chosen.skip) continue;
      listedPlayable++;
      await add(identifier, identifier, chosen.file, doc);
    }
    // Forget films neither the list nor the picks hold, so storage does not grow forever.
    for (const old of storage.get("listed") ?? []) {
      if (!kept.has(old)) ["f", "p", "m"].forEach((kind) => storage.delete(`${kind}:${old}`));
    }
    storage.set("listed", [...kept]);
    if (picks.length) console.log(`${brought.length} of ${picks.length} films picked can be played`);
    if (count > 0) console.log(`${listedPlayable} of ${docs.length} films have one playable video`);

    // An empty answer changes nothing in rex, so the films from before would stay: say why instead.
    if (!items.length && count === 0 && !failed) {
      throw new Error(picks.length
        ? "none of your own films can be played, and Most downloaded films to include is 0: see what was left out"
        : "Most downloaded films to include is 0 and there are no films of your own: nothing to show");
    }
    // A film picked since the last sync comes back even if it was deleted in a Plex app before:
    // picking it again is asking for it.
    const before = new Set(storage.get("brought") ?? []);
    storage.set("brought", brought);
    const answer = { items, warnings, restore: brought.filter((key) => !before.has(key)).map((key) => `ia-${key}`) };
    if (failed) answer.sync_again_in = RETRY_PICKS;
    return answer;
  },

  async open(id) {
    const key = id.replace(/^ia-/, "");
    const pick = storage.get(`m:${key}`);
    if (pick?.file) return { url: link(pick.identifier, pick.file) };
    // A file the person picked by its link, named in the id.
    const at = key.indexOf("/");
    if (at > 0) return { url: link(key.slice(0, at), key.slice(at + 1)) };
    const chosen = await fileOf(key);
    if (!chosen.file) throw new Error(`${key}: ${chosen.skip}`);
    return { url: link(key, chosen.file) };
  },
};
