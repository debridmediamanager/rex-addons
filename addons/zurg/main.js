// zurg 1.x exposes a sorted HTTP index with one folder per torrent.
// Keep the original escaped path as the playback key across host restarts.
const VIDEO = /\.(?:mkv|mp4|m4v|avi|mov|ts|m2ts|mpg|mpeg|webm|wmv|flv|vob|ogm)$/i;
const EPISODE = /(?:^|[\s._\-[\(])(?:s(\d{1,3})[ ._-]*e(\d{1,4})|(\d{1,2})x(\d{1,3}))(?:(?:[ ._-]*e|-e?)(\d{1,4}))?(?!\d)/i;

function connection(config, path) {
  const host = config.server.trim().replace(/\/+$/, "");
  const headers = {};
  if (config.username || config.password) {
    if (!config.username || !config.password || config.username.includes(":"))
      throw new Error("Enter both the zurg WebDAV username and password");
    const bytes = encodeURIComponent(config.username + ":" + config.password)
      .replace(/%([0-9a-f]{2})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)));
    headers.Authorization = "Basic " + btoa(bytes);
  }
  return {url: (host.includes("://") ? host : "http://" + host) + "/http/" + path, headers};
}

// Only accept direct children in the requested folder. Never follow arbitrary
// links or send the WebDAV login to a URL supplied by a listing.
function segment(raw) {
  const name = decodeURIComponent(raw);
  if (!name || name === "." || name === ".." || /[\/\\\x00-\x1f]/.test(name) || /[?#]/.test(raw))
    throw new Error("Invalid zurg path");
  return name;
}

async function list(config, parent, directories) {
  const {url, headers} = connection(config, parent);
  const response = await fetch(url, {headers});
  if (response.status === 401) throw new Error("Check the zurg WebDAV username and password");
  if (!response.ok) throw new Error("Cannot list zurg folder (HTTP " + response.status + "). Check folder names and server availability.");
  const text = await response.text();
  // v1.0.2 closes the list for files only. A group can also be empty.
  const groupEnd = directories && /(?:<\/li>|<\/style><ol>)\s*$/.test(text);
  if (!text.includes("<ol>") || !(groupEnd || text.trimEnd().endsWith("</ol>")))
    throw new Error("Expected a complete zurg 1.x HTTP listing");
  const children = [];
  for (const [, path] of text.matchAll(/<li><a href="\/http\/([^"]+)">/g)) {
    if (!path.startsWith(parent) || path.endsWith("/") !== directories) continue;
    const tail = path.slice(parent.length, directories ? -1 : undefined);
    if (tail.includes("/")) continue;
    segment(tail);
    children.push(path);
  }
  return children;
}

function clean(s) {
  return s.replace(/[._]+/g, " ").replace(/[{\[](imdb|tmdb|tvdb)[- =:]+\w+[}\]]/gi, "")
    .replace(/(?:^|\s)(?:\d{3,4}p|blu[- ]?ray|web[- ]?(?:dl|rip)|hdtv|remux|x26[45]|hevc)\b.*/i, "")
    .replace(/^[\s\-[\]()]+|[\s\-[\]]+$/g, "").trim();
}

function describe(id) {
  const [, folder, file] = id.split("/").map(segment);
  const stem = file.replace(VIDEO, "");
  const imdb = (folder + " " + stem).match(/\btt\d{7,10}\b/i)?.[0];
  const key = hash("sha256", id);
  const item = {id, release: key, ids: imdb ? {imdb: imdb.toLowerCase()} : undefined};
  const episode = EPISODE.exec(stem);
  if (episode && Number(episode[2] ?? episode[4])) {
    const season = Number(episode[1] ?? episode[3]);
    const number = Number(episode[2] ?? episode[4]);
    const name = clean(stem.slice(0, episode.index)) || clean(folder.split(/\b(?:s\d+|season)\b/i)[0]) || folder;
    const title = clean(stem.slice(episode.index + episode[0].length)) || "Episode " + number;
    return {...item, path: "zurg-shows/" + key + "/" + file, name, kind: "episode",
      season, episode: number, episode_end: Number(episode[5]) > number ? Number(episode[5]) : undefined,
      display: {title, show: {title: name}}};
  }
  const label = clean(stem);
  const year = [...label.matchAll(/[ (\[]((?:19|20)\d{2})(?=[)\]\s]|$)/g)].pop();
  const title = (year ? label.slice(0, year.index).trim() : label) || stem;
  return {...item, path: "zurg-movies/" + key + "/" + file, name: title, kind: "movie",
    display: {title, date: year?.[1]}};
}

export default {
  async items({config, cursor}) {
    let folders = cursor;
    if (!folders) {
      const unique = new Map();
      for (const name of config.folders?.length ? config.folders : ["__all__"]) {
        const parent = encodeURIComponent(name.trim()) + "/";
        segment(parent.slice(0, -1));
        for (const path of await list(config, parent, true)) {
          const torrent = path.slice(parent.length);
          if (!unique.has(torrent)) unique.set(torrent, path);
        }
      }
      folders = [...unique.values()];
    }
    const items = [];
    let scanned = 0;
    while (scanned < folders.length && scanned < 100 && items.length < 500) {
      for (const path of await list(config, folders[scanned++], false)) {
        if (VIDEO.test(path)) items.push(describe(path));
      }
    }
    return {items, next: scanned < folders.length ? folders.slice(scanned) : null};
  },

  open(id, {config}) {
    const parts = id.split("/");
    if (parts.length !== 3 || !VIDEO.test(id)) throw new Error("Invalid zurg video");
    parts.forEach(segment);
    // Headers select the host's byte relay. Even without Basic auth, keep
    // Docker-only names (and zurg itself) out of redirects sent to rex.
    const stream = connection(config, id);
    stream.headers.Accept = "video/*, application/octet-stream, */*;q=0.1";
    return stream;
  },
};
