// The helper lists files and serves bytes. All placement stays in the addon.
const KEY = /^[a-f0-9]{64}$/;
const EPISODE = /(?:^|[ ._\-[(])(?:s(\d{1,3})[ ._-]*e(\d{1,4})|(\d{1,2})x(\d{1,3}))((?:[ ._-]*e\d{1,4}|-\d{1,3})*)(?!\d)/i;
const SEASON = /^(?:season[ ._-]*|s)(\d{1,3})$|^specials$/i;
const TAG = /[{\[](imdb|tmdb|tvdb)[- =:]+(tt\d+|\d+)[}\]]/gi;

function connection(config, suffix) {
  const address = config.server.trim().replace(/\/+$/, "");
  const base = address.includes("://") ? address : "http://" + address;
  return { url: base + "/v1/" + suffix, headers: { Authorization: "Bearer " + config.token.trim() } };
}

function clean(s) {
  return s.replace(TAG, "").replace(/[._]+/g, " ")
    .replace(/(?:^|\s)(?:\d{3,4}p|blu[- ]?ray|web[- ]?(?:dl|rip)|hdtv|remux|x26[45]|hevc)\b.*/i, "")
    .replace(/^[\s\-[\]()]+|[\s\-[\]]+$/g, "").replace(/\s+/g, " ");
}

function ids(text) {
  const found = {};
  for (const [, provider, value] of text.matchAll(TAG)) {
    const key = provider.toLowerCase();
    if (key === "imdb" ? /^tt\d+$/i.test(value) : /^[1-9]\d*$/.test(value)) found[key] = value.toLowerCase();
  }
  return Object.keys(found).length ? found : undefined;
}

function subtitles(file) {
  // A 1.0 helper omits the field. Only a complete listing may clear tracks.
  if (file.subtitles == null) return;
  return file.subtitles.map(({ id, format, language, forced, hearing_impaired, size }) => {
    if (!KEY.test(id) || !["srt", "ass", "ssa"].includes(format)) {
      throw new Error("Local Files returned an invalid subtitle");
    }
    return { path: ".subtitles/" + file.id + "/" + id + "." + format,
      language, forced, hearing_impaired, size };
  });
}

function describe(file, artwork, warnings) {
  if (!KEY.test(file.id) || typeof file.path !== "string" || !["movies", "shows", "folder"].includes(file.mode)) {
    throw new Error("Local Files returned an invalid file");
  }
  const folders = file.path.split("/");
  const filename = folders.pop();
  const ext = filename.match(/\.([a-z0-9]{2,5})$/i)?.[1];
  if (!ext) throw new Error("Local Files returned a file without a video extension");
  const stem = filename.slice(0, -ext.length - 1);
  const image = key => artwork && KEY.test(key) ? artwork + key : undefined;
  const thumb = image(file.thumb);
  const poster = image(file.poster);
  const id = file.id;
  const episode = file.mode !== "movies" && EPISODE.exec(stem);
  if (!episode) {
    if (file.mode === "shows") {
      warnings.push("Skipped " + filename + ". Include an episode number such as S01E02.");
      return;
    }
    const label = clean(stem);
    // A year can be part of the title, as in Blade Runner 2049 (2017).
    const year = [...label.matchAll(/[ (\[]((?:19|20)\d{2})(?=[)\]\s]|$)/g)].pop();
    const title = (year ? label.slice(0, year.index).trim() : label) || stem;
    return {
      id, path: "local-movies/" + id + "/" + filename, release: id, subtitles: subtitles(file),
      name: title, kind: "movie", ids: ids((folders.pop() ?? "") + " " + stem),
      display: { title, date: year?.[1], thumb: thumb ?? poster },
    };
  }
  const season = Number(episode[1] ?? episode[3]);
  const number = Number(episode[2] ?? episode[4]);
  const last = Number(episode[5].match(/\d+$/)?.[0]);
  if (SEASON.test(folders.at(-1) ?? "")) folders.pop();
  const folder = folders.pop() ?? "";
  const prefix = stem.slice(0, episode.index);
  const show = clean(prefix) || clean(folder);
  if (!show || !number) {
    warnings.push("Skipped " + filename + ". Use Show Name - S01E02 or put the file in a show folder.");
    return;
  }
  const title = clean(stem.slice(episode.index + episode[0].length)) || "Episode " + number;
  return {
    id, path: "local-shows/" + id + "/" + filename, release: id, subtitles: subtitles(file),
    name: show, kind: "episode", ids: ids(folder + " " + prefix),
    season, episode: number, episode_end: last > number ? last : undefined,
    display: { title, thumb, show: { title: show, poster } },
  };
}

export default {
  async items({ config, cursor, artwork_url, host }) {
    const { url, headers } = connection(config, cursor ? "list?cursor=" + encodeURIComponent(cursor) : "list");
    const response = await fetch(url, { headers });
    if (response.status === 401) throw new Error("Check the Local Files access token");
    if (response.status === 503) throw new Error("Local Files could not scan every folder. Check the mounts and the helper log.");
    if (!response.ok) throw new Error("Local Files scan failed (HTTP " + response.status + ")");
    const page = await response.json();
    if (!Array.isArray(page.files) || typeof page.next !== "string") throw new Error("Invalid Local Files listing");
    const warnings = [];
    const [major, minor] = (host ?? "").split(".").map(Number);
    const supportsTracks = major > 0 || minor >= 15;
    if (!supportsTracks && !cursor && page.files.some(file => file.subtitles?.length)) {
      warnings.push("Update rex-addons to 0.15 or later for external subtitles.");
    }
    const items = page.files.map(file => {
      if (!supportsTracks) delete file.subtitles;
      return describe(file, artwork_url, warnings);
    }).filter(Boolean);
    return { items, warnings, next: page.next || null };
  },

  open(id, { config }) {
    const sidecar = /^\.subtitles\/[a-f0-9]{64}\/([a-f0-9]{64})\.(?:srt|ass|ssa)$/.exec(id);
    if (sidecar) return connection(config, "file/" + sidecar[1]);
    if (!KEY.test(id)) throw new Error("Invalid Local Files id");
    return connection(config, "file/" + id);
  },

  artwork(key, { config }) {
    return KEY.test(key) ? connection(config, "file/" + key) : null;
  },
};
