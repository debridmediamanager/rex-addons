//! The HTTP side: the management API (this device only) and the byte paths rex reads.
use std::io::{Cursor, Read};
use std::sync::Arc;

use serde_json::{json, Value as Json};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use crate::app::{self, App};
use crate::net;

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn json_response(status: u16, body: Json) -> Response<Cursor<Vec<u8>>> {
    Response::from_data(serde_json::to_vec(&body).unwrap())
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
}

fn error(status: u16, message: &str) -> Response<Cursor<Vec<u8>>> {
    json_response(status, json!({"error": message}))
}

/// `token`, when given, is what every `/api/` request must carry as `Authorization: Bearer`.
pub fn serve(app: Arc<App>, server: tiny_http::Server, token: Option<String>) {
    let token: Option<Arc<str>> = token.map(Arc::from);
    for request in server.incoming_requests() {
        let (app, token) = (app.clone(), token.clone());
        let spawned = std::thread::Builder::new().stack_size(4 << 20).spawn(move || handle(&app, request, token.as_deref()));
        if let Err(e) = spawned {
            app::warn("host", &format!("cannot start a request thread: {e}"));
        }
    }
}

/// Equal in a time that does not depend on where they first differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A `Host` header naming anything but this host is a web page that got here through DNS
/// rebinding; no header (an HTTP/1.0 client) is this device's own program.
fn host_is_ours(request: &Request, listen: std::net::SocketAddr) -> bool {
    let Some(host) = request.headers().iter().find(|h| h.field.equiv("Host")) else { return true };
    let port = listen.port();
    let host = host.value.as_str().to_ascii_lowercase();
    [format!("127.0.0.1:{port}"), format!("localhost:{port}"), format!("[::1]:{port}"), listen.to_string()].contains(&host)
}

/// A `Host` that is an address or `localhost`, or none: DNS rebinding needs a name of its own.
/// rex reaches the subtitle paths at the address it registered with, on this device or the network.
fn host_is_an_address(request: &Request) -> bool {
    let Some(host) = request.headers().iter().find(|h| h.field.equiv("Host")) else { return true };
    let host = host.value.as_str();
    let name = match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name.parse::<std::net::IpAddr>().is_ok() || name.eq_ignore_ascii_case("localhost")
}

/// A `Host` that is the advertised one, port included: the name the person gave rex for this host.
fn host_is_advertised(request: &Request, app: &App) -> bool {
    let advertised = app.advertise.get().and_then(|url| url.strip_prefix("http://"));
    let host = request.headers().iter().find(|h| h.field.equiv("Host")).map(|h| h.value.as_str());
    advertised.zip(host).is_some_and(|(advertised, host)| advertised.eq_ignore_ascii_case(host))
}

/// A request a web page made (an `<img>`, a fetch): browsers say so in `Origin` or
/// `Sec-Fetch-Site`, which rex never sends; `none` is a person typing the address.
fn from_a_page(request: &Request) -> bool {
    request.headers().iter().any(|h| h.field.equiv("Origin") || (h.field.equiv("Sec-Fetch-Site") && !h.value.as_str().eq_ignore_ascii_case("none")))
}

/// A web page asking the API: anything but the settings page served here, in a browser that
/// says where a request comes from (`Sec-Fetch-Site`, or `Origin` from older ones), is refused,
/// so no website the person visits can drive it. Programs send neither header.
fn from_another_page(request: &Request) -> bool {
    let value = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_ascii_lowercase());
    let site = value("Sec-Fetch-Site");
    if site.as_deref().is_some_and(|site| site != "same-origin" && site != "none") {
        return true;
    }
    match (value("Origin"), value("Host")) {
        (Some(origin), Some(host)) => origin != format!("http://{host}"),
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The settings page: one file, nothing fetched from elsewhere.
const PAGE: &str = include_str!("settings.html");

fn page(request: Request) {
    let html = match request.url().split('?').next() {
        Some("/posters") => include_str!("posters.html"),
        Some("/channels") => include_str!("channels.html"),
        _ => PAGE,
    };
    let response = Response::from_string(html)
        .with_header(header("Content-Type", "text/html; charset=utf-8"))
        .with_header(header("Content-Security-Policy", "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src https: data:; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'"))
        .with_header(header("X-Frame-Options", "DENY"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header("Cache-Control", "no-store"));
    let _ = request.respond(response);
}

fn handle(app: &Arc<App>, mut request: Request, token: Option<&str>) {
    let peer = request.remote_addr().map(|addr| addr.ip());
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or_default().to_string();
    if path.starts_with("/bytes/") || path.starts_with("/subtitles/") {
        // rex reads these; like rex's own feed, only from this device or a private network.
        if !peer.is_some_and(net::is_private) {
            let _ = request.respond(error(403, "only rex on a private network reads bytes and subtitles here"));
            return;
        }
        return match path.strip_prefix("/bytes/") {
            Some(rest) => bytes(app, request, rest),
            // A subtitle path spends the person's quota at a website, or their translation account.
            None if !(host_is_an_address(&request) || host_is_advertised(&request, app)) || from_a_page(&request) => {
                let _ = request.respond(error(403, "only rex reads subtitles here, by an address, never a web page"));
            }
            None => subtitles(app, request, &url),
        };
    }
    let is_page = matches!(path.as_str(), "/" | "/posters" | "/channels") && matches!(request.method(), Method::Get | Method::Head);
    if !is_page && !path.starts_with("/api/") && !path.starts_with("/relay/") {
        let _ = request.respond(error(404, "not found"));
        return;
    }
    // The socket's own peer, never a header: the API answers only this device.
    if !peer.is_some_and(net::is_loopback) {
        let _ = request.respond(error(403, "the management API answers only this device"));
        return;
    }
    if let Some(rest) = url.strip_prefix("/relay/") {
        return relay(app, request, rest);
    }
    if !host_is_ours(&request, app.listen) {
        let _ = request.respond(error(403, "the management API answers only requests addressed to this host"));
        return;
    }
    if is_page {
        return page(request);
    }
    if from_another_page(&request) {
        let _ = request.respond(error(403, "the management API answers no web page but its own settings page"));
        return;
    }
    if let Some(token) = token {
        let given = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str().to_string());
        if !given.and_then(|v| v.strip_prefix("Bearer ").map(str::to_string)).is_some_and(|v| same(v.as_bytes(), token.as_bytes())) {
            let _ = request.respond(error(401, "give the API token as Authorization: Bearer <token>"));
            return;
        }
    }
    let platform = path == "/api/platforms" || path.starts_with("/api/platforms/");
    if platform && token.is_none() {
        let _ = request.respond(error(403, "platform access requires REX_ADDONS_TOKEN"));
        return;
    }
    let posters = path.starts_with("/api/posters/");
    if posters && token.is_none() {
        let _ = request.respond(error(403, "Set REX_ADDONS_TOKEN and REX_POSTERS_TOKEN to enable Posters."));
        return;
    }
    let limit = if posters { 24 << 20 } else { 1 << 20 };
    let mut body = String::new();
    if request.as_reader().take(limit + 1).read_to_string(&mut body).is_err() {
        let _ = request.respond(error(400, "the body is not UTF-8"));
        return;
    }
    if body.len() as u64 > limit {
        let _ = request.respond(error(413, "request too large"));
        return;
    }
    let method = request.method().clone();
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let response = match api(app, &method, &path, query, &body) {
        Ok((status, answer)) => json_response(status, answer),
        Err((status, message)) => error(status, &message),
    };
    let response = if platform { response.with_header(header("Cache-Control", "no-store")) } else { response };
    let _ = request.respond(response);
}

type Answer = Result<(u16, Json), (u16, String)>;

fn parse(body: &str) -> Result<Json, (u16, String)> {
    serde_json::from_str(body).map_err(|e| (400, format!("the body is not JSON: {e}")))
}

fn detail(app: &App, id: &str) -> Answer {
    let mut answer = app.status(id).ok_or((404, "no such addon".to_string()))?;
    let addons = app.addons.lock().unwrap();
    let addon = addons.get(id).ok_or((404, "no such addon".to_string()))?;
    answer["manifest"] = addon.manifest.raw.clone();
    answer["config"] = Json::Object(addon.manifest.masked(&addon.config));
    answer["deleted"] = json!(addon.deleted.len());
    Ok((200, answer))
}

fn api(app: &Arc<App>, method: &Method, path: &str, query: &str, body: &str) -> Answer {
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').skip(2).collect();
    let text = |body: &Json, key: &str| body[key].as_str().map(str::to_string).ok_or((400, format!("give {key}")));
    match (method, parts.as_slice()) {
        (Method::Get, ["platforms"]) => crate::platforms::call("", json!({})),
        (Method::Post, ["platforms", id]) => crate::platforms::call(id, parse(body)?),
        (Method::Post, ["posters", action]) => crate::posters::handle(app, action, parse(body)?).map(|answer| (200, answer)),
        (Method::Get, ["status"]) => Ok((200, json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platforms": std::env::var_os("REX_PLATFORMS_SOCKET").is_some(),
            "rex": {"url": app.rex, "reachable": app.rex_reachable()},
            "addons": app.statuses(),
        }))),
        (Method::Get, ["repos"]) => Ok((200, app.list_repos())),
        (Method::Post, ["repos"]) => app.add_repo(&text(&parse(body)?, "url")?),
        (Method::Delete, ["repos", id]) => {
            app.remove_repo(id).map_err(|e| (404, e))?;
            Ok((200, json!({"removed": true})))
        }
        (Method::Post, ["repos", id, "refresh"]) => app.refresh_repo(id).map(|repo| (200, repo)),
        (Method::Get, ["repos", id, "addons"]) => app.repo_addons_json(id).map(|list| (200, list)).ok_or((404, "no such repository".into())),
        (Method::Post, ["addons"]) => {
            let body = parse(body)?;
            if body.get("url").is_some() && body.get("repo").is_none() {
                return Err((400, "addons install from a repository: add it with POST /api/repos, then send {\"repo\", \"addon\"}".into()));
            }
            let (status, id) = app.install_from_repo(&text(&body, "repo")?, &text(&body, "addon")?)?;
            app.start_sync(&id, false, "install");
            detail(app, &id).map(|(_, answer)| (status, answer))
        }
        (Method::Get, ["addons", id]) => detail(app, id),
        // The channel editor's lists: rex's libraries and titles, read as the addon reads them.
        (Method::Get, ["addons", id, "library"]) => {
            let reads = app.addons.lock().unwrap().get(*id).map(|addon| addon.manifest.library).ok_or((404, "no such addon".to_string()))?;
            if !reads {
                return Err((403, "this addon does not read the library".into()));
            }
            let value = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key).and_then(|v| v.strip_prefix('='))).map(|v| percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned());
            let (section, after) = (value("section"), value("after"));
            app.library(&app::source_name(id), section.as_deref(), after.as_deref()).map(|answer| (200, answer)).map_err(|e| (502, e))
        }
        // The Live TV channels its last full sync gave rex, guides included.
        (Method::Get, ["addons", id, "channels"]) => {
            let addons = app.addons.lock().unwrap();
            let addon = addons.get(*id).ok_or((404, "no such addon".to_string()))?;
            Ok((200, json!({"channels": addon.channels, "last_sync": addon.last_sync, "syncing": addon.syncing})))
        }
        (Method::Get, ["addons", id, "log"]) => {
            if !app.addons.lock().unwrap().contains_key(*id) {
                return Err((404, "no such addon".into()));
            }
            let lines = match query.split('&').find_map(|pair| pair.strip_prefix("lines=")) {
                None => app::LOG_LINES,
                Some(n) => n.parse().map_err(|_| (400, "lines must be a whole number".to_string()))?,
            };
            Ok((200, json!({"lines": app::recent(id, lines)})))
        }
        (Method::Delete, ["addons", id]) => {
            let answer = app.remove(id).map_err(|e| (if e == "no such addon" { 404 } else { 500 }, e))?;
            Ok((200, answer))
        }
        (Method::Put, ["addons", id, "config"]) => {
            let config = app.set_config(id, &parse(body)?).map_err(|e| (if e == "no such addon" { 404 } else { 400 }, e))?;
            Ok((200, json!({"config": config})))
        }
        (Method::Post, ["addons", id, "sync"]) => {
            let force = !body.trim().is_empty() && parse(body)?["force"].as_bool().unwrap_or(false);
            let enabled = {
                let addons = app.addons.lock().unwrap();
                if addons.get(*id).is_some_and(|a| a.editor_only()) {
                    return Err((409, "open the poster editor to make changes".into()));
                }
                addons.get(*id).map(|a| a.enabled)
            };
            match enabled {
                None => Err((404, "no such addon".into())),
                Some(false) => Err((409, "the addon is disabled".into())),
                Some(true) => {
                    app.start_sync(id, force, "manual");
                    Ok((202, json!({"syncing": true})))
                }
            }
        }
        (Method::Post, ["addons", id, "restore"]) => {
            app.restore(id).map_err(|e| (404, e))?;
            detail(app, id)
        }
        (Method::Post, ["addons", id, "sign-in"]) => {
            app.sign_in(id)?;
            detail(app, id)
        }
        (Method::Delete, ["addons", id, "sign-in"]) => {
            app.sign_out(id)?;
            detail(app, id)
        }
        (Method::Post, ["addons", id, "enabled"]) => {
            let enabled = parse(body)?["enabled"].as_bool().ok_or((400, "give enabled: true or false".to_string()))?;
            app.set_enabled(id, enabled).map_err(|e| (404, e))?;
            detail(app, id)
        }
        _ => Err((404, "not found".into())),
    }
}

/// `/bytes/{addon}/{path}`: the item's link from `open()`, as a redirect, or relayed when
/// the link needs headers of its own; or the playlists `open()` wrote, its master at the item's
/// path and the playlists it names under it (`{path}/{name}`). rex's DELETE is a person deleting
/// the item in a Plex app.
fn bytes(app: &Arc<App>, request: Request, rest: &str) {
    let Some((id, encoded)) = rest.split_once('/') else {
        let _ = request.respond(error(404, "no such item"));
        return;
    };
    let decoded: Vec<String> = encoded.split('/').map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()).collect();
    let path = decoded.join("/");
    let sidecar = path.starts_with(".subtitles/");
    if sidecar {
        if !matches!(request.method(), Method::Get | Method::Head) {
            let _ = request.respond(error(405, "GET or HEAD"));
            return;
        }
        if !(host_is_an_address(&request) || host_is_advertised(&request, app)) || from_a_page(&request) {
            let _ = request.respond(error(403, "only rex reads addon subtitles here"));
            return;
        }
    }
    let item = {
        let addons = app.addons.lock().unwrap();
        let addon = addons.get(id).filter(|a| a.enabled);
        let find = |key: &str| addon.and_then(|a| Some((a.paths.get(key)?.clone(), a.manifest.reach(&a.config))));
        // Sidecars use the exact indexed path as their open() and cache key.
        if sidecar {
            find(&path).map(|(_, hosts)| (path, hosts, None))
        } else {
            find(&path).map(|(item, hosts)| (item, hosts, None))
                .or_else(|| find(&decoded[..decoded.len() - 1].join("/")).filter(|_| decoded.len() > 1).map(|(item, hosts)| (item, hosts, decoded.last().cloned())))
        }
    };
    let Some((item, hosts, child)) = item else {
        if let Some(key) = encoded.strip_prefix(".artwork/") {
            return artwork(app, request, id, key);
        }
        let _ = request.respond(error(404, "no such item"));
        return;
    };
    match request.method() {
        Method::Delete if child.is_none() => {
            app.delete_item(id, &item);
            let _ = request.respond(Response::empty(204));
        }
        Method::Get | Method::Head => {
            let opened = match app.open(id, &item) {
                Ok(opened) => opened,
                Err(e) => {
                    app::warn(id, &format!("open({item}): {e}"));
                    let _ = request.respond(error(502, &e));
                    return;
                }
            };
            if let Some(playlists) = &opened.playlists {
                let file = encoded.split('/').next_back().unwrap_or_default();
                let text = match &child {
                    None => Some(playlists.master_under(&format!("{file}/"))),
                    Some(name) => playlists.children.get(name).cloned(),
                };
                let _ = request.respond(match text {
                    Some(text) => Response::from_string(text).with_header(header("Content-Type", "application/vnd.apple.mpegurl")),
                    None => error(404, "no such playlist"),
                });
                return;
            }
            if child.is_some() {
                let _ = request.respond(error(404, "no such item"));
                return;
            }
            if opened.headers.is_empty() {
                let _ = request.respond(Response::empty(302).with_header(header("Location", &opened.url)));
                return;
            }
            if let Err(e) = proxy(request, &hosts, &opened.url, &opened.headers, ProxyKind::Bytes) {
                app.forget_open(id, &item);
                app::warn(id, &format!("{item}: {e}"));
            }
        }
        _ => {
            let _ = request.respond(error(405, "GET, HEAD or DELETE"));
        }
    }
}

fn artwork(app: &Arc<App>, request: Request, id: &str, key: &str) {
    if !matches!(request.method(), Method::Get | Method::Head) {
        let _ = request.respond(error(405, "GET or HEAD"));
        return;
    }
    if !host_is_an_address(&request) || from_a_page(&request) {
        let _ = request.respond(error(403, "only rex reads addon artwork here"));
        return;
    }
    if key.is_empty() || key.len() > 128 || !key.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) {
        let _ = request.respond(error(404, "no such artwork"));
        return;
    }
    match app.artwork(id, key) {
        Ok(Some((opened, hosts))) => {
            let _ = proxy(request, &hosts, &opened.url, &opened.headers, ProxyKind::Artwork);
        }
        Ok(None) => { let _ = request.respond(error(404, "no such artwork")); }
        Err(e) => {
            app::warn(id, &e);
            let _ = request.respond(error(502, "could not open artwork"));
        }
    }
}

/// `/subtitles/{addon}/search?...`, `/subtitles/{addon}/file/{candidate}?...`, `POST
/// /subtitles/{addon}/translate` and `/subtitles/{addon}/translate/{job}`: what rex asks an addon
/// for subtitles, answered as JSON, or a file as its text with its format in `X-Subtitle-Format`.
/// Errors are `{"error"}`.
fn subtitles(app: &Arc<App>, mut request: Request, url: &str) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let rest = path.strip_prefix("/subtitles/").unwrap_or_default();
    let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
    let method = request.method().clone();
    let response = match (method, what) {
        (Method::Get, "search") => app.subtitle_search(id, query).map(|answer| json_response(200, answer)),
        (Method::Get, file) if file.starts_with("file/") => {
            // The id as the addon gave it: an encoded `/` in it is part of it.
            let candidate = percent_encoding::percent_decode_str(&file["file/".len()..]).decode_utf8_lossy().into_owned();
            app.subtitle_file(id, &candidate, query).map(|subtitle| {
                Response::from_string(subtitle.text)
                    .with_header(header("Content-Type", "text/plain; charset=utf-8"))
                    .with_header(header("X-Subtitle-Format", subtitle.format))
            })
        }
        (Method::Post, "translate") => json_body(&mut request).and_then(|body| app.translate(id, &body)).map(|(status, answer)| json_response(status, answer)),
        (Method::Get, job) if job.starts_with("translate/") => app.translation(id, &job["translate/".len()..]).map(|answer| json_response(200, answer)),
        _ => Err((404, "not found".to_string())),
    };
    let _ = request.respond(response.unwrap_or_else(|(status, message)| error(status, &message)));
}

/// A translation's body, JSON only: a web page can't send that to another site without asking it
/// first. With the Host and page checks before it, a page in the person's browser can't spend
/// their translation account, through DNS rebinding or not.
fn json_body(request: &mut Request) -> Result<String, (u16, String)> {
    let json = request.headers().iter().any(|h| h.field.equiv("Content-Type") && h.value.as_str().to_ascii_lowercase().starts_with("application/json"));
    if !json {
        return Err((415, "send the body as Content-Type: application/json".into()));
    }
    let mut body = String::new();
    request.as_reader().take(crate::translations::MAX_REQUEST + 1).read_to_string(&mut body).map_err(|_| (400, "the body is not UTF-8".to_string()))?;
    if body.len() as u64 > crate::translations::MAX_REQUEST {
        return Err((413, format!("a translation is at most {} MB of JSON", crate::translations::MAX_REQUEST >> 20)));
    }
    Ok(body)
}

/// Relays a link with the client's Range, through the addon's sandboxed client. With
/// `playlists` (the relay's own base), an HLS playlist comes back with its URIs pointed
/// through the relay. An error, or an answer of 400 or more, is the caller's to log.
enum ProxyKind<'a> {
    Bytes,
    Playlist(&'a str),
    Artwork,
}

fn proxy(request: Request, hosts: &net::Hosts, url: &str, extra: &[(String, String)], kind: ProxyKind<'_>) -> Result<(), String> {
    let mut headers = extra.to_vec();
    headers.push(("Accept-Encoding".into(), "identity".into()));
    if let Some(range) = request.headers().iter().find(|h| h.field.equiv("Range")) {
        headers.push(("Range".into(), range.value.to_string()));
    }
    let method = if request.method() == &Method::Head { "HEAD" } else { "GET" };
    let (upstream, final_url) = match net::request(&net::sandboxed_agent(hosts), hosts, method, url, &headers, None) {
        Ok(answer) => answer,
        Err(e) => {
            let _ = request.respond(error(502, if matches!(kind, ProxyKind::Artwork) { "could not fetch artwork" } else { &e }));
            return Err(e);
        }
    };
    let status = upstream.status();
    let content_type = upstream.header("Content-Type").unwrap_or_default().to_ascii_lowercase();
    let artwork = matches!(kind, ProxyKind::Artwork);
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    if artwork && (status >= 300 || !matches!(mime, "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/avif")) {
        let _ = request.respond(error(502, "the artwork link did not return an image"));
        return Err("the artwork link did not return an image".into());
    }
    if let ProxyKind::Playlist(base) = kind {
        if status < 300 && (content_type.contains("mpegurl") || final_url.split(['?', '#']).next().unwrap_or("").ends_with(".m3u8")) {
            let mut text = String::new();
            upstream.into_reader().take(4 << 20).read_to_string(&mut text).map_err(|e| e.to_string())?;
            let playlist = url::Url::parse(&final_url).map_err(|e| e.to_string())?;
            let rewritten = crate::probe::rewrite_playlist(&text, &playlist, base);
            let _ = request.respond(Response::from_string(rewritten).with_header(header("Content-Type", "application/vnd.apple.mpegurl")));
            return Ok(());
        }
    }
    let mut copied: Vec<Header> = ["Content-Type", "Content-Range", "Accept-Ranges", "Last-Modified", "ETag"]
        .iter()
        .filter_map(|name| upstream.header(name).map(|value| header(name, value)))
        .collect();
    if artwork {
        copied.push(header("X-Content-Type-Options", "nosniff"));
    }
    let length = upstream.header("Content-Length").and_then(|v| v.parse().ok());
    // With the origin's length, never chunked (tiny_http chunks 32 KB and more by default): FFmpeg
    // 4.4 reads `Transfer-Encoding: chunked` after `Content-Range` as a file of unknown size, then
    // reads past its end, each read a 416, until its probe is killed.
    let response = Response::new(StatusCode(status), copied, upstream.into_reader(), length, None).with_chunked_threshold(usize::MAX);
    let _ = request.respond(response);
    if status >= 400 {
        return Err(format!("the link answered {status}"));
    }
    Ok(())
}

/// `/relay/{token}/{rest}`: what an addon's `ffprobe()` reads, while it runs. `rest` is the
/// link's own file name, a URI relative to it, or `abs/<an absolute URI, percent-encoded>/<name>`.
fn relay(app: &Arc<App>, request: Request, rest: &str) {
    let (token, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let Some(relay) = app.prober.relay(token) else {
        let _ = request.respond(error(404, "no such probe"));
        return;
    };
    let base = format!("http://{}/relay/{token}", net::reachable(app.listen));
    if let Some(text) = relay.playlists.as_ref().and_then(|p| p.relayed(rest, &base)) {
        let _ = request.respond(Response::from_string(text).with_header(header("Content-Type", "application/vnd.apple.mpegurl")));
        return;
    }
    let target = if let Some(absolute) = rest.strip_prefix("abs/") {
        let encoded = absolute.split('/').next().unwrap_or("");
        Some(percent_encoding::percent_decode_str(encoded).decode_utf8_lossy().into_owned())
    } else {
        url::Url::parse(&relay.url).ok().and_then(|link| {
            let own = link.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
            if rest == own || rest == "media" { Some(relay.url.clone()) } else { link.join(rest).ok().map(String::from) }
        })
    };
    let Some(target) = target else {
        let _ = request.respond(error(400, "not a link"));
        return;
    };
    let _ = proxy(request, &relay.hosts, &target, &relay.headers, ProxyKind::Playlist(&base));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, SocketAddr, UdpSocket};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// This machine's address on its network, to reach the host as a peer that is not loopback.
    fn lan_ip() -> Option<IpAddr> {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
    }

    fn start(listen: &str, hosts: Json, source: &str) -> (Arc<App>, SocketAddr) {
        start_with(listen, hosts, source, None)
    }

    fn start_with(listen: &str, hosts: Json, source: &str, token: Option<&str>) -> (Arc<App>, SocketAddr) {
        start_manifest(listen, json!({"id": "demo", "name": "Demo", "version": "1.0.0", "hosts": hosts}), source, token)
    }

    fn start_manifest(listen: &str, manifest: Json, source: &str, token: Option<&str>) -> (Arc<App>, SocketAddr) {
        static N: AtomicUsize = AtomicUsize::new(0);
        let server = tiny_http::Server::http(listen).unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let data = std::env::temp_dir().join(format!("rex-addons-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&data);
        let app = App::new(data, "http://127.0.0.1:9".into(), addr, None, None);
        app.install(&manifest, source, None).unwrap();
        app.addons.lock().unwrap().get_mut(manifest["id"].as_str().unwrap()).unwrap().paths.insert("films/a film.mp4".into(), "a".into());
        let served = app.clone();
        let token = token.map(str::to_string);
        std::thread::spawn(move || serve(served, server, token));
        (app, addr)
    }

    fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new().redirects(0).build()
    }

    fn status(result: Result<ureq::Response, ureq::Error>) -> ureq::Response {
        match result {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn management_api_answers_only_this_device() {
        let (_, addr) = start("0.0.0.0:0", json!([]), "export default { items() { return []; }, open() {} };");
        let port = addr.port();
        let answer: Json = serde_json::from_str(&status(agent().get(&format!("http://127.0.0.1:{port}/api/status")).call()).into_string().unwrap()).unwrap();
        assert_eq!(answer["addons"][0]["id"], "demo");
        assert_eq!(answer["rex"]["reachable"], false);
        let Some(lan) = lan_ip() else {
            eprintln!("SKIP: no network address to come from");
            return;
        };
        // A header saying otherwise changes nothing: the socket's peer decides.
        let refused = status(agent().get(&format!("http://{lan}:{port}/api/status")).set("X-Forwarded-For", "127.0.0.1").call());
        assert_eq!(refused.status(), 403);
        // rex on the home network may still read bytes.
        let bytes = status(agent().get(&format!("http://{lan}:{port}/bytes/demo/nothing")).call());
        assert_eq!(bytes.status(), 404);
    }

    /// rex asks for subtitles at the address it was given: an advertised container name is let in
    /// there, with its port, and opens nothing else.
    #[test]
    fn an_advertised_name_reaches_the_subtitles_and_not_the_api() {
        let (app, addr) = start("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };");
        let port = addr.port();
        let _ = app.advertise.set(format!("http://rex-addons:{port}"));
        let get = |path: &str, host: &str| status(agent().get(&format!("http://127.0.0.1:{port}{path}")).set("Host", host).call()).status();
        let named = format!("rex-addons:{port}");
        assert_ne!(get("/subtitles/demo/search", &named), 403);
        assert_eq!(get("/subtitles/demo/search", &format!("evil.example:{port}")), 403);
        assert_eq!(get("/subtitles/demo/search", "rex-addons:1"), 403);
        assert_eq!(get("/api/status", &named), 403);
        let _ = std::fs::remove_dir_all(&app.data);
    }

    /// The settings page is served at `/` on this device only, framed by nothing, and only it,
    /// of all web pages, may drive the API: another site's page is refused however it asks.
    #[test]
    fn the_settings_page_is_ours_and_no_other_page_drives_the_api() {
        let (app, addr) = start("0.0.0.0:0", json!([]), "export default { items() { return []; }, open() {} };");
        let port = addr.port();
        let page = status(agent().get(&format!("http://127.0.0.1:{port}/")).set("Sec-Fetch-Site", "none").call());
        assert_eq!((page.status(), page.header("Content-Type")), (200, Some("text/html; charset=utf-8")));
        assert_eq!(page.header("X-Frame-Options"), Some("DENY"));
        assert!(page.header("Content-Security-Policy").unwrap().contains("frame-ancestors 'none'"));
        let html = page.into_string().unwrap();
        assert!(html.contains("<title>rex-addons</title>") && html.contains("fetch(`/api/${path}`"), "{html}");
        // A link from another site opens it too; it holds nothing but the page.
        assert_eq!(status(agent().get(&format!("http://127.0.0.1:{port}/")).set("Sec-Fetch-Site", "cross-site").call()).status(), 200);
        // DNS rebinding: a name of its own is refused, the page as the API.
        assert_eq!(status(agent().get(&format!("http://127.0.0.1:{port}/")).set("Host", &format!("evil.example:{port}")).call()).status(), 403);
        assert_eq!(status(agent().post(&format!("http://127.0.0.1:{port}/")).call()).status(), 404);
        assert_eq!(status(agent().get(&format!("http://127.0.0.1:{port}/other")).call()).status(), 404);

        let api = format!("http://127.0.0.1:{port}/api/addons/demo/config");
        let put = |headers: &[(&str, &str)]| {
            let request = headers.iter().fold(agent().put(&api), |request, (name, value)| request.set(name, value));
            status(request.send_string("{}")).status()
        };
        // Programs (no header), a person typing an address, and the page itself.
        assert_eq!(put(&[]), 200);
        assert_eq!(put(&[("Sec-Fetch-Site", "none")]), 200);
        let own = format!("http://127.0.0.1:{port}");
        assert_eq!(put(&[("Sec-Fetch-Site", "same-origin"), ("Origin", &own)]), 200);
        assert_eq!(put(&[("Origin", &own)]), 200, "an older browser, Origin only");
        for headers in [
            vec![("Sec-Fetch-Site", "cross-site")],
            vec![("Sec-Fetch-Site", "same-site")],
            vec![("Origin", "https://evil.example")],
            vec![("Origin", "null")],
            // Another program on this device serving a page on another port.
            vec![("Sec-Fetch-Site", "same-site"), ("Origin", "http://127.0.0.1:8080")],
            vec![("Origin", "http://127.0.0.1:8080")],
        ] {
            assert_eq!(put(&headers), 403, "{headers:?}");
        }
        let refused = status(agent().get(&format!("http://127.0.0.1:{port}/api/status")).set("Sec-Fetch-Site", "cross-site").call());
        assert_eq!(refused.into_string().unwrap(), r#"{"error":"the management API answers no web page but its own settings page"}"#);
        let Some(lan) = lan_ip() else {
            let _ = std::fs::remove_dir_all(&app.data);
            return;
        };
        assert_eq!(status(agent().get(&format!("http://{lan}:{port}/")).call()).status(), 403);
        let _ = std::fs::remove_dir_all(&app.data);
    }

    /// The channel editor's page and its two reads: the library, as an addon that reads it reads
    /// it, and the channels its last sync gave rex, guides included.
    #[test]
    fn the_channel_editor_reads_the_library_and_the_channels_of_the_last_sync() {
        // A rex that takes every push and answers a library read.
        let rex = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let rex_url = format!("http://{}", rex.server_addr().to_ip().unwrap());
        std::thread::spawn(move || {
            for request in rex.incoming_requests() {
                let url = request.url().to_string();
                let answer = if url.contains("/library?section=1") {
                    json!({"section": "1", "items": [{"ratingKey": "7", "type": "movie", "title": "Alpha", "genres": ["Comedy"]}]})
                } else if url.contains("/library") {
                    json!({"sections": [{"id": "1", "title": "Movies", "type": "movie"}]})
                } else {
                    json!({"created": 1})
                };
                let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
            }
        });
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let data = std::env::temp_dir().join(format!("rex-addons-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let app = App::new(data.clone(), rex_url, addr, None, None);
        let guide = json!([{"start": 1_800_000_000, "end": 1_800_005_400, "title": "Alpha", "type": "movie", "item": "7"}]);
        let source = format!("export default {{ async items() {{ await library.sections();
            return [{{id: 'c5', path: 'channels/5 Mix.m3u8', media_info: {{format: {{format_name: 'hls'}}, streams: []}},
                     channel: {{number: '5', title: 'Mix', guide: {guide}}}}}]; }}, open() {{}} }};");
        let channels = json!({"id": "channels", "name": "Channels", "version": "1.0.0", "host": "0.18", "library": true,
                              "config": [{"key": "channels", "label": "My channels", "type": "list"}]});
        app.install(&channels, &source, None).unwrap();
        app.install(&json!({"id": "demo", "name": "Demo", "version": "1.0.0"}), "export default { items() { return []; }, open() {} };", None).unwrap();
        let served = app.clone();
        std::thread::spawn(move || serve(served, server, None));
        let get = |path: &str| {
            let response = status(agent().get(&format!("http://{addr}{path}")).call());
            (response.status(), response.into_string().unwrap())
        };
        let json_of = |path: &str| -> (u16, Json) {
            let (code, body) = get(path);
            (code, serde_json::from_str(&body).unwrap())
        };

        let (code, page) = get("/channels?addon=channels");
        assert!(code == 200 && page.contains("<title>Channels · rex-addons</title>"), "{code} {page}");
        let (_, status_now) = json_of("/api/status");
        let editors: Vec<&Json> = status_now["addons"].as_array().unwrap().iter().map(|a| &a["editor"]).collect();
        assert!(editors.contains(&&json!("channels")) && editors.contains(&&Json::Null), "only the addon of channels: {status_now}");
        // Its library, a page as the addon reads it; no other addon's.
        assert_eq!(json_of("/api/addons/channels/library").1["sections"][0]["title"], "Movies");
        assert_eq!(json_of("/api/addons/channels/library?section=1").1["items"][0]["genres"], json!(["Comedy"]));
        assert_eq!(json_of("/api/addons/demo/library").0, 403);
        assert_eq!(json_of("/api/addons/nobody/library").0, 404);
        // No channels before a sync; its channels after.
        assert_eq!(json_of("/api/addons/channels/channels").1["channels"], json!([]));
        assert!(app.start_sync("channels", false, "manual"));
        for _ in 0..200 {
            if app.addons.lock().unwrap()["channels"].status()["state"] != "syncing" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let (_, answer) = json_of("/api/addons/channels/channels");
        assert_eq!(answer["channels"], json!([{"number": "5", "title": "Mix", "guide": guide}]), "{answer}");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn management_api_needs_the_token_and_a_host_of_its_own() {
        let (_, addr) = start_with("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };", Some("s3cret"));
        let api = format!("http://{addr}/api/status");
        assert_eq!(status(agent().get(&api).call()).status(), 401);
        assert_eq!(status(agent().get(&api).set("Authorization", "Bearer wrong!").call()).status(), 401);
        assert_eq!(status(agent().get(&api).set("Authorization", "s3cret").call()).status(), 401);
        // A text/plain POST from a web page carries no Authorization header.
        assert_eq!(status(agent().post(&format!("http://{addr}/api/addons/demo/sync")).set("Content-Type", "text/plain").send_string("{}")).status(), 401);
        assert_eq!(status(agent().get(&api).set("Authorization", "Bearer s3cret").call()).status(), 200);
        let port = addr.port();
        for host in [format!("localhost:{port}"), format!("LOCALHOST:{port}"), format!("[::1]:{port}")] {
            assert_eq!(status(agent().get(&api).set("Authorization", "Bearer s3cret").set("Host", &host).call()).status(), 200, "{host}");
        }
        // DNS rebinding: a page on evil.example resolved to 127.0.0.1, token or not.
        for host in [format!("evil.example:{port}"), "localhost:1".to_string(), "localhost".to_string()] {
            assert_eq!(status(agent().get(&api).set("Authorization", "Bearer s3cret").set("Host", &host).call()).status(), 403, "{host}");
        }
        // rex and ffprobe read bytes with neither.
        assert_eq!(status(agent().get(&format!("http://{addr}/bytes/demo/nothing")).set("Host", "evil.example").call()).status(), 404);
        // Without a token the API stays open to this device, but never to another Host.
        let (_, open) = start("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };");
        assert_eq!(status(agent().get(&format!("http://{open}/api/status")).call()).status(), 200);
        assert_eq!(status(agent().get(&format!("http://{open}/api/status")).set("Host", "evil.example").call()).status(), 403);
    }

    #[test]
    fn sidecar_reads_are_scoped_and_never_delete_the_video() {
        let (app, addr) = start("127.0.0.1:0", json!(["cdn.example.com"]),
            "export default { items() { return []; }, open(id) { return { url: 'https://cdn.example.com/' + id }; } };");
        let path = ".subtitles/a/en.srt";
        app.addons.lock().unwrap().get_mut("demo").unwrap().paths.insert(path.into(), "a".into());
        let base = format!("http://{addr}/bytes/demo");
        let url = format!("{base}/{path}");
        let response = status(agent().get(&url).call());
        assert_eq!(response.header("location"), Some("https://cdn.example.com/.subtitles/a/en.srt"));
        assert_eq!(status(agent().head(&url).call()).status(), 302);
        assert_eq!(status(agent().delete(&url).call()).status(), 405);
        assert_eq!(status(agent().get(&url).set("Origin", "http://example.org").call()).status(), 403);
        assert_eq!(status(agent().get(&format!("{url}/child")).call()).status(), 404);
        assert_eq!(status(agent().get(&format!("{base}/.subtitles/b/en.srt")).call()).status(), 404);
        assert_eq!(status(agent().get(&format!("{base}/films/a%20film.mp4")).call()).header("location"), Some("https://cdn.example.com/a"));
    }

    #[test]
    fn bytes_redirect_when_the_link_needs_nothing() {
        let (_, addr) = start(
            "127.0.0.1:0",
            json!(["cdn.example.com"]),
            "export default { items() { return []; }, open(id) { return { url: 'https://cdn.example.com/' + id + '.mp4' }; } };",
        );
        let response = status(agent().get(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call());
        assert_eq!(response.status(), 302);
        assert_eq!(response.header("location"), Some("https://cdn.example.com/a.mp4"));
        assert_eq!(status(agent().get(&format!("http://{addr}/bytes/demo/films/other.mp4")).call()).status(), 404);
    }

    #[test]
    fn bytes_refuse_a_link_off_the_hosts() {
        let (_, addr) = start("127.0.0.1:0", json!(["cdn.example.com"]), "export default { items() { return []; }, open() { return { url: 'https://evil.example/x.mp4' }; } };");
        let response = status(agent().get(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call());
        assert_eq!(response.status(), 502);
        assert!(response.into_string().unwrap().contains("not on the addon's hosts"));
    }

    #[test]
    fn artwork_relays_images_and_keeps_upstream_credentials_at_the_host() {
        let Some(lan) = lan_ip() else { return; };
        let upstream = tiny_http::Server::http("0.0.0.0:0").unwrap();
        let upstream_port = upstream.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || {
            for request in upstream.incoming_requests() {
                assert!(request.headers().iter().any(|h| h.field.equiv("Authorization") && h.value == "Bearer artwork-secret"));
                let mime = if request.url() == "/cover" { "image/png" } else { "text/html" };
                let _ = request.respond(Response::from_string("upstream body").with_header(header("Content-Type", mime)));
            }
        });
        let source = format!(r#"export default {{
          items() {{ return []; }}, open() {{}},
          artwork(key) {{
            if (key === 'unknown') return null;
            if (key === 'elsewhere') return {{ url: 'https://example.com/image.jpg' }};
            return {{ url: 'http://{lan}:{upstream_port}/' + key, headers: {{ Authorization: 'Bearer artwork-secret' }} }};
          }},
        }};"#);
        let (_, addr) = start_manifest("127.0.0.1:0", json!({
            "id": "demo", "name": "Demo", "version": "1.0.0", "hosts": [lan.to_string()], "artwork": true,
        }), &source, None);
        let base = format!("http://{addr}/bytes/demo/.artwork");
        let cover = status(agent().get(&format!("{base}/cover")).call());
        assert_eq!(cover.status(), 200);
        assert_eq!(cover.header("Content-Type"), Some("image/png"));
        assert_eq!(cover.header("Location"), None);
        assert_eq!(cover.header("Authorization"), None);
        assert_eq!(cover.into_string().unwrap(), "upstream body");
        assert_eq!(status(agent().get(&format!("{base}/cover")).set("Origin", "https://example.com").call()).status(), 403);
        for (key, expected) in [("unknown", 404), ("other", 502), ("elsewhere", 502)] {
            let response = status(agent().get(&format!("{base}/{key}")).call());
            assert_eq!(response.status(), expected);
            assert!(!response.into_string().unwrap().contains("upstream body"));
        }
    }

    #[test]
    fn bytes_are_relayed_with_range_when_the_link_needs_headers() {
        let Some(lan) = lan_ip() else {
            eprintln!("SKIP: no network address for the upstream (loopback is never fetched)");
            return;
        };
        let upstream = tiny_http::Server::http("0.0.0.0:0").unwrap();
        let upstream_port = upstream.server_addr().to_ip().unwrap().port();
        let file: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let served = file.clone();
        std::thread::spawn(move || {
            for request in upstream.incoming_requests() {
                let referer = request.headers().iter().any(|h| h.field.equiv("Referer") && h.value == "https://site.example/");
                let range = request.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.to_string());
                let response = match (referer, range.as_deref()) {
                    (false, _) => Response::from_string("no referer").with_status_code(403),
                    (true, Some("bytes=100-199")) => Response::from_data(served[100..200].to_vec())
                        .with_status_code(206)
                        .with_header(header("Content-Range", "bytes 100-199/1000"))
                        .with_header(header("Content-Type", "video/mp4")),
                    (true, _) => Response::from_data(served.clone()).with_header(header("Content-Type", "video/mp4")),
                };
                let _ = request.respond(response);
            }
        });
        let source = format!(
            "export default {{ items() {{ return []; }}, open() {{ return {{ url: 'http://{lan}:{upstream_port}/file.mp4', headers: {{ Referer: 'https://site.example/' }} }}; }} }};"
        );
        let (_, addr) = start("127.0.0.1:0", json!([lan.to_string()]), &source);
        let response = status(agent().get(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).set("Range", "bytes=100-199").call());
        assert_eq!(response.status(), 206);
        assert_eq!(response.header("content-range"), Some("bytes 100-199/1000"));
        assert_eq!(response.header("content-length"), Some("100"));
        let mut body = Vec::new();
        response.into_reader().read_to_end(&mut body).unwrap();
        assert_eq!(body, file[100..200]);
        let whole = status(agent().get(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call());
        assert_eq!(whole.status(), 200);
        assert_eq!(whole.header("content-length"), Some("1000"));
    }

    /// The status line and headers of a GET with `range`, read off the wire as a client sees them.
    fn head_of(addr: SocketAddr, path: &str, range: &str) -> (u16, Vec<(String, String)>) {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {addr}\r\nRange: {range}\r\nConnection: close\r\n\r\n").unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
            head.push(byte[0]);
        }
        let text = String::from_utf8(head).unwrap();
        let mut lines = text.lines();
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines.filter_map(|l| l.split_once(": ")).map(|(n, v)| (n.to_ascii_lowercase(), v.to_string())).collect();
        (status, headers)
    }

    /// What ffprobe 4.4 asked the relay for and what the origin answered, replayed: the relay, and
    /// /bytes/ for a link with headers, answer with the origin's status, Content-Range and
    /// Content-Length, never chunked. Chunked, FFmpeg 4.4 takes the file's size as unknown (its
    /// `Transfer-Encoding: chunked` line comes after `Content-Range`), reads past the end and gets a
    /// 416 for each read until it is killed (tests/fixtures/relay-ffprobe44.json).
    #[test]
    fn relayed_bytes_keep_the_origins_length() {
        let Some(lan) = lan_ip() else {
            eprintln!("SKIP: no network address for the upstream (loopback is never fetched)");
            return;
        };
        let fixture: Json = serde_json::from_str(include_str!("../tests/fixtures/relay-ffprobe44.json")).unwrap();
        let exchange = fixture["exchange"].as_array().unwrap().clone();
        // The origin, answering each recorded Range as archive.org did, its body zeros.
        let origin = tiny_http::Server::http("0.0.0.0:0").unwrap();
        let link = format!("http://{lan}:{}/his_girl_friday.mp4", origin.server_addr().to_ip().unwrap().port());
        let answers = exchange.clone();
        std::thread::spawn(move || {
            for request in origin.incoming_requests() {
                let range = request.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.to_string());
                let Some(answer) = answers.iter().find(|a| a["range"].as_str() == range.as_deref()) else {
                    let _ = request.respond(error(400, "a range not in the fixture"));
                    continue;
                };
                let recorded = answer["origin"]["headers"].as_object().unwrap();
                let length: usize = recorded["Content-Length"].as_str().unwrap().parse().unwrap();
                let headers = recorded.iter().filter(|(name, _)| *name != "Content-Length").map(|(name, value)| header(name, value.as_str().unwrap())).collect();
                let status = StatusCode(answer["origin"]["status"].as_u64().unwrap() as u16);
                let body = std::io::Read::take(std::io::repeat(0), length as u64);
                let _ = request.respond(Response::new(status, headers, body, Some(length), None).with_chunked_threshold(usize::MAX));
            }
        });
        let source = format!("export default {{ items() {{ return []; }}, open() {{ return {{ url: '{link}', headers: {{ Referer: 'https://archive.org/' }} }}; }} }};");
        let (app, addr) = start("127.0.0.1:0", json!([lan.to_string()]), &source);
        let token = app.prober.hold(crate::probe::Relay { url: link, headers: Vec::new(), hosts: net::Hosts::from(vec![lan.to_string()]), playlists: None });
        for path in [format!("/relay/{token}/his_girl_friday.mp4"), "/bytes/demo/films/a%20film.mp4".to_string()] {
            for answer in &exchange {
                let range = answer["range"].as_str().unwrap();
                let (status, headers) = head_of(addr, &path, range);
                let got = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
                let origin = &answer["origin"];
                assert_eq!(status as u64, origin["status"].as_u64().unwrap(), "{path} {range}");
                assert_eq!(got("content-length"), origin["headers"]["Content-Length"].as_str(), "{path} {range}: {headers:?}");
                assert_eq!(got("content-range"), origin["headers"]["Content-Range"].as_str(), "{path} {range}: {headers:?}");
                assert_eq!(got("transfer-encoding"), None, "{path} {range}: {headers:?}");
            }
        }
    }

    /// An addon whose `open()` writes a master playlist and two media playlists over `link`.
    fn playlist_addon(host: &str, link: &str) -> (Arc<App>, SocketAddr) {
        let source = format!(
            r#"const media = (url) => `#EXTM3U\n#EXT-X-MAP:URI="${{url}}",BYTERANGE="10@0"\n#EXTINF:5.0,\n#EXT-X-BYTERANGE:100@10\n${{url}}\n#EXT-X-ENDLIST\n`;
               export default {{ items() {{ return []; }}, open() {{ return {{
                 playlist: '#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="Original",URI="audio.m3u8"\n#EXT-X-STREAM-INF:BANDWIDTH=9,AUDIO="a"\nvideo.m3u8\n',
                 playlists: {{ "video.m3u8": media("{link}"), "audio.m3u8": media("{link}") }} }}; }} }};"#
        );
        let manifest = json!({"id": "demo", "name": "Demo", "version": "1.0.0", "host": host, "hosts": ["cdn.example.com"]});
        start_manifest("127.0.0.1:0", manifest, &source, None)
    }

    #[test]
    fn playlists_an_addon_writes_are_served_at_the_item_and_under_it() {
        let (_, addr) = playlist_addon("0.4", "https://cdn.example.com/v.mp4?n=1");
        let item = format!("http://{addr}/bytes/demo/films/a%20film.mp4");
        let master = status(agent().get(&item).call());
        assert_eq!((master.status(), master.header("content-type")), (200, Some("application/vnd.apple.mpegurl")));
        let text = master.into_string().unwrap();
        assert!(text.contains("URI=\"a%20film.mp4/audio.m3u8\"") && text.ends_with("\na%20film.mp4/video.m3u8"), "{text}");
        // Where FFmpeg resolves the master's names to.
        let video = url::Url::parse(&item).unwrap().join("a%20film.mp4/video.m3u8").unwrap();
        let child = status(agent().get(video.as_str()).call());
        assert_eq!(child.status(), 200);
        assert!(child.into_string().unwrap().contains("#EXT-X-BYTERANGE:100@10\nhttps://cdn.example.com/v.mp4?n=1"));
        assert_eq!(status(agent().head(&item).call()).status(), 200);
        assert_eq!(status(agent().get(&format!("{item}/other.m3u8")).call()).status(), 404);
        assert_eq!(status(agent().get(&format!("http://{addr}/bytes/demo/films/other.mp4/video.m3u8")).call()).status(), 404);
        // A playlist under an item is not the item: it cannot be deleted.
        assert_eq!(status(agent().delete(video.as_str()).call()).status(), 405);
    }

    #[test]
    fn playlists_are_refused_off_the_hosts_and_without_host_0_4() {
        for (host, link, want) in [
            ("0.4", "https://evil.example/v.mp4", "https://evil.example/..., is not on the addon's hosts"),
            ("0.4", "v.mp4", "v.mp4 is no playlist of its own"),
            ("0.3", "https://cdn.example.com/v.mp4", "open() returned playlists, which need \"host\": \"0.4\" in the manifest"),
        ] {
            let (_, addr) = playlist_addon(host, link);
            let response = status(agent().get(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call());
            assert_eq!(response.status(), 502);
            let body: Json = serde_json::from_str(&response.into_string().unwrap()).unwrap();
            assert!(body["error"].as_str().unwrap().contains(want), "{body}");
        }
    }

    #[test]
    fn a_delete_from_rex_stops_the_item() {
        let (app, addr) = start("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };");
        let response = status(agent().delete(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call());
        assert_eq!(response.status(), 204);
        assert!(app.addons.lock().unwrap()["demo"].deleted.contains("a"));
        assert_eq!(status(agent().delete(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call()).status(), 404);
    }

    #[test]
    fn deleted_titles_are_counted_and_restored() {
        let (app, addr) = start("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };");
        assert_eq!(status(agent().delete(&format!("http://{addr}/bytes/demo/films/a%20film.mp4")).call()).status(), 204);
        let read = |r: ureq::Response| -> Json { serde_json::from_str(&r.into_string().unwrap()).unwrap() };
        assert_eq!(read(status(agent().get(&format!("http://{addr}/api/addons/demo")).call()))["deleted"], 1);
        let restored = status(agent().post(&format!("http://{addr}/api/addons/demo/restore")).call());
        assert_eq!(restored.status(), 200);
        assert_eq!(read(restored)["deleted"], 0);
        assert!(app.addons.lock().unwrap()["demo"].deleted.is_empty());
        let saved = crate::addons::read_json(&app.data.join("addons/demo/state.json")).unwrap();
        assert_eq!(saved["deleted"], json!([]));
        assert_eq!(status(agent().post(&format!("http://{addr}/api/addons/nope/restore")).call()).status(), 404);
    }

    /// An addon's recent log: its own console output and the host's lines about it, masked as
    /// they were logged, the last `lines` of them; nothing of another addon's.
    #[test]
    fn an_addons_log_is_its_last_lines_as_logged() {
        let (app, addr) = start_manifest(
            "127.0.0.1:0",
            json!({"id": "logged", "name": "Logged", "version": "1.0.0", "config": [{"key": "token", "label": "Token", "type": "secret"}]}),
            "export default { items() { return []; }, open(id, ctx) { console.log('opening', id, 'with', ctx.config.token); console.warn('x'.repeat(10000)); throw new Error('nope'); } };",
            None,
        );
        // Disabled, so the new settings start no sync whose lines would land among these.
        app.addons.lock().unwrap().get_mut("logged").unwrap().enabled = false;
        app.set_config("logged", &json!({"token": "SECRET-123"})).unwrap();
        app::log("other", "another addon's line");
        let _ = app.open("logged", "a");
        app::warn("logged", "open(a): nope");
        let read = |query: &str| -> (u16, Json) {
            let response = status(agent().get(&format!("http://{addr}/api/addons/logged/log{query}")).call());
            (response.status(), serde_json::from_str(&response.into_string().unwrap()).unwrap())
        };
        let (code, all) = read("");
        assert_eq!(code, 200);
        let lines: Vec<&str> = all["lines"].as_array().unwrap().iter().map(|l| l["line"].as_str().unwrap()).collect();
        assert!(lines.contains(&"[addon logged] opening a with ********"), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("WARN [addon logged] xxx") && l.len() == 4096), "{lines:?}");
        assert_eq!(lines.last(), Some(&"WARN [logged] open(a): nope"));
        assert!(!lines.iter().any(|l| l.contains("SECRET-123") || l.contains("another addon")), "{lines:?}");
        assert!(all["lines"][0]["at"].as_u64().unwrap() > 1_700_000_000);
        let (_, last) = read("?lines=1");
        assert_eq!(last["lines"], json!([all["lines"].as_array().unwrap().last().unwrap()]));
        assert_eq!(read("?lines=many").0, 400);
        assert_eq!(status(agent().get(&format!("http://{addr}/api/addons/nope/log")).call()).status(), 404);
    }

    /// An addon for a server of the person's own: its `server` host setting is where it fetches
    /// and plays from, its links needing a header so every read goes through its sandboxed client.
    /// `b` always opens `fixed`; `c` a private address nobody typed; `d` the next port of the
    /// address typed.
    fn home_addon(fixed: &str) -> (Arc<App>, SocketAddr) {
        let manifest = json!({"id": "home", "name": "Home", "version": "1.0.0", "host": "0.7", "hosts": ["*"],
            "config": [{"key": "server", "label": "Server", "type": "host", "required": true}]});
        let source = format!(
            r#"const base = (ctx) => {{ if (!ctx.config.server) throw new Error("set Server first"); return /^https?:\/\//.test(ctx.config.server) ? ctx.config.server : "http://" + ctx.config.server; }};
               export default {{
                 async items(ctx) {{ return [await (await fetch(base(ctx) + "/a.mp4")).text()]; }},
                 open(id, ctx) {{ return {{ url: {{ a: () => base(ctx) + "/a.mp4", b: () => "{fixed}", c: () => "http://192.168.255.254/c.mp4",
                   d: () => {{ const u = new URL(base(ctx)); u.port = String(Number(u.port) + 1); return u.href + "d.mp4"; }} }}[id](), headers: {{ "X-Home": "1" }} }}; }} }};"#
        );
        let (app, addr) = start_manifest("127.0.0.1:0", manifest, &source, None);
        let mut addons = app.addons.lock().unwrap();
        let paths = &mut addons.get_mut("home").unwrap().paths;
        paths.insert("films/b.mp4".into(), "b".into());
        paths.insert("films/c.mp4".into(), "c".into());
        paths.insert("films/d.mp4".into(), "d".into());
        drop(addons);
        (app, addr)
    }

    /// The address typed into a host setting is reachable, from fetch() and from open()'s links,
    /// though `*` never reaches a private network; nothing else private is, and once the setting
    /// changes the old address isn't either.
    #[test]
    fn a_host_setting_reaches_the_host_typed_and_no_other() {
        let Some(lan) = lan_ip() else {
            eprintln!("SKIP: no network address for the person's server (loopback is never fetched)");
            return;
        };
        let upstream = tiny_http::Server::http("0.0.0.0:0").unwrap();
        let typed = format!("{lan}:{}", upstream.server_addr().to_ip().unwrap().port());
        std::thread::spawn(move || {
            for request in upstream.incoming_requests() {
                let header_sent = request.headers().iter().any(|h| h.field.equiv("X-Home"));
                let _ = request.respond(Response::from_string(if header_sent { "film" } else { "fetched" }));
            }
        });
        let (app, addr) = home_addon(&format!("http://{typed}/a.mp4"));
        let read = |path: &str| {
            let response = status(agent().get(&format!("http://{addr}{path}")).call());
            (response.status(), response.into_string().unwrap())
        };
        let config = |value: Json| {
            let response = status(agent().put(&format!("http://{addr}/api/addons/home/config")).send_string(&json!({"server": value}).to_string()));
            (response.status(), serde_json::from_str::<Json>(&response.into_string().unwrap()).unwrap())
        };
        let fetched = |app: &Arc<App>| {
            let addons = app.addons.lock().unwrap();
            let addon = &addons["home"];
            let env = app.env("home", &addon.manifest, &addon.config, &addon.source, Arc::new(crate::sandbox::Storage::open("/dev/null".into())), false);
            crate::sandbox::call(&env, "items", &[app::call_ctx(&addon.manifest, &addon.config)], crate::sandbox::OPEN)
        };
        // Nothing typed: the same address is out of reach.
        let (code, body) = read("/bytes/home/films/b.mp4");
        assert_eq!(code, 502);
        assert!(body.contains(&format!("http://{typed}/a.mp4, which is not on the addon's hosts")), "{body}");

        let (code, answer) = config(json!(typed));
        assert_eq!((code, &answer["config"]["server"]), (200, &json!(typed)));
        let shown: Json = serde_json::from_str(&read("/api/addons/home").1).unwrap();
        assert_eq!((&shown["hosts"], &shown["granted_hosts"]), (&json!(["*"]), &json!([typed])));
        assert_eq!(read("/bytes/home/films/a%20film.mp4"), (200, "film".to_string()));
        assert_eq!(read("/bytes/home/films/b.mp4"), (200, "film".to_string()));
        assert_eq!(fetched(&app).unwrap(), json!(["fetched"]));
        // Another private address, which nobody typed.
        let (code, body) = read("/bytes/home/films/c.mp4");
        assert_eq!(code, 502);
        assert!(body.contains("http://192.168.255.254/c.mp4, which is not on the addon's hosts"), "{body}");
        // Another port of the address typed.
        let port: u16 = typed.rsplit_once(':').unwrap().1.parse().unwrap();
        let (code, body) = read("/bytes/home/films/d.mp4");
        assert_eq!(code, 502);
        assert!(body.contains(&format!("which is not on the addon's hosts: its settings allow {lan} on port {port} only, not {}", port + 1)), "{body}");

        // Typed elsewhere: the old address is out of reach again, cached open() or not.
        assert_eq!(config(json!("http://nas.invalid:8096")).0, 200);
        let (code, body) = read("/bytes/home/films/b.mp4");
        assert_eq!(code, 502);
        assert!(body.contains("which is not on the addon's hosts"), "{body}");
        assert_eq!(read("/bytes/home/films/a%20film.mp4").0, 502);
        assert!(fetched(&app).unwrap_err().contains("nas.invalid"));
        let shown: Json = serde_json::from_str(&read("/api/addons/home").1).unwrap();
        assert_eq!(shown["granted_hosts"], json!(["nas.invalid:8096"]));
    }

    /// What a PUT refuses for a host setting, with what the app shows; this device's own ports
    /// first. Nothing refused is saved.
    #[test]
    fn host_settings_refuse_what_is_no_host_or_this_device() {
        let (_, addr) = home_addon("http://192.168.255.254/b.mp4");
        let url = format!("http://{addr}/api/addons/home/config");
        let device = "Server: that is this device, which addons never reach";
        let shape = "Server: give an address such as 192.168.1.20:8096 or http://nas.local:8096";
        for (typed, says) in [
            (json!(format!("127.0.0.1:{}", addr.port())), device),
            (json!(format!("http://localhost:{}/api/status", addr.port())), device),
            (json!("127.0.0.1:32400"), device),
            (json!("[::1]:32400"), device),
            (json!("[::ffff:127.0.0.1]:32400"), device),
            (json!("0.0.0.0:32400"), device),
            (json!("*"), shape),
            (json!("*.lan"), shape),
            (json!("my nas"), shape),
            (json!("ftp://nas.lan"), "Server: give an http:// or https:// address"),
            (json!("admin:hunter2@nas.lan"), "Server: leave the user name and password out of the address"),
            (json!(8096), "Server: must be an address, as text"),
        ] {
            let refused = status(agent().put(&url).send_string(&json!({"server": typed}).to_string()));
            assert_eq!(refused.status(), 400, "{typed}");
            assert_eq!(serde_json::from_str::<Json>(&refused.into_string().unwrap()).unwrap()["error"], says, "{typed}");
        }
        let shown: Json = serde_json::from_str(&status(agent().get(&format!("http://{addr}/api/addons/home")).call()).into_string().unwrap()).unwrap();
        assert_eq!((&shown["config"]["server"], &shown["granted_hosts"]), (&Json::Null, &json!([])));
    }

    /// addons.call: each addon reaches its own grant only. The callee runs with its own, never the
    /// caller's; the caller can't reach the callee's; a link the callee returns on its own grant
    /// is refused in the caller's open().
    #[test]
    fn addons_called_reach_only_their_own_grant() {
        let Some(lan) = lan_ip() else {
            eprintln!("SKIP: no network address for the servers (loopback is never fetched)");
            return;
        };
        let serve = |says: &'static str| {
            let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
            let port = server.server_addr().to_ip().unwrap().port();
            std::thread::spawn(move || {
                for request in server.incoming_requests() {
                    let _ = request.respond(Response::from_string(says));
                }
            });
            format!("{lan}:{port}")
        };
        let (mine, theirs) = (serve("caller's server"), serve("callee's server"));
        let config = json!([{"key": "server", "label": "Server", "type": "host"}]);
        let peek = "async peek(url) { try { return await (await fetch(url)).text(); } catch (e) { return e.message.split('\\n')[0]; } }";
        let (app, _) = start_manifest(
            "127.0.0.1:0",
            json!({"id": "caller", "name": "Caller", "version": "1.0.0", "host": "0.7", "requires": ["callee"], "config": config}),
            &format!("export default {{ items() {{ return []; }}, async open(id) {{ return {{ url: await addons.call('callee', 'link') }}; }}, {peek} }};"),
            None,
        );
        app.install(
            &json!({"id": "callee", "name": "Callee", "version": "1.0.0", "host": "0.7", "exports": ["link", "peek"], "config": config}),
            &format!("export default {{ items() {{ return []; }}, open() {{}}, link(ctx) {{ return 'http://' + ctx.config.server + '/b.mp4'; }}, {peek} }};"),
            None,
        )
        .unwrap();
        app.set_config("caller", &json!({"server": mine})).unwrap();
        app.set_config("callee", &json!({"server": theirs})).unwrap();
        let peek_as = |id: &str, link: &str| {
            let addons = app.addons.lock().unwrap();
            let addon = &addons[id];
            let env = app.env(id, &addon.manifest, &addon.config, &addon.source, Arc::new(crate::sandbox::Storage::open("/dev/null".into())), true);
            crate::sandbox::call(&env, "peek", &[json!(link), app::call_ctx(&addon.manifest, &addon.config)], crate::sandbox::OPEN).unwrap()
        };
        let refused = |own: &str, other: &str| {
            let (port, other_port) = (own.rsplit_once(':').unwrap().1, other.rsplit_once(':').unwrap().1);
            json!(format!("fetch: {lan} is not in the addon's hosts: its settings allow {lan} on port {port} only, not {other_port}"))
        };
        assert_eq!(peek_as("caller", &format!("http://{mine}/")), json!("caller's server"));
        assert_eq!(peek_as("caller", &format!("http://{theirs}/")), refused(&mine, &theirs));
        assert_eq!(peek_as("callee", &format!("http://{theirs}/")), json!("callee's server"));
        assert_eq!(peek_as("callee", &format!("http://{mine}/")), refused(&theirs, &mine));
        // Through addons.call, the callee is still itself.
        assert_eq!(app.call_export("caller", "callee", "peek", vec![json!(format!("http://{mine}/"))]).unwrap(), refused(&theirs, &mine));
        assert_eq!(app.call_export("caller", "callee", "peek", vec![json!(format!("http://{theirs}/"))]).unwrap(), json!("callee's server"));
        let error = app.open("caller", "a").err().unwrap();
        assert!(error.starts_with(&format!("open() returned http://{theirs}/b.mp4, which is not on the addon's hosts")), "{error}");
    }

    #[test]
    fn config_is_validated_and_secrets_masked() {
        let (_, addr) = start("127.0.0.1:0", json!([]), "export default { items() { return []; }, open() {} };");
        let url = format!("http://{addr}/api/addons/demo/config");
        // The test manifest has no settings at all.
        let refused = status(agent().put(&url).send_string(r#"{"token": "x"}"#));
        assert_eq!(refused.status(), 400);
        assert!(refused.into_string().unwrap().contains("no setting"));
        assert_eq!(status(agent().get(&format!("http://{addr}/api/addons/nope")).call()).status(), 404);
    }
}
