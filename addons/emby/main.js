// The Emby item id and media source id are independent. Never infer either from a filename.
function connection(config) {
  const base = config.server.trim().replace(/\/+$/, "");
  const scope = hash("sha256", base);
  const headers = { "X-Emby-Token": config.token };
  async function get(path, params) {
    const response = await fetch(base + path + (params ? "?" + new URLSearchParams(params) : ""), { headers });
    if (!response.ok) throw new Error("Emby " + path + " returned " + response.status);
    const data = await response.json();
    if (!Array.isArray(data.Items)) throw new Error("Missing Emby items");
    return data;
  }
  return { base, scope, headers, get };
}

function itemId(value) {
  if (!/^[0-9]+$/.test(String(value))) throw new Error("Expected an Emby item ID");
  return String(value);
}

function providers(item) {
  const ids = {};
  for (const [key, value] of Object.entries(item.ProviderIds || {})) {
    const k = key.toLowerCase();
    if (k === "imdb" ? /^tt\d+$/.test(value) : ["tmdb", "tvdb"].includes(k) && /^[1-9]\d*$/.test(value)) ids[k] = String(value);
  }
  return Object.keys(ids).length ? ids : undefined;
}

export default {
  async items({ config, cursor, artwork_url }) {
    const { get, scope } = connection(config);
    let { libraries, offset } = cursor || { offset: 0 };
    if (!libraries) {
      if (!config.libraries?.length) throw new Error("Select at least one Emby library");
      const folders = (await get("/Library/MediaFolders")).Items;
      libraries = [...new Set(config.libraries.map(name => {
        const matches = folders.filter(f => f.Name === name || String(f.Id) === name);
        if (matches.length !== 1) throw new Error("Select a unique Emby library by title or ID");
        return itemId(matches[0].Id);
      }))];
    }
    const page = await get("/Items", {
      ParentId: libraries[0], Recursive: "true", IncludeItemTypes: "Movie,Episode",
      Fields: "Overview,MediaSources,ProviderIds", StartIndex: offset, Limit: 50, SortBy: "SortName",
    });
    const shows = new Map();
    const series = [...new Set(page.Items.filter(i => i.SeriesId).map(i => itemId(i.SeriesId)))];
    if (series.length) {
      for (const show of (await get("/Items", { Ids: series.join(","), Fields: "Overview,ProviderIds" })).Items) {
        shows.set(itemId(show.Id), show);
      }
    }
    const items = [];
    function poster(i) {
      return artwork_url && i?.ImageTags?.Primary ? artwork_url + scope + "-" + itemId(i.Id) : undefined;
    }
    for (const i of page.Items) {
      if (!i.Name || !["Episode", "Movie"].includes(i.Type)) continue;
      const key = itemId(i.Id);
      const episode = i.Type === "Episode";
      const show = episode ? shows.get(String(i.SeriesId)) : undefined;
      if (episode && (!show || !Number.isInteger(i.ParentIndexNumber) || !(i.IndexNumber > 0))) continue;
      const ids = providers(show || i);
      const folder = episode ? "emby-shows" : "emby-movies";
      const group = episode ? scope + "-" + i.SeriesId : scope;
      const versions = i.MediaSources?.length ? i.MediaSources : [{}];
      for (const media of ids ? versions : versions.slice(0, 1)) {
        const source = String(media.Id || "");
        const ext = /^[a-z0-9]{2,6}$/i.test(media.Container) ? media.Container : "mkv";
        const id = scope + ":" + key + ":" + encodeURIComponent(source);
        items.push({
          id, ids, path: folder + "/" + group + "/" + hash("sha256", id) + "." + ext,
          name: episode ? group : i.Name, kind: episode ? "episode" : "movie",
          season: i.ParentIndexNumber, episode: i.IndexNumber,
          release: versions.length > 1 ? id : episode ? group + ":" + i.ParentIndexNumber : undefined,
          display: {
            title: i.Name, summary: i.Overview, thumb: poster(i), date: i.PremiereDate?.slice(0,10),
            show: show ? { title: show.Name, summary: show.Overview, poster: poster(show) } : undefined,
          },
        });
      }
    }
    offset += page.Items.length;
    const more = page.Items.length && (Number.isFinite(page.TotalRecordCount) ? offset < page.TotalRecordCount : page.Items.length === 50);
    const next = more ? { libraries, offset } : libraries.length > 1 ? { libraries: libraries.slice(1), offset: 0 } : null;
    return { items, next };
  },
  open(id, { config }) {
    const { base, headers, scope } = connection(config);
    const [server, key, source] = id.split(":");
    if (server !== scope) throw new Error("Emby server changed");
    const query = new URLSearchParams({ Static: "true" });
    if (source) query.set("MediaSourceId", decodeURIComponent(source));
    return { url: base + "/Videos/" + itemId(key) + "/stream?" + query, headers };
  },
  artwork(id, { config }) {
    const { base, headers, scope } = connection(config);
    const [server, key] = id.split("-");
    if (server !== scope) return null;
    return { url: base + "/Items/" + itemId(key) + "/Images/Primary?maxWidth=600", headers };
  },
};
