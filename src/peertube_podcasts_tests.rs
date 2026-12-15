//! The community PeerTube and Podcasts addons against real servers' recorded answers
//! (tests/fixtures/peertube, tests/fixtures/podcasts, captured 2026-12-06), served from this
//! machine's network address as addon_tests.rs serves Stremio's: every recorded origin
//! (framatube.org, PeerTube 9.0 with HLS only; peertube.wtf, 8.2 with the sound kept apart;
//! video.blender.org, 8.3 with web videos) becomes this server.
use std::net::{IpAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value as Json};

use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};

const FRAMATUBE: [&str; 3] = [
    "4294a720-f263-4ea4-9392-cf9cea4d5277",
    "d2e9e7a4-b331-4bad-bfee-a0c803e64011",
    "8519184e-b0c0-45f9-a005-4baddcd41f88",
];
const WTF: &str = "750114e8-55c2-4df2-bb8b-a3a0f9974255";
const BLENDER: &str = "1a45063d-669d-4390-97dd-9f09d6892f98";
const ORIGINS: [&str; 4] = ["https://framatube.org", "https://peertube.wtf", "https://video.blender.org", "https://atp.fm"];

fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

struct Fixture {
    base: String,
    /// While set, the ATP feed answers 503.
    down: Arc<AtomicBool>,
    hosts: Hosts,
    storage: Arc<Storage>,
    prober: Arc<Prober>,
}

fn serve(name: &str) -> Option<Fixture> {
    let lan = lan_ip()?;
    let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
    let base = format!("http://{lan}:{}", server.server_addr().to_ip().unwrap().port());
    let routes: Vec<(String, &'static str, &'static str)> = vec![
        ("/api/v1/video-channels/joinpeertube/videos".into(), include_str!("../tests/fixtures/peertube/framatube-channel.json"), "application/json"),
        (format!("/api/v1/videos/{}", FRAMATUBE[0]), include_str!("../tests/fixtures/peertube/framatube-4294a720-f263-4ea4-9392-cf9cea4d5277.json"), "application/json"),
        (format!("/api/v1/videos/{}", FRAMATUBE[1]), include_str!("../tests/fixtures/peertube/framatube-d2e9e7a4-b331-4bad-bfee-a0c803e64011.json"), "application/json"),
        (format!("/api/v1/videos/{}", FRAMATUBE[2]), include_str!("../tests/fixtures/peertube/framatube-8519184e-b0c0-45f9-a005-4baddcd41f88.json"), "application/json"),
        (format!("/api/v1/videos/{WTF}"), include_str!("../tests/fixtures/peertube/wtf-video.json"), "application/json"),
        (format!("/static/streaming-playlists/hls/{WTF}/a4cbb002-c712-4393-9c64-4ef55720a191-master.m3u8"), include_str!("../tests/fixtures/peertube/wtf-master.m3u8"), "application/vnd.apple.mpegurl"),
        (format!("/api/v1/videos/{BLENDER}"), include_str!("../tests/fixtures/peertube/blender-video.json"), "application/json"),
        ("/rss".into(), include_str!("../tests/fixtures/podcasts/atp.xml"), "application/rss+xml"),
    ];
    let served_base = base.clone();
    let down: Arc<AtomicBool> = Arc::default();
    let served_down = down.clone();
    // ATP's feed made larger than the 16 MB a fetch reads: its newest episode, 17 MB of comment,
    // then the next, as The Daily's 20 MB feed is (rss.art19.com, 2026-12-06), served with Range.
    let atp = include_str!("../tests/fixtures/podcasts/atp.xml").replace("https://atp.fm", &base);
    let second = atp.rfind("<item>").unwrap();
    let big = format!("{}<!--{}-->{}", &atp[..second], " ".repeat(17 << 20), &atp[second..]).into_bytes();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let path = request.url().split('?').next().unwrap_or_default().to_string();
            if path == "/big" {
                let range = request.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.as_str().to_string());
                let total = big.len();
                let (start, end) = match range.as_deref().and_then(|r| r.strip_prefix("bytes=")) {
                    Some(r) if r.starts_with('-') => (total - r[1..].parse::<usize>().unwrap().min(total), total - 1),
                    Some(r) => {
                        let (a, b) = r.split_once('-').unwrap();
                        (a.parse().unwrap(), b.parse::<usize>().map_or(total - 1, |b| b.min(total - 1)))
                    }
                    None => (0, total - 1),
                };
                let response = tiny_http::Response::from_data(big[start..=end].to_vec())
                    .with_status_code(if range.is_some() { 206 } else { 200 })
                    .with_header(tiny_http::Header::from_bytes(&b"Content-Range"[..], format!("bytes {start}-{end}/{total}").as_bytes()).unwrap());
                let _ = request.respond(response);
                continue;
            }
            if path == "/rss" && served_down.load(Ordering::SeqCst) {
                let _ = request.respond(tiny_http::Response::from_string("down").with_status_code(503));
                continue;
            }
            let response = match routes.iter().find(|(route, _, _)| *route == path) {
                Some((_, body, kind)) => {
                    let body = ORIGINS.iter().fold(body.to_string(), |body, origin| body.replace(origin, &served_base));
                    tiny_http::Response::from_string(body)
                        .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], kind.as_bytes()).unwrap())
                }
                None => tiny_http::Response::from_string("no").with_status_code(404),
            };
            let _ = request.respond(response);
        }
    });
    let path = std::env::temp_dir().join(format!("rex-addons-{name}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let prober = Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap()));
    Some(Fixture { hosts: Hosts::from(vec![lan.to_string()]), base, down, storage: Arc::new(Storage::open(path)), prober })
}

impl Fixture {
    fn call(&self, addon: &'static str, source: &'static str, method: &str, args: &[Json]) -> Result<Json, String> {
        let env = Env {
            addon,
            source,
            hosts: self.hosts.clone(),
            storage: self.storage.clone(),
            prober: self.prober.clone(),
            calls: None, library: None,
        };
        let limits = if method == "items" { sandbox::ITEMS } else { sandbox::OPEN };
        sandbox::call(&env, method, args, limits)
    }

    fn peertube(&self, method: &str, args: &[Json]) -> Result<Json, String> {
        self.call("peertube", include_str!("../community/addons/peertube/main.js"), method, args)
    }
}

/// framatube.org keeps no web videos, only HLS: version 1.0.0 handed rex the master playlist of
/// five variants, and rex's conversion played 426x240 of a 1920x1080 video. The fragmented MP4
/// behind the 1080p rendition has picture and sound and seeks, so that is what plays.
#[test]
fn peertube_plays_the_best_file_with_picture_and_sound() {
    let Some(fx) = serve("peertube") else {
        eprintln!("SKIP: no network address to serve the fixtures from");
        return;
    };
    let config = json!({"config": {"channels": [format!("{}/c/joinpeertube", fx.base)], "count": 3}});
    let items = fx.peertube("items", &[config.clone()]).unwrap();
    let ids: Vec<&str> = items.as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    let expected: Vec<String> = FRAMATUBE.iter().rev().map(|uuid| format!("{}/{uuid}", fx.base)).collect();
    assert_eq!(ids, expected);
    // No ffprobe here: the titles still come, without a probe, for rex-addons to probe.
    assert!(items.as_array().unwrap().iter().all(|i| i.get("media_info").is_none()), "{items}");

    for uuid in FRAMATUBE {
        let opened = fx.peertube("open", &[json!(format!("{}/{uuid}", fx.base)), config.clone()]).unwrap();
        let url = opened["url"].as_str().unwrap_or_default();
        let folder = format!("{}/static/streaming-playlists/hls/{uuid}/", fx.base);
        assert!(url.starts_with(&folder) && url.ends_with("-1080-fragmented.mp4"), "{opened}");
    }

    // video.blender.org: web videos, the largest first; its audio-only file (resolution 0) never.
    let opened = fx.peertube("open", &[json!(format!("{}/{BLENDER}", fx.base)), config.clone()]).unwrap();
    assert_eq!(opened["url"], format!("{}/object-storage/web_videos/b26c019b-967d-46de-a917-b5e0d4ec5aff-1080.mp4", fx.base));

    // peertube.wtf keeps the sound apart: its 360p file is silent, so no file plays alone. The
    // master is cut down to its best variant and the sound, every link absolute.
    let opened = fx.peertube("open", &[json!(format!("{}/{WTF}", fx.base)), config]).unwrap();
    let hls = format!("{}/static/streaming-playlists/hls/{WTF}", fx.base);
    assert!(opened.get("url").is_none(), "{opened}");
    assert_eq!(
        opened["playlist"],
        format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n\
             #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"Audio\",AUTOSELECT=YES,DEFAULT=YES,URI=\"{hls}/d6dcc293-229f-4935-9afe-ede5142739e8-0.m3u8\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=861051,RESOLUTION=360x640,FRAME-RATE=25,CODECS=\"avc1.64001e,mp4a.40.2\",AUDIO=\"audio\"\n\
             {hls}/aadb737a-2fcc-43c3-8767-8060e0daeac8-360.m3u8\n"
        )
    );
}

/// ATP's show notes are HTML in CDATA, which XML does not decode: version 1.0.0 showed
/// "across your company&mdash;for real" in Plex.
#[test]
fn podcast_show_notes_decode_html_entities() {
    let Some(fx) = serve("podcasts") else {
        eprintln!("SKIP: no network address to serve the fixtures from");
        return;
    };
    let source = include_str!("../community/addons/podcasts/main.js");
    let config = json!({"config": {"feeds": [format!("{}/rss", fx.base)], "count": 25}, "last_sync": null, "full": true});
    let items = fx.call("podcasts", source, "items", &[config.clone()]).unwrap();
    let items = items.as_array().unwrap();
    let titles: Vec<&str> = items.iter().map(|i| i["display"]["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["667: Wisdom and Treachery", "666: We Have Nothing That Hot"]);
    let notes: Vec<&str> = items.iter().map(|i| i["display"]["summary"].as_str().unwrap()).collect();
    assert!(notes[0].contains("across your company\u{2014}for real"), "{}", notes[0]);
    assert!(notes[1].contains("Talk Me Out of It \u{2014} 16 October 2023"), "{}", notes[1]);
    assert!(notes.iter().all(|n| !n.contains("&mdash;")), "{notes:?}");
    let opened = fx.call("podcasts", source, "open", &[items[0]["id"].clone(), config]).unwrap();
    assert_eq!(opened["url"], format!("{}/audio/rmtruulqtgt4wgxk/atp667.mp3", fx.base));
}

/// A feed over the 16 MB a fetch reads failed every podcast's sync in 1.0.1 ("the body is over
/// 16 MB"). It is read as its first and last 8 MB, which hold its newest episodes.
#[test]
fn a_podcast_feed_over_16_mb_is_read_from_both_ends() {
    let Some(fx) = serve("podcasts-big") else {
        eprintln!("SKIP: no network address to serve the fixtures from");
        return;
    };
    let source = include_str!("../community/addons/podcasts/main.js");
    let config = json!({"config": {"feeds": [format!("{}/big", fx.base)], "count": 25}, "last_sync": null, "full": true});
    let items = fx.call("podcasts", source, "items", &[config]).unwrap();
    let titles: Vec<&str> = items.as_array().unwrap().iter().map(|i| i["display"]["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["667: Wisdom and Treachery", "666: We Have Nothing That Hot"]);
}

/// One feed that fails no longer fails every podcast (1.0.1 threw, and rex kept the last sync of
/// all of them): a feed read before keeps its episodes, one never read is left out, and the
/// answer says so.
#[test]
fn one_podcast_feed_failing_keeps_the_rest_syncing() {
    let Some(fx) = serve("podcasts-down") else {
        eprintln!("SKIP: no network address to serve the fixtures from");
        return;
    };
    let source = include_str!("../community/addons/podcasts/main.js");
    let config = json!({"config": {"feeds": [format!("{}/rss", fx.base), format!("{}/gone", fx.base)], "count": 25}, "last_sync": null, "full": true});
    let first = fx.call("podcasts", source, "items", &[config.clone()]).unwrap();
    let ids: Vec<Json> = first["items"].as_array().unwrap().iter().map(|i| i["id"].clone()).collect();
    assert_eq!(ids.len(), 2, "{first}");
    assert!(first["warnings"][0].as_str().unwrap().ends_with("answered 404; left out"), "{first}");
    assert_eq!(first["sync_again_in"], 3600);

    fx.down.store(true, Ordering::SeqCst);
    let second = fx.call("podcasts", source, "items", &[config.clone()]).unwrap();
    let kept: Vec<Json> = second["items"].as_array().unwrap().iter().map(|i| i["id"].clone()).collect();
    assert_eq!(kept, ids);
    assert_eq!(second["items"][0]["display"]["title"], "667: Wisdom and Treachery");
    assert!(second["warnings"][0].as_str().unwrap().ends_with("answered 503; its 2 episodes are kept from the last sync"), "{second}");
    // The kept episodes still play.
    let opened = fx.call("podcasts", source, "open", &[ids[0].clone(), config]).unwrap();
    assert_eq!(opened["url"], format!("{}/audio/rmtruulqtgt4wgxk/atp667.mp3", fx.base));
}
