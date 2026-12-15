//! One QuickJS runtime per call: the addon's `main.js` is loaded, one method of its default
//! export is called and its promise driven to the end, and the runtime is dropped. Nothing
//! survives a call but what the addon put in `storage`.
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::function::Args;
use rquickjs::{Context, Ctx, Exception, Function, Module, Object, Runtime, TypedArray, Value};
use serde_json::{Map, Value as Json};

use crate::net::{self, Hosts};
use crate::probe::Prober;

/// How much a call may take. `cpu` counts the time JavaScript runs, not the time a `fetch`
/// waits on the network; `wall` bounds the whole call.
#[derive(Clone, Copy)]
pub struct Limits {
    pub memory: usize,
    pub cpu: Duration,
    pub wall: Duration,
}

pub const ITEMS: Limits = Limits { memory: 64 << 20, cpu: Duration::from_secs(30), wall: Duration::from_secs(20 * 60) };
pub const OPEN: Limits = Limits { memory: 64 << 20, cpu: Duration::from_secs(10), wall: Duration::from_secs(90) };
/// A subtitle search answers a dialog someone is looking at: one slow website must not hold it,
/// so the whole call, its fetches included, ends at `wall`.
pub const SUBTITLES: Limits = Limits { memory: 64 << 20, cpu: Duration::from_secs(5), wall: Duration::from_secs(8) };
/// Each `translate()` call, one batch of lines: `open()`'s, as an LLM can take a minute over one.
pub const TRANSLATE: Limits = Limits { memory: 64 << 20, cpu: Duration::from_secs(10), wall: Duration::from_secs(90) };

/// A fetched body is read up to this; more is an error the addon sees.
const MAX_BODY: u64 = 16 << 20;
/// Fetched responses whose body was not read yet, at most: each holds a connection open.
const UNREAD: usize = 32;
/// An addon's storage, all keys together, as JSON: room for a probe of each of 1,000 films.
const MAX_STORAGE: usize = 16 << 20;

/// An addon's `storage`: one JSON object, written to disk when a call ends.
pub struct Storage {
    path: PathBuf,
    state: Mutex<Stored>,
}

struct Stored {
    map: Map<String, Json>,
    size: usize,
    dirty: bool,
}

fn entry_size(key: &str, value: &Json) -> usize {
    key.len() + value.to_string().len() + 4
}

impl Storage {
    pub fn open(path: PathBuf) -> Storage {
        let map: Map<String, Json> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let size = map.iter().map(|(k, v)| entry_size(k, v)).sum();
        Storage { path, state: Mutex::new(Stored { map, size, dirty: false }) }
    }

    fn get(&self, key: &str) -> Option<Json> {
        self.state.lock().unwrap().map.get(key).cloned()
    }

    /// The keys starting with `prefix`, sorted.
    fn keys(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self.state.lock().unwrap().map.keys().filter(|key| key.starts_with(prefix)).cloned().collect();
        keys.sort();
        keys
    }

    pub(crate) fn change(&self, key: &str, value: Option<Json>) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let before = state.map.get(key).map_or(0, |v| entry_size(key, v));
        let after = value.as_ref().map_or(0, |v| entry_size(key, v));
        if state.size - before + after > MAX_STORAGE {
            return Err(format!("storage is limited to {} MB", MAX_STORAGE >> 20));
        }
        state.size = state.size - before + after;
        match value {
            Some(value) => state.map.insert(key.to_string(), value),
            None => state.map.remove(key),
        };
        state.dirty = true;
        Ok(())
    }

    /// Writes what changed. Every call ends with it, so a call that sets thousands of keys
    /// writes the file once.
    pub fn flush(&self) {
        let mut state = self.state.lock().unwrap();
        if state.dirty {
            let text = serde_json::to_vec(&state.map).unwrap();
            if let Err(error) = crate::addons::write_atomic(&self.path, &text) {
                eprintln!("WARN [host] {}: {error}", self.path.display());
            }
            state.dirty = false;
        }
    }
}

pub struct Env<'a> {
    pub addon: &'a str,
    pub source: &'a str,
    /// What it may reach: its manifest's hosts and the ones its settings grant.
    pub hosts: Hosts,
    pub storage: Arc<Storage>,
    pub prober: Arc<Prober>,
    /// `addons.call`, for an addon with `requires`: (addon, function, arguments) to its result.
    pub calls: Option<Bridge>,
    /// `library`, for an addon whose manifest says `"library": true`: (section, after) to rex's
    /// answer (`GET /rex/feed/{source}/library`); no section lists the libraries.
    pub library: Option<Library>,
}

/// The host function behind `library`. Its time counts as waiting.
pub type Library = Arc<dyn Fn(Option<&str>, Option<&str>) -> Result<Json, String> + Send + Sync>;

/// The host function behind `addons.call`, which only some addons get. Its time counts as waiting.
pub type Bridge = Arc<dyn Fn(&str, &str, Vec<Json>) -> Result<Json, String> + Send + Sync>;

const PRELUDE: &str = r#"
(() => {
  const host = globalThis.__rex;
  delete globalThis.__rex;
  // QuickJS-NG's web extras: an addon gets plain ECMAScript, atob and btoa, and the globals below only.
  for (const name of ["queueMicrotask", "performance", "DOMException"]) delete globalThis[name];
  const show = (args) => args.map((arg) => {
    if (typeof arg === "string") return arg;
    if (arg instanceof Error) return arg.stack ? `${arg}\n${arg.stack}` : String(arg);
    try { return JSON.stringify(arg) ?? String(arg); } catch { return String(arg); }
  }).join(" ");
  const console = Object.freeze({
    log: (...args) => host.log("info", show(args)),
    info: (...args) => host.log("info", show(args)),
    debug: (...args) => host.log("info", show(args)),
    warn: (...args) => host.log("warn", show(args)),
    error: (...args) => host.log("error", show(args)),
  });
  async function fetch(url, init = {}) {
    let body = init.body;
    if (body instanceof ArrayBuffer) body = new Uint8Array(body);
    else if (ArrayBuffer.isView(body)) body = new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
    const binary = body instanceof Uint8Array;
    const answer = JSON.parse(host.fetch(String(url), JSON.stringify({
      method: init.method, headers: init.headers, body: binary ? undefined : body,
    }), binary ? body : null));
    let used = false;
    const read = (bytes) => {
      if (used) throw new TypeError("the body was already read");
      used = true;
      return host.body(answer.handle, bytes);
    };
    return Object.freeze({
      status: answer.status,
      ok: answer.status >= 200 && answer.status < 300,
      headers: Object.freeze(answer.headers),
      url: answer.url,
      text: async () => read(false),
      json: async () => JSON.parse(read(false)),
      bytes: async () => read(true),
    });
  }
  async function sleep(ms) {
    host.sleep(Number(ms));
  }
  async function ffprobe(target, init = {}) {
    // A link, or playlists the addon wrote ({playlist, playlists}, as open() returns them).
    const own = typeof target === "object" && target !== null && !(target instanceof URL);
    return JSON.parse(host.ffprobe(own ? "" : String(target), JSON.stringify({ headers: init.headers }), own ? JSON.stringify(target) : null));
  }
  // URL and URLSearchParams, small: the url crate parses and resolves, each URL keeps its parts
  // and each URLSearchParams its list of pairs, and a URL's params write back to its search.
  const parts = new WeakMap(), lists = new WeakMap(), paramsOf = new WeakMap(), owners = new WeakMap();
  const parse = (link, base = null, field = null, value = null) => JSON.parse(host.url(link, base, field, value));
  const decode = (text) => { text = text.replace(/\+/g, " "); try { return decodeURIComponent(text); } catch { return text; } };
  const encode = (text) => encodeURIComponent(text).replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase()).replace(/%20/g, "+");
  const pairs = (query) => query.replace(/^\?/, "").split("&").filter(Boolean).map((pair) => {
    const at = pair.indexOf("=");
    return at < 0 ? [decode(pair), ""] : [decode(pair.slice(0, at)), decode(pair.slice(at + 1))];
  });
  const changed = (params) => {
    const url = owners.get(params);
    if (url) parts.set(url, parse(url.href, null, "search", params.toString()));
  };
  class URLSearchParams {
    constructor(init = "") {
      lists.set(this, typeof init === "object" && init !== null
        ? (Symbol.iterator in init ? [...init] : Object.entries(init)).map(([name, value]) => [String(name), String(value)])
        : pairs(String(init)));
    }
    get(name) { return lists.get(this).find(([n]) => n === String(name))?.[1] ?? null; }
    getAll(name) { return lists.get(this).filter(([n]) => n === String(name)).map(([, v]) => v); }
    has(name) { return lists.get(this).some(([n]) => n === String(name)); }
    append(name, value) { lists.get(this).push([String(name), String(value)]); changed(this); }
    delete(name) { lists.set(this, lists.get(this).filter(([n]) => n !== String(name))); changed(this); }
    set(name, value) {
      name = String(name);
      const list = lists.get(this), at = list.findIndex(([n]) => n === name);
      if (at < 0) list.push([name, String(value)]);
      else { list[at] = [name, String(value)]; lists.set(this, list.filter(([n], i) => n !== name || i === at)); }
      changed(this);
    }
    toString() { return lists.get(this).map(([n, v]) => `${encode(n)}=${encode(v)}`).join("&"); }
    entries() { return lists.get(this).map(([n, v]) => [n, v])[Symbol.iterator](); }
    keys() { return lists.get(this).map(([n]) => n)[Symbol.iterator](); }
    values() { return lists.get(this).map(([, v]) => v)[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
  }
  class URL {
    constructor(link, base) { parts.set(this, parse(String(link), base === undefined ? null : String(base))); }
    get searchParams() {
      if (!paramsOf.has(this)) {
        const params = new URLSearchParams(this.search);
        paramsOf.set(this, params);
        owners.set(params, this);
      }
      return paramsOf.get(this);
    }
    toString() { return this.href; }
    toJSON() { return this.href; }
  }
  // Bytes as they are; anything else as text, in UTF-8.
  const view = (value) => value instanceof ArrayBuffer ? new Uint8Array(value)
    : ArrayBuffer.isView(value) ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength) : null;
  const utf8 = (text) => host.encode(String(text).toWellFormed());
  const bytesOf = (value) => view(value) ?? utf8(value);
  const hash = (algorithm, data) => host.hash(String(algorithm), null, bytesOf(data), false);
  const hmac = (algorithm, key, data) => host.hash(String(algorithm), bytesOf(key), bytesOf(data), true);
  class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(text = "") { return utf8(text); }
  }
  class TextDecoder {
    constructor(label = "utf-8") {
      if (!["utf-8", "utf8", "unicode-1-1-utf-8"].includes(String(label).trim().toLowerCase())) {
        throw new RangeError(`TextDecoder: ${label} is not supported, only utf-8`);
      }
    }
    get encoding() { return "utf-8"; }
    decode(bytes) {
      if (bytes === undefined) return "";
      const bytesView = view(bytes);
      if (!bytesView) throw new TypeError("TextDecoder: decode() takes an ArrayBuffer or a typed array");
      return host.decode(bytesView);
    }
  }
  const integers = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, BigInt64Array, BigUint64Array];
  const crypto = Object.freeze({
    getRandomValues(array) {
      if (!integers.some((type) => array instanceof type)) throw new TypeError("crypto.getRandomValues: give an integer typed array");
      if (array.byteLength > 65536) throw new RangeError("crypto.getRandomValues: at most 65536 bytes at a time");
      new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(host.random(array.byteLength));
      return array;
    },
    randomUUID() {
      const b = host.random(16);
      b[6] = (b[6] & 0x0f) | 0x40;
      b[8] = (b[8] & 0x3f) | 0x80;
      const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
      return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
    },
  });
  for (const name of ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"]) {
    Object.defineProperty(URL.prototype, name, {
      get() { return parts.get(this)[name]; },
      set: name === "origin" ? undefined : function (value) {
        parts.set(this, parse(this.href, null, name, String(value)));
        if (paramsOf.has(this)) lists.set(paramsOf.get(this), pairs(this.search));
      },
      configurable: true,
    });
  }
  const storage = Object.freeze({
    get: (key) => { const value = host.storageGet(String(key)); return value === undefined ? undefined : JSON.parse(value); },
    set: (key, value) => { value === undefined ? host.storageDelete(String(key)) : host.storageSet(String(key), JSON.stringify(value)); },
    delete: (key) => { host.storageDelete(String(key)); },
    keys: (prefix = "") => JSON.parse(host.storageKeys(String(prefix))),
  });
  const globals = { console, fetch, ffprobe, storage, sleep, URL, URLSearchParams, hash, hmac, TextEncoder, TextDecoder, crypto };
  if (host.library) {
    globals.library = Object.freeze({
      sections: async () => JSON.parse(host.library("", "")).sections,
      items: async (section, after) => JSON.parse(host.library(String(section), after == null ? "" : String(after))),
    });
  }
  if (host.call) {
    globals.addons = Object.freeze({
      call: async (id, name, ...args) => JSON.parse(host.call(String(id), String(name), JSON.stringify(args))),
    });
  }
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { value, writable: false, configurable: false, enumerable: false });
  }
})();
"#;

/// `default[method](...args)` in a fresh runtime, its promise driven to the end, as JSON. An
/// empty `method` only loads the module and answers which of the functions `args` names it exports.
pub fn call(env: &Env, method: &str, args: &[Json], limits: Limits) -> Result<Json, String> {
    run(env.source, Some(env), method, args, limits)
}

/// Owner-facing editors process private metadata. Give them only JSON and
/// standard JavaScript, even if the same addon has network access for its feed.
pub fn pure(source: &str, method: &str, args: &[Json]) -> Result<Json, String> {
    let limits = Limits { memory: 16 << 20, cpu: Duration::from_secs(1), wall: Duration::from_secs(2) };
    run(source, None, method, args, limits)
}

fn run(source: &str, env: Option<&Env>, method: &str, args: &[Json], limits: Limits) -> Result<Json, String> {
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    runtime.set_memory_limit(limits.memory);
    // Calls run on the host's request threads, whose stacks are small.
    runtime.set_max_stack_size(512 << 10);
    let start = Instant::now();
    let waited = Rc::new(Cell::new(Duration::ZERO));
    let stopped = Rc::new(Cell::new(None::<&'static str>));
    {
        let (waited, stopped) = (waited.clone(), stopped.clone());
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let elapsed = start.elapsed();
            let reason = if elapsed > limits.wall {
                Some("wall")
            } else if elapsed.saturating_sub(waited.get()) > limits.cpu {
                Some("cpu")
            } else {
                None
            };
            stopped.set(stopped.get().or(reason));
            reason.is_some()
        })));
    }
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let result = context.with(|ctx| -> Result<Json, String> {
        let caught = |error: rquickjs::Error| describe(&ctx, error);
        if let Some(env) = env {
            install(&ctx, env, waited.clone(), start + limits.wall, limits.wall).map_err(caught)?;
        }
        let module = Module::declare(ctx.clone(), "main.js", source).map_err(caught)?;
        let (module, loaded) = module.eval().map_err(caught)?;
        loaded.finish::<()>().map_err(caught)?;
        let exported: Value = module.get("default").map_err(caught)?;
        let Some(exported) = exported.into_object() else {
            return Err("main.js has no default export object".into());
        };
        if method.is_empty() {
            // Installing: the module loads; which of the functions asked about it exports.
            let mut found = Vec::new();
            for name in args.iter().filter_map(Json::as_str) {
                if exported.get::<_, Value>(name).map_err(caught)?.is_function() {
                    found.push(Json::from(name));
                }
            }
            return Ok(Json::Array(found));
        }
        let function: Value = exported.get(method).map_err(caught)?;
        let Some(function) = function.into_function() else {
            return Err(format!("main.js exports no {method}()"));
        };
        let mut call_args = Args::new(ctx.clone(), args.len());
        call_args.this(exported).map_err(caught)?;
        for arg in args {
            call_args.push_arg(ctx.json_parse(arg.to_string()).map_err(caught)?).map_err(caught)?;
        }
        let mut returned: Value = function.call_arg(call_args).map_err(caught)?;
        if let Some(promise) = returned.as_promise() {
            returned = promise.finish::<Value>().map_err(|error| match error {
                rquickjs::Error::WouldBlock => format!("{method}() never finished: it waits on something that never comes (there are no timers)"),
                error => caught(error),
            })?;
        }
        match ctx.json_stringify(returned).map_err(caught)? {
            Some(text) => serde_json::from_str(&text.to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string()),
            None => Ok(Json::Null),
        }
    });
    if let Some(env) = env { env.storage.flush(); }
    match stopped.get() {
        Some("wall") => Err(format!("{method}() took longer than {} s", limits.wall.as_secs())),
        Some(_) => Err(format!("{method}() ran JavaScript for longer than {} s", limits.cpu.as_secs())),
        None => result,
    }
}

/// An error out of QuickJS as text: the thrown value's message and stack.
fn describe(ctx: &Ctx, error: rquickjs::Error) -> String {
    if !matches!(error, rquickjs::Error::Exception) {
        return error.to_string();
    }
    let thrown = ctx.catch();
    if let Some(exception) = thrown.as_exception() {
        let message = exception.message().unwrap_or_default();
        return match exception.stack() {
            Some(stack) if !stack.trim().is_empty() => format!("{message}\n{}", stack.trim_end()),
            _ => message,
        };
    }
    match ctx.json_stringify(thrown.clone()) {
        Ok(Some(text)) => text.to_string().unwrap_or_default(),
        _ => format!("{thrown:?}"),
    }
}

fn throw(ctx: &Ctx, message: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, message)
}

/// What a fetch or body read that failed at the call's deadline says, rather than ureq's timeout.
fn out_of_time(deadline: Instant, wall: Duration, what: &str, error: String) -> String {
    if Instant::now() >= deadline {
        format!("{what}: no time left, a call may take {} s in all", wall.as_secs())
    } else {
        format!("{what}: {error}")
    }
}

fn install<'js>(ctx: &Ctx<'js>, env: &Env, waited: Rc<Cell<Duration>>, deadline: Instant, wall: Duration) -> rquickjs::Result<()> {
    let host = Object::new(ctx.clone())?;
    let addon = env.addon.to_string();
    host.set(
        "log",
        Function::new(ctx.clone(), move |level: String, text: String| {
            let line = format!("[addon {addon}] {}", crate::app::masked(&addon, &text));
            match level.as_str() {
                "info" => crate::app::emit(&addon, &line, false),
                _ => crate::app::emit(&addon, &format!("{} {line}", level.to_uppercase()), true),
            }
        })?,
    )?;

    let agent = net::sandboxed_agent(&env.hosts);
    let hosts = env.hosts.clone();
    let bodies: Rc<RefCell<Vec<Option<ureq::Response>>>> = Rc::default();
    let (fetch_bodies, fetch_waited) = (bodies.clone(), waited.clone());
    host.set(
        "fetch",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, url: String, init: String, bytes: Option<TypedArray<'js, u8>>| -> rquickjs::Result<String> {
            let init: Json = serde_json::from_str(&init).unwrap_or_default();
            // A copy: no JavaScript runs while it's taken.
            let bytes = bytes.map(|bytes| unsafe { bytes.as_bytes() }.map(<[u8]>::to_vec).unwrap_or_default());
            let body = bytes.as_deref().or(init["body"].as_str().map(str::as_bytes));
            let method = init["method"].as_str().unwrap_or("GET").to_ascii_uppercase();
            if !matches!(method.as_str(), "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE") {
                return Err(throw(&ctx, &format!("fetch: method {method} is not allowed")));
            }
            let headers: Vec<(String, String)> = init["headers"]
                .as_object()
                .map(|headers| {
                    headers
                        .iter()
                        .map(|(name, value)| (name.clone(), value.as_str().map_or_else(|| value.to_string(), str::to_string)))
                        .collect()
                })
                .unwrap_or_default();
            let started = Instant::now();
            // The response's body is bounded by the same deadline.
            let sent = net::request_until(&agent, &hosts, &method, &url, &headers, body, Some(deadline));
            fetch_waited.set(fetch_waited.get() + started.elapsed());
            let (response, final_url) = sent.map_err(|error| throw(&ctx, &out_of_time(deadline, wall, "fetch", error)))?;
            let mut names = response.headers_names();
            names.dedup();
            let headers: Map<String, Json> = names
                .into_iter()
                .map(|name| {
                    let value = response.all(&name).join(", ");
                    (name.to_ascii_lowercase(), Json::String(value))
                })
                .collect();
            let status = response.status();
            let mut bodies = fetch_bodies.borrow_mut();
            // Each unread body holds a connection: past UNREAD, the oldest is closed.
            if bodies.iter().filter(|body| body.is_some()).count() >= UNREAD {
                if let Some(oldest) = bodies.iter_mut().find(|body| body.is_some()) {
                    *oldest = None;
                }
            }
            bodies.push(Some(response));
            Ok(serde_json::json!({"status": status, "headers": headers, "url": final_url, "handle": bodies.len() - 1}).to_string())
        })?,
    )?;
    host.set(
        "body",
        Function::new(ctx.clone(), {
            let waited = waited.clone();
            move |ctx: Ctx<'js>, handle: usize, binary: bool| -> rquickjs::Result<Value<'js>> {
            let response = bodies.borrow_mut().get_mut(handle).and_then(Option::take);
            let Some(response) = response else {
                return Err(throw(&ctx, &format!("the body was already read, or closed after {UNREAD} newer unread ones")));
            };
            let started = Instant::now();
            let mut bytes = Vec::new();
            let read = response.into_reader().take(MAX_BODY + 1).read_to_end(&mut bytes);
            waited.set(waited.get() + started.elapsed());
            read.map_err(|error| throw(&ctx, &out_of_time(deadline, wall, "reading the body", error.to_string())))?;
            if bytes.len() as u64 > MAX_BODY {
                return Err(throw(&ctx, &format!("the body is over {} MB", MAX_BODY >> 20)));
            }
            // Copied into QuickJS's own memory, so the call's memory limit counts it.
            match binary {
                true => Ok(TypedArray::<u8>::new_copy(ctx, bytes)?.into_value()),
                false => Ok(rquickjs::String::from_str(ctx, &String::from_utf8_lossy(&bytes))?.into_value()),
            }
        }})?,
    )?;

    host.set(
        "url",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, link: String, base: Option<String>, field: Option<String>, value: Option<String>| -> rquickjs::Result<String> {
                use url::quirks;
                let invalid = |link: &str| throw(&ctx, &format!("Invalid URL: {link}"));
                let mut url = match &base {
                    Some(base) => url::Url::parse(base).and_then(|base| base.join(&link)),
                    None => url::Url::parse(&link),
                }
                .map_err(|_| invalid(&link))?;
                // A setter: as in browsers, a value that doesn't fit leaves the URL as it was.
                if let (Some(field), Some(value)) = (field, value) {
                    match field.as_str() {
                        "href" => quirks::set_href(&mut url, &value).map_err(|_| invalid(&value))?,
                        "protocol" => quirks::set_protocol(&mut url, &value).unwrap_or(()),
                        "username" => quirks::set_username(&mut url, &value).unwrap_or(()),
                        "password" => quirks::set_password(&mut url, &value).unwrap_or(()),
                        "host" => quirks::set_host(&mut url, &value).unwrap_or(()),
                        "hostname" => quirks::set_hostname(&mut url, &value).unwrap_or(()),
                        "port" => quirks::set_port(&mut url, &value).unwrap_or(()),
                        "pathname" => quirks::set_pathname(&mut url, &value),
                        "search" => quirks::set_search(&mut url, &value),
                        "hash" => quirks::set_hash(&mut url, &value),
                        _ => (),
                    };
                }
                Ok(serde_json::json!({
                    "href": quirks::href(&url), "origin": quirks::origin(&url), "protocol": quirks::protocol(&url),
                    "username": quirks::username(&url), "password": quirks::password(&url), "host": quirks::host(&url),
                    "hostname": quirks::hostname(&url), "port": quirks::port(&url), "pathname": quirks::pathname(&url),
                    "search": quirks::search(&url), "hash": quirks::hash(&url),
                })
                .to_string())
            },
        )?,
    )?;
    host.set(
        "hash",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, algorithm: String, key: Option<TypedArray<'js, u8>>, data: TypedArray<'js, u8>, keyed: bool| -> rquickjs::Result<String> {
                use hmac::Mac;
                use md5::Digest;
                use ring::{digest, hmac as ring_hmac};
                // Copies: no JavaScript runs while they're taken.
                let key = key.and_then(|key| unsafe { key.as_bytes() }.map(<[u8]>::to_vec)).unwrap_or_default();
                let data = unsafe { data.as_bytes() }.map(<[u8]>::to_vec).unwrap_or_default();
                let (plain, keyed_with) = match algorithm.to_ascii_lowercase().replace('-', "").as_str() {
                    "md5" => {
                        return Ok(crate::git::hex(&match keyed {
                            true => hmac::Hmac::<md5::Md5>::new_from_slice(&key).expect("any key length").chain_update(&data).finalize().into_bytes().to_vec(),
                            false => md5::Md5::digest(&data).to_vec(),
                        }))
                    }
                    "sha1" => (&digest::SHA1_FOR_LEGACY_USE_ONLY, ring_hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY),
                    "sha256" => (&digest::SHA256, ring_hmac::HMAC_SHA256),
                    "sha512" => (&digest::SHA512, ring_hmac::HMAC_SHA512),
                    _ => return Err(throw(&ctx, &format!("{}: {algorithm} is not md5, sha1, sha256 or sha512", if keyed { "hmac" } else { "hash" }))),
                };
                Ok(match keyed {
                    true => crate::git::hex(ring_hmac::sign(&ring_hmac::Key::new(keyed_with, &key), &data).as_ref()),
                    false => crate::git::hex(digest::digest(plain, &data).as_ref()),
                })
            },
        )?,
    )?;
    // TextEncoder and TextDecoder: UTF-8 only. A lone surrogate is encoded as U+FFFD and bytes
    // that aren't UTF-8 decode as U+FFFD, as in browsers; a leading BOM is dropped.
    host.set(
        "encode",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, text: String| -> rquickjs::Result<Value<'js>> {
            Ok(TypedArray::<u8>::new_copy(ctx, text.into_bytes())?.into_value())
        })?,
    )?;
    host.set(
        "decode",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, bytes: TypedArray<'js, u8>| -> rquickjs::Result<Value<'js>> {
            // Read in place: no JavaScript runs while it's taken.
            let bytes = unsafe { bytes.as_bytes() }.unwrap_or_default();
            let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).into_owned();
            Ok(rquickjs::String::from_str(ctx, &text)?.into_value())
        })?,
    )?;
    host.set(
        "random",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, length: usize| -> rquickjs::Result<Value<'js>> {
            let mut bytes = vec![0u8; length.min(65536)];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).map_err(|_| throw(&ctx, "crypto: no randomness"))?;
            Ok(TypedArray::<u8>::new_copy(ctx, bytes)?.into_value())
        })?,
    )?;
    let sleep_waited = waited.clone();
    host.set(
        "sleep",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, ms: f64| -> rquickjs::Result<()> {
            let wanted = Duration::try_from_secs_f64(ms.max(0.0) / 1000.0).unwrap_or(Duration::MAX);
            if wanted > deadline.saturating_duration_since(Instant::now()) {
                return Err(throw(&ctx, &format!("sleep({ms}) would outlast the call: a call may take {} s in all", wall.as_secs())));
            }
            std::thread::sleep(wanted);
            sleep_waited.set(sleep_waited.get() + wanted);
            Ok(())
        })?,
    )?;
    let storage = env.storage.clone();
    host.set(
        "storageGet",
        Function::new(ctx.clone(), move |key: String| storage.get(&key).map(|value| value.to_string()))?,
    )?;
    let storage = env.storage.clone();
    host.set(
        "storageKeys",
        Function::new(ctx.clone(), move |prefix: String| Json::from(storage.keys(&prefix)).to_string())?,
    )?;
    let storage = env.storage.clone();
    host.set(
        "storageSet",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: String, value: String| -> rquickjs::Result<()> {
            let value = serde_json::from_str(&value).map_err(|e| throw(&ctx, &e.to_string()))?;
            storage.change(&key, Some(value)).map_err(|e| throw(&ctx, &e))
        })?,
    )?;
    let storage = env.storage.clone();
    host.set(
        "storageDelete",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: String| -> rquickjs::Result<()> {
            storage.change(&key, None).map_err(|e| throw(&ctx, &e))
        })?,
    )?;
    let (prober, hosts, probe_waited) = (env.prober.clone(), env.hosts.clone(), waited.clone());
    host.set(
        "ffprobe",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, url: String, init: String, playlists: Option<String>| -> rquickjs::Result<String> {
            let init: Json = serde_json::from_str(&init).unwrap_or_default();
            let headers = init["headers"]
                .as_object()
                .map(|h| h.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect())
                .unwrap_or_default();
            let started = Instant::now();
            let probed = match playlists {
                Some(text) => prober.probe_playlists(&serde_json::from_str(&text).unwrap_or_default(), &hosts),
                None => prober.probe(&url, headers, &hosts),
            };
            probe_waited.set(probe_waited.get() + started.elapsed());
            probed.map(|probe| probe.to_string()).map_err(|error| throw(&ctx, &format!("ffprobe: {error}")))
        })?,
    )?;
    if let Some(bridge) = env.calls.clone() {
        let bridge_waited = waited.clone();
        host.set(
            "call",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, addon: String, function: String, args: String| -> rquickjs::Result<String> {
                let args = match serde_json::from_str(&args).map_err(|e| throw(&ctx, &e.to_string()))? {
                    Json::Array(args) => args,
                    _ => Vec::new(),
                };
                let started = Instant::now();
                let answer = bridge(&addon, &function, args);
                bridge_waited.set(bridge_waited.get() + started.elapsed());
                answer.map(|value| value.to_string()).map_err(|error| throw(&ctx, &error))
            })?,
        )?;
    }
    if let Some(library) = env.library.clone() {
        let library_waited = waited.clone();
        host.set(
            "library",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, section: String, after: String| -> rquickjs::Result<String> {
                let started = Instant::now();
                let answer = library((!section.is_empty()).then_some(section.as_str()), (!after.is_empty()).then_some(after.as_str()));
                library_waited.set(library_waited.get() + started.elapsed());
                answer.map(|value| value.to_string()).map_err(|error| throw(&ctx, &format!("library: {error}")))
            })?,
        )?;
    }
    ctx.globals().set("__rex", host)?;
    ctx.eval::<(), _>(PRELUDE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str, hosts: &[&str], limits: Limits) -> Result<Json, String> {
        let path = std::env::temp_dir().join(format!("rex-addons-storage-{}-{:?}.json", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let env = Env {
            addon: "test",
            source,
            hosts: Hosts::from(hosts.iter().map(|h| h.to_string()).collect::<Vec<_>>()),
            storage: Arc::new(Storage::open(path)),
            prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())),
            calls: None, library: None,
        };
        call(&env, "items", &[serde_json::json!({"config": {"n": 2}})], limits)
    }

    const QUICK: Limits = Limits { memory: 16 << 20, cpu: Duration::from_secs(1), wall: Duration::from_secs(10) };

    #[test]
    fn returns_json_and_reads_config() {
        let got = run("export default { async items(ctx) { return [{id: 'a', n: ctx.config.n}]; }, open() {} };", &[], QUICK);
        assert_eq!(got.unwrap(), serde_json::json!([{"id": "a", "n": 2}]));
    }

    #[test]
    fn library_reads_rex_through_the_host_and_only_where_the_manifest_asks() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let source = "export default { async items() {
            return [typeof library === 'undefined' ? 'none' : 'some', await library.sections(), await library.items(2, 100300), await library.items('1')];
        }, open() {} };";
        let env = Env {
            addon: "channels", source, hosts: Hosts::default(), storage: Arc::new(Storage::open(PathBuf::from("/dev/null"))),
            prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())), calls: None,
            library: Some(Arc::new(move |section: Option<&str>, after: Option<&str>| {
                seen.lock().unwrap().push(format!("{section:?} {after:?}"));
                Ok(match section {
                    None => serde_json::json!({"sections": [{"id": "1", "type": "movie"}]}),
                    Some(section) => serde_json::json!({"section": section, "items": [{"ratingKey": "7"}]}),
                })
            })),
        };
        let answer = call(&env, "items", &[], QUICK).unwrap();
        assert_eq!(answer, serde_json::json!(["some", [{"id": "1", "type": "movie"}], {"section": "2", "items": [{"ratingKey": "7"}]},
            {"section": "1", "items": [{"ratingKey": "7"}]}]));
        assert_eq!(*asked.lock().unwrap(), vec!["None None", "Some(\"2\") Some(\"100300\")", "Some(\"1\") None"]);
        let without = Env { library: None, ..env };
        assert_eq!(call(&without, "items", &[], QUICK).unwrap_err().contains("library is not defined"), true);
    }

    #[test]
    fn only_the_host_globals_beyond_ecmascript() {
        let got = run(
            "export default { items() { return ['setTimeout', 'setInterval', 'require', 'process', 'XMLHttpRequest', 'WebSocket', '__rex', 'os', 'std', 'print',
               'queueMicrotask', 'performance', 'DOMException', 'spotify', 'addons']
               .filter((name) => typeof globalThis[name] !== 'undefined')
               .concat([typeof fetch, typeof console.log, typeof storage.get, typeof storage.keys, typeof ffprobe, typeof sleep, typeof atob, typeof btoa, typeof URL,
                 typeof URLSearchParams, typeof hash, typeof hmac, typeof TextEncoder, typeof TextDecoder, typeof crypto.getRandomValues, typeof crypto.randomUUID,
                 typeof crypto.subtle]); }, open() {} };",
            &[],
            QUICK,
        );
        let mut want = vec!["function"; 16];
        want.push("undefined");
        assert_eq!(got.unwrap(), serde_json::json!(want));
    }

    /// `addons.call`, which an addon gets only when its manifest asks: its answers come back as
    /// JSON, its errors as thrown errors, and its time is waiting, not JavaScript time.
    #[test]
    fn the_calls_bridge_answers_json_throws_errors_and_counts_as_waiting() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let calls_seen = seen.clone();
        let env = Env {
            addon: "test",
            source: "export default { async items() {
               const thrown = async (f) => { try { await f(); return 'no error'; } catch (e) { return e.message; } };
               return [await addons.call('other', 'find', 'a song', 2, {x: [1]}), await addons.call('other', 'find', 'another'),
                 await addons.call('other', 'nothing'), await thrown(() => addons.call('other', 'fail'))];
             }, open() {} };",
            hosts: Hosts::default(),
            storage: Arc::new(Storage::open(PathBuf::from("/dev/null"))),
            prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())),
            library: None,
            calls: Some(Arc::new(move |id: &str, name: &str, args: Vec<Json>| {
                calls_seen.lock().unwrap().push(format!("{id}.{name} {}", Json::Array(args.clone())));
                match name {
                    "fail" => Err("other: no such song".into()),
                    "nothing" => Ok(Json::Null),
                    // Slow: the 1 s of JavaScript time allowed is not spent on it.
                    _ => { std::thread::sleep(Duration::from_millis(700)); Ok(serde_json::json!({"url": "https://cdn.example/a.m4a"})) }
                }
            })),
        };
        let got = call(&env, "items", &[], QUICK).unwrap();
        assert_eq!(got, serde_json::json!([{"url": "https://cdn.example/a.m4a"}, {"url": "https://cdn.example/a.m4a"}, null, "other: no such song"]));
        assert_eq!(*seen.lock().unwrap(), ["other.find [\"a song\",2,{\"x\":[1]}]", "other.find [\"another\"]", "other.nothing []", "other.fail []"]);
    }

    #[test]
    fn base64_as_browsers_do_it() {
        let got = run(
            "export default { items() {
               const thrown = (f) => { try { f(); return 'no error'; } catch (e) { return e.name; } };
               return [btoa(''), btoa('hello'), btoa('\\xff\\xfe\\x00'), atob('aGVsbG8='), atob(' aGVs bG8\\n'), atob('aGVsbG8'), atob('//4A') === '\\xff\\xfe\\x00',
                 thrown(() => btoa('\\u20ac')), thrown(() => atob('a')), thrown(() => atob('a*bc')), thrown(() => atob('aGVsbG8=='))];
             }, open() {} };",
            &[],
            QUICK,
        );
        assert_eq!(
            got.unwrap(),
            serde_json::json!(["", "aGVsbG8=", "//4A", "hello", "hello", "hello", true, "InvalidCharacterError", "InvalidCharacterError", "InvalidCharacterError", "InvalidCharacterError"])
        );
    }

    #[test]
    fn url_resolves_links_and_edits_queries() {
        let got = run(
            r#"export default { items() {
               const thrown = (f) => { try { f(); return 'no error'; } catch (e) { return e.name; } };
               const u = new URL('../b/c.mp4?x=1#t', 'https://user:pw@Example.com:8443/a/d/index.html');
               const got = [u.href, u.protocol, u.host, u.hostname, u.port, u.pathname, u.search, u.hash, u.origin, u.username,
                 new URL('//cdn.example/x', 'https://a.example/y').href, new URL('/root', new URL('https://a.example/y/z')).href,
                 new URL('?page=2', 'https://a.example/list?page=1').href, new URL('https://a.example:443/').port,
                 thrown(() => new URL('not a link')), thrown(() => new URL('/relative'))];
               const v = new URL('https://api.example/search?q=a+b&q=c%26d&empty');
               const p = v.searchParams;
               got.push(p.get('q'), p.getAll('q'), p.has('empty'), p.get('empty'), p.get('none'));
               p.set('q', 'x y'); p.append('key', "it's~"); p.delete('empty');
               got.push(v.href, [...p], [...p.keys()], p.toString());
               v.search = '?z=1';
               v.pathname = '/other';
               got.push(p.get('z'), String(v), JSON.stringify({ v }), new URLSearchParams({ a: 1, b: 'two words' }).toString(),
                 new URLSearchParams([['x', 'é']]).toString());
               return got;
             }, open() {} };"#,
            &[],
            QUICK,
        );
        assert_eq!(
            got.unwrap(),
            serde_json::json!([
                "https://user:pw@example.com:8443/a/b/c.mp4?x=1#t", "https:", "example.com:8443", "example.com", "8443", "/a/b/c.mp4",
                "?x=1", "#t", "https://example.com:8443", "user",
                "https://cdn.example/x", "https://a.example/root", "https://a.example/list?page=2", "",
                "TypeError", "TypeError",
                "a b", ["a b", "c&d"], true, "", null,
                "https://api.example/search?q=x+y&key=it%27s%7E", [["q", "x y"], ["key", "it's~"]], ["q", "key"], "q=x+y&key=it%27s%7E",
                "1", "https://api.example/other?z=1", "{\"v\":\"https://api.example/other?z=1\"}", "a=1&b=two+words", "x=%C3%A9"
            ])
        );
    }

    #[test]
    fn hash_and_hmac_in_hex() {
        let got = run(
            "export default { items() {
               const fox = 'The quick brown fox jumps over the lazy dog';
               const thrown = (f) => { try { f(); return 'no error'; } catch (e) { return e.message; } };
               const abc = new Uint8Array([0x61, 0x62, 0x63]);
               return [hash('sha1', 'abc'), hash('sha256', 'abc'), hash('SHA-512', 'abc'), hash('sha256', '\\u00e9'),
                 hmac('sha1', 'key', fox), hmac('sha256', 'key', fox), hmac('sha512', 'key', fox), thrown(() => hash('crc32', 'abc')),
                 hash('md5', 'abc'), hmac('MD5', 'key', fox),
                 // Bytes as they are: a Uint8Array, a view into a larger buffer, an ArrayBuffer.
                 hash('sha256', abc), hash('sha256', new Uint8Array([0, 0x61, 0x62, 0x63, 0]).subarray(1, 4)), hash('md5', abc.buffer),
                 hmac('sha256', new TextEncoder().encode('key'), fox), hash('sha256', new Uint8Array([0xff])) === hash('sha256', '\\u00ff')];
             }, open() {} };",
            &[],
            QUICK,
        );
        let abc256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let fox256 = "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8";
        assert_eq!(
            got.unwrap(),
            serde_json::json!([
                "a9993e364706816aba3e25717850c26c9cd0d89d",
                abc256,
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
                "4a99557e4033c3539de2eb65472017cad5f9557f7a0625a09f1c3f6e2ba69c4c",
                "de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9",
                fox256,
                "b42af09057bac1e2d41708e48a902e09b5ff7f12ab428a4fe86653c73dd248fb82f948a549f7b791a5b41915ee4d1ec3935357e4e2317250d0372afa2ebeeb3a",
                "hash: crc32 is not md5, sha1, sha256 or sha512",
                "900150983cd24fb0d6963f7d28e17f72",
                "80070713463e7749b90c2dc24911e275",
                abc256, abc256, "900150983cd24fb0d6963f7d28e17f72", fox256,
                // Text is UTF-8: U+00FF is two bytes, not the byte 0xff.
                false
            ])
        );
    }

    #[test]
    fn text_encoding_and_random_values_as_browsers_do_them() {
        let got = run(
            r#"export default { items() {
               const thrown = (f) => { try { f(); return 'no error'; } catch (e) { return e.name; } };
               const encoded = new TextEncoder().encode('aé€😀');
               const decoder = new TextDecoder();
               const ints = new Uint32Array(4), view = new Uint8Array(32).subarray(8, 24);
               const filled = crypto.getRandomValues(ints) === ints && crypto.getRandomValues(view) === view;
               const uuid = crypto.randomUUID();
               return [encoded instanceof Uint8Array, Array.from(encoded), Array.from(new TextEncoder().encode('\ud800x')), new TextEncoder().encode().length,
                 new TextEncoder().encoding, decoder.encoding, decoder.decode(encoded), decoder.decode(encoded.buffer), decoder.decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x68, 0xff])),
                 decoder.decode(), new TextDecoder('UTF8').decode(new Uint8Array([0x6f, 0x6b])),
                 thrown(() => new TextDecoder('latin1')), thrown(() => decoder.decode('text')),
                 filled, ints.some((n) => n !== 0), view.some((n) => n !== 0),
                 /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid), uuid !== crypto.randomUUID(),
                 thrown(() => crypto.getRandomValues(new Float32Array(2))), thrown(() => crypto.getRandomValues(new Uint8Array(65537))),
                 crypto.getRandomValues(new Uint8Array(65536)).length];
             }, open() {} };"#,
            &[],
            QUICK,
        );
        assert_eq!(
            got.unwrap(),
            serde_json::json!([
                true, [0x61, 0xc3, 0xa9, 0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80], [0xef, 0xbf, 0xbd, 0x78], 0,
                "utf-8", "utf-8", "a\u{e9}\u{20ac}\u{1f600}", "a\u{e9}\u{20ac}\u{1f600}", "h\u{fffd}",
                "", "ok",
                "RangeError", "TypeError",
                true, true, true,
                true, true,
                "TypeError", "RangeError",
                65536
            ])
        );
    }

    #[test]
    fn memory_is_limited() {
        let error = run("export default { items() { const a = []; for (;;) a.push('x'.repeat(1 << 20) + a.length); }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.contains("out of memory"), "{error}");
    }

    #[test]
    fn cpu_is_limited() {
        let started = Instant::now();
        let error = run("export default { items() { for (;;) {} }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.contains("longer than 1 s"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn sleep_is_waited_time_within_the_call() {
        // 1.2 s asleep, with 1 s of JavaScript time allowed.
        let started = Instant::now();
        let got = run("export default { async items() { await sleep(600); await sleep('600'); return 'woke'; }, open() {} };", &[], QUICK);
        assert_eq!(got.unwrap(), serde_json::json!("woke"));
        assert!(started.elapsed() >= Duration::from_millis(1200));
        let started = Instant::now();
        let error = run("export default { async items() { await sleep(60000); }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.starts_with("sleep(60000) would outlast the call: a call may take 10 s in all"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn fetch_refuses_hosts_not_listed() {
        let error = run("export default { async items() { await fetch('https://elsewhere.example.org/x'); }, open() {} };", &["example.com"], QUICK).unwrap_err();
        assert!(error.contains("elsewhere.example.org is not in the addon's hosts"), "{error}");
        // `*` is any public host, never this device.
        let error = run("export default { async items() { await fetch('http://127.0.0.1:32400/rex/sources'); }, open() {} };", &["*"], QUICK).unwrap_err();
        assert!(error.contains("127.0.0.1 is not in the addon's hosts"), "{error}");
        let error = run("export default { async items() { await fetch('http://localtest.me:32400/'); }, open() {} };", &["*"], QUICK);
        if let Err(error) = error {
            // localtest.me resolves to 127.0.0.1 where DNS answers; offline it does not resolve at all.
            assert!(error.contains("this device") || error.contains("resolve"), "{error}");
        }
    }

    #[test]
    fn no_imports_and_no_timers_to_wait_on() {
        let error = run("import x from './other.js'; export default { items() { return x; }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.contains("other.js"), "{error}");
        let error = run("export default { items() { return new Promise(() => {}); }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.contains("never finished"), "{error}");
    }

    #[test]
    fn storage_persists_between_calls() {
        let path = std::env::temp_dir().join(format!("rex-addons-storage-keep-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let source = "export default { items() { const n = (storage.get('n') ?? 0) + 1; storage.set('n', n); storage.set('gone', 1); storage.delete('gone');
            storage.set('probe:b', 1); storage.set('probe:a', 2); storage.set('probed', 3);
            return [n, storage.get('gone'), storage.keys(), storage.keys('probe:'), storage.keys('none')]; }, open() {} };";
        let call_once = || {
            let env = Env {
                addon: "test",
                source,
                hosts: Hosts::default(),
                storage: Arc::new(Storage::open(path.clone())),
                prober: Arc::new(Prober::new(None, "127.0.0.1:9".parse().unwrap())),
                    calls: None, library: None,
            };
            call(&env, "items", &[], QUICK).unwrap()
        };
        let keys = serde_json::json!(["n", "probe:a", "probe:b", "probed"]);
        assert_eq!(call_once(), serde_json::json!([1, null, keys, ["probe:a", "probe:b"], []]));
        assert_eq!(call_once(), serde_json::json!([2, null, keys, ["probe:a", "probe:b"], []]));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_thrown_error_names_its_message() {
        let error = run("export default { items() { throw new Error('catalog down'); }, open() {} };", &[], QUICK).unwrap_err();
        assert!(error.starts_with("catalog down"), "{error}");
    }

    #[test]
    fn ffprobe_needs_the_flag_and_the_hosts() {
        let error = run("export default { async items() { return await ffprobe('https://example.com/a.mp4'); }, open() {} };", &["example.com"], QUICK).unwrap_err();
        assert!(error.starts_with("ffprobe: ffprobe() is not available: rex-addons runs without --ffprobe"), "{error}");
        let env = Env {
            addon: "test",
            source: "export default { async items() { return await ffprobe('http://127.0.0.1:32400/library/parts/1/file.mp4'); }, open() {} };",
            hosts: Hosts::from(vec!["*".into()]),
            storage: Arc::new(Storage::open(PathBuf::from("/dev/null"))),
            prober: Arc::new(Prober::new(Some("ffprobe".into()), "127.0.0.1:9".parse().unwrap())),
            calls: None, library: None,
        };
        let error = call(&env, "items", &[], QUICK).unwrap_err();
        assert!(error.starts_with("ffprobe: 127.0.0.1 is not in the addon's hosts"), "{error}");
    }

    /// This machine's network address: the sandbox never fetches loopback.
    fn lan_ip() -> Option<std::net::IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
    }

    /// A server that sends `/stall` nothing and `/drip` a byte every 100 ms, each for 15 s.
    fn slow_server() -> Option<(String, String)> {
        use std::io::Write;
        let lan = lan_ip()?;
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let base = format!("http://{lan}:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut request = [0u8; 1024];
                    let read = stream.read(&mut request).unwrap_or(0);
                    if request[..read].starts_with(b"GET /drip") {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n");
                        for _ in 0..150 {
                            if stream.write_all(b"x").is_err() {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    } else {
                        std::thread::sleep(Duration::from_secs(15));
                    }
                });
            }
        });
        Some((base, lan.to_string()))
    }

    #[test]
    fn binary_bodies_both_ways() {
        let Some(lan) = lan_ip() else {
            eprintln!("skipped: no network address");
            return;
        };
        let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
        let base = format!("http://{lan}:{}", server.server_addr().to_ip().unwrap().port());
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = Vec::new();
                request.as_reader().read_to_end(&mut body).unwrap();
                let answer = if request.url() == "/bin" { vec![0, 255, 128, 10] } else { body };
                let _ = request.respond(tiny_http::Response::from_data(answer));
            }
        });
        let got = run(
            &format!(
                "export default {{ async items() {{
                   const echo = async (body) => (await fetch('{base}/echo', {{ method: 'POST', body }}));
                   const bin = await (await fetch('{base}/bin')).bytes();
                   const once = await fetch('{base}/bin');
                   await once.bytes();
                   let again;
                   try {{ await once.text(); }} catch (e) {{ again = e.message; }}
                   const sent = new Uint8Array([1, 2, 250, 0]);
                   return [bin instanceof Uint8Array, Array.from(bin), again, Array.from(await (await echo(sent.subarray(1))).bytes()),
                     Array.from(await (await echo(sent.buffer)).bytes()), await (await echo('text \\u00e9')).text()];
                 }}, open() {{}} }};"
            ),
            &[&lan.to_string()],
            QUICK,
        );
        assert_eq!(got.unwrap(), serde_json::json!([true, [0, 255, 128, 10], "the body was already read", [2, 250, 0], [1, 2, 250, 0], "text é"]));
    }

    #[test]
    fn a_slow_server_cannot_outlast_the_call() {
        let Some((base, lan)) = slow_server() else {
            eprintln!("skipped: no network address");
            return;
        };
        let limits = Limits { wall: Duration::from_secs(2), ..QUICK };
        for (what, source) in [
            ("fetch", format!("export default {{ async items() {{ await fetch('{base}/stall'); }}, open() {{}} }};")),
            ("body", format!("export default {{ async items() {{ try {{ return await (await fetch('{base}/drip')).text(); }} catch (e) {{ return e.message; }} }}, open() {{}} }};")),
        ] {
            let started = Instant::now();
            let got = run(&source, &[&lan], limits);
            assert!(started.elapsed() < Duration::from_secs(5), "{what}: took {:?}", started.elapsed());
            let (Ok(Json::String(message)) | Err(message)) = got else { panic!("{what}: {got:?}") };
            assert!(message.contains("2 s"), "{what}: {message}");
        }
    }
}
