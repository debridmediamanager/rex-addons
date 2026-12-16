//! The Channels addon (`addons/channels`) in the same QuickJS sandbox as a sync, reading a
//! library through `library` as rex answers it (`GET /rex/feed/{source}/library`). What it pushes
//! is checked as rex takes it: a channel item a guide of whose programmes names rows by
//! ratingKey (`item`, or `play` with filler), back to back, 48 hours ahead. rex playing such a
//! channel is rex's own `tests/test_livetv_schedule.py`; the two together are `tests/e2e-channels.py`.
use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};
use serde_json::{json, Value as Json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const SOURCE: &str = include_str!("../addons/channels/main.js");

/// A library of films, shows and adverts, as rex lists it.
fn library() -> Json {
    let mut films = Vec::new();
    let mut key = 1000;
    for (genre, count, rating) in [("Comedy", 12, "PG-13"), ("Drama", 7, "R"), ("Family", 4, "G")] {
        for n in 0..count {
            key += 1;
            films.push(json!({"ratingKey": key.to_string(), "type": "movie", "title": format!("{genre} {n}"), "year": 1980 + n,
                              "durationMs": (85 + n * 3) * 60_000, "genres": [genre], "contentRating": rating}));
        }
    }
    let mut ads = Vec::new();
    for n in 0..6 {
        key += 1;
        ads.push(json!({"ratingKey": key.to_string(), "type": "movie", "title": format!("Advert {n}"), "durationMs": (15 + n * 5) * 1000,
                        "collections": ["Commercials"]}));
    }
    let mut shows = Vec::new();
    for (title, genre, seasons, rating) in [("Animaniacs", "Animation", 2, "TV-Y7"), ("Tiny Toons", "Animation", 1, "TV-Y"),
                                            ("Firefly", "Drama", 1, "TV-14"), ("Night Show", "Drama", 1, "TV-MA")] {
        key += 1;
        let show = key;
        let mut episodes = Vec::new();
        for season in 1..=seasons {
            for episode in 1..=6 {
                key += 1;
                episodes.push(json!({"ratingKey": key.to_string(), "type": "episode", "title": format!("{title} {season}x{episode}"),
                                     "season": season, "episode": episode, "durationMs": 22 * 60_000 + episode * 1000, "contentRating": rating}));
            }
        }
        shows.push(json!({"ratingKey": show.to_string(), "type": "show", "title": title, "genres": [genre], "contentRating": rating, "episodes": episodes}));
    }
    let movies = [films, ads].concat();
    json!({"1": movies, "2": shows})
}

struct Rig {
    storage: Arc<Storage>,
    library: Arc<Mutex<Json>>,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let path = std::env::temp_dir().join(format!("rex-channels-test-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Rig { storage: Arc::new(Storage::open(path)), library: Arc::new(Mutex::new(library())) }
    }

    fn sync(&self, config: Json) -> Result<Json, String> {
        let library = self.library.clone();
        let env = Env {
            addon: "channels", source: SOURCE, hosts: Hosts::default(), storage: self.storage.clone(),
            prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())), calls: None,
            library: Some(Arc::new(move |section: Option<&str>, after: Option<&str>| {
                let library = library.lock().unwrap();
                let sections = json!([{"id": "1", "title": "Movies", "type": "movie"}, {"id": "2", "title": "TV Shows", "type": "show"}]);
                let Some(section) = section else { return Ok(json!({"sections": sections})) };
                // Two to a page, so the addon must follow `next`.
                let all = library[section].as_array().cloned().unwrap_or_default();
                let start = after.map_or(0, |after| all.iter().position(|item| item["ratingKey"] == after).map_or(all.len(), |at| at + 1));
                let page: Vec<Json> = all.iter().skip(start).take(2).cloned().collect();
                let mut answer = json!({"section": section, "items": page});
                if start + 2 < all.len() {
                    answer["next"] = page.last().unwrap()["ratingKey"].clone();
                }
                Ok(answer)
            })),
        };
        // The genre channels' test keeps the late hour on, as a person may set it.
        let mut defaults = json!({"auto": true, "auto_count": 8, "channels": [], "filler": "", "slot": "0", "late": "21:00", "utc_offset": "+0"});
        for (key, value) in config.as_object().unwrap() {
            defaults[key] = value.clone();
        }
        sandbox::call(&env, "items", &[json!({"config": defaults})], sandbox::ITEMS)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn channel<'a>(answer: &'a Json, number: &str) -> &'a Json {
    answer["items"].as_array().unwrap().iter().find(|item| item["channel"]["number"] == number)
        .unwrap_or_else(|| panic!("no channel {number} in {}", answer["items"].as_array().unwrap().iter().map(|i| i["channel"]["number"].to_string()).collect::<Vec<_>>().join(",")))
}

fn guide(item: &Json) -> &Vec<Json> {
    item["channel"]["guide"].as_array().unwrap()
}

/// What each programme plays, by ratingKey.
fn played(programme: &Json) -> Vec<String> {
    match programme.get("play") {
        Some(play) => play.as_array().unwrap().iter().map(|part| part["item"].as_str().unwrap().to_string()).collect(),
        None => vec![programme["item"].as_str().unwrap().to_string()],
    }
}

fn durations() -> HashMap<String, i64> {
    let library = library();
    let mut out = HashMap::new();
    for item in library["1"].as_array().unwrap() {
        out.insert(item["ratingKey"].as_str().unwrap().to_string(), item["durationMs"].as_i64().unwrap() / 1000);
    }
    for show in library["2"].as_array().unwrap() {
        for episode in show["episodes"].as_array().unwrap() {
            out.insert(episode["ratingKey"].as_str().unwrap().to_string(), episode["durationMs"].as_i64().unwrap() / 1000);
        }
    }
    out
}

#[test]
fn genre_channels_are_made_and_planned_back_to_back_two_days_ahead() {
    let rig = Rig::new("auto");
    let answer = rig.sync(json!({})).unwrap();
    let items = answer["items"].as_array().unwrap();
    let titles: Vec<&str> = items.iter().map(|item| item["channel"]["title"].as_str().unwrap()).collect();
    // Kids first, then genres by size: a show counts as four films.
    assert_eq!(titles[0], "Kids", "{titles:?}");
    for wanted in ["Comedy Movies", "Animation Shows", "Drama Movies", "Drama Shows"] {
        assert!(titles.contains(&wanted), "{wanted} in {titles:?}");
    }
    let numbers: Vec<&str> = items.iter().map(|item| item["channel"]["number"].as_str().unwrap()).collect();
    assert_eq!(numbers[..3], ["1", "2", "3"]);
    let lengths = durations();
    for item in items {
        // Drama Movies is all R: off the air from 06:00 to 21:00, a hole rex plays as black.
        if item["channel"]["title"] == "Drama Movies" {
            continue;
        }
        assert!(item["path"].as_str().unwrap().starts_with("channels/") && item["path"].as_str().unwrap().ends_with(".m3u8"), "{}", item["path"]);
        assert_eq!(item["media_info"]["format"]["format_name"], "hls");
        let guide = guide(item);
        assert!(guide[0]["start"].as_i64().unwrap() <= now() + 1, "starts now");
        assert!(guide.last().unwrap()["end"].as_i64().unwrap() >= now() + 48 * 3600, "two days ahead");
        for pair in guide.windows(2) {
            assert_eq!(pair[0]["end"], pair[1]["start"], "back to back on {}", item["channel"]["title"]);
        }
        for programme in guide {
            let keys = played(programme);
            assert!(keys.iter().all(|key| lengths.contains_key(key)), "every key is the library's: {programme}");
            // Back to back with no filler: each programme is its row's length.
            assert_eq!(programme["end"].as_i64().unwrap() - programme["start"].as_i64().unwrap(), lengths[&keys[0]], "{programme}");
        }
    }
    // The genre channel plays only its genre's films.
    let comedy = items.iter().find(|item| item["channel"]["title"] == "Comedy Movies").unwrap();
    assert!(guide(comedy).iter().all(|programme| programme["title"].as_str().unwrap().starts_with("Comedy ")));
    assert!(guide(comedy).iter().all(|programme| programme["type"] == "movie" && programme["categories"] == json!(["Comedy"])));
    // Kids plays only titles rated for children.
    let kids = items.iter().find(|item| item["channel"]["title"] == "Kids").unwrap();
    for programme in guide(kids) {
        let title = programme["show"].as_str().or(programme["title"].as_str()).unwrap();
        assert!(title.starts_with("Family") || title == "Animaniacs" || title == "Tiny Toons", "{programme}");
    }
}

#[test]
fn a_sync_keeps_the_guide_it_planned_and_plans_on() {
    let rig = Rig::new("stable");
    let first = rig.sync(json!({"auto": false, "channels": ["30 Comedy: genres=Comedy"]})).unwrap();
    let second = rig.sync(json!({"auto": false, "channels": ["30 Comedy: genres=Comedy"]})).unwrap();
    let (a, b) = (guide(channel(&first, "30")), guide(channel(&second, "30")));
    let common = a.len().min(b.len());
    assert!(common > 20);
    assert_eq!(a[..common], b[..common], "the same programmes at the same times");
}

#[test]
fn cycle_plays_each_show_in_order_and_block_keeps_a_show_together() {
    let rig = Rig::new("orders");
    let answer = rig.sync(json!({"auto": false, "channels": [
        "40 Toons: shows=Animaniacs, Tiny Toons; order=cycle",
        "41 Blocks: shows=Animaniacs, Tiny Toons; order=block 3",
    ]})).unwrap();
    // Cycle: the shows in turn, each one's episodes in order, season after season.
    let toons = guide(channel(&answer, "40"));
    let animaniacs: Vec<(i64, i64)> = toons.iter().filter(|p| p["show"] == "Animaniacs").map(|p| (p["season"].as_i64().unwrap(), p["episode"].as_i64().unwrap())).collect();
    assert_eq!(animaniacs[..8], [(1, 1), (1, 2), (1, 3), (1, 4), (1, 5), (1, 6), (2, 1), (2, 2)]);
    let shows: Vec<&str> = toons.iter().take(4).map(|p| p["show"].as_str().unwrap()).collect();
    assert!(shows[0] != shows[1] && shows[0] == shows[2], "in turn: {shows:?}");
    // Block 3: three of one show at a time, in order.
    let blocks = guide(channel(&answer, "41"));
    for chunk in blocks.chunks(3).take(10) {
        if chunk.len() == 3 {
            assert!(chunk.iter().all(|p| p["show"] == chunk[0]["show"]), "{chunk:?}");
            let episodes: Vec<i64> = chunk.iter().map(|p| p["episode"].as_i64().unwrap()).collect();
            assert!(episodes.windows(2).all(|w| w[1] == w[0] + 1 || w[1] == 1), "in order: {episodes:?}");
        }
    }
    // A repeat is said so.
    assert!(toons.iter().any(|p| p["previously_shown"] == true));
}

#[test]
fn adult_ratings_air_only_from_the_late_hour_to_six() {
    let rig = Rig::new("late");
    let answer = rig.sync(json!({"auto": false, "channels": ["50 Drama: genres=Drama; late=21:00"]})).unwrap();
    let guide = guide(channel(&answer, "50"));
    let adult: Vec<i64> = guide.iter().filter(|p| p["title"].as_str().unwrap().starts_with("Drama ") || p["show"] == "Night Show")
        .map(|p| p["start"].as_i64().unwrap()).collect();
    assert!(!adult.is_empty(), "some do air");
    for start in adult {
        let minute = (start % 86400) / 60;
        assert!(minute >= 21 * 60 || minute < 6 * 60, "an R or TV-MA title at {:02}:{:02}", minute / 60, minute % 60);
    }
}

#[test]
fn slots_are_filled_with_filler_to_the_half_hour() {
    let rig = Rig::new("slots");
    let answer = rig.sync(json!({"auto": false, "channels": ["60 Toons: shows=Animaniacs; order=cycle; slot=30; filler=Commercials"]})).unwrap();
    let lengths = durations();
    for programme in guide(channel(&answer, "60")) {
        let (start, end) = (programme["start"].as_i64().unwrap(), programme["end"].as_i64().unwrap());
        assert_eq!(end % 1800, 0, "ends on the half hour: {programme}");
        let play = programme["play"].as_array().expect("filler after the episode");
        assert!(lengths[play[0]["item"].as_str().unwrap()] > 20 * 60, "the episode first");
        let filled: i64 = play.iter().map(|part| part["duration"].as_i64().unwrap_or_else(|| lengths[part["item"].as_str().unwrap()])).sum();
        assert_eq!(filled, end - start, "the slot exactly: {programme}");
        assert!(play[1..].iter().all(|part| lengths[part["item"].as_str().unwrap()] <= 40), "adverts after it");
    }
}

#[test]
fn a_daily_slot_puts_its_show_on_at_its_time_every_day() {
    let rig = Rig::new("daily");
    let answer = rig.sync(json!({"auto": false, "channels": ["70 Evenings: genres=Comedy; daily=20:00 Firefly"]})).unwrap();
    let guide = guide(channel(&answer, "70"));
    let at_eight: Vec<&Json> = guide.iter().filter(|p| p["start"].as_i64().unwrap() % 86400 == 20 * 3600).collect();
    assert!(at_eight.len() >= 1, "a programme starts at 20:00");
    assert!(at_eight.iter().all(|p| p["show"] == "Firefly"), "and it is Firefly: {at_eight:?}");
    if at_eight.len() == 2 {
        assert_eq!(at_eight[1]["episode"].as_i64().unwrap(), at_eight[0]["episode"].as_i64().unwrap() + 1, "the next episode the next day");
    }
    // Back to back, but for a stretch under five minutes before the slot that nothing fitted: black
    // there rather than a few minutes of a film.
    for pair in guide.windows(2) {
        let (end, start) = (pair[0]["end"].as_i64().unwrap(), pair[1]["start"].as_i64().unwrap());
        assert!(end == start || (start - end < 300 && start % 86400 == 20 * 3600), "{} to {}", pair[0], pair[1]);
    }
}

#[test]
fn a_changed_channel_or_a_row_gone_is_planned_again_from_there_on() {
    let rig = Rig::new("replan");
    let first = rig.sync(json!({"auto": false, "channels": ["80 Comedy: genres=Comedy"]})).unwrap();
    let before = guide(channel(&first, "80")).clone();
    // The order changed: what is on air stays, the rest is planned again.
    let changed = rig.sync(json!({"auto": false, "channels": ["80 Comedy: genres=Comedy, Family"]})).unwrap();
    let after = guide(channel(&changed, "80"));
    assert_eq!(before[0], after[0], "the programme on air stays");
    assert!(after.iter().any(|p| p["title"].as_str().unwrap().starts_with("Family")), "the new genre airs");
    // A film the guide names leaves the library.
    let gone = played(&after[3])[0].clone();
    {
        let mut library = rig.library.lock().unwrap();
        let films = library["1"].as_array_mut().unwrap();
        films.retain(|film| film["ratingKey"] != gone.as_str());
    }
    let replanned = rig.sync(json!({"auto": false, "channels": ["80 Comedy: genres=Comedy, Family"]})).unwrap();
    let replanned = guide(channel(&replanned, "80"));
    // Shuffled, the gone film may also be an earlier programme: the guide is planned again from
    // its first.
    let first = after.iter().position(|p| played(p).contains(&gone)).unwrap();
    assert_eq!(replanned[..first], after[..first], "what came before it stays");
    assert!(replanned.iter().all(|p| !played(p).contains(&gone)), "the gone film is planned no more");
}

/// A replan carries on from the last programme it keeps, as if the dropped ones were never
/// planned: the next episode in order, nothing skipped, no "previously shown" from them. Before,
/// it carried on from the end of the two days it threw away.
#[test]
fn a_changed_channel_carries_on_from_the_programme_it_keeps() {
    let rig = Rig::new("replan-cycle");
    let first = rig.sync(json!({"auto": false, "channels": ["81 Toons: shows=Animaniacs; order=cycle"]})).unwrap();
    let before = guide(channel(&first, "81")).clone();
    // Filler, which plays only between time slots: the guide planned again is the one it had.
    let changed = rig.sync(json!({"auto": false, "channels": ["81 Toons: shows=Animaniacs; order=cycle; filler=Commercials"]})).unwrap();
    let after = guide(channel(&changed, "81"));
    assert_eq!(after[0], before[0], "the programme on air stays");
    assert_eq!(after[1]["title"], before[1]["title"], "then the next episode in order, not one two days on");
    assert_eq!(after, &before, "and the rest as before");
    assert!(after.iter().all(|p| p.get("_undo").is_none()), "what a replan needs stays with the addon");
}

#[test]
fn a_row_gone_carries_on_from_the_programme_before_it() {
    let rig = Rig::new("replan-gone");
    let config = json!({"auto": false, "channels": ["82 Toons: shows=Animaniacs; order=cycle"]});
    let first = rig.sync(config.clone()).unwrap();
    let before = guide(channel(&first, "82")).clone();
    let gone = played(&before[3])[0].clone();
    {
        let mut library = rig.library.lock().unwrap();
        let show = library["2"].as_array_mut().unwrap().iter_mut().find(|show| show["title"] == "Animaniacs").unwrap();
        show["episodes"].as_array_mut().unwrap().retain(|episode| episode["ratingKey"] != gone.as_str());
    }
    let replanned = rig.sync(config).unwrap();
    let replanned = guide(channel(&replanned, "82"));
    assert_eq!(replanned[..3], before[..3], "what came before it stays");
    assert_eq!(replanned[3]["title"], before[4]["title"], "then the episode after the gone one: {}", replanned[3]);
}

#[test]
fn a_bad_line_is_a_warning_and_the_rest_still_sync() {
    let rig = Rig::new("bad");
    let answer = rig.sync(json!({"auto": false, "channels": ["Cartoons without a number", "90 Ok: genres=Comedy", "91 Odd: order=sideways",
                                                              "92 Nothing: genres=Opera"]})).unwrap();
    let warnings: Vec<&str> = answer["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[0].contains("start with a number"), "{warnings:?}");
    assert!(warnings[1].contains("order is shuffle, cycle or block"), "{warnings:?}");
    assert!(warnings[2].contains("nothing in the library fits"), "{warnings:?}");
    let numbers: HashSet<&str> = answer["items"].as_array().unwrap().iter().map(|i| i["channel"]["number"].as_str().unwrap()).collect();
    assert_eq!(numbers, HashSet::from(["90"]));
    // An empty library fails the sync rather than taking every channel away.
    *rig.library.lock().unwrap() = json!({"1": [], "2": []});
    assert!(rig.sync(json!({})).unwrap_err().contains("no films or episodes"));
}
