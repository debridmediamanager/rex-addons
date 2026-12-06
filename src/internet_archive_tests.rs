//! The internet-archive addon against archive.org's answers, served from this machine's network
//! address with the addon's links pointed there (the sandbox never fetches loopback).
//!
//! Recorded from archive.org on 2026-12-06 (tests/fixtures/internet-archive), with people's
//! details taken out (reviews dropped, email addresses and account names replaced): the
//! addon's own search for the two most downloaded films, and `/metadata/<id>` for both and for
//! the films a person might pick: Night.Of.The.Living.Dead_1080p (a feature with eight originals),
//! NightOfTheLivingDeadTrailer (outside feature_films, no licence, no year), night_of_the_living_dead
//! (taken down: `is_dark`, no metadata or files), InvasionOfTheBeeGirlsWidescreenQualityUpgrade
//! (subjects sexploitation and nudity, which only the most downloaded list leaves out),
//! feature_films (a collection, not a film) and an identifier archive.org has no item for, which it
//! answers `{}` with 200.
use std::net::{IpAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value as Json};

use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};

const SOURCE: &str = include_str!("../addons/internet-archive/main.js");
/// An identifier archive.org answers 503 for, as it does when it is busy.
const BUSY: &str = "busy_film";

fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/internet-archive")
}

struct Rig {
    /// The addon's name in the log, its own for each test.
    addon: String,
    base: String,
    hosts: Hosts,
    storage: Arc<Storage>,
    prober: Arc<Prober>,
    /// Each path and query the website was asked for.
    hits: Arc<Mutex<Vec<String>>>,
    path: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn rig(name: &str) -> Option<Rig> {
    let lan = lan_ip()?;
    let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
    let base = format!("http://{lan}:{}", server.server_addr().to_ip().unwrap().port());
    let hits: Arc<Mutex<Vec<String>>> = Arc::default();
    let served = hits.clone();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let url = request.url().to_string();
            served.lock().unwrap().push(url.clone());
            let path = url.split('?').next().unwrap_or("");
            let file = if path == "/advancedsearch.php" {
                Some(fixtures().join("advancedsearch-top2.json"))
            } else if let Some(id) = path.strip_prefix("/metadata/") {
                let id = percent_encoding::percent_decode_str(id).decode_utf8_lossy().into_owned();
                let file = fixtures().join("metadata").join(format!("{id}.json"));
                // archive.org answers `{}` for an identifier it has no item of.
                Some(if file.is_file() || id == BUSY { file } else { fixtures().join("metadata/this_id_does_not_exist_rex_test.json") })
            } else {
                None
            };
            let response = match file.and_then(|file| std::fs::read(file).ok()) {
                Some(body) => tiny_http::Response::from_data(body)
                    .with_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap()),
                None if path.ends_with(BUSY) => tiny_http::Response::from_data(b"busy".to_vec()).with_status_code(503),
                None => tiny_http::Response::from_data(b"no".to_vec()).with_status_code(404),
            };
            let _ = request.respond(response);
        }
    });
    let path = std::env::temp_dir().join(format!("rex-addons-ia-{name}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let prober = Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap()));
    Some(Rig {
        addon: format!("internet-archive-{name}"),
        base,
        hosts: Hosts::from(vec![lan.to_string()]),
        storage: Arc::new(Storage::open(path.clone())),
        prober,
        hits,
        path,
    })
}

impl Rig {
    fn source(&self) -> String {
        for constant in ["const SEARCH = \"https://archive.org/advancedsearch.php\";", "fetch(`https://archive.org/metadata/"] {
            assert!(SOURCE.contains(constant), "main.js no longer has {constant}");
        }
        SOURCE.replace("https://archive.org", &self.base)
    }

    fn run(&self, source: &str, method: &str, args: &[Json]) -> Result<Json, String> {
        let env = Env { addon: &self.addon, source, hosts: self.hosts.clone(), storage: self.storage.clone(), prober: self.prober.clone(), calls: None };
        sandbox::call(&env, method, args, sandbox::ITEMS)
    }

    /// What items() answers: `{items, warnings, restore, sync_again_in}`.
    fn answer(&self, config: Json) -> Result<Json, String> {
        self.run(&self.source(), "items", &[json!({"config": config})])
    }

    fn items(&self, config: Json) -> Vec<Json> {
        self.answer(config).unwrap()["items"].as_array().unwrap().clone()
    }

    fn open(&self, id: &str) -> Result<Json, String> {
        self.run(&self.source(), "open", &[json!(id)])
    }

    /// `js` run inside the addon's module, with its functions in reach.
    fn inside(&self, js: &str) -> Json {
        let source = self.source().replace("export default {", "const addon = {") + &format!("\nexport default {{ async items() {{ {js} }}, open() {{}} }};");
        self.run(&source, "items", &[]).unwrap()
    }

    fn logged(&self) -> Vec<String> {
        crate::app::recent(&self.addon, 300).as_array().unwrap().iter().map(|line| line["line"].as_str().unwrap().to_string()).collect()
    }

    fn hits(&self, prefix: &str) -> Vec<String> {
        self.hits.lock().unwrap().iter().filter(|hit| hit.starts_with(prefix)).cloned().collect()
    }
}

fn ids(items: &[Json]) -> Vec<&str> {
    items.iter().map(|item| item["id"].as_str().unwrap()).collect()
}

macro_rules! rig {
    ($name:expr) => {
        match rig($name) {
            Some(rig) => rig,
            None => {
                eprintln!("SKIP: no network address to serve the fixtures from");
                return;
            }
        }
    };
}

#[test]
fn picks_are_read_from_links_and_identifiers() {
    let rig = rig!("parse");
    let typed = json!([
        "https://archive.org/details/Night.Of.The.Living.Dead_1080p",
        "  ",
        "",
        // One entry with several, as an API caller may send them.
        "his_girl_friday, NightOfTheLivingDeadTrailer\nhttp://www.archive.org/details/his_girl_friday?autoplay=1#start",
        "https://archive.org/download/charlie_chaplin_film_fest/charlie_chaplin_film_fest.mp4",
        "https://archive.org/download/charlie_chaplin_film_fest/",
        "archive.org/embed/Popeye_forPresident",
        "https://ia800300.us.archive.org/27/items/TheGeneral_201403/The%20General.mp4",
        "https://archive.org/details/night%5Fof%5Fthe%5Fliving%5Fdead/",
        "https://example.com/details/his_girl_friday",
        "https://archive.org/details/@someone",
        "https://archive.org/search?query=noir",
        "not/an/id",
        42,
    ]);
    let answer = rig.inside(&format!("return picksOf({typed});"));
    assert_eq!(
        answer["picks"],
        json!([
            {"identifier": "Night.Of.The.Living.Dead_1080p"},
            {"identifier": "his_girl_friday"},
            {"identifier": "NightOfTheLivingDeadTrailer"},
            {"identifier": "charlie_chaplin_film_fest", "file": "charlie_chaplin_film_fest.mp4"},
            {"identifier": "charlie_chaplin_film_fest"},
            {"identifier": "Popeye_forPresident"},
            {"identifier": "TheGeneral_201403", "file": "The General.mp4"},
            {"identifier": "night_of_the_living_dead"},
        ])
    );
    assert_eq!(
        answer["refused"],
        json!(["https://example.com/details/his_girl_friday", "https://archive.org/details/@someone", "https://archive.org/search?query=noir", "not/an/id"])
    );
    // A single text instead of a list, and nothing at all.
    assert_eq!(rig.inside("return picksOf(\"his_girl_friday\");")["picks"], json!([{"identifier": "his_girl_friday"}]));
    assert_eq!(rig.inside("return picksOf(undefined);")["picks"], json!([]));
}

#[test]
fn picked_films_are_synced_beside_the_most_downloaded() {
    let rig = rig!("beside");
    let answer = rig.answer(json!({
        "count": 2,
        "picks": [
            "https://archive.org/details/night_of_the_living_dead",
            "https://archive.org/details/Night.Of.The.Living.Dead_1080p",
            "NightOfTheLivingDeadTrailer",
            // Also the second most downloaded: listed once.
            "https://archive.org/details/his_girl_friday",
            "https://archive.org/details/feature_films",
            // Tagged sexploitation and nudity: only the most downloaded list leaves that out.
            "InvasionOfTheBeeGirlsWidescreenQualityUpgrade",
            "this_id_does_not_exist_rex_test",
            "NightOfTheLivingDeadTrailer",
            "https://archive.org/films/noir",
        ],
    }))
    .unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(
        ids(items),
        ["ia-Night.Of.The.Living.Dead_1080p", "ia-NightOfTheLivingDeadTrailer", "ia-his_girl_friday", "ia-InvasionOfTheBeeGirlsWidescreenQualityUpgrade", "ia-charlie_chaplin_film_fest"]
    );
    let notld = &items[0];
    assert_eq!(notld["path"], "internet-archive/Night.Of.The.Living.Dead_1080p/Night.Of.The.Living.Dead_1080p.mp4");
    assert_eq!(notld["name"], "Night of the Living Dead (1968)");
    assert_eq!(notld["display"]["date"], "1968");
    assert!(notld["display"]["summary"].as_str().unwrap().starts_with("This is the full 1080p Blu-Ray rip"), "{notld}");
    assert_eq!(notld["display"]["thumb"], format!("{}/services/img/Night.Of.The.Living.Dead_1080p", rig.base));
    // A trailer outside feature_films, with no licence and no year: picked, so it is synced.
    assert_eq!(items[1]["name"], "Night of the living dead Trailer");
    assert!(items[1]["display"].get("date").is_none_or(Json::is_null), "{}", items[1]);

    // Why each pick left out was is what the app shows, in this order.
    assert_eq!(
        answer["warnings"],
        json!([
            "https://archive.org/films/noir: not an archive.org link or identifier, left out",
            "night_of_the_living_dead: archive.org has taken it down, left out",
            "feature_films: it is a collection item, not a film, left out",
            "this_id_does_not_exist_rex_test: archive.org has no item of that identifier, left out",
        ])
    );
    // Every pick is new, so each is asked back should it have been deleted in a Plex app.
    assert_eq!(
        answer["restore"],
        json!(["ia-Night.Of.The.Living.Dead_1080p", "ia-NightOfTheLivingDeadTrailer", "ia-his_girl_friday", "ia-InvasionOfTheBeeGirlsWidescreenQualityUpgrade"])
    );
    assert!(answer.get("sync_again_in").is_none());
    let logged = rig.logged();
    for line in ["4 of 7 films picked can be played", "2 of 2 films have one playable video", "night_of_the_living_dead: archive.org has taken it down, left out"] {
        assert!(logged.iter().any(|l| l.ends_with(line)), "no {line:?} in {logged:#?}");
    }
    assert_eq!(rig.hits("/advancedsearch.php").len(), 1);
    assert!(rig.hits("/advancedsearch.php")[0].contains("rows=2"));

    // The picked feature plays its best MP4, the 1080p PS3 file, and a listed film its own.
    assert_eq!(
        rig.open("ia-Night.Of.The.Living.Dead_1080p").unwrap()["url"],
        format!("{}/download/Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_PS3.mp4", rig.base)
    );
    assert_eq!(rig.open("ia-charlie_chaplin_film_fest").unwrap()["url"], format!("{}/download/charlie_chaplin_film_fest/charlie_chaplin_film_fest.mp4", rig.base));
    assert!(rig.open("ia-night_of_the_living_dead").unwrap_err().contains("not available"));

    // A pick archive.org answered is never asked for again; a dark one is, each sync. Picks kept
    // are not asked back again; his_girl_friday, no longer picked, is a listed film now.
    let before = rig.hits("/metadata/").len();
    let again = rig.answer(json!({"count": 2, "picks": ["Night.Of.The.Living.Dead_1080p", "night_of_the_living_dead"]})).unwrap();
    assert_eq!(rig.hits("/metadata/")[before..], ["/metadata/night_of_the_living_dead", "/metadata/his_girl_friday"]);
    assert_eq!(again["restore"], json!([]));
}

/// A link to one file of an item picks that file, named by archive.org's title for it; a link to its best file, or to a file that is
/// no video, picks the item.
#[test]
fn a_download_link_picks_its_file() {
    let rig = rig!("file");
    let answer = rig.answer(json!({"count": 0, "picks": [
        "https://archive.org/download/Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4",
        "https://archive.org/download/Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_PS3.mp4",
        "https://archive.org/download/NightOfTheLivingDeadTrailer/__ia_thumb.jpg",
        "https://archive.org/download/NightOfTheLivingDeadTrailer/no_such_file.mp4",
    ]}))
    .unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(ids(items), ["ia-Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4", "ia-Night.Of.The.Living.Dead_1080p", "ia-NightOfTheLivingDeadTrailer"]);
    assert_eq!(items[0]["path"], "internet-archive/Night.Of.The.Living.Dead_1080p/Night.Of.The.Living.Dead_1080p - NightOfTheLivingDead_iPod.mp4");
    assert_eq!(items[0]["name"], "Night of the Living Dead: iPod (1968)");
    assert_eq!(answer["warnings"], json!(["NightOfTheLivingDeadTrailer/no_such_file.mp4: archive.org's item has no file no_such_file.mp4, left out"]));
    assert_eq!(
        rig.open("ia-Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4").unwrap()["url"],
        format!("{}/download/Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4", rig.base)
    );
    // Its storage gone, the id still says what to play.
    rig.inside("storage.delete('m:Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4'); return null;");
    assert_eq!(
        rig.open("ia-Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4").unwrap()["url"],
        format!("{}/download/Night.Of.The.Living.Dead_1080p/NightOfTheLivingDead_iPod.mp4", rig.base)
    );
}

#[test]
fn no_picks_syncs_the_most_downloaded_as_before() {
    let rig = rig!("before");
    let items = rig.items(json!({"count": 2}));
    assert_eq!(ids(&items), ["ia-charlie_chaplin_film_fest", "ia-his_girl_friday"]);
    let answer = rig.answer(json!({"count": 2, "picks": []})).unwrap();
    assert_eq!(ids(answer["items"].as_array().unwrap()), ["ia-charlie_chaplin_film_fest", "ia-his_girl_friday"]);
    assert_eq!((&answer["warnings"], &answer["restore"]), (&json!([]), &json!([])));
}

/// count 0 is only the picks. With none that plays, an empty answer would leave the films from
/// before in rex, so the sync fails saying why instead.
#[test]
fn count_zero_syncs_only_the_picks() {
    let rig = rig!("only");
    let items = rig.items(json!({"count": 0, "picks": ["https://archive.org/details/NightOfTheLivingDeadTrailer"]}));
    assert_eq!(ids(&items), ["ia-NightOfTheLivingDeadTrailer"]);
    assert!(rig.hits("/advancedsearch.php").is_empty(), "{:?}", rig.hits(""));
    assert_eq!(
        rig.answer(json!({"count": 0})).unwrap_err().lines().next().unwrap(),
        "Most downloaded films to include is 0 and there are no films of your own: nothing to show"
    );
    assert_eq!(
        rig.answer(json!({"count": 0, "picks": ["feature_films"]})).unwrap_err().lines().next().unwrap(),
        "none of your own films can be played, and Most downloaded films to include is 0: see what was left out"
    );
}

/// A pick archive.org fails to answer for is a warning, and the addon asks to be synced again in
/// five minutes instead of the next day; what was answered is kept.
#[test]
fn a_pick_archive_org_failed_on_is_tried_again_soon() {
    let rig = rig!("busy");
    let answer = rig.answer(json!({"count": 0, "picks": [BUSY, "NightOfTheLivingDeadTrailer"]})).unwrap();
    assert_eq!(ids(answer["items"].as_array().unwrap()), ["ia-NightOfTheLivingDeadTrailer"]);
    assert_eq!(answer["warnings"], json!([format!("{BUSY}: archive.org answered 503 for {BUSY}; tried again in 5 minutes")]));
    assert_eq!(answer["sync_again_in"], 300);
    // Only archive.org failing: nothing to show is not the person's doing, and no error.
    let alone = rig.answer(json!({"count": 0, "picks": [BUSY]})).unwrap();
    assert_eq!((alone["items"].as_array().unwrap().len(), &alone["sync_again_in"]), (0, &json!(300)));
    assert_eq!(rig.hits(&format!("/metadata/{BUSY}")).len(), 2);
    assert_eq!(rig.hits("/metadata/NightOfTheLivingDeadTrailer").len(), 1);
}

/// A pick left out is looked at again every sync, so one archive.org fixes, or a rule that
/// changes, takes it in; a film kept from an older version of the rules is looked at again too.
#[test]
fn a_pick_left_out_is_looked_at_again() {
    let rig = rig!("again");
    rig.items(json!({"count": 0, "picks": ["NightOfTheLivingDeadTrailer", "feature_films"]}));
    rig.items(json!({"count": 0, "picks": ["NightOfTheLivingDeadTrailer", "feature_films"]}));
    assert_eq!(rig.hits("/metadata/feature_films").len(), 2);
    assert_eq!(rig.hits("/metadata/NightOfTheLivingDeadTrailer").len(), 1);
    rig.inside("storage.set('m:NightOfTheLivingDeadTrailer', {...storage.get('m:NightOfTheLivingDeadTrailer'), rules: 1}); return null;");
    rig.items(json!({"count": 0, "picks": ["NightOfTheLivingDeadTrailer"]}));
    assert_eq!(rig.hits("/metadata/NightOfTheLivingDeadTrailer").len(), 2);
}

/// A pick taken out of the list and put back is new again: asked back from a Plex deletion.
#[test]
fn a_pick_put_back_is_asked_back() {
    let rig = rig!("back");
    let picks = |list: Json| rig.answer(json!({"count": 0, "picks": list})).unwrap()["restore"].clone();
    assert_eq!(picks(json!(["NightOfTheLivingDeadTrailer", "his_girl_friday"])), json!(["ia-NightOfTheLivingDeadTrailer", "ia-his_girl_friday"]));
    assert_eq!(picks(json!(["NightOfTheLivingDeadTrailer", "his_girl_friday"])), json!([]));
    assert_eq!(picks(json!(["his_girl_friday"])), json!([]));
    assert_eq!(picks(json!(["his_girl_friday", "NightOfTheLivingDeadTrailer"])), json!(["ia-NightOfTheLivingDeadTrailer"]));
}

#[test]
fn a_pick_taken_out_is_forgotten() {
    let rig = rig!("forget");
    rig.items(json!({"count": 0, "picks": ["NightOfTheLivingDeadTrailer"]}));
    assert!(rig.inside("return storage.get('m:NightOfTheLivingDeadTrailer');").is_object());
    rig.items(json!({"count": 0, "picks": ["his_girl_friday"]}));
    assert!(rig.inside("return storage.get('m:NightOfTheLivingDeadTrailer') ?? null;").is_null());
}
