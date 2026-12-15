//! Naming cases for the local-files addon in the same QuickJS sandbox as a sync.
//! The real helper, probe, library, playback and rescan are in tests/e2e-local-files.py.
use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};
use serde_json::json;
use std::sync::Arc;

#[test]
fn local_videos_are_placed_by_the_addon() {
    let source = concat!(
        r#"
        const fetch = async (url, {headers}) => {
            if (url !== "http://nas:32411/v1/list?cursor=abc.100" || headers.Authorization !== "Bearer example")
                throw new Error("wrong connection");
            const files = [
                ["folder", "2001.A.Space.Odyssey.1968.2160p.{imdb-tt0062622}.mkv"],
                ["shows", "Example (2020) {tmdb-42}/Season 01/S01E02E03 - Hello.mp4"],
                ["folder", "A.Show.S00E01.720p.WEB-DL.mkv"],
                ["shows", "No number.mp4"],
                ["movies", "Personal.S01E02.mp4"],
                ["folder", "A.Show.1x02-03.Next.mp4"],
                ["movies", "Blade Runner 2049 (2017).mkv"],
            ].map(([mode,path], i) => ({mode, path, id: String(i).repeat(64)}));
            files[0].subtitles = [{id:"f".repeat(64), format:"srt", size:80, language:"en", forced:true, path:"ignored"}];
            files[1].subtitles = [];
            return {ok:true, json:()=>({files, next:"abc.200"})};
        };
        "#,
        include_str!("../addons/local-files/main.js")
    );
    let env = Env {
        addon: "local-files",
        source,
        hosts: Hosts::from(vec![]),
        storage: Arc::new(Storage::open(
            std::env::temp_dir().join("rex-local-files-test.json"),
        )),
        prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())),
        calls: None, library: None,
    };
    let mut config = json!({"config":{"server":"nas:32411/", "token":"example"}, "cursor":"abc.100"});
    config["host"] = json!("0.14.0");
    let old = sandbox::call(&env, "items", &[config.clone()], sandbox::ITEMS).unwrap();
    assert!(old["items"][0].get("subtitles").is_none());
    config["host"] = json!("0.15.0");
    let page = sandbox::call(&env, "items", &[config], sandbox::ITEMS).unwrap();
    assert_eq!(page["next"], "abc.200");
    assert_eq!(page["warnings"].as_array().unwrap().len(), 1);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    let path = format!(".subtitles/{}/{}.srt", "0".repeat(64), "f".repeat(64));
    assert_eq!(items[0]["subtitles"], json!([{"path":path, "language":"en", "size":80, "forced":true}]));
    assert_eq!(items[1]["subtitles"], json!([]));
    assert!(items[2].get("subtitles").is_none());
    let opened = sandbox::call(&env, "open", &[json!(path), json!({"config":{"server":"nas:32411", "token":"abc"}})], sandbox::ITEMS).unwrap();
    assert_eq!(opened["url"], format!("http://nas:32411/v1/file/{}", "f".repeat(64)));
    assert_eq!(items[0]["ids"]["imdb"], "tt0062622");
    assert_eq!(
        items[0]["display"],
        json!({"title":"2001 A Space Odyssey","date":"1968"})
    );
    assert_eq!(items[1]["ids"]["tmdb"], "42");
    assert_eq!(items[1]["display"]["show"]["title"], "Example (2020)");
    assert_eq!(items[1]["episode_end"], 3);
    assert_eq!(items[2]["name"], "A Show");
    assert_eq!(items[2]["season"], 0);
    assert_eq!(items[2]["display"]["title"], "Episode 1");
    assert_eq!(items[3]["kind"], "movie");
    assert_eq!(items[4]["episode_end"], 3);
    assert_eq!(items[4]["display"]["title"], "Next");
    assert_eq!(
        items[5]["display"],
        json!({"title":"Blade Runner 2049","date":"2017"})
    );
}
