//! The community IPTV addon's XMLTV guide, read in QuickJS as rex-addons runs it. A guide is
//! often over 4 MB (epg.pw's German one was 10.7 MB on 2026-12-06), and IPTV 1.1.0 checked that
//! it was whole with one regular expression over all of it, which ran out of QuickJS's memory
//! there ("out of memory in regexp execution") and failed the whole sync. The guide here is
//! epg.pw's, trimmed to one channel (tests/fixtures/iptv/epg.pw-DE-excerpt.xml), its programmes
//! moved to now and repeated on other channels to over 4 MB, served from this machine's network
//! address with Das Erste's real master playlist (tests/fixtures/iptv/daserste-master.m3u8).
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value as Json};

use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};

const EXCERPT: &str = include_str!("../tests/fixtures/iptv/epg.pw-DE-excerpt.xml");

fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// XMLTV's `YYYYMMDDhhmmss +0000` of epoch seconds.
fn xmltv(secs: i64) -> String {
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}{:02}{:02}{:02} +0000", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// epg.pw's channel 10781 with its 12 programmes an hour each from an hour ago, and the same
/// programmes on other channels until the guide is over `size` bytes.
fn big_guide(size: usize) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let head = &EXCERPT[..EXCERPT.find("<channel").unwrap()];
    let channel = &EXCERPT[EXCERPT.find("<channel").unwrap()..EXCERPT.find("<programme").unwrap()];
    let programmes: Vec<&str> = EXCERPT.match_indices("<programme").map(|(at, _)| {
        let end = at + EXCERPT[at..].find("</programme>").unwrap() + "</programme>".len();
        &EXCERPT[at..end]
    }).collect();
    assert_eq!(programmes.len(), 12);
    let timed = |programme: &str, start: i64| {
        let start_at = programme.find("start=\"").unwrap() + 7;
        let stop_at = programme.find("stop=\"").unwrap() + 6;
        let mut text = programme.to_string();
        // stop comes after start in epg.pw's programmes; replace the later one first.
        assert!(stop_at > start_at);
        text.replace_range(stop_at..stop_at + 20, &xmltv(start + 3600));
        text.replace_range(start_at..start_at + 20, &xmltv(start));
        text
    };
    let mut guide = format!("{head}{channel}");
    for (i, programme) in programmes.iter().enumerate() {
        guide.push_str(&timed(programme, now - 3600 + i as i64 * 3600));
        guide.push('\n');
    }
    let mut filler = 0;
    while guide.len() < size {
        for programme in &programmes {
            guide.push_str(&programme.replace("channel=\"10781\"", &format!("channel=\"filler{filler}\"")));
            guide.push('\n');
        }
        filler += 1;
    }
    guide.push_str("</tv>\n");
    guide
}

#[test]
fn an_iptv_guide_over_4_mb_is_read() {
    let Some(lan) = lan_ip() else {
        eprintln!("SKIP: no network address to serve the fixtures from");
        return;
    };
    let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
    let base = format!("http://{lan}:{}", server.server_addr().to_ip().unwrap().port());
    let guide = big_guide(5 << 20);
    assert!(guide.len() > 5 << 20);
    let playlist = format!("#EXTM3U\n#EXTINF:-1 tvg-id=\"10781\" group-title=\"Sport\",SKY Sport F1\n{base}/daserste/master.m3u8\n");
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let body = match request.url() {
                "/guide.xml" => guide.clone(),
                "/de.m3u" => playlist.clone(),
                "/daserste/master.m3u8" => include_str!("../tests/fixtures/iptv/daserste-master.m3u8").to_string(),
                _ => {
                    let _ = request.respond(tiny_http::Response::from_string("no").with_status_code(404));
                    continue;
                }
            };
            let _ = request.respond(tiny_http::Response::from_string(body));
        }
    });

    // ffprobe stands in for what it says of a live 1080p channel; this test is about the guide.
    let dir = std::env::temp_dir().join(format!("rex-addons-iptv-guide-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ffprobe = dir.join("ffprobe");
    std::fs::write(&ffprobe, "#!/bin/sh\necho '{\"format\":{\"format_name\":\"hls\"},\"streams\":[{\"index\":0,\"codec_type\":\"video\",\"codec_name\":\"h264\",\"width\":1920,\"height\":1080},{\"index\":1,\"codec_type\":\"audio\",\"codec_name\":\"aac\"}]}'\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&ffprobe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let env = Env {
        addon: "iptv",
        source: include_str!("../community/addons/iptv/main.js"),
        hosts: Hosts::from(vec![lan.to_string()]),
        storage: Arc::new(Storage::open(dir.join("storage.json"))),
        prober: Arc::new(Prober::new(Some(ffprobe.to_string_lossy().into_owned()), "127.0.0.1:9".parse().unwrap())),
        calls: None, library: None,
    };
    let config = json!({"config": {"source": "custom", "playlist": format!("{base}/de.m3u"), "guide": format!("{base}/guide.xml"),
        "first_number": 500, "count": 5}, "last_sync": null});
    let answer = sandbox::call(&env, "items", &[config], sandbox::ITEMS);
    let _ = std::fs::remove_dir_all(&dir);
    let answer: Json = answer.unwrap();
    assert_eq!(answer["warnings"], json!([]), "{answer}");
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let guide = items[0]["channel"]["guide"].as_array().unwrap();
    assert_eq!(guide.len(), 12, "{}", items[0]["channel"]);
    assert_eq!(guide[0]["title"], "Formel 1: Großer Preis von Abu Dhabi");
}
