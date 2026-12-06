// @ts-check
/// <reference path="../../types/rex-addons.d.ts" />
// Public domain feature films from the Internet Archive.
//
// The films are archive.org's Feature Films collection, only those it lists as public domain
// (a public domain mark or CC0) and dated before 1978, the last year a US film could lose its
// copyright by being published without a notice or never renewed. Anything sexual or sold as
// exploitation is left out, so the default list is fine for anyone.
//
// The person may also pick films and shows of their own: archive.org links or identifiers, synced
// as well as the most downloaded ones (or alone, with count 0). They chose them, so nothing above is
// asked of them, the adult filter neither: each must only exist, be a movies item, and have a video
// to play.
//
// A pick is a show when archive.org's item is one: several videos numbered as episodes (S01E02,
// 1x02, Episode 12) or dated as broadcasts (1990.01.06, 01.06.96, January 6, 1996), or one video
// whose item title or file name numbers or dates it. This addon reads those numbers off its own
// source's names, as only a source may: rex is told each episode's show, season and number. The
// person can also make any pick a show, and put picks in one show, by writing a show's name before
// the link (`WWF Superstars: <link>`). Episodes with the same show name are one show in rex, so a
// single-episode item joins the show of the same name from another item.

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
const PICK_RULES = 4;
// A pick archive.org failed to answer for is tried again this soon (seconds), not at the next daily sync.
const RETRY_PICKS = 300;
// A show's item is read again this long (seconds) after it was read, so episodes its uploader adds
// arrive: at the daily sync, a little less than a day leaving room for a sync that ran late.
const REREAD_SHOWS = 20 * 3600;
// An item whose metadata is more than an addon may read (16 MB: tens of thousands of files) is
// left out, and only looked at again this long (seconds) after: it is not going to shrink by the
// next sync, and each try reads 16 MB from archive.org.
const RECHECK_TOO_BIG = 7 * 86400;
const TOO_BIG = "archive.org's list of its files is over 16 MB, more than an addon may read";

const VIDEO = /\.(mp4|m4v|mkv|webm|ogv|mpeg|mpg|avi|mov)$/i;

// What the app shows the person, as the sync's warnings, and the log. Each call runs in a fresh
// sandbox, so this holds one sync's.
const warnings = [];
function warn(line) {
  console.warn(line);
  warnings.push(line);
}

// storage holds 16 MB. A few hundred shows' episodes and their probes can fill it, and a full
// storage failed the whole sync: what does not fit is not kept (a probe is then rex-addons' to
// make, a pick read again next sync), said once.
let full = false;
function keep(key, value) {
  try {
    storage.set(key, value);
    return true;
  } catch (error) {
    if (!/storage is limited/.test(error.message)) throw error;
    if (!full) warn(`storage is full (${error.message}): some probes and picks are not kept, and are made again at the next sync`);
    full = true;
    return false;
  }
}

// What the next sync needs (which picks were asked, the episodes' numbers) is kept whatever it
// takes: probes, which rex-addons can make again, give way to it.
function keepSurely(key, value) {
  if (keep(key, value)) return;
  const probes = storage.keys("p:");
  while (probes.length) {
    for (const probe of probes.splice(-200)) storage.delete(probe);
    if (keep(key, value)) return;
  }
  storage.set(key, value);
}

function seconds(length) {
  if (!length) return 0;
  const parts = String(length).split(":").map(Number);
  return parts.reduce((total, part) => total * 60 + part, 0) || 0;
}

const playable = (file) => VIDEO.test(file.name) && !/\.(ia|thumbs)\b/i.test(file.name);

// The video of several that plays: an MP4 (what every Plex app plays as it is), else another
// container, then the tallest, then the largest.
function best(videos) {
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
  return videos.reduce((kept, file) => (kept ? better(kept, file) : file), null);
}

// The file an item plays from as a film: its best video. An item of several videos is a feature
// only when its best one is an hour or more; otherwise it is shorts or episodes under one title, and
// it is left out of the list. A film the person picked plays its best video even then.
function choose(files, picked = false) {
  const videos = files.filter(playable);
  const originals = videos.filter((file) => file.source === "original").length;
  const chosen = best(videos);
  if (!chosen) return { skip: "no video file" };
  if (!picked && (originals > 10 || (originals > 1 && seconds(chosen.length) < 3600))) return { skip: `${originals} videos, not one film` };
  return { file: chosen.name };
}

// ---- Shows: what archive.org's names say an episode is ----

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const MONTH = "(jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)\\.?";
const YEAR = "(1[89]\\d\\d|20\\d\\d)";
// Not inside a word or a number.
const B = "(?<![A-Za-z0-9])";
const A = "(?![A-Za-z0-9])";
// S01E02, s1 e2, S01.E02, S01Ep01, S19 Ep07; also with a letter touching it, as in BonanzaS02e02
// and s01e03TheLoneRangersTriumph, but never a digit.
const SEASON_EPISODE = /(?<!\d)s(\d{1,4})[ .-]?ep?\.? ?(\d{1,4})(?!\d)/i;
// 1x02
const CROSS = new RegExp(`${B}(\\d{1,2})x(\\d{2,3})${A}`);
// Episode 12, Ep. 314, Episode #86, and E330 or E 330 in capitals.
const EPISODE = new RegExp(`${B}(?:episode|ep)\\.?\\s*#?\\s*(\\d{1,4})${A}`, "i");
const E_NUMBER = new RegExp(`${B}E ?(\\d{2,4})${A}`);
// A season alone, as in an item titled WWF Superstars S1: no number, but not the show's name.
const SEASON = new RegExp(`${B}(?:season|s) ?\\d{1,2}${A}`, "gi");
// The word, before an episode's number (Wild Kratts Season 1_S01E01): S alone there is a name's own
// (Blake's 7 S01E01).
const SEASON_WORD = new RegExp(`${B}season ?\\d{1,2}${A}`, "gi");
// Dates: 1990.01.06, 1997-01-06, 2002 01 14; January 5, 1997, SEP. 04, 1995, February 28th 1982;
// 9 January 1987; and 01.06.96, 1-10-87, 1-10-1987, month first unless an item's own dates say
// otherwise: day first (23-10-21), or year first (09.10.30 in a folder 2009).
const YMD = new RegExp(`${B}${YEAR}[ .-](\\d{1,2})[ .-](\\d{1,2})${A}`);
const NAMED_MDY = new RegExp(`${B}${MONTH}\\s*(\\d{1,2})(?:st|nd|rd|th)?,?\\s+${YEAR}${A}`, "i");
const NAMED_DMY = new RegExp(`${B}(\\d{1,2})(?:st|nd|rd|th)?\\s+(?:of\\s+)?${MONTH},?\\s+${YEAR}${A}`, "i");
const AMBIGUOUS = new RegExp(`${B}(\\d{1,2})[.-](\\d{1,2})[.-](\\d{4}|\\d{2})${A}`);
const MONTH_YEAR = new RegExp(`${B}${MONTH}\\s+${YEAR}${A}`, "gi");
const BARE_YEAR = new RegExp(`(?<![A-Za-z0-9(])${YEAR}(?![A-Za-z0-9)])`, "g");
// Words in archive.org's file names that say how a file was made, not what it is.
const JUNK = new RegExp(
  `${B}(?:\\d{3,4}[pi]|\\d{2,3} ?fps|[xh]\\.?26[45]|hevc|avc|hd|sd|vhs|dvd(?:rip)?|rip|restored|remastered|original|inc|incomplete|complete|full(?: shows?)?|k81|web(?:-?dl)?|aac|mp3)${A}`,
  "gi",
);
// A file that is one part of its episode: (1), Part 2, pt. 2, CD 1, disc 2, Part Four.
const PART_WORDS = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
const PART = new RegExp(`(?:\\((\\d)\\)|${B}(?:part|pt|cd|disc)\\.? ?(\\d|${PART_WORDS.join("|")})${A})`, "i");
const partOf = (name) => {
  const match = String(name).match(PART);
  if (!match) return undefined;
  const said = (match[1] ?? match[2]).toLowerCase();
  return /^\d$/.test(said) ? Number(said) : PART_WORDS.indexOf(said) + 1;
};
// A leading index, as in `01. Total Drama Island - Episode 1`: where the file is in its folder, not
// the show's name.
const INDEX = /^\s*\d{1,4}\s*\.(?!\d)/;

const monthOf = (name) => ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].indexOf(name.slice(0, 3).toLowerCase()) + 1;

function dateFrom(year, month, day) {
  year = Number(year);
  if (year < 100) year += year < 30 ? 2000 : 1900;
  month = Number(month);
  day = Number(day);
  if (year < 1880 || year > 2099 || month < 1 || month > 12 || day < 1 || day > 31) return undefined;
  if (new Date(Date.UTC(year, month - 1, day)).getUTCDate() !== day) return undefined;
  return { year, month, day, iso: `${year}-${String(month).padStart(2, "0")}-${String(day).padStart(2, "0")}` };
}

// A date of three numbers, as the order (`mdy`, `dmy` or `ymd`) reads it.
function ordered(match, order) {
  if (order === "ymd") return match[3].length === 2 ? dateFrom(match[1], match[2], match[3]) : undefined;
  return order === "dmy" ? dateFrom(match[3], match[2], match[1]) : dateFrom(match[3], match[1], match[2]);
}

// `true` was day first, as it once was told.
const orderOf = (order) => (order === true ? "dmy" : order || "mdy");

// The first date in a name, and where it is.
function dateIn(text, order) {
  let match;
  if ((match = text.match(YMD))) return { match, date: dateFrom(match[1], match[2], match[3]) };
  if ((match = text.match(NAMED_MDY))) return { match, date: dateFrom(match[3], monthOf(match[1]), match[2]) };
  if ((match = text.match(NAMED_DMY))) return { match, date: dateFrom(match[3], monthOf(match[2]), match[1]) };
  if ((match = text.match(AMBIGUOUS))) return { match, date: ordered(match, orderOf(order)) };
  return undefined;
}

// How an item writes its dates of three numbers: month first unless one of them can only be day
// first, or the year folders they are in (2009/09.10.30) say year first.
function dateOrder(names) {
  const found = names.map((name) => [String(name), String(name).split("/").pop().replace(/_/g, " ").match(AMBIGUOUS)]).filter(([, match]) => match);
  const score = (order) => {
    let valid = 0;
    let inFolder = 0;
    for (const [name, match] of found) {
      const date = ordered(match, order);
      if (!date) continue;
      valid++;
      if (name.split("/").slice(0, -1).some((folder) => folder === String(date.year))) inFolder++;
    }
    return [valid, inFolder];
  };
  const mdy = score("mdy");
  const dmy = score("dmy");
  const ymd = score("ymd");
  // A year folder decides it: only year first puts them in the years they are filed under.
  if (ymd[1] > Math.max(mdy[1], dmy[1]) && ymd[0] >= Math.max(mdy[0], dmy[0])) return "ymd";
  return found.some(([, match]) => Number(match[1]) > 12 && Number(match[2]) <= 12) ? "dmy" : "mdy";
}

const spoken = (date) => `${MONTHS[date.month - 1]} ${date.day}, ${date.year}`;

// A name as a person would write it: separators as spaces (a dot before a number, as in The Big
// .22 Rifle, stays), what says how the file was made and
// brackets left out (but a year in brackets, as in Dragnet (1951)), no dangling punctuation. The
// first word stays whatever it is: Full House is a show.
function tidy(name) {
  const spaced = String(name)
    .replace(/_+|(?<! )\.(?!\d)/g, " ")
    .replace(/[[({][^\])}]*[\])}]/g, (group) => (/^\(\s*(1[89]|20)\d\d\s*\)$/.test(group) ? group.replace(/\s+/g, "") : " "))
    .replace(/\s+/g, " ")
    .trim();
  const at = spaced.indexOf(" ");
  const tidied = (at < 0 ? spaced : spaced.slice(0, at) + spaced.slice(at).replace(JUNK, " "))
    .replace(/\s+/g, " ")
    .replace(/^[\s\-–—:,;#&+.]+|[\s\-–—:,;#&+.]+$/g, "")
    .replace(/\s+(?:and|&)$/i, "")
    .trim();
  return /[A-Za-z]/.test(tidied) ? tidied : "";
}

// What a name says an episode is: its season and number, its air date, and the show and the
// episode's title around them. S01E02 comes first, then a date (a season per year, numbered by
// month and day, so a broadcast keeps its number whatever else is picked), then Episode 12.
function numbering(name, order) {
  const text = String(name).replace(/_/g, " ");
  // The show before a number: its season and a leading index left out (Wild Kratts Season 1_S01E01,
  // 01. Total Drama Island - Episode 1).
  const showIn = (part, season = SEASON_WORD) => tidy(String(part).replace(INDEX, " ").replace(season, " "));
  const cut = (...matches) => {
    let left = text;
    for (const match of matches.filter(Boolean).sort((a, b) => b.index - a.index)) left = `${left.slice(0, match.index)} ${left.slice(match.index + match[0].length)}`;
    return left;
  };
  const se = text.match(SEASON_EPISODE) ?? text.match(CROSS);
  const dated = dateIn(text, order);
  const date = dated?.date;
  const ep = text.match(EPISODE) ?? text.match(E_NUMBER);
  if (se) {
    const before = text.slice(0, se.index);
    return {
      numbered: true,
      season: Number(se[1]),
      episode: Number(se[2]),
      date: date?.iso,
      show: showIn(dated && dated.match.index < se.index ? cut(dated.match).slice(0, se.index) : before),
      title: tidy(text.slice(se.index + se[0].length)) || `Episode ${Number(se[2])}`,
    };
  }
  if (date) {
    const left = cut(dated.match, ep).replace(MONTH_YEAR, " ");
    return { numbered: true, season: date.year, episode: date.month * 100 + date.day, date: date.iso, show: showIn(left, SEASON), title: spoken(date) };
  }
  if (ep) {
    return { numbered: true, season: 1, episode: Number(ep[1]), show: showIn(text.slice(0, ep.index)), title: tidy(text.slice(ep.index + ep[0].length)) || `Episode ${Number(ep[1])}` };
  }
  return { numbered: false, show: tidy(text), title: tidy(text) };
}

// A show's name from an item's title, for files that name none: its season, years and dates left out.
function showOfTitle(title, order) {
  const found = numbering(title, order);
  if (found.numbered && found.show) return found.show;
  return tidy(String(title).replace(MONTH_YEAR, " ").replace(SEASON, " ").replace(BARE_YEAR, " "));
}

// Names that differ only in case, spaces and punctuation are one show.
const showKey = (name) => String(name).toLowerCase().replace(/[^a-z0-9]+/g, "");

const collate = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

// An item's videos as episodes, one per original file (with the renditions archive.org made of
// it, playing the best), in file-name order: each its show's name, its season, number and air date
// as its names say (or unnumbered), its title, and a still. `series` says whether the item is a
// show by itself.
function episodesOf(metadata, identifier, title) {
  const files = metadata.files;
  const byName = new Map(files.map((file) => [file.name, file]));
  const rootOf = (file) => {
    let at = file;
    for (let i = 0; i < 4 && at.source !== "original" && byName.has(at.original); i++) at = byName.get(at.original);
    return at.name;
  };
  const groups = new Map();
  for (const file of files.filter(playable)) {
    const root = rootOf(file);
    groups.set(root, [...(groups.get(root) ?? []), file]);
  }
  const roots = [...groups.keys()].sort(collate);
  const bases = roots.map((root) => root.split("/").pop().replace(/\.[^.]+$/, ""));
  const order = dateOrder([title, ...roots]);
  const single = roots.length === 1;
  const stills = (root) =>
    files
      .filter((file) => file.format === "Thumbnail" && file.original === root)
      .map((file) => file.name)
      .sort(collate);

  const episodes = roots.map((root, i) => {
    const file = best(groups.get(root)).name;
    // One video: the item's title says what it is better than a file name.
    let found = single ? numbering(title, order) : { numbered: false };
    if (!found.numbered) found = numbering(bases[i], order);
    else if (!found.show) found.show = numbering(bases[i], order).show;
    const own = text(first(byName.get(root)?.title));
    const thumbs = stills(root);
    return {
      // Named after the file the uploader gave, which stays: not the MP4 archive.org makes of it,
      // maybe later, so an episode keeps its id, and its watch history, when one is made.
      key: single ? identifier : `${identifier}/${root}`,
      root,
      file,
      numbered: found.numbered,
      season: found.season,
      episode: found.episode,
      date: found.date,
      // The show its name says, if it says one: the item's own show is decided below.
      show: found.numbered ? found.show : "",
      title: (found.numbered ? found.title : "") || (single ? title : own || found.title) || bases[i],
      part: partOf(bases[i]),
      thumb: thumbs[1] ?? thumbs[0],
    };
  });

  // The item's show: the name most of its files give (in the item title's spelling when that is
  // the same name), else its title's. A name only one file of several gives, such as a pay-per-view
  // in a year of weekly shows, goes on the item's show; names two or more give are shows of their own.
  const titled = showOfTitle(title, order);
  const counts = new Map();
  for (const episode of episodes.filter((e) => e.show)) {
    const key = showKey(episode.show);
    const entry = counts.get(key) ?? { count: 0, spellings: new Map() };
    entry.count++;
    entry.spellings.set(episode.show, (entry.spellings.get(episode.show) ?? 0) + 1);
    counts.set(key, entry);
  }
  const ranked = [...counts.entries()].sort((a, b) => b[1].count - a[1].count);
  const spelling = (key, entry) => {
    if (showKey(titled) === key) return titled;
    const inTitle = [...entry.spellings.keys()].find((name) => title.includes(name));
    if (inTitle) return inTitle;
    return [...entry.spellings.entries()].sort((a, b) => b[1] - a[1])[0][0];
  };
  const main = (ranked.length && (single || ranked[0][1].count > 1) ? spelling(...ranked[0]) : titled) || tidy(identifier) || identifier;
  // A numbered file that names no show is on the item's own: the show most files name when that
  // is at least half of the numbered ones, else the item title's (Thomas & Friends' `001. [S01.E01]
  // - Edward and Gordon`, beside 26 files of its spin-off `184. J&P Ep02 - ...`, is Thomas & Friends).
  const numberedCount = episodes.filter((episode) => episode.numbered).length;
  const unnamed = ranked.length && ranked[0][1].count * 2 >= numberedCount ? main : titled || main;
  for (const episode of episodes) {
    const entry = episode.show && counts.get(showKey(episode.show));
    episode.show = entry && (single || entry.count > 1) ? spelling(showKey(episode.show), entry) : episode.show || !episode.numbered ? main : unnamed;
  }
  const numbered = episodes.filter((episode) => episode.numbered).length;
  const series = single ? numbered === 1 && Boolean(episodes[0].show) : numbered >= 2;
  return { episodes, series };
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
  keep(`f:${identifier}`, chosen);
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
// A /download/ link to one file of an item picks that file. A line that starts with a name and a
// colon (`WWF Superstars: <link>`) makes the picks on it episodes of the show of that name. Each
// once, in the order typed; what is neither is refused.
function picksOf(entries) {
  const picks = [];
  const refused = [];
  const texts = (Array.isArray(entries) ? entries : [entries]).filter((entry) => typeof entry === "string");
  for (const line of texts.flatMap((entry) => entry.split(/[\r\n]+/))) {
    // A name before a colon and a space (NWA/WCW Worldwide: ...): never a link's own `https:`,
    // which a space doesn't follow. A name may hold colons of its own (Star Trek: The Original
    // Series: <link>), so it ends at the last one before the first link.
    const linkAt = line.search(/(?:https?:\/\/)?(?:[a-z0-9-]+\.)*archive\.org/i);
    const colon = [...(linkAt < 0 ? line : line.slice(0, linkAt)).matchAll(/\s*:\s+/g)].pop();
    const name = colon ? line.slice(0, colon.index).trim() : "";
    const show = name && !name.startsWith(":") ? name.slice(0, 200) : undefined;
    for (const word of (show ? line.slice(colon.index + colon[0].length) : line).split(/[\s,]+/).filter(Boolean)) {
      const linked = word.match(/^(?:https?:\/\/)?(?:[a-z0-9-]+\.)*archive\.org(?::\d+)?\/(?:(details|download|embed|stream|metadata|serve)\/|\d+\/items\/)([^/?#]+)((?:\/[^/?#]+)*)/i);
      const identifier = decoded(linked ? linked[2] : /^[a-z0-9]/i.test(word) && !word.includes("/") ? word : "");
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(identifier)) {
        refused.push(word);
        continue;
      }
      // A file only from a link that names one to download.
      const file = linked && /^(download|serve|\d)/i.test(linked[1] ?? "0") ? linked[3].split("/").filter(Boolean).map(decoded).join("/") : "";
      const pick = { identifier, ...(file ? { file } : {}), ...(show ? { show } : {}) };
      if (!picks.some((p) => p.identifier === pick.identifier && p.file === pick.file)) picks.push(pick);
    }
  }
  return { picks, refused };
}

function first(value) {
  return Array.isArray(value) ? value[0] : value;
}

// A picked item, from archive.org's metadata of it: what items() needs to list it as a film and
// open() to play it (`key`, its id after `ia-`, and its file), and its videos as episodes, with
// whether it is a show by itself; or why it is left out. Only an item to play is kept, so a pick
// left out is looked at again each sync; a failed fetch throws. A film is read once; a show again
// each day, for the episodes added to it since, each keeping its id.
async function pickOf({ identifier, file: named, show }) {
  const asked = named ? `${identifier}/${named}` : identifier;
  const known = storage.get(`m:${asked}`);
  const now = Math.floor(Date.now() / 1000);
  if (known?.rules === PICK_RULES) {
    const age = now - (known.read ?? 0);
    if (known.skip ? age < RECHECK_TOO_BIG : !((show || known.series) && age >= REREAD_SHOWS)) return known;
  }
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
  const title = text(first(about.title)) || canonical;
  const description = text(about.description);
  let { episodes, series } = episodesOf(metadata, canonical, title);
  // An episode keeps the id it had: one an older version named after archive.org's MP4 of it, or
  // the item's own while it was its only video.
  const had = new Map();
  for (const episode of known?.episodes ?? []) {
    had.set(`r:${rootOf(episode, canonical)}`, episode.key);
    had.set(`f:${episode.file}`, episode.key);
  }
  for (const episode of episodes) episode.key = had.get(`r:${episode.root}`) ?? had.get(`f:${episode.file}`) ?? episode.key;
  // The original's name is in the id; kept apart only where it is not.
  for (const episode of episodes) if (episode.key === `${canonical}/${episode.root}`) delete episode.root;
  // A link to one video of a show is that episode.
  if (own && playable(own)) {
    const linked = episodes.length === 1 ? episodes[0] : episodes.find((episode) => episode.file === own.name) ?? rootEpisode(metadata, episodes, own);
    episodes = linked ? [linked] : [];
  }
  const pick = {
    rules: PICK_RULES,
    read: now,
    key: part ? `${canonical}/${file}` : canonical,
    identifier: canonical,
    file,
    title: title + (part ? `: ${part}` : ""),
    year: String(first(about.year) ?? first(about.date) ?? "").match(/^\d{4}/)?.[0],
    description,
    imdb: first(about.imdb),
    series,
    // A single-episode item is described by its own description; a show's goes on the show.
    episodes: episodes.map((episode) => (episodes.length === 1 && !named ? { ...episode, summary: description || undefined } : episode)),
    show_summary: episodes.length > 1 || named ? description || undefined : undefined,
  };
  // What a show's ids and a failed read rely on: probes give way to it.
  keepSurely(`m:${asked}`, pick);
  if (pick.key !== asked) keep(`m:${pick.key}`, pick);
  return pick;
}

// The original file an episode is of.
const rootOf = (episode, identifier) => episode.root ?? (episode.key.startsWith(`${identifier}/`) ? episode.key.slice(identifier.length + 1) : episode.file);

// The episode a download link to a derivative (an MP4 archive.org made of an AVI) belongs to.
function rootEpisode(metadata, episodes, own) {
  const byName = new Map(metadata.files.map((file) => [file.name, file]));
  let at = own;
  for (let i = 0; i < 4 && at.source !== "original" && byName.has(at.original); i++) at = byName.get(at.original);
  const siblings = new Set(metadata.files.filter((file) => file.name === at.name || file.original === at.name).map((file) => file.name));
  return episodes.find((episode) => siblings.has(episode.file));
}

function link(identifier, file) {
  return `https://archive.org/download/${encodeURIComponent(identifier)}/${file.split("/").map(encodeURIComponent).join("/")}`;
}

// Probing a film reads a little of it from archive.org, a second or two each. Past this budget a
// sync stops probing, and rex-addons probes the rest itself, several at once.
const PROBE_BUDGET_MS = 10 * 60 * 1000;
// A call has 64 MB. 120 shows' 11,737 episodes went past it on 1.3.0 ("QuickJS library created a
// unknown error"), and with their probes kept they still do. So a sync's answer carries at most this
// much of probes (JSON, about 1,500 titles' worth; 8 MB of them went past it), the rest going
// without for rex-addons to probe through open() and remember, and at most MAX_EPISODES episodes:
// 11,737 took about 45 MB at their peak.
const PROBES_IN_ANSWER = 4 << 20;
const MAX_EPISODES = 12000;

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

// Episodes from every pick, each on its show (the name the person gave, else its own), numbered:
// a show's unnumbered files after its numbered ones in Specials (season 0), or as season 1 when
// none is numbered, in the order first picked: `numbers` keeps each one's number by show, so a
// pick moved, taken out or failing renumbers none of the others (it was the order picked each
// sync). Files of one folder of one item on one number that each
// say which part they are (Part 1, (2), Part Three) are parts of that episode; other files on one
// number, such as an alternative ending or the same episode in another folder, are versions of it.
function placed(episodes, numbers = {}) {
  const kept = {};
  const shows = new Map();
  for (const episode of episodes) {
    const key = showKey(episode.show);
    if (!shows.has(key)) shows.set(key, { title: episode.show, poster: `https://archive.org/services/img/${episode.identifier}`, episodes: [] });
    const show = shows.get(key);
    show.summary ??= episode.show_summary;
    show.episodes.push(episode);
  }
  for (const show of shows.values()) {
    const numbered = show.episodes.some((episode) => episode.numbered);
    const key = showKey(show.title);
    const had = numbers[key] ?? {};
    const mine = {};
    let last = Object.values(had).reduce((top, number) => Math.max(top, number), 0);
    for (const episode of show.episodes) {
      episode.show = show.title;
      episode.show_display = { title: show.title, summary: show.summary, poster: show.poster };
      if (episode.numbered) continue;
      mine[episode.key] = had[episode.key] ?? ++last;
      Object.assign(episode, { season: numbered ? 0 : 1, episode: mine[episode.key] });
    }
    if (Object.keys(mine).length) kept[key] = mine;
    const at = new Map();
    const spot = (episode) => `${episode.identifier}\n${episode.file.replace(/[^/]*$/, "")}\n${episode.season}\n${episode.episode}`;
    for (const episode of show.episodes.filter((e) => e.part)) at.set(spot(episode), [...(at.get(spot(episode)) ?? []), episode]);
    for (const same of at.values()) {
      if (same.length < 2) continue;
      same.sort((a, b) => a.part - b.part || collate(a.file, b.file)).forEach((episode, i) => (episode.part = i + 1));
    }
    for (const episode of show.episodes) {
      if (!(episode.part && at.get(spot(episode)).length > 1)) delete episode.part;
    }
  }
  return { episodes, numbers: kept };
}

/** @type {Addon} */
export default {
  async items(ctx) {
    const count = Math.max(0, Math.min(1000, Math.floor(Number(ctx.config.count ?? 100)) || 0));
    const { picks, refused } = picksOf(ctx.config.picks ?? []);
    for (const word of refused) warn(`${word}: not an archive.org link or identifier, left out`);
    if (picks.length > MAX_PICKS) warn(`only the first ${MAX_PICKS} of ${picks.length} films picked are synced`);
    picks.splice(MAX_PICKS);

    const items = [];
    const seen = new Set();
    let probeUntil = Date.now() + PROBE_BUDGET_MS;
    // rex shows a title once it knows what is in it. A file never changes, so each is probed once.
    let probeRoom = PROBES_IN_ANSWER;
    const probed = async (key, identifier, file) => {
      if (probeRoom <= 0) return undefined;
      let probe = storage.get(`p:${key}`);
      if (!probe && Date.now() < probeUntil) {
        try {
          probe = await ffprobe(link(identifier, file));
          keep(`p:${key}`, probe);
        } catch (error) {
          console.warn(`${key}: ${error.message}`);
          // Without ffprobe on this host, none will work: leave them all to rex-addons.
          if (/not available/.test(error.message)) probeUntil = 0;
        }
      }
      if (probe) probeRoom -= JSON.stringify(probe).length;
      if (probeRoom <= 0) console.warn(`probes for ${PROBES_IN_ANSWER >> 20} MB of titles sent: rex-addons probes the rest itself`);
      return probe;
    };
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
      const probe = await probed(key, identifier, file);
      if (probe) item.media_info = probe;
      items.push(item);
    };
    // An episode: on the show its source names, with no ids (archive.org knows none), so rex puts
    // it in a TV library under a show of that name, on its season and number.
    const described = new Set();
    const addEpisode = async (episode) => {
      if (seen.has(episode.key)) return;
      seen.add(episode.key);
      const { identifier, file } = episode;
      const extension = file.split(".").pop().toLowerCase();
      const name = (episode.key === identifier ? identifier : rootOf(episode, identifier)).replace(/\.[^.]+$/, "");
      // The id names the original file, and open() plays the one archive.org made of it; or it is
      // the item's own, kept from when this was its only video, and open() plays this one, not the
      // item's best.
      const plays = episode.key === identifier ? storage.get(`m:${identifier}`)?.file : episode.key.slice(identifier.length + 1);
      if (plays !== file) keepSurely(`e:${episode.key}`, file);
      else if (storage.get(`e:${episode.key}`)) storage.delete(`e:${episode.key}`);
      const item = {
        id: `ia-${episode.key}`,
        path: `internet-archive/${identifier}/${name}.${extension}`,
        kind: "episode",
        season: episode.season,
        episode: episode.episode,
        ...(episode.part ? { part: episode.part } : {}),
        name: episode.show,
        release: `internet-archive/${identifier}`,
        display: {
          title: episode.title,
          summary: episode.summary,
          date: episode.date,
          thumb: episode.thumb ? link(identifier, episode.thumb) : `https://archive.org/services/img/${identifier}`,
          // The show's summary once a sync, on its first episode: an empty field says nothing to
          // rex, and on each of thousands of episodes its summary was most of the answer.
          show: described.has(episode.show) ? { title: episode.show, poster: episode.show_display.poster } : episode.show_display,
        },
      };
      described.add(episode.show);
      const probe = await probed(episode.key, identifier, file);
      if (probe) item.media_info = probe;
      items.push(item);
    };

    // The person's own films and shows first, so they are probed first.
    const kept = new Set();
    // Each pick's titles, by what the person typed.
    const keysOf = new Map();
    const episodes = [];
    const picked = new Set();
    let playing = 0;
    let failed = false;
    for (const asked of picks) {
      const typed = asked.file ? `${asked.identifier}/${asked.file}` : asked.identifier;
      kept.add(typed);
      let pick;
      try {
        pick = await pickOf(asked);
      } catch (error) {
        const before = storage.get(`m:${typed}`);
        if (/over 16 MB/.test(error.message)) {
          // Not tried again each sync: what it brought before stays, until it is looked at again.
          const now = Math.floor(Date.now() / 1000);
          keepSurely(`m:${typed}`, before && !before.skip ? { ...before, rules: PICK_RULES, read: now + RECHECK_TOO_BIG - REREAD_SHOWS } : { rules: PICK_RULES, skip: TOO_BIG, read: now });
          pick = before && !before.skip ? before : { skip: TOO_BIG };
          warn(`${typed}: ${TOO_BIG}, left out; looked at again in ${RECHECK_TOO_BIG / 86400} days`);
          if (pick.skip) continue;
        } else {
          warn(`${typed}: ${error.message}; tried again in ${RETRY_PICKS / 60} minutes`);
          failed = true;
          // What it brought before stays until archive.org answers again: dropped, it would come
          // back as new, and bring back what the person deleted in a Plex app.
          pick = before;
          if (!pick || pick.skip) continue;
        }
      }
      if (pick.skip) {
        warn(pick.skip === TOO_BIG ? `${typed}: ${TOO_BIG}, left out; looked at again in ${RECHECK_TOO_BIG / 86400} days` : `${typed}: ${pick.skip}, left out`);
        continue;
      }
      kept.add(pick.key);
      playing++;
      if ((asked.show || pick.series) && pick.episodes.length) {
        keysOf.set(typed, pick.episodes.map((episode) => episode.key));
        for (const episode of pick.episodes) {
          kept.add(episode.key);
          if (picked.has(episode.key)) continue;
          picked.add(episode.key);
          // Past the cap, not even held: memory would grow with every episode picked.
          if (episodes.length >= MAX_EPISODES) continue;
          episodes.push({ ...episode, identifier: pick.identifier, show: asked.show || episode.show, show_summary: pick.show_summary });
        }
        continue;
      }
      keysOf.set(typed, [pick.key]);
      await add(pick.key, pick.identifier, pick.file, pick);
    }
    const shows = placed(episodes, storage.get("numbers") ?? {});
    if (Object.keys(shows.numbers).length) keepSurely("numbers", shows.numbers);
    else storage.delete("numbers");
    if (picked.size > MAX_EPISODES) {
      warn(`only the first ${MAX_EPISODES} of the ${picked.size} episodes picked are synced: more do not fit in the memory an addon has`);
    }
    for (const episode of shows.episodes) {
      await addEpisode(episode);
    }
    // Done with: the picks' episodes are as large again as the titles made of them.
    const episodeCount = picked.size;
    const showCount = new Set(episodes.map((e) => e.show)).size;
    episodes.length = 0;
    shows.episodes.length = 0;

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
    // Forget films and episodes neither the list nor the picks hold, so storage does not grow
    // forever. (1.3.0 kept a list of them, "listed": as large again as their ids.)
    for (const kind of ["f", "p", "m", "e"]) {
      for (const old of storage.keys(`${kind}:`)) if (!kept.has(old.slice(2))) storage.delete(old);
    }
    storage.delete("listed");
    if (picks.length) console.log(`${playing} of ${picks.length} films picked can be played`);
    if (episodeCount) console.log(`${episodeCount} episodes of ${showCount} shows picked`);
    if (count > 0) console.log(`${listedPlayable} of ${docs.length} films have one playable video`);

    // An empty answer changes nothing in rex, so the films from before would stay: say why instead.
    if (!items.length && count === 0 && !failed) {
      throw new Error(picks.length
        ? "none of your own films can be played, and Most downloaded films to include is 0: see what was left out"
        : "Most downloaded films to include is 0 and there are no films of your own: nothing to show");
    }
    // A film or show picked since the last sync comes back even if it was deleted in a Plex app
    // before: picking it again is asking for it. Nothing else is: not a title that is new because
    // archive.org failed last time, or added an episode, or because its id changed.
    const askedBefore = storage.get("asked");
    // 1.3.0 kept what it brought, not what was asked: a pick with a title brought then was asked.
    const broughtBefore = askedBefore || !storage.get("brought") ? undefined : new Set(storage.get("brought"));
    const wasAsked = (typed, keys) =>
      askedBefore ? askedBefore.includes(typed) : broughtBefore ? [typed, ...keys].some((key) => broughtBefore.has(key)) : false;
    const shown = new Set(items.map((item) => item.id));
    const restore = [];
    for (const [typed, keys] of keysOf) {
      if (!wasAsked(typed, keys)) restore.push(...keys.map((key) => `ia-${key}`).filter((id) => shown.has(id)));
    }
    keepSurely("asked", picks.map((asked) => (asked.file ? `${asked.identifier}/${asked.file}` : asked.identifier)));
    storage.delete("brought");
    const answer = { items, warnings, restore };
    if (failed) answer.sync_again_in = RETRY_PICKS;
    return answer;
  },

  async open(id) {
    const key = id.replace(/^ia-/, "");
    // A file the person picked by its link, or an episode of an item of several: named in the id,
    // which names the original file; it plays the MP4 archive.org made of it, if there is one.
    const at = key.indexOf("/");
    const file = storage.get(`e:${key}`);
    if (file) return { url: link(at > 0 ? key.slice(0, at) : key, file) };
    if (at > 0) return { url: link(key.slice(0, at), key.slice(at + 1)) };
    const pick = storage.get(`m:${key}`);
    if (pick?.file) return { url: link(pick.identifier, pick.file) };
    const chosen = await fileOf(key);
    if (!chosen.file) throw new Error(`${key}: ${chosen.skip}`);
    return { url: link(key, chosen.file) };
  },
};
