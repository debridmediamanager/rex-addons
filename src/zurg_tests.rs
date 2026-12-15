//! Run the addon in the same QuickJS sandbox as a real sync.
use crate::net::Hosts;
use crate::probe::Prober;
use crate::sandbox::{self, Env, Storage};
use serde_json::json;
use std::sync::Arc;

#[test]
fn zurg_index_and_playback() {
    let source = concat!(
        r#"
        async function fetch(url, {headers}) {
            if (url.startsWith("http://real-zurg:9999/http/")) {
                const path = url.split("/http/")[1];
                const html = path === "movies/" ? `"#,
        include_str!("../tests/fixtures/zurg/movies.html"),
        r#"`
                  : path === "shows/" ? `"#,
        include_str!("../tests/fixtures/zurg/shows.html"),
        r#"`
                  : path === "movies/Big%20Buck%20Bunny/" ? `"#,
        include_str!("../tests/fixtures/zurg/bunny.html"),
        r#"`
                  : "<ol></ol>";
                return {ok:true, text:()=>html};
            }
            if (headers.Authorization !== "Basic " + btoa("user:pass")) throw new Error("login");
            const base = "http://zurg-rd:9999/http/";
            if (!url.startsWith(base)) throw new Error("wrong host");
            const path = url.slice(base.length);
            if (path === "broken/") return {ok:true, text:()=>"<ol>"};
            if (path === "denied/") return {status:401};
            const entries = {
              "movies/": ["A%20film/","Show/"],
              "shows/": ["Show/"],
              "movies/A%20film/": ["A%20film%20%282023%29.mp4","A.srt","dir/"],
              "movies/Show/": ["Example.S02E03E04.Title.1080p.mkv"]
            }[path];
            const rows = entries.map(file => '<li><a href="/http/'+path+file+'">name</a></li>');
            return {ok:true, text:()=>'<ol><li><a href="https://elsewhere">external</a></li>'+rows.join("")+'</ol>'};
        }
        "#,
        include_str!("../addons/zurg/main.js")
    );
    let env = Env {
        addon: "zurg",
        source,
        hosts: Hosts::from(vec![]),
        storage: Arc::new(Storage::open(
            std::env::temp_dir().join("rex-zurg-test.json"),
        )),
        prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())),
        calls: None, library: None,
    };
    let mut ctx = json!({"config":{"server":"zurg-rd:9999/", "username":"user","password":"pass","folders":["movies","shows"]}});
    let sync = |ctx| sandbox::call(&env, "items", &[ctx], sandbox::ITEMS);
    // v1.0.2 omits the closing ol in group listings, including empty groups.
    let live =
        sync(json!({"config":{"server":"real-zurg:9999","folders":["movies","shows"]}})).unwrap();
    assert_eq!(live["items"].as_array().unwrap().len(), 1);
    assert_eq!(live["items"][0]["name"], "Big Buck Bunny");
    // With no WebDAV login, an empty header set redirects rex to zurg-rd,
    // a Docker service name only the addon host can resolve.
    let anonymous = sandbox::call(
        &env,
        "open",
        &[
            live["items"][0]["id"].clone(),
            json!({"config":{"server":"zurg-rd:9999"}}),
        ],
        sandbox::ITEMS,
    )
    .unwrap();
    assert!(!anonymous["headers"].as_object().unwrap().is_empty());
    assert!(anonymous["headers"].get("Authorization").is_none());
    let result = sync(ctx.clone()).unwrap();
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["display"], json!({"title":"A film","date":"2023"}));
    assert_eq!(items[1]["display"]["show"]["title"], "Example");
    assert_eq!(items[1]["season"], 2);
    assert_eq!(items[1]["episode"], 3);
    assert_eq!(items[1]["episode_end"], 4);
    let open = |id| sandbox::call(&env, "open", &[id, ctx.clone()], sandbox::ITEMS);
    let opened = open(items[0]["id"].clone()).unwrap();
    assert_eq!(
        opened["url"],
        "http://zurg-rd:9999/http/movies/A%20film/A%20film%20%282023%29.mp4"
    );
    assert_eq!(opened["headers"]["Authorization"], "Basic dXNlcjpwYXNz");
    assert!(open(json!("movies/%2e%2e/example.mp4")).is_err());
    ctx["config"]["folders"] = json!(["broken"]);
    assert!(sync(ctx.clone()).unwrap_err().contains("complete zurg"));
    ctx["config"]["folders"] = json!(["denied"]);
    assert!(sync(ctx).unwrap_err().contains("WebDAV"));
}
