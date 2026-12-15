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
use std::collections::HashMap;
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

/// What archive.org answers for an identifier's metadata in place of its fixture, from the next
/// request on: as it changes between two syncs.
#[derive(Clone)]
enum Served {
    /// Another recording of the item, such as one with a file the uploader added since.
    File(PathBuf),
    /// A failure, as 503 when archive.org is busy.
    Status(u16),
    /// A recording padded with trailing whitespace to this many bytes, as large as archive.org's
    /// answer for an item of tens of thousands of files.
    Padded(PathBuf, usize),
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
    served: Arc<Mutex<HashMap<String, Served>>>,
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
    let overrides: Arc<Mutex<HashMap<String, Served>>> = Arc::default();
    let (logged, answers) = (hits.clone(), overrides.clone());
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let url = request.url().to_string();
            logged.lock().unwrap().push(url.clone());
            let path = url.split('?').next().unwrap_or("");
            let id = path.strip_prefix("/metadata/").map(|id| percent_encoding::percent_decode_str(id).decode_utf8_lossy().into_owned());
            let json = || tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
            match id.and_then(|id| answers.lock().unwrap().get(&id).cloned()) {
                Some(Served::File(file)) => {
                    let _ = request.respond(tiny_http::Response::from_data(std::fs::read(file).unwrap()).with_header(json()));
                    continue;
                }
                Some(Served::Status(code)) => {
                    let _ = request.respond(tiny_http::Response::from_data(b"busy".to_vec()).with_status_code(code));
                    continue;
                }
                Some(Served::Padded(file, size)) => {
                    let mut body = std::fs::read(file).unwrap();
                    body.resize(size.max(body.len()), b' ');
                    let _ = request.respond(tiny_http::Response::from_data(body).with_header(json()));
                    continue;
                }
                None => {}
            }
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
        served: overrides,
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
        let env = Env { addon: &self.addon, source, hosts: self.hosts.clone(), storage: self.storage.clone(), prober: self.prober.clone(), calls: None, library: None };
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

    /// archive.org answers `served` for `identifier` from now on; `None` is its fixture again.
    fn serve(&self, identifier: &str, served: Option<Served>) {
        let mut answers = self.served.lock().unwrap();
        match served {
            Some(served) => answers.insert(identifier.to_string(), served),
            None => answers.remove(identifier),
        };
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

// Shows. Recorded from archive.org on 2026-12-06 as well, scrubbed the same way: Dragnet1951 (56
// episodes named `Dragnet/Season 1/Dragnet (1951) - S01E01 - The Human Bomb.mp4`, the item a
// person picked and saw one episode of), wrestling as archive.org has it -- whole years of weekly
// shows named by air date in several orders (wcw.-pro.-wrestling.-complete_202406 `01.06.96`,
// nwa.-wcw-.worldwide_complete `1990.01.06` with an episode in two files, WAR-1997 `1997-01-06`
// with no show name at all, sep.-1995 `SEP. 04, 1995`, wwf-1999-complete-collection with six
// shows in one item), a season of S01E01 files (wwf-superstars-s1, in two spellings), AVIs
// archive.org made MP4s of (hulk-hogans-...), single broadcasts per item (superstars11087,
// wwf-superstars-january-5-1997, 1986-01-04-e-330-mid-south-wrestling, ...) and an item of four
// unnumbered files (Prime-Time-Wrestling-Sept-1989).

fn by_id<'a>(items: &'a [Json], id: &str) -> &'a Json {
    items.iter().find(|item| item["id"] == id).unwrap_or_else(|| panic!("no {id} in {:#?}", ids(items)))
}

fn placement(item: &Json) -> (String, i64, i64) {
    (item["name"].as_str().unwrap().to_string(), item["season"].as_i64().unwrap(), item["episode"].as_i64().unwrap())
}

/// The item a person picked and saw one episode of: each of its 56 videos is an episode of
/// Dragnet (1951), on the season and number its name gives, titled after it.
#[test]
fn an_item_of_numbered_episodes_is_a_show() {
    let rig = rig!("dragnet");
    let answer = rig.answer(json!({"count": 0, "picks": ["https://archive.org/details/Dragnet1951"]})).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 56, "{:#?}", ids(items));
    assert!(items.iter().all(|item| item["kind"] == "episode" && item["name"] == "Dragnet (1951)"), "{items:#?}");
    let first = by_id(items, "ia-Dragnet1951/Dragnet/Season 1/Dragnet (1951) - S01E01 - The Human Bomb.mp4");
    assert_eq!(placement(first), ("Dragnet (1951)".into(), 1, 1));
    assert_eq!(first["path"], "internet-archive/Dragnet1951/Dragnet/Season 1/Dragnet (1951) - S01E01 - The Human Bomb.mp4");
    assert_eq!(first["release"], "internet-archive/Dragnet1951");
    assert_eq!(first["display"]["title"], "The Human Bomb");
    assert_eq!(first["display"]["show"]["title"], "Dragnet (1951)");
    assert_eq!(first["display"]["show"]["poster"], format!("{}/services/img/Dragnet1951", rig.base));
    assert!(first["display"]["show"]["summary"].as_str().unwrap().starts_with("All the episodes of the original Dragnet"), "{first}");
    assert!(first["display"]["thumb"].as_str().unwrap().starts_with(&format!("{}/download/Dragnet1951/Dragnet1951.thumbs/Dragnet/Season%201/", rig.base)), "{first}");
    assert!(first.get("ids").is_none() && first.get("part").is_none(), "{first}");
    // Numbers as the files give them, gaps and all.
    let last = by_id(items, "ia-Dragnet1951/Dragnet/Season 8/Dragnet (1951) - S08E04 - The Big Oskar.mp4");
    assert_eq!(placement(last), ("Dragnet (1951)".into(), 8, 4));
    let mut spots: Vec<_> = items.iter().map(|item| (item["season"].as_i64().unwrap(), item["episode"].as_i64().unwrap())).collect();
    spots.sort();
    spots.dedup();
    assert_eq!(spots.len(), 56);
    // Each a new title, asked back from a Plex deletion; plays from its own folder.
    assert_eq!(answer["restore"].as_array().unwrap().len(), 56);
    assert_eq!(
        rig.open("ia-Dragnet1951/Dragnet/Season 1/Dragnet (1951) - S01E01 - The Human Bomb.mp4").unwrap()["url"],
        format!("{}/download/Dragnet1951/Dragnet/Season%201/Dragnet%20(1951)%20-%20S01E01%20-%20The%20Human%20Bomb.mp4", rig.base)
    );
    assert!(rig.logged().iter().any(|line| line.ends_with("56 episodes of 1 shows picked")), "{:#?}", rig.logged());
}

/// A person who picked Dragnet on 1.2.0 has it kept as one film: the new rules look at it again.
#[test]
fn a_show_kept_as_a_film_by_an_older_version_becomes_its_episodes() {
    let rig = rig!("upgrade");
    rig.inside(
        "storage.set('m:Dragnet1951', {rules: 2, key: 'Dragnet1951', identifier: 'Dragnet1951', file: 'Dragnet/Season 7/Dragnet (1951) - S07E28 - The Big War.mp4', title: 'Dragnet ( 1951)', year: '1951'}); \
         storage.set('brought', ['Dragnet1951']); storage.set('listed', ['Dragnet1951']); return null;",
    );
    let answer = rig.answer(json!({"count": 0, "picks": ["Dragnet1951"]})).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 56);
    assert!(!ids(items).contains(&"ia-Dragnet1951"));
    assert_eq!(rig.hits("/metadata/Dragnet1951").len(), 1);
    // Picked before, so not asked back from a Plex deletion.
    assert_eq!(answer["restore"], json!([]));
}

/// Weekly wrestling as archive.org has it: a season per year, numbered by month and day so a
/// broadcast keeps its number whatever else is picked, titled by its air date.
#[test]
fn dated_broadcasts_are_a_season_per_year() {
    let rig = rig!("dated");
    let items = rig.items(json!({"count": 0, "picks": [
        "https://archive.org/details/wcw.-pro.-wrestling.-complete_202406",
        "https://archive.org/details/nwa.-wcw-.worldwide_complete",
        "https://archive.org/details/WAR-1997",
        "https://archive.org/details/sep.-1995",
    ]}));
    assert_eq!(items.len(), 51 + 31 + 50 + 4);
    let wcw = by_id(&items, "ia-wcw.-pro.-wrestling.-complete_202406/WCW.Pro.Wrestling.01.06.96.mp4");
    assert_eq!(placement(wcw), ("WCW Pro Wrestling".into(), 1996, 106));
    assert_eq!((&wcw["display"]["title"], &wcw["display"]["date"]), (&json!("January 6, 1996"), &json!("1996-01-06")));
    assert_eq!(placement(by_id(&items, "ia-wcw.-pro.-wrestling.-complete_202406/WCW.Pro.Wrestling.12.29.96.mp4")), ("WCW Pro Wrestling".into(), 1996, 1229));
    // An M4V original plays the MP4 archive.org made of it, and is named after the M4V.
    let nwa = by_id(&items, "ia-nwa.-wcw-.worldwide_complete/1990.01.27.NWA,Worldwide.m4v");
    assert_eq!(placement(nwa), ("NWA Worldwide".into(), 1990, 127));
    assert_eq!(nwa["path"], "internet-archive/nwa.-wcw-.worldwide_complete/1990.01.27.NWA,Worldwide.mp4");
    assert_eq!(
        rig.open("ia-nwa.-wcw-.worldwide_complete/1990.01.27.NWA,Worldwide.m4v").unwrap()["url"],
        format!("{}/download/nwa.-wcw-.worldwide_complete/1990.01.27.NWA%2CWorldwide.mp4", rig.base)
    );
    // A broadcast in two files is one episode in two parts.
    let halves: Vec<_> = ["1990.07.28.NWA.Worldwide(1).mp4", "1990.07.28.NWA.Worldwide(2).mp4"]
        .iter()
        .map(|file| by_id(&items, &format!("ia-nwa.-wcw-.worldwide_complete/{file}")))
        .collect();
    assert_eq!(halves.iter().map(|item| (placement(item), item["part"].as_i64().unwrap())).collect::<Vec<_>>(), [
        (("NWA Worldwide".into(), 1990, 728), 1),
        (("NWA Worldwide".into(), 1990, 728), 2)
    ]);
    assert!(nwa.get("part").is_none());
    // Files named only by their date: the show is the item's title without its year.
    assert_eq!(placement(by_id(&items, "ia-WAR-1997/1997-01-06.mp4")), ("WAR".into(), 1997, 106));
    assert_eq!(placement(by_id(&items, "ia-sep.-1995/SEP. 04, 1995.mp4")), ("WCW Monday Nitro Chasing That W".into(), 1995, 904));
}

/// A year of six shows in one item is six shows.
#[test]
fn an_item_of_several_shows_is_each_of_them() {
    let rig = rig!("mixed");
    let items = rig.items(json!({"count": 0, "picks": ["wwf-1999-complete-collection"]}));
    assert_eq!(items.len(), 240);
    let mut shows: Vec<_> = items.iter().map(|item| item["name"].as_str().unwrap()).collect();
    shows.sort();
    shows.dedup();
    assert_eq!(shows, ["Sunday Night HeAT", "WWF Metal", "WWF RAW is WAR", "WWF Shotgun Saturday Night", "WWF Smackdown", "WWF Superstars"]);
    assert_eq!(placement(by_id(&items, "ia-wwf-1999-complete-collection/1999-01-04 WWF RAW is WAR.mp4")), ("WWF RAW is WAR".into(), 1999, 104));
    // A pay-per-view, the only one of its name, goes on the item's biggest show.
    assert_eq!(placement(by_id(&items, "ia-wwf-1999-complete-collection/1999-01-24 Royal Rumble.mp4")).0, "WWF RAW is WAR");
}

/// Items of one show join it by its name, whatever each item holds: a season of S01E01 files in
/// two spellings, and broadcasts one per item, dated in their titles.
#[test]
fn single_broadcasts_join_their_show() {
    let rig = rig!("join");
    let answer = rig.answer(json!({"count": 0, "picks": [
        "https://archive.org/details/wwf-superstars-s1",
        "https://archive.org/details/superstars11087",
        "https://archive.org/details/wwf-superstars-january-5-1997",
        "https://archive.org/details/1986-01-04-e-330-mid-south-wrestling",
        "https://archive.org/details/nwa-georgia-championship-wrestling-february-28th-1982",
        "https://archive.org/details/world-class-championship-wrestling-january-9-1987-most",
    ]}))
    .unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 17 + 5);
    assert_eq!(placement(by_id(items, "ia-wwf-superstars-s1/Wwf Superstars - S01e06 - Wwf Superstars Of Wrestling 6.mp4")), ("WWF Superstars".into(), 1, 6));
    // A single broadcast keeps its item's id, as a film did, and its item's description.
    let one = by_id(items, "ia-superstars11087");
    assert_eq!(placement(one), ("WWF Superstars".into(), 1987, 110));
    assert_eq!(one["path"], "internet-archive/superstars11087/superstars11087.mp4");
    assert_eq!((&one["display"]["title"], &one["display"]["date"]), (&json!("January 10, 1987"), &json!("1987-01-10")));
    assert!(one["display"]["summary"].as_str().unwrap().starts_with("Junkyard Dog"), "{one}");
    // The show's poster is its first item's; its summary is said on the show's first episode only.
    assert_eq!(one["display"]["show"]["poster"], format!("{}/services/img/wwf-superstars-s1", rig.base));
    let shown: Vec<_> = items.iter().filter(|item| item["name"] == "WWF Superstars").collect();
    assert!(shown[0]["display"]["show"]["summary"].is_string(), "{:#}", shown[0]);
    assert!(shown[1..].iter().all(|item| item["display"]["show"].get("summary").is_none()), "{shown:#?}");
    assert_eq!(placement(by_id(items, "ia-wwf-superstars-january-5-1997")), ("WWF Superstars".into(), 1997, 105));
    assert_eq!(placement(by_id(items, "ia-1986-01-04-e-330-mid-south-wrestling")), ("Mid South Wrestling".into(), 1986, 104));
    assert_eq!(placement(by_id(items, "ia-nwa-georgia-championship-wrestling-february-28th-1982")), ("NWA Georgia Championship Wrestling".into(), 1982, 228));
    assert_eq!(placement(by_id(items, "ia-world-class-championship-wrestling-january-9-1987-most")), ("World Class Championship Wrestling".into(), 1987, 109));
    assert_eq!(rig.open("ia-superstars11087").unwrap()["url"], format!("{}/download/superstars11087/Superstars%201-10-87.mp4", rig.base));
}

/// AVIs archive.org made MP4s of play the MP4; files numbered and nothing else are titled by number.
#[test]
fn an_episode_plays_the_mp4_archive_org_made_of_it() {
    let rig = rig!("avi");
    let items = rig.items(json!({"count": 0, "picks": ["hulk-hogans-celebrity-championship-wrestling-s-01-e-04_202405"]}));
    assert_eq!(items.len(), 8);
    let third = by_id(&items, "ia-hulk-hogans-celebrity-championship-wrestling-s-01-e-04_202405/Hulk Hogans Celebrity Championship Wrestling S01E03.avi");
    // The item title's spelling of the show its files name.
    assert_eq!(placement(third), ("Hulk Hogan's Celebrity Championship Wrestling".into(), 1, 3));
    assert_eq!(third["display"]["title"], "Episode 3");
}

/// A name before the link makes any pick a show, and puts picks in it: unnumbered files are
/// numbered in their order, and in a show of numbered ones go to Specials.
#[test]
fn a_name_before_a_link_makes_it_a_show() {
    let rig = rig!("named");
    // Without one, four unnumbered videos are one film, as before.
    let film = rig.items(json!({"count": 0, "picks": ["https://archive.org/details/Prime-Time-Wrestling-Sept-1989"]}));
    assert_eq!(ids(&film), ["ia-Prime-Time-Wrestling-Sept-1989"]);
    assert!(film[0].get("kind").is_none());
    let items = rig.items(json!({"count": 0, "picks": [
        "Prime Time Wrestling: https://archive.org/details/Prime-Time-Wrestling-Sept-1989",
        "https://archive.org/details/Dragnet1951",
        "Dragnet (1951): NightOfTheLivingDeadTrailer",
        // Another name for an item that is a show: the name given wins.
        "Superstars of Wrestling: superstars11087",
    ]}));
    let prime: Vec<_> = items.iter().filter(|item| item["name"] == "Prime Time Wrestling").collect();
    assert_eq!(
        prime.iter().map(|item| (item["id"].as_str().unwrap(), item["season"].as_i64().unwrap(), item["episode"].as_i64().unwrap())).collect::<Vec<_>>(),
        [
            ("ia-Prime-Time-Wrestling-Sept-1989/01 Prime Time Wrestling Sept 1989.mp4", 1, 1),
            ("ia-Prime-Time-Wrestling-Sept-1989/02 Prime Time Wrestling Sept 1989.mp4", 1, 2),
            ("ia-Prime-Time-Wrestling-Sept-1989/03 Prime Time Wrestling Sept 1989.mp4", 1, 3),
            ("ia-Prime-Time-Wrestling-Sept-1989/04 Prime Time Wrestling Sept 1989.mp4", 1, 4),
        ]
    );
    let special = by_id(&items, "ia-NightOfTheLivingDeadTrailer");
    assert_eq!(placement(special), ("Dragnet (1951)".into(), 0, 1));
    assert_eq!(special["display"]["title"], "Night of the living dead Trailer");
    assert_eq!(placement(by_id(&items, "ia-superstars11087")), ("Superstars of Wrestling".into(), 1987, 110));
    assert_eq!(items.len(), 4 + 56 + 1 + 1);
}

/// A download link to one episode of a show is that episode, on its show.
#[test]
fn a_download_link_picks_one_episode() {
    let rig = rig!("episode");
    let items = rig.items(json!({"count": 0, "picks": [
        "https://archive.org/download/Dragnet1951/Dragnet%2FSeason%202%2FDragnet%20(1951)%20-%20S02E07%20-%20The%20Big%20.22%20Rifle%20for%20Christmas.mp4",
        // The AVI's MP4 by its own link, and the AVI: one episode.
        "https://archive.org/download/hulk-hogans-celebrity-championship-wrestling-s-01-e-04_202405/Hulk%20Hogans%20Celebrity%20Championship%20Wrestling%20S01E02.avi",
    ]}));
    assert_eq!(
        ids(&items),
        [
            "ia-Dragnet1951/Dragnet/Season 2/Dragnet (1951) - S02E07 - The Big .22 Rifle for Christmas.mp4",
            "ia-hulk-hogans-celebrity-championship-wrestling-s-01-e-04_202405/Hulk Hogans Celebrity Championship Wrestling S01E02.avi",
        ]
    );
    assert_eq!(placement(&items[0]), ("Dragnet (1951)".into(), 2, 7));
    assert_eq!(items[0]["display"]["title"], "The Big .22 Rifle for Christmas");
}

#[test]
fn names_say_what_an_episode_is() {
    let rig = rig!("names");
    let read = |name: &str, day_first: bool| rig.inside(&format!("return numbering({}, {day_first});", json!(name)));
    // From archive.org titles and file names.
    for (name, day_first, season, episode, show, title) in [
        ("AEW Saturday Night Dynamite 23-10-21", true, 2021, 1023, "AEW Saturday Night Dynamite", "October 23, 2021"),
        ("Mat Men Ep. 260 - Lack of Superstars is hurting WWE", false, 1, 260, "Mat Men", "Lack of Superstars is hurting WWE"),
        ("The Wrestling Kennection - Episode #86", false, 1, 86, "The Wrestling Kennection", "Episode 86"),
        ("Monday_Night_Raw_2002_01_14_HD", false, 2002, 114, "Monday Night Raw", "January 14, 2002"),
        ("MSW.1981.12.03 Mid South Wrestling EP 117_original", false, 1981, 1203, "MSW Mid South Wrestling", "December 3, 1981"),
        ("Full House S01E01 Pilot", false, 1, 1, "Full House", "Pilot"),
    ] {
        let found = read(name, day_first);
        assert_eq!((&found["season"], &found["episode"], &found["show"], &found["title"]), (&json!(season), &json!(episode), &json!(show), &json!(title)), "{name}: {found}");
    }
    for name in ["NightOfTheLivingDead_1080p", "WWF Royal Rumble 1999 CD 1", "Plan 9 from Outer Space", "Prime Time Wrestling - Sept 1989"] {
        assert_eq!(read(name, false)["numbered"], false, "{name}");
    }
    // A name before a colon names the show; a link's own colon does not.
    let answer = rig.inside("return picksOf(['WWF Superstars: https://archive.org/details/superstars11087 wwf-superstars-s1', 'https://archive.org/details/Dragnet1951\\nPrime Time Wrestling : Prime-Time-Wrestling-Sept-1989', 'NWA/WCW Worldwide: nwa.-wcw-.worldwide_complete']);");
    assert_eq!(
        answer["picks"],
        json!([
            {"identifier": "superstars11087", "show": "WWF Superstars"},
            {"identifier": "wwf-superstars-s1", "show": "WWF Superstars"},
            {"identifier": "Dragnet1951"},
            {"identifier": "Prime-Time-Wrestling-Sept-1989", "show": "Prime Time Wrestling"},
            {"identifier": "nwa.-wcw-.worldwide_complete", "show": "NWA/WCW Worldwide"},
        ])
    );
}

/// Episodes' probes are kept from one sync to the next, and forgotten with their show.
#[test]
fn episodes_are_remembered_with_their_show() {
    let rig = rig!("keep");
    rig.items(json!({"count": 0, "picks": ["sep.-1995"]}));
    rig.inside("storage.set('p:sep.-1995/SEP. 04, 1995.mp4', {format: {}}); return null;");
    rig.items(json!({"count": 0, "picks": ["sep.-1995"]}));
    assert!(rig.inside("return storage.get('p:sep.-1995/SEP. 04, 1995.mp4') ?? null;").is_object());
    rig.items(json!({"count": 0, "picks": ["his_girl_friday"]}));
    assert!(rig.inside("return storage.get('p:sep.-1995/SEP. 04, 1995.mp4') ?? null;").is_null());
}

// Shows as archive.org has them in other uploads, recorded on 2026-12-06 and trimmed to a few files
// each: Bonanza_pd (`Bonanza s01e19.mp4` beside `BonanzaS02e02.mp4`), theloneranger_201705
// (`s01e03TheLoneRangersTriumph.mp4` among `s01e01_EntertheLoneRanger.mp4`), miss-marple-1984-92
// (`S01Ep01 The Body in the Library (Part One).mp4`), wild-kratts-season-1-s-01-e-01-mom-of-a-croc
// (`Wild Kratts Season 1_S01E01_Mom of a Croc.mp4`), TeleElxTeleNit (`2009/Mes10/09.10.30.TelenitViernes`,
// year first, beside `2013/Mes05/13.05.20TelenitLunes`), doctor-who_202210 (`S21E12 - Resurrection of
// the Daleks, Part Four.mkv` and `Part Three`) and total-drama-all-episodes (a folder per show of
// `01. Total Drama Island - Episode 1 - ....mp4`, an alternative ending on an episode's number, the
// same folder again under `Total Drama/`, and Total DramaRama's `001. Total DramaRama - S01E01 - ...`).

/// A letter touching the number (BonanzaS02e02, s01e03TheLone...) and S01Ep01 are numbers too: on
/// 1.3.0 they were unnumbered, in Specials or the whole item one film.
#[test]
fn episode_numbers_touching_letters_or_written_ep_are_read() {
    let rig = rig!("touching");
    let items = rig.items(json!({"count": 0, "picks": ["Bonanza_pd", "theloneranger_201705", "miss-marple-1984-92"]}));
    assert_eq!(placement(by_id(&items, "ia-Bonanza_pd/BonanzaS02e02.mp4")), ("Bonanza".into(), 2, 2));
    assert_eq!(placement(by_id(&items, "ia-Bonanza_pd/Bonanza s01e19.mp4")), ("Bonanza".into(), 1, 19));
    let triumph = by_id(&items, "ia-theloneranger_201705/s01e03TheLoneRangersTriumph.mp4");
    assert_eq!(placement(triumph), ("The Lone Ranger TV Show".into(), 1, 3));
    assert_eq!(triumph["display"]["title"], "TheLoneRangersTriumph");
    let marple = by_id(&items, "ia-miss-marple-1984-92/Agatha Christie's Miss Marple (1984 - 92)/01 The Body in the Library (1984)/S01Ep02 The Body in the Library (Part Two).mp4");
    assert_eq!((marple["season"].as_i64(), marple["episode"].as_i64()), (Some(1), Some(2)));
    assert!(items.iter().all(|item| item["kind"] == "episode" && item["season"] != 0), "{items:#?}");
}

/// `Wild Kratts Season 1_S01E01`: the season is not the show's name, so one show, not one a season.
#[test]
fn a_season_in_a_file_name_is_not_its_show() {
    let rig = rig!("season-name");
    let items = rig.items(json!({"count": 0, "picks": ["wild-kratts-season-1-s-01-e-01-mom-of-a-croc"]}));
    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|item| item["name"] == "Wild Kratts"), "{items:#?}");
    assert_eq!(placement(by_id(&items, "ia-wild-kratts-season-1-s-01-e-01-mom-of-a-croc/Wild Kratts Season 2_S02E01_Fireflies.mp4")), ("Wild Kratts".into(), 2, 1));
}

/// Dates in year folders (`2009/Mes10/09.10.30`) are year first: on 1.3.0, `13.05.20` made the item
/// day first and 09.10.30 was October 9, 1930.
#[test]
fn year_folders_say_dates_are_year_first() {
    let rig = rig!("year-first");
    let items = rig.items(json!({"count": 0, "picks": ["TeleElxTeleNit"]}));
    let first = by_id(&items, "ia-TeleElxTeleNit/2009/Mes10/09.10.30.TelenitViernes.flv");
    assert_eq!((first["season"].as_i64(), first["episode"].as_i64()), (Some(2009), Some(1030)));
    assert_eq!((&first["display"]["title"], &first["display"]["date"]), (&json!("October 30, 2009"), &json!("2009-10-30")));
    let next = by_id(&items, "ia-TeleElxTeleNit/2009/Mes11/09.11.02.TelenitLunes.flv");
    assert_eq!(next["display"]["date"], "2009-11-02");
    // Without a folder to say so, day first as before.
    assert_eq!(rig.inside("return numbering('AEW Saturday Night Dynamite 23-10-21', dateOrder(['AEW Saturday Night Dynamite 23-10-21']));")["date"], "2021-10-23");
    assert_eq!(rig.inside("return numbering('WCW.Pro.Wrestling.01.06.96', dateOrder(['WCW.Pro.Wrestling.01.06.96']));")["date"], "1996-01-06");
}

/// Parts written as words (Part Three, Part Four) are in that order, not the file names'.
#[test]
fn parts_written_as_words_are_in_order() {
    let rig = rig!("part-words");
    let items = rig.items(json!({"count": 0, "picks": ["doctor-who_202210"]}));
    let part = |file: &str| {
        let item = by_id(&items, &format!("ia-doctor-who_202210/{file}"));
        (placement(item), item["part"].as_i64())
    };
    assert_eq!(part("S21E12 - Resurrection of the Daleks, Part Three.mkv"), (("Doctor Who".into(), 21, 12), Some(1)));
    assert_eq!(part("S21E12 - Resurrection of the Daleks, Part Four.mkv"), (("Doctor Who".into(), 21, 12), Some(2)));
    assert_eq!(part("S21E11 - Resurrection of the Daleks, Part One.mkv"), (("Doctor Who".into(), 21, 11), Some(1)));
}

/// A folder per show, each file led by its index in the folder (`01. Total Drama Island - Episode
/// 1 - ...`): each folder's show is its own, and no file is a part of another's episode. On 1.3.0 the
/// index made `01 Total Drama Island` a show of every first file, and Total Drama Island, All Stars,
/// Pahkitew Island, the Ridonculous Race, the copy under `Total Drama/` and DramaRama's S01E01
/// were parts 1 to 7 of its S1E1. An alternative ending on an episode's number, and the copy in
/// another folder, are versions of that episode, not parts of it.
#[test]
fn unrelated_files_are_not_parts_of_one_episode() {
    let rig = rig!("total-drama");
    let items = rig.items(json!({"count": 0, "picks": ["total-drama-all-episodes"]}));
    assert_eq!(items.len(), 15);
    assert!(items.iter().all(|item| item.get("part").is_none()), "{items:#?}");
    let mut shows: Vec<_> = items.iter().map(|item| item["name"].as_str().unwrap()).collect();
    shows.sort();
    shows.dedup();
    assert_eq!(shows, ["Total Drama Action", "Total Drama All Stars", "Total Drama Island", "Total Drama Pahkitew Island", "Total Drama Presents The Ridonculous Race", "Total DramaRama"]);
    let id = |file: &str| format!("ia-total-drama-all-episodes/{file}");
    assert_eq!(placement(by_id(&items, &id("05.01.Total Drama All Stars/01. Total Drama All Stars - Episode 1 - Heroes vs Villains.mp4"))), ("Total Drama All Stars".into(), 1, 1));
    assert_eq!(placement(by_id(&items, &id("Total DramaRama/001. Total DramaRama - S01E01 - Venthalla.mp4"))), ("Total DramaRama".into(), 1, 1));
    for file in ["01.Total Drama Island/26. Total Drama Island - Episode 26 - The Very Last Episode, Really!.mp4", "01.Total Drama Island/27. Total Drama Island - Episode 26 (alternative ending).mp4"] {
        assert_eq!(placement(by_id(&items, &id(file))), ("Total Drama Island".into(), 1, 26));
    }
}

/// A show's name may hold colons (Kolchak: The Night Stalker, the item's own title): the name ends
/// at the last colon before the link. On 1.3.0 it ended at the first, so the show was `Kolchak`
/// and `The`, `Night` and `Stalker:` were picks of their own.
#[test]
fn a_show_name_with_a_colon_is_one_name() {
    let rig = rig!("colon");
    let answer = rig.inside("return picksOf(['Kolchak: The Night Stalker: https://archive.org/details/KolchakTheNightStalker', 'Star Trek: The Original Series: Dragnet1951 superstars11087']);");
    assert_eq!(
        answer["picks"],
        json!([
            {"identifier": "KolchakTheNightStalker", "show": "Kolchak: The Night Stalker"},
            {"identifier": "Dragnet1951", "show": "Star Trek: The Original Series"},
            {"identifier": "superstars11087", "show": "Star Trek: The Original Series"},
        ])
    );
    assert_eq!(answer["refused"], json!([]));
    let answer = rig.answer(json!({"count": 0, "picks": ["Kolchak: The Night Stalker: https://archive.org/details/KolchakTheNightStalker"]})).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{items:#?}");
    assert!(items.iter().all(|item| item["name"] == "Kolchak: The Night Stalker"), "{items:#?}");
    assert_eq!(answer["warnings"], json!([]));
}

/// An episode's id names the file its uploader gave (an AVI), not the MP4 archive.org made of it,
/// which may come later and changed the id on 1.3.0, losing its watch history. It plays the MP4.
/// A person who synced it on 1.3.0 keeps the MP4's id it got then.
#[test]
fn an_episode_is_named_after_its_original_file() {
    let rig = rig!("original");
    const HULK: &str = "hulk-hogans-celebrity-championship-wrestling-s-01-e-04_202405";
    let items = rig.items(json!({"count": 0, "picks": [HULK]}));
    let second = by_id(&items, &format!("ia-{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.avi"));
    assert_eq!(second["path"], format!("internet-archive/{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4"));
    let mp4 = format!("{}/download/{HULK}/Hulk%20Hogans%20Celebrity%20Championship%20Wrestling%20S01E02.mp4", rig.base);
    assert_eq!(rig.open(&format!("ia-{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.avi")).unwrap()["url"], mp4);
    // An episode whose original is an MP4 is named as before.
    let dragnet = rig.items(json!({"count": 0, "picks": ["Dragnet1951"]}));
    by_id(&dragnet, "ia-Dragnet1951/Dragnet/Season 1/Dragnet (1951) - S01E01 - The Human Bomb.mp4");

    // Kept by 1.3.0, named after the MP4: the MP4's id stays.
    let upgraded = rig!("original-upgrade");
    upgraded.inside(&format!(
        "storage.set('m:{HULK}', {{rules: 3, key: '{HULK}', identifier: '{HULK}', file: 'Hulk Hogans Celebrity Championship Wrestling S01E01.mp4', title: \"Hulk Hogan's Celebrity Championship Wrestling\", series: true, \
         episodes: [{{key: '{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4', file: 'Hulk Hogans Celebrity Championship Wrestling S01E02.mp4', numbered: true, season: 1, episode: 2, show: \"Hulk Hogan's Celebrity Championship Wrestling\", title: 'Episode 2'}}]}}); \
         storage.set('brought', ['{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4']); storage.set('listed', ['{HULK}', '{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4']); return null;"
    ));
    let items = upgraded.items(json!({"count": 0, "picks": [HULK]}));
    let kept = by_id(&items, &format!("ia-{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4"));
    assert_eq!(kept["path"], format!("internet-archive/{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4"));
    by_id(&items, &format!("ia-{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E03.avi"));
    assert_eq!(upgraded.open(&format!("ia-{HULK}/Hulk Hogans Celebrity Championship Wrestling S01E02.mp4")).unwrap()["url"], mp4.replace(&rig.base, &upgraded.base));
}

/// archive.org failing for a pick it answered before leaves what it brought: on 1.3.0 Dragnet's
/// 56 episodes left rex for the five minutes until the next try, and that sync asked them all
/// back, bringing back any the person had deleted in a Plex app. Only a pick the person typed again
/// is asked back.
#[test]
fn a_pick_archive_org_fails_on_keeps_its_titles() {
    let rig = rig!("keep-titles");
    let config = json!({"count": 0, "picks": ["Dragnet1951", "his_girl_friday"]});
    let first = rig.answer(config.clone()).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 57);
    assert_eq!(first["restore"].as_array().unwrap().len(), 57);
    rig.serve("Dragnet1951", Some(Served::Status(503)));
    // Kept by an older version of the rules: this sync asks archive.org again, and it fails.
    rig.inside("const m = storage.get('m:Dragnet1951'); storage.set('m:Dragnet1951', {...m, rules: 1}); return null;");
    let failing = rig.answer(config.clone()).unwrap();
    assert_eq!(failing["warnings"], json!(["Dragnet1951: archive.org answered 503 for Dragnet1951; tried again in 5 minutes"]));
    assert_eq!(failing["sync_again_in"], 300);
    assert_eq!(failing["items"].as_array().unwrap().len(), 57, "{:#?}", ids(failing["items"].as_array().unwrap()));
    assert_eq!(failing["restore"], json!([]));
    rig.serve("Dragnet1951", None);
    let back = rig.answer(config).unwrap();
    assert_eq!(back["items"].as_array().unwrap().len(), 57);
    assert_eq!(back["restore"], json!([]));
    // Typed again after it was taken out, it is asked back.
    rig.answer(json!({"count": 0, "picks": ["his_girl_friday"]})).unwrap();
    let again = rig.answer(json!({"count": 0, "picks": ["his_girl_friday", "Dragnet1951"]})).unwrap();
    assert_eq!(again["restore"].as_array().unwrap().len(), 56);
}

/// A show's item is read again a day after it was read, so an episode its uploader adds arrives;
/// the episodes it had keep their ids and numbers. On 1.3.0 a pick, once read, was never read again.
/// `later/KolchakTheNightStalker.json` is the same recording with a fourth episode (Firefall) the
/// trimmed one leaves out, as the item was before its uploader added it.
#[test]
fn a_show_is_read_again_for_its_new_episodes() {
    let rig = rig!("reread");
    let config = json!({"count": 0, "picks": ["Kolchak: The Night Stalker: KolchakTheNightStalker"]});
    let before = rig.items(config.clone());
    assert_eq!(before.len(), 3);
    rig.serve("KolchakTheNightStalker", Some(Served::File(fixtures().join("later/KolchakTheNightStalker.json"))));
    // Read less than a day ago: not read again.
    assert_eq!(rig.items(config.clone()).len(), 3);
    assert_eq!(rig.hits("/metadata/KolchakTheNightStalker").len(), 1);
    rig.inside("const m = storage.get('m:KolchakTheNightStalker'); storage.set('m:KolchakTheNightStalker', {...m, read: m.read - 20 * 3600}); return null;");
    let answer = rig.answer(config).unwrap();
    let after = answer["items"].as_array().unwrap();
    assert_eq!(rig.hits("/metadata/KolchakTheNightStalker").len(), 2);
    assert_eq!(after.len(), 4);
    for item in &before {
        assert_eq!(placement(by_id(after, item["id"].as_str().unwrap())), placement(item));
    }
    let firefall = by_id(after, "ia-KolchakTheNightStalker/Firefall/avi/KOLCHAK_DISC2/KOLCHAK_DISC2.Title5.avi");
    assert_eq!(placement(firefall), ("Kolchak: The Night Stalker".into(), 1, 4));
    // New, not asked for again: nothing to bring back.
    assert_eq!(answer["restore"], json!([]));
}

/// Unnumbered episodes keep the numbers they were first given: on 1.3.0 they were numbered in the
/// order picked at each sync, so moving a pick, taking one out or one failing renumbered the rest.
#[test]
fn unnumbered_episodes_keep_their_numbers() {
    let rig = rig!("numbers");
    let prime = "Late Night: https://archive.org/details/Prime-Time-Wrestling-Sept-1989";
    let kolchak = "Late Night: https://archive.org/details/KolchakTheNightStalker";
    let spots = |picks: Json| -> Vec<(String, i64)> {
        let mut spots: Vec<_> = rig.items(json!({"count": 0, "picks": picks})).iter().map(|item| (item["id"].as_str().unwrap().to_string(), item["episode"].as_i64().unwrap())).collect();
        spots.sort();
        spots
    };
    let first = spots(json!([prime, kolchak]));
    assert_eq!(first.len(), 7);
    assert_eq!(
        first.iter().map(|(_, number)| *number).collect::<Vec<_>>(),
        // Kolchak's three, then Prime Time's four, by id.
        [5, 6, 7, 1, 2, 3, 4]
    );
    assert_eq!(spots(json!([kolchak, prime])), first);
    assert_eq!(spots(json!([kolchak])), first[..3]);
}

/// An item whose metadata is over the 16 MB an addon may read (2015BaseballJune: 73,484 files,
/// 24,474,064 bytes) is left out with a warning, and looked at again a week later, not tried
/// every five minutes forever as on 1.3.0. Its recording is trimmed to one file and served padded
/// with whitespace to its real size.
#[test]
fn a_pick_too_big_to_read_is_left_out_for_a_week() {
    let rig = rig!("too-big");
    rig.serve("2015BaseballJune", Some(Served::Padded(fixtures().join("metadata/2015BaseballJune.json"), 24_474_064)));
    let config = json!({"count": 0, "picks": ["2015BaseballJune", "NightOfTheLivingDeadTrailer"]});
    let warning = json!(["2015BaseballJune: archive.org's list of its files is over 16 MB, more than an addon may read, left out; looked at again in 7 days"]);
    let answer = rig.answer(config.clone()).unwrap();
    assert_eq!(ids(answer["items"].as_array().unwrap()), ["ia-NightOfTheLivingDeadTrailer"]);
    assert_eq!(answer["warnings"], warning);
    assert!(answer.get("sync_again_in").is_none(), "{answer}");
    let again = rig.answer(config.clone()).unwrap();
    assert_eq!(again["warnings"], warning);
    assert_eq!(rig.hits("/metadata/2015BaseballJune").len(), 1);
    // A week on, looked at again: smaller now, it is picked.
    rig.serve("2015BaseballJune", None);
    rig.inside("const m = storage.get('m:2015BaseballJune'); storage.set('m:2015BaseballJune', {...m, read: m.read - 7 * 86400}); return null;");
    let later = rig.answer(config).unwrap();
    assert_eq!(rig.hits("/metadata/2015BaseballJune").len(), 2);
    assert_eq!(ids(later["items"].as_array().unwrap()), ["ia-2015BaseballJune", "ia-NightOfTheLivingDeadTrailer"]);
}

/// What ffprobe() answered for Bonanza_pd's MP4 (2,750 bytes of JSON, as most are), as storage
/// keeps a probe.
fn probe() -> Json {
    serde_json::from_slice(&std::fs::read(fixtures().join("probe-Bonanza_pd.json")).unwrap()).unwrap()
}

/// A storage near its 16 MB, as a few hundred shows' probes make it: what does not fit is not
/// kept, with a warning, and the sync works. On 1.3.0 storing the pick threw, so the pick was
/// "tried again in 5 minutes" forever and its titles left rex. A stand-in for 5,800 real probes:
/// each of Dragnet's 56 episodes' kept probe is the real one padded until storage is full.
#[test]
fn a_full_storage_leaves_things_unkept_not_the_sync_failed() {
    let rig = rig!("full");
    rig.items(json!({"count": 0, "picks": ["Dragnet1951", "his_girl_friday"]}));
    // Each episode's probe padded until storage is full to the last few hundred bytes.
    let probe = probe();
    let filled = rig.inside(&format!(
        "const probe = {probe}; const keys = storage.get('m:Dragnet1951').episodes.map((e) => `p:${{e.key}}`); \
         for (const key of storage.keys()) if (key !== 'asked') storage.delete(key); \
         const fits = (key, size) => {{ try {{ storage.set(key, {{...probe, padding: 'x'.repeat(size)}}); return true; }} catch (e) {{ return false; }} }}; \
         for (const key of keys) {{ let low = 0, high = 300000; if (!fits(key, low)) break; \
           while (high - low > 64) {{ const mid = (low + high) >> 1; if (fits(key, mid)) low = mid; else high = mid; }} fits(key, low); }} \
         return storage.keys('p:').length;"
    ));
    assert!(filled.as_i64().unwrap() >= 50, "{filled}");
    let answer = rig.answer(json!({"count": 0, "picks": ["Dragnet1951", "his_girl_friday"]})).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 57, "{answer:#}");
    assert!(answer.get("sync_again_in").is_none(), "{answer:#}");
    let warnings = answer["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    assert!(warnings[0].as_str().unwrap().starts_with("storage is full"), "{warnings:#?}");
    // What the next sync needs is kept, and it works as well.
    assert_eq!(rig.inside("return storage.get('asked');"), json!(["Dragnet1951", "his_girl_friday"]));
    assert_eq!(rig.items(json!({"count": 0, "picks": ["Dragnet1951", "his_girl_friday"]})).len(), 57);
}

/// More episodes than fit in an addon's 64 MB are cut, with a warning, and the probes an answer
/// carries are capped too, rather than the sync failing as 120 shows' 11,737 episodes did on 1.3.0
/// (scaled: wwf-1999-complete-collection's 240 episodes against a cap of 100, and 60 kB of probes).
#[test]
fn a_large_pick_set_is_cut_with_a_warning() {
    let rig = rig!("large");
    let source = rig.source().replace("const MAX_EPISODES = 12000;", "const MAX_EPISODES = 100;").replace("const PROBES_IN_ANSWER = 4 << 20;", "const PROBES_IN_ANSWER = 60000;");
    let probe = probe();
    rig.inside(&format!("const probe = {probe}; for (const key of ['1999-01-04 WWF RAW is WAR', '1999-01-11 WWF RAW is WAR']) storage.set(`p:wwf-1999-complete-collection/${{key}}.mp4`, probe); return null;"));
    let answer = rig.run(&source, "items", &[json!({"config": {"count": 0, "picks": ["wwf-1999-complete-collection"]}})]).unwrap();
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert_eq!(answer["warnings"], json!(["only the first 100 of the 240 episodes picked are synced: more do not fit in the memory an addon has"]));
    let probed = items.iter().filter(|item| item.get("media_info").is_some()).count();
    assert!(probed >= 1 && probed <= 22, "{probed} titles carry a probe");
}

/// thomas-and-friends-the-complete-series-uk (recorded 2026-12-06, trimmed to six files): most files
/// name no show (`001. [S01.E01] - Edward and Gordon`), a few are its spin-off (`184. J&P Ep02 - ...`).
/// Those name no show, so they are the item's own, Thomas & Friends, not J&P's, which leaving the
/// index out of `184. J&P` had made the only show named twice. `S12 Ep06` is season 12, and a
/// possessive is no season (`Blake's 7`).
#[test]
fn files_naming_no_show_are_the_items_own() {
    let rig = rig!("spin-off");
    let items = rig.items(json!({"count": 0, "picks": ["thomas-and-friends-the-complete-series-uk"]}));
    let id = |file: &str| format!("ia-thomas-and-friends-the-complete-series-uk/{file}");
    assert_eq!(placement(by_id(&items, &id("001. [S01.E01] - Edward and Gordon.mpg"))), ("Thomas & Friends™ - The Series".into(), 1, 1));
    assert_eq!(placement(by_id(&items, &id("307. S12 Ep06 - Heave Ho Thomas!.mp4"))), ("Thomas & Friends™ - The Series".into(), 12, 6));
    assert_eq!(placement(by_id(&items, &id("184. J&P Ep02 - Thomas' Trusty Friends.mpg"))), ("J&P".into(), 1, 2));
    assert!(items.iter().all(|item| item.get("part").is_none()), "{items:#?}");
    assert_eq!(rig.inside("return numbering(\"Blake's 7 S01E01 The Way Back\", false);")["show"], "Blake's 7");
}

/// An item of one video that grows: its video keeps the item's id it had (and its watch history)
/// and plays itself, not the best of the item's videos, which open() played for an id with no file
/// in it. `one/KolchakTheNightStalker.json` is the recording trimmed to Chopper; Bad Medicine is the
/// best of the four in `later/`.
#[test]
fn an_item_that_grows_keeps_its_first_video_playing() {
    let rig = rig!("grows");
    let config = json!({"count": 0, "picks": ["Kolchak: The Night Stalker: KolchakTheNightStalker"]});
    rig.serve("KolchakTheNightStalker", Some(Served::File(fixtures().join("one/KolchakTheNightStalker.json"))));
    assert_eq!(ids(&rig.items(config.clone())), ["ia-KolchakTheNightStalker"]);
    let chopper = format!("{}/download/KolchakTheNightStalker/Chopper/avi/KOLCHAK_DISC4/KOLCHAK_DISC4.Title7.mp4", rig.base);
    assert_eq!(rig.open("ia-KolchakTheNightStalker").unwrap()["url"], chopper);
    rig.serve("KolchakTheNightStalker", Some(Served::File(fixtures().join("later/KolchakTheNightStalker.json"))));
    rig.inside("const m = storage.get('m:KolchakTheNightStalker'); storage.set('m:KolchakTheNightStalker', {...m, read: m.read - 20 * 3600}); return null;");
    let items = rig.items(config);
    assert_eq!(items.len(), 4);
    assert_eq!(by_id(&items, "ia-KolchakTheNightStalker")["path"], "internet-archive/KolchakTheNightStalker/KolchakTheNightStalker.mp4");
    assert_eq!(rig.open("ia-KolchakTheNightStalker").unwrap()["url"], chopper);
    by_id(&items, "ia-KolchakTheNightStalker/Bad Medicine/avi/KOLCHAK_DISC2/Bad Medicine.avi");
}
