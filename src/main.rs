//! rex-addons: runs JavaScript addons in QuickJS sandboxes and feeds what they return to rex,
//! each addon one source of rex's feed API.
#[cfg(test)]
mod addon_tests;
mod addons;
mod app;
#[cfg(test)]
mod calls_tests;
mod check;
mod git;
#[cfg(test)]
mod internet_archive_tests;
#[cfg(test)]
mod iptv_guide_tests;
#[cfg(test)]
mod local_files_tests;
#[cfg(test)]
mod channels_tests;
mod net;
#[cfg(test)]
mod peertube_podcasts_tests;
mod platforms;
mod posters;
mod probe;
mod probes;
mod repos;
#[cfg(test)]
mod retired_tests;
mod sandbox;
mod server;
#[cfg(test)]
mod sign_in_tests;
#[cfg(test)]
mod spotify_addon_tests;
#[cfg(test)]
mod subtitle_tests;
mod subtitles;
mod translations;
#[cfg(test)]
mod youtube_tests;
#[cfg(test)]
mod zurg_tests;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "rex-addons --listen 127.0.0.1:32410 --rex http://127.0.0.1:32400 --data <dir> [--advertise <url>] [--ffprobe <path>] [--bundled <dir>] [--dev <dir>] [--default-repo <url>]...

  --listen   where the management API and the byte paths rex reads answer (default 127.0.0.1:32410)
  --advertise  the address rex reads that listener at, such as http://rex-addons:32410, where rex runs in another container (default the --listen address)
  --rex      rex's address (default http://127.0.0.1:32400)
  --data     where installed addons, their settings and storage are kept (default ./rex-addons-data)
  --ffprobe  the ffprobe that checks each item once; without it rex holds every item unshown
  --bundled  addons installed on the first start and updated when a newer version is bundled
  --dev      addons installed on start, and again, then synced, whenever their manifest.json or main.js changes
  --default-repo  an addon repository added once, the first time it is given; repeatable
  --device-name   accepted and ignored: older hosts named this device by it for a sign-in kind 0.9 removed

  REX_ADDONS_TOKEN  when set, every /api/ request must carry Authorization: Bearer <it>
  REX_PLATFORMS_SOCKET  optional path to rex-platforms worker.sock (requires REX_ADDONS_TOKEN)
  REX_POSTERS_TOKEN  optional rex owner token for /posters (also requires REX_ADDONS_TOKEN)
  REX_FEED_TOKEN    rex's own REX_FEED_TOKEN, where rex was started with one

rex-addons check <addon folder> [--config '<json>'] [--open <item id>] [--ffprobe <path>] [--data <dir>]
  tries an addon once, without rex: rex-addons check --help says more";

fn main() {
    let mut listen: SocketAddr = "127.0.0.1:32410".parse().unwrap();
    let mut rex = "http://127.0.0.1:32400".to_string();
    let mut data = PathBuf::from("rex-addons-data");
    let mut advertise = None;
    let (mut ffprobe, mut bundled, mut dev, mut defaults) = (None, None, None, Vec::new());
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().map(String::as_str) == Some("check") {
        if all.iter().any(|arg| arg == "--help" || arg == "-h") {
            println!("{}", check::USAGE);
            return;
        }
        std::process::exit(check::run(&all[1..]));
    }
    let mut args = all.into_iter();
    while let Some(flag) = args.next() {
        if matches!(flag.as_str(), "-h" | "--help") {
            println!("{USAGE}");
            return;
        }
        if flag == "--version" {
            println!("rex-addons {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        let Some(value) = args.next() else {
            eprintln!("{flag} needs a value\n\n{USAGE}");
            std::process::exit(2);
        };
        match flag.as_str() {
            "--listen" => {
                listen = value.parse().unwrap_or_else(|_| {
                    eprintln!("--listen {value}: give an address and port, such as 127.0.0.1:32410");
                    std::process::exit(2)
                })
            }
            "--advertise" => {
                advertise = Some(net::advertised(&value).unwrap_or_else(|| {
                    eprintln!("--advertise {value}: give the address rex reaches this host at, such as http://rex-addons:32410");
                    std::process::exit(2)
                }))
            }
            "--rex" => rex = value,
            "--data" => data = value.into(),
            "--ffprobe" => ffprobe = Some(value),
            "--bundled" => bundled = Some(PathBuf::from(value)),
            "--dev" => dev = Some(PathBuf::from(value)),
            "--default-repo" => defaults.push(value),
            // Apps written for hosts before 0.9 still pass it.
            "--device-name" => {}
            _ => {
                eprintln!("unknown flag {flag}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if !rex.starts_with("http://") && !rex.starts_with("https://") {
        eprintln!("--rex {rex}: give rex's http(s) address");
        std::process::exit(2);
    }
    let server = tiny_http::Server::http(listen).unwrap_or_else(|e| {
        eprintln!("cannot listen on {listen}: {e}");
        std::process::exit(1)
    });
    let app = app::App::new(data, rex, listen, ffprobe, bundled.as_deref());
    if let Some(advertise) = advertise {
        let _ = app.advertise.set(advertise);
    }
    app::log("host", &format!("rex-addons {} on {listen}, rex at {}, {} addons", env!("CARGO_PKG_VERSION"), app.rex, app.addons.lock().unwrap().len()));
    app.start_repos(&defaults);
    if let Some(dev) = dev {
        app.watch_dev(dev);
    }
    if app.prober.bin.is_none() {
        app::warn("host", "no --ffprobe: rex holds every item it is sent until it is probed, so nothing shows in Plex");
    }
    // An environment variable, never a flag: other programs on the device can read flags.
    let token = std::env::var("REX_ADDONS_TOKEN").ok().filter(|t| !t.is_empty());
    if token.is_none() {
        app::warn("host", "no REX_ADDONS_TOKEN: the management API is open to every program on this device");
    }
    let scheduler = app.clone();
    let mut registered = false;
    std::thread::spawn(move || loop {
        registered = registered || scheduler.reregister();
        let due = scheduler.due();
        // rex may start after this host: nothing is tried, and nothing counts as failed, until it answers.
        if !due.is_empty() && scheduler.rex_reachable() {
            for (id, reason) in due {
                scheduler.start_sync(&id, false, reason);
            }
        }
        for id in scheduler.due_repos() {
            let app = scheduler.clone();
            std::thread::spawn(move || {
                let _ = app.refresh_repo(&id);
            });
        }
        std::thread::sleep(Duration::from_secs(10));
    });
    server::serve(app, server, token);
}
