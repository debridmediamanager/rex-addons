//! Owner-only poster operations. The sandbox never gets a Plex or image provider token.
//! Keep clean artwork separate from the rendered upload so overlays never compound.
use crate::{
    addons::write_atomic,
    app::{self, App},
    sandbox,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ring::digest::{digest, SHA256};
use serde_json::{json, Value as J};
use std::sync::Arc;
use std::{env, fs, io::Read, path::Path, sync::Mutex, time::Duration};

type Result<T> = std::result::Result<T, (u16, String)>;
const MAX_IMAGE: usize = 8 << 20;
static WRITE: Mutex<()> = Mutex::new(());
static GENERATE: Mutex<()> = Mutex::new(());

fn setting(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}
fn hash(data: impl AsRef<[u8]>) -> String {
    digest(&SHA256, data.as_ref())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn id(value: &J) -> Result<&str> {
    value
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 20 && v.bytes().all(|c| c.is_ascii_digit()))
        .ok_or((400, "Expected a numeric rex ID".into()))
}
fn strval(value: &J) -> &str {
    value.as_str().unwrap_or_default()
}
fn rows(value: &J) -> &[J] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn image(bytes: &[u8]) -> Result<&'static str> {
    if bytes.len() > MAX_IMAGE {
        return Err((413, "Use an image under 8 MiB".into()));
    }
    if bytes.starts_with(&[255, 216, 255]) && bytes.ends_with(&[255, 217]) {
        Ok("jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("png")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Ok("webp")
    } else {
        Err((400, "Expected JPEG, PNG or WebP artwork".into()))
    }
}
fn decode(value: &J) -> Result<Vec<u8>> {
    let bytes = B64
        .decode(strval(value))
        .map_err(|_| (400, "Invalid base64 image".into()))?;
    image(&bytes)?;
    Ok(bytes)
}
fn disk(_: std::io::Error) -> (u16, String) {
    (
        500,
        "Cannot read or save poster data. Check --data permissions and disk space.".into(),
    )
}
fn response(
    r: std::result::Result<ureq::Response, ureq::Error>,
    label: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let fail = || (502, format!("Cannot reach {label}"));
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(_) => return Err(fail()),
    };
    if !(200..300).contains(&r.status()) {
        return Err((502, format!("{label} returned HTTP {}", r.status())));
    }
    let mut data = Vec::new();
    r.into_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| fail())?;
    if data.len() > limit {
        return Err((413, format!("{label} response too large")));
    }
    Ok(data)
}
fn parse(bytes: &[u8]) -> Result<J> {
    serde_json::from_slice(bytes).map_err(|_| (502, "Unexpected JSON response".into()))
}

/// The management request selects an installed editor. Never run addon code in
/// the browser, pass an image or credential into QuickJS, or grant a write API.
struct Editor {
    source: Arc<String>,
    ctx: J,
}

fn bounded(value: &J, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= max)
}

pub fn definition(source: &str, ctx: J) -> std::result::Result<J, String> {
    let def = sandbox::pure(source, "posterEditor", &[ctx])?;
    let styles = rows(&def["styles"]);
    let batches = rows(&def["batches"]);
    if !def["styles"].is_array()
        || styles.len() > 100
        || styles.iter().any(|s| {
            !bounded(&s["name"], 100) || !bounded(&s["group"], 100) || !bounded(&s["prompt"], 1500)
        })
        || !def["batches"].is_array()
        || batches.len() > 4
        || batches.iter().any(|b| {
            !matches!(
                strval(&b["action"]),
                "refresh" | "decorate" | "missing" | "all"
            ) || !bounded(&b["label"], 100)
        })
        || !def["limit"]
            .as_u64()
            .is_some_and(|n| (1..=100).contains(&n))
        || !bounded(&def["defaultStyle"], 100)
    {
        return Err("Invalid posterEditor() styles, batches or limit".into());
    }
    Ok(def)
}

impl Editor {
    fn installed(app: &App, id: &str) -> Result<Self> {
        let addons = app.addons.lock().unwrap();
        let a = addons
            .get(id)
            .filter(|a| a.provides("posters"))
            .ok_or((404, "Install a poster addon in rex-addons first.".into()))?;
        if !a.enabled || a.manifest.retired().is_some() {
            return Err((409, "Enable or update the poster addon first.".into()));
        }
        if let Some(label) = a.manifest.missing(&a.config).first() {
            return Err((409, format!("Set {label} in addon settings first.")));
        }
        Ok(Self {
            source: a.source.clone(),
            ctx: app::call_ctx(&a.manifest, &a.manifest.masked(&a.config)),
        })
    }

    fn call(&self, method: &str, arg: J) -> Result<J> {
        sandbox::pure(&self.source, method, &[arg, self.ctx.clone()])
            .map_err(|_| (422, format!("The poster addon failed in {method}()")))
    }

    fn layout(&self, item: &J) -> Result<J> {
        let layout = self.call("posterLayout", item.clone())?;
        let labels = rows(&layout["badges"]);
        if !layout["title"].is_string()
            || !layout["subtitle"].is_string()
            || !layout["badges"].is_array()
            || labels.len() > 256
            || labels
                .iter()
                .any(|l| rows(l).len() != 2 || !bounded(&l[0], 256) || !bounded(&l[1], 256))
        {
            return Err((
                422,
                "Invalid posterLayout() title, subtitle or badges".into(),
            ));
        }
        Ok(layout)
    }
}

struct Rex<'a> {
    app: &'a App,
    editor: Editor,
    token: String,
    agent: ureq::Agent,
}
impl Rex<'_> {
    fn request(&self, method: &str, path: &str) -> ureq::Request {
        self.agent
            .request(
                method,
                &format!("{}{path}", self.app.rex.trim_end_matches('/')),
            )
            .set("X-Plex-Token", &self.token)
            .set("Accept", "application/json")
    }
    fn get(&self, path: &str) -> Result<J> {
        let mut data = parse(&response(
            self.request("GET", path).call(),
            "rex",
            16 << 20,
        )?)?;
        if !data["MediaContainer"].is_object() {
            return Err((502, "Unexpected rex response".into()));
        }
        Ok(data["MediaContainer"].take())
    }
    fn browse(&self, b: &J) -> Result<J> {
        let (path, field) = if !b["collection"].is_null() {
            (
                format!("/library/collections/{}/children", id(&b["collection"])?),
                "Metadata",
            )
        } else if !b["show"].is_null() {
            (
                format!("/library/metadata/{}/children", id(&b["show"])?),
                "Metadata",
            )
        } else if !b["section"].is_null() {
            let op = if b["collections"] == true {
                "collections"
            } else {
                "all"
            };
            (
                format!("/library/sections/{}/{op}", id(&b["section"])?),
                "Metadata",
            )
        } else {
            ("/library/sections".into(), "Directory")
        };
        let start = b["start"].as_u64().unwrap_or(0).min(10_000_000);
        let path = if field == "Directory" {
            path
        } else {
            format!("{path}?X-Plex-Container-Start={start}&X-Plex-Container-Size=60")
        };
        let data = self.get(&path)?;
        let list = rows(&data[field]);
        let items: Vec<_> = list
            .iter()
            .filter(|m| {
                matches!(
                    strval(&m["type"]),
                    "movie" | "show" | "collection" | "season"
                )
            })
            .map(|m| {
                let key = if field == "Directory" {
                    &m["key"]
                } else {
                    &m["ratingKey"]
                };
                json!({
                    "id": key, "title": m["title"], "year": m["year"], "type": m["type"],
                    "missing": strval(&m["thumb"]).is_empty()
                })
            })
            .collect();
        let end = start + list.len() as u64;
        let next =
            if !list.is_empty() && data["totalSize"].as_u64().is_some_and(|total| end < total) {
                Some(end)
            } else {
                None
            };
        Ok(json!({"items":items,"next":next,"ai":provider().map(|p|p.0)}))
    }
    fn metadata(&self, key: &str) -> Result<J> {
        let data = self.get(&format!("/library/metadata/{key}"))?;
        let m = &data["Metadata"][0];
        if !matches!(strval(&m["type"]), "movie" | "show" | "season") || m["ratingKey"] != key {
            return Err((404, "Choose a movie, show or season".into()));
        }
        // Never return file paths, source URLs, stream keys or the full Plex response.
        let mut info = json!({});
        for name in [
            "title",
            "parentTitle",
            "year",
            "type",
            "summary",
            "guid",
            "index",
            "rating",
            "ratingImage",
            "audienceRating",
            "audienceRatingImage",
            "Rating",
            "Genre",
            "editionTitle",
        ] {
            if let Some(value) = m.get(name) {
                info[name] = value.clone();
            }
        }
        info["badges"] = json!(badges(m));
        info["missing"] = json!(strval(&m["thumb"]).is_empty());
        info["locked"] = json!(rows(&m["Field"])
            .iter()
            .any(|f| f["name"] == "thumb" && (f["locked"] == true || f["locked"] == 1)));
        Ok(info)
    }

    fn item(&self, key: &str, b: &J, action: &str, root: &Path) -> Result<J> {
        let mut m = self.metadata(key)?;
        let path = format!("/library/metadata/{key}");
        let bytes = if m["missing"] == true {
            vec![]
        } else {
            let bytes = response(
                self.request("GET", &format!("{path}/poster")).call(),
                "rex poster",
                MAX_IMAGE,
            )?;
            image(&bytes)?;
            bytes
        };
        let identity = hash(
            json!([
                self.app.rex,
                key,
                m["guid"],
                m["type"],
                m["title"],
                m["year"],
                m["parentTitle"]
            ])
            .to_string(),
        );
        let file = root.join(format!("{identity}.json"));
        let current = hash(&bytes);
        let pending = file.with_extension("pending");
        // Recover an interrupted commit only if rex actually has the staged image.
        if let Ok(bytes) = fs::read(&pending) {
            if parse(&bytes)?["render"] == current {
                fs::rename(&pending, &file).map_err(disk)?;
            } else {
                fs::remove_file(&pending).map_err(disk)?;
            }
        }
        let saved = match fs::read(&file) {
            Ok(bytes) => parse(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => J::Null,
            Err(e) => return Err(disk(e)),
        };
        let managed = saved["render"] == current;
        let protected = !managed
            && (m["locked"] == true
                || !saved.is_null()
                || (!bytes.is_empty() && {
                    let picker = self.get(&format!("{path}/posters"))?;
                    rows(&picker["Metadata"]).iter().any(|p| {
                        (p["selected"] == true || p["selected"] == 1)
                            && strval(&p["ratingKey"]).starts_with("upload://")
                    })
                }));
        let revision = hash(json!([identity, current, protected, managed]).to_string());
        let original = if managed {
            saved["original"].clone()
        } else {
            json!(B64.encode(&bytes))
        };
        if action == "item" {
            m["overlay"] = self.editor.layout(&m)?;
            m["revision"] = json!(revision);
            m["managed"] = json!(managed);
            m["protected"] = json!(protected);
            m["current"] = json!(B64.encode(bytes));
            m["base"] = if managed {
                saved["base"].clone()
            } else {
                original.clone()
            };
            if managed {
                m["layout"] = saved["layout"].clone();
            }
            m["original"] = original;
            return Ok(m);
        }
        if b["expected"] != revision {
            return Err((409, "Poster changed. Load it again before applying.".into()));
        }
        if action == "restore" && !managed {
            return Err((409, "This poster is no longer managed here.".into()));
        }
        if protected && b["replace"] != true {
            return Err((
                409,
                "Confirm replacement of the manually selected poster.".into(),
            ));
        }
        let restore = action == "restore";
        let upload = if restore {
            if original == "" {
                vec![]
            } else {
                decode(&original)?
            }
        } else {
            decode(&b["base"])?;
            decode(&b["image"])?
        };
        let after = hash(&upload);
        if !restore {
            if current == after {
                if managed
                    && saved["layout"] != b["layout"]
                    && b["layout"].to_string().len() <= 16384
                {
                    let mut record = saved;
                    record["layout"] = b["layout"].clone();
                    write_atomic(&file, record.to_string().as_bytes()).map_err(disk)?;
                }
                return Ok(json!({"unchanged":true}));
            }
            // Keep the previous record usable even if a write fails or the process stops mid-upload.
            if b["layout"].to_string().len() > 16384 {
                return Err((400, "Too many badge settings".into()));
            }
            let record =
                json!({"original":original,"base":b["base"],"render":after,"layout":b["layout"]});
            write_atomic(
                &file.with_extension("pending"),
                record.to_string().as_bytes(),
            )
            .map_err(disk)?;
        }
        let result = if upload.is_empty() {
            self.request("PUT", &format!("{path}?thumb.value=")).call()
        } else {
            self.request("POST", &format!("{path}/posters"))
                .set("Content-Type", &format!("image/{}", image(&upload)?))
                .send_bytes(&upload)
        };
        response(result, "rex poster write", 1 << 20)?;
        if restore {
            fs::remove_file(&file).map_err(disk)?
        } else {
            fs::rename(file.with_extension("pending"), &file).map_err(disk)?
        }
        Ok(json!({"ok":true}))
    }
}

fn badges(m: &J) -> Vec<String> {
    let mut out = vec![];
    let mut add = |s: String| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s)
        }
    };
    for media in rows(&m["Media"]) {
        match strval(&media["videoResolution"]) {
            "4k" | "2160" => add("4K".into()),
            "8k" | "4320" => add("8K".into()),
            n if n.parse::<u32>().is_ok() => add(format!("{n}p")),
            _ => (),
        }
        for part in rows(&media["Part"]) {
            for stream in rows(&part["Stream"]) {
                if stream["DOVIPresent"] == true
                    || stream["DOVIPresent"] == 1
                    || !stream["DOVIProfile"].is_null()
                {
                    add("Dolby Vision".into())
                }
                if stream["HDR10PlusPresent"] == true || stream["HDR10PlusPresent"] == 1 {
                    add("HDR10+".into())
                }
                if strval(&stream["displayTitle"]).contains("HDR")
                    || matches!(strval(&stream["colorTrc"]), "smpte2084" | "arib-std-b67")
                {
                    add("HDR".into())
                }
                if strval(&stream["displayTitle"])
                    .to_lowercase()
                    .contains("atmos")
                {
                    add("Atmos".into())
                }
                let lang = strval(&stream["languageCode"]).to_uppercase();
                if stream["streamType"] == 2 {
                    add(lang)
                } else if stream["streamType"] == 3 {
                    add(format!("Sub {lang}").trim().to_string())
                }
            }
        }
    }
    add(strval(&m["editionTitle"]).to_string());
    out
}

fn provider() -> Option<(&'static str, String)> {
    if let Some(url) = setting("REX_POSTERS_SD_URL") {
        Some(("Stable Diffusion", url))
    } else {
        setting("REX_POSTERS_OPENAI_KEY").map(|_| {
            (
                "OpenAI",
                setting("REX_POSTERS_MODEL").unwrap_or_else(|| "gpt-image-1".into()),
            )
        })
    }
}
fn generate(editor: &Editor, root: &Path, m: &J, b: &J) -> Result<J> {
    let (name, model) = provider().ok_or((
        400,
        "Configure REX_POSTERS_SD_URL or REX_POSTERS_OPENAI_KEY".into(),
    ))?;
    let style = strval(&b["style"]);
    if style.trim().is_empty() || style.len() > 2000 {
        return Err((400, "Give a style up to 2000 bytes".into()));
    }
    let reference = if b["reference"].is_null() {
        None
    } else {
        Some(decode(&b["reference"])?)
    };
    let restyle = b["restyle"] == true;
    if restyle && reference.is_none() {
        return Err((400, "Restyling needs a reference poster".into()));
    }
    // Restyles do not send library details. The addon chooses the prompt,
    // the owner chooses the reference, and only the host chooses a provider.
    let item = if restyle { J::Null } else { m.clone() };
    let prompt = editor.call(
        "posterPrompt",
        json!({"item": item, "style": style, "restyle": restyle}),
    )?;
    if !bounded(&prompt, 12000) {
        return Err((422, "Invalid posterPrompt() text".into()));
    }
    let prompt = strval(&prompt);
    let variant = b["variant"].as_u64().unwrap_or(0);
    let key = hash(json!([name, model, prompt, variant, reference.as_ref().map(hash)]).to_string());
    let file = root.join(format!("{key}.image"));
    let _guard = GENERATE.try_lock().map_err(|_| {
        (
            409,
            "Another poster is generating. Wait for it to finish.".into(),
        )
    })?;
    if let Ok(bytes) = fs::read(&file) {
        image(&bytes)?;
        return Ok(json!({"cached":true,"image":B64.encode(bytes)}));
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(300))
        .build();
    let result = if name == "Stable Diffusion" {
        let mut payload =
            json!({"prompt":prompt,"width":640,"height":960,"steps":25,"batch_size":1});
        let action = if reference.is_some() {
            payload["init_images"] = json!([b["reference"]]);
            payload["denoising_strength"] = json!(if restyle { 0.53 } else { 0.72 });
            "img2img"
        } else {
            "txt2img"
        };
        agent
            .post(&format!(
                "{}/sdapi/v1/{action}",
                model.trim_end_matches('/')
            ))
            .set("Content-Type", "application/json")
            .send_string(&payload.to_string())
    } else {
        let auth = format!(
            "Bearer {}",
            setting("REX_POSTERS_OPENAI_KEY").unwrap_or_default()
        );
        openai(
            &agent,
            "https://api.openai.com/v1/images",
            &auth,
            &model,
            &prompt,
            reference,
            &key,
        )?
    };
    let answer = parse(&response(result, name, 16 << 20)?)?;
    let bytes = decode(if name == "Stable Diffusion" {
        &answer["images"][0]
    } else {
        &answer["data"][0]["b64_json"]
    })?;
    write_atomic(&file, &bytes).map_err(disk)?;
    Ok(json!({"image":B64.encode(bytes),"cached":false}))
}

fn openai(
    agent: &ureq::Agent,
    url: &str,
    auth: &str,
    model: &str,
    prompt: &str,
    reference: Option<Vec<u8>>,
    key: &str,
) -> Result<std::result::Result<ureq::Response, ureq::Error>> {
    Ok(if let Some(bytes) = reference {
        let boundary = format!("rex-{}", &key[..32]);
        let mut form = Vec::new();
        for (field, value) in [
            ("model", &model[..]),
            ("prompt", &prompt[..]),
            ("size", "1024x1536"),
        ] {
            form.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n").as_bytes());
        }
        let kind = image(&bytes)?;
        form.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"poster.{kind}\"\r\nContent-Type: image/{kind}\r\n\r\n").as_bytes());
        form.extend(bytes);
        form.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
        agent
            .post(&format!("{url}/edits"))
            .set("Authorization", auth)
            .set(
                "Content-Type",
                &format!("multipart/form-data; boundary={boundary}"),
            )
            .send_bytes(&form)
    } else {
        agent
            .post(&format!("{url}/generations"))
            .set("Authorization", auth)
            .set("Content-Type", "application/json")
            .send_string(&json!({"model":model,"prompt":prompt,"size":"1024x1536"}).to_string())
    })
}

pub fn handle(app: &App, action: &str, b: J) -> Result<J> {
    let editor = Editor::installed(app, b["addon"].as_str().unwrap_or("posters"))?;
    let rex = Rex {
        app,
        editor,
        token: setting("REX_POSTERS_TOKEN").ok_or((
            403,
            "Set REX_POSTERS_TOKEN to the rex owner's token and restart rex-addons.".into(),
        ))?,
        agent: ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(30))
            .build(),
    };
    if action == "browse" {
        let mut result = rex.browse(&b)?;
        if b["section"].is_null() && b["collection"].is_null() && b["show"].is_null() {
            result["editor"] = definition(&rex.editor.source, rex.editor.ctx)
                .map_err(|_| (422, "Invalid poster editor configuration".into()))?;
        }
        return Ok(result);
    }
    let key = id(&b["id"])?;
    let root = app.data.join("posters");
    fs::create_dir_all(&root).map_err(disk)?;
    match action {
        "generate" => generate(&rex.editor, &root, &rex.metadata(key)?, &b),
        "item" | "apply" | "restore" => {
            let _guard = WRITE
                .lock()
                .map_err(|_| (500, "Restart rex-addons".into()))?;
            rex.item(key, &b, action, &root)
        }
        _ => Err((404, "Unknown poster action".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_api_requests_with_and_without_a_reference() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let client = std::thread::spawn(move || {
            for reference in [None, Some(vec![255, 216, 255, 217])] {
                let result = openai(
                    &ureq::agent(),
                    &url,
                    "Bearer test",
                    "model",
                    "illustration",
                    reference,
                    &"a".repeat(64),
                )
                .unwrap();
                assert_eq!(result.unwrap().status(), 200);
            }
        });
        for path in ["/generations", "/edits"] {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_eq!(req.url(), path);
            assert!(req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str() == "Bearer test"));
            let mut body = Vec::new();
            req.as_reader().read_to_end(&mut body).unwrap();
            if path == "/generations" {
                assert_eq!(
                    parse(&body).unwrap(),
                    json!({"model":"model","size":"1024x1536","prompt":"illustration"})
                );
            } else {
                let form = String::from_utf8_lossy(&body);
                assert!(
                    form.contains("name=\"image[]\"")
                        && form.contains("image/jpeg")
                        && form.contains("illustration")
                );
            }
            req.respond(tiny_http::Response::empty(200)).unwrap();
        }
        client.join().unwrap();
    }
    #[test]
    fn editors_run_without_host_bindings_and_return_data_only() {
        let source = r#"export default {
            posterEditor(ctx) {
                if ([typeof fetch, typeof storage, typeof addons, typeof console, typeof ffprobe]
                    .some(t => t !== 'undefined')) throw Error('host binding');
                return {styles:[],defaultStyle:'Custom prompt', batches:[],limit:ctx.limit};
            },
            posterLayout() { return { title:"Film", subtitle:"", badges:[["broken"]] }; }
        }"#;
        assert!(definition(source, json!({"limit":5})).is_ok());
        assert!(definition(source, json!({"limit":101})).is_err());
        let editor = Editor {
            source: Arc::new(source.into()),
            ctx: J::Null,
        };
        assert_eq!(editor.layout(&J::Null).unwrap_err().0, 422);
    }

    #[test]
    fn only_observed_badges() {
        let m = json!({"editionTitle":"Extended","Media":[{"videoResolution":"4k","Part":[{"Stream":[
            {"streamType":1,"DOVIProfile":5,"colorTrc":"smpte2084"},
            {"streamType":2,"displayTitle":"TrueHD Atmos","languageCode":"eng"},
            {"streamType":2,"languageCode":"eng"},{"streamType":3,"languageCode":"deu"}
        ]}]}]});
        assert_eq!(
            badges(&m),
            [
                "4K",
                "Dolby Vision",
                "HDR",
                "Atmos",
                "ENG",
                "Sub DEU",
                "Extended"
            ]
        );
        assert!(badges(&json!({})).is_empty());
    }
}
