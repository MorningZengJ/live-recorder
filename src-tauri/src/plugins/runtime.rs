use crate::plugins::manifest::host_matches;
use crate::plugins::models::LoadedPlugin;
use base64::Engine;
use md5::Md5;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use rquickjs::{Context, Function, Module, Object, Runtime, Value};
use serde_json::{json, Value as JsonValue};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(15);
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const STACK_LIMIT: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REQUESTS: u32 = 24;
const MAX_LOGS: usize = 200;

#[derive(Debug, Clone)]
pub struct PluginRuntimeError {
    pub code: String,
    pub message: String,
    pub details: Option<String>,
}

impl PluginRuntimeError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            details: None,
        }
    }
    fn with_details(mut self, details: impl Into<String>) -> Self {
        let d = details.into();
        if !d.trim().is_empty() {
            self.details = Some(d);
        }
        self
    }
}

const URL_JS: &str = r#"
(function () {
  function decodePart(value) {
    try { return decodeURIComponent(String(value).replace(/\+/g, " ")); }
    catch (e) { return String(value); }
  }
  function encodePart(value) { return encodeURIComponent(String(value)); }

  function URLSearchParams(init) {
    var pairs = [];
    function addPair(raw) {
      var idx = raw.indexOf("=");
      var k = idx < 0 ? raw : raw.slice(0, idx);
      var v = idx < 0 ? "" : raw.slice(idx + 1);
      pairs.push([decodePart(k), decodePart(v)]);
    }
    if (typeof init === "string") {
      var s = init.charAt(0) === "?" ? init.slice(1) : init;
      if (s) s.split("&").forEach(addPair);
    } else if (Array.isArray(init)) {
      init.forEach(function (p) { pairs.push([String(p[0]), String(p[1])]); });
    } else if (init && typeof init === "object") {
      Object.keys(init).forEach(function (k) { pairs.push([k, String(init[k])]); });
    }
    this.append = function (k, v) { pairs.push([String(k), String(v)]); };
    this.delete = function (k) { k = String(k); pairs = pairs.filter(function (p) { return p[0] !== k; }); };
    this.get = function (k) { k = String(k); for (var i = 0; i < pairs.length; i++) if (pairs[i][0] === k) return pairs[i][1]; return null; };
    this.getAll = function (k) { k = String(k); return pairs.filter(function (p) { return p[0] === k; }).map(function (p) { return p[1]; }); };
    this.has = function (k) { return this.get(k) !== null; };
    this.set = function (k, v) {
      k = String(k);
      var replaced = false;
      var next = [];
      for (var i = 0; i < pairs.length; i++) {
        if (pairs[i][0] === k) {
          if (!replaced) { next.push([k, String(v)]); replaced = true; }
        } else next.push(pairs[i]);
      }
      if (!replaced) next.push([k, String(v)]);
      pairs = next;
    };
    this.sort = function () { pairs.sort(function (a, b) { return a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0; }); };
    this.forEach = function (cb, thisArg) { pairs.forEach(function (p) { cb.call(thisArg, p[1], p[0], this); }); };
    this.keys = function () { return pairs.map(function (p) { return p[0]; }); };
    this.values = function () { return pairs.map(function (p) { return p[1]; }); };
    this.entries = function () { return pairs.map(function (p) { return [p[0], p[1]]; }); };
    this.toString = function () {
      return pairs.map(function (p) { return encodePart(p[0]) + "=" + encodePart(p[1]); }).join("&");
    };
  }

  function parseUrl(input, base) {
    var res = JSON.parse(__lr_url_parse(String(input), base === undefined || base === null ? null : String(base)));
    if (!res.ok) throw new TypeError(__LR_MSG_INVALID_URL__ + ": " + input);
    return res.data;
  }

  function URL(input, base) {
    if (!(this instanceof URL)) throw new TypeError(__LR_MSG_URL_CONSTRUCTOR__);
    var p = parseUrl(input, base);
    this.href = p.href;
    this.origin = p.origin;
    this.protocol = p.protocol;
    this.username = p.username;
    this.password = p.password;
    this.host = p.host;
    this.hostname = p.hostname;
    this.port = p.port;
    this.pathname = p.pathname;
    this.search = p.search;
    this.hash = p.hash;
    this.searchParams = new URLSearchParams(p.search);
  }
  URL.prototype.toString = function () { return this.href; };
  URL.prototype.toJSON = function () { return this.href; };
  URL.canParse = function (input, base) {
    try { parseUrl(input, base); return true; } catch (e) { return false; }
  };

  globalThis.URL = URL;
  globalThis.URLSearchParams = URLSearchParams;
})();
"#;

fn host_url_parts(input: &str, base: Option<&str>) -> String {
    let parsed = if let Ok(url) = url::Url::parse(input) {
        Ok(url)
    } else if let Some(base) = base {
        url::Url::parse(base).and_then(|b| b.join(input))
    } else {
        Err(url::ParseError::RelativeUrlWithoutBase)
    };
    match parsed {
        Ok(u) => {
            let origin = u.origin().ascii_serialization();
            data_envelope(json!({
                "href": u.as_str(),
                "origin": origin,
                "protocol": u.scheme(),
                "username": u.username(),
                "password": u.password().unwrap_or(""),
                "host": u.host_str().map(|h| match u.port() {
                    Some(p) => format!("{h}:{p}"),
                    None => h.to_string(),
                }).unwrap_or_default(),
                "hostname": u.host_str().unwrap_or(""),
                "port": u.port().map(|p| p.to_string()).unwrap_or_default(),
                "pathname": u.path(),
                "search": if u.query().is_some() { format!("?{}", u.query().unwrap_or("")) } else { String::new() },
                "hash": if u.fragment().is_some() { format!("#{}", u.fragment().unwrap_or("")) } else { String::new() }
            }))
        }
        Err(e) => error_envelope(
            "INVALID_URL",
            t!("plugins.runtime.invalid_url", error = e).as_ref(),
        ),
    }
}

/// Encode translated text as a JavaScript string literal for injection into the bridge scripts.
fn js_string_literal(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn url_js() -> String {
    URL_JS
        .replace(
            "__LR_MSG_INVALID_URL__",
            &js_string_literal(&t!("plugins.runtime.js_invalid_url")),
        )
        .replace(
            "__LR_MSG_URL_CONSTRUCTOR__",
            &js_string_literal(&t!("plugins.runtime.js_url_constructor")),
        )
}

fn install_url_shim(ctx: &rquickjs::Ctx<'_>) -> Result<(), PluginRuntimeError> {
    let f = Function::new(
        ctx.clone(),
        |input: String, base: Option<String>| -> rquickjs::Result<String> {
            Ok(host_url_parts(&input, base.as_deref()))
        },
    )
    .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    ctx.globals()
        .set("__lr_url_parse", f)
        .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    ctx.eval::<(), _>(url_js()).map_err(|_| {
        let (code, message, _) = take_exception(ctx);
        PluginRuntimeError::new(&code, message)
    })?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ResolveOutput {
    pub value: JsonValue,
    pub logs: Vec<String>,
}

struct BridgeState {
    approved_network: Vec<String>,
    plugin_id: String,
    logs: parking_lot::Mutex<Vec<String>>,
    requests: AtomicU32,
    deadline: Instant,
    client: Client,
}

impl BridgeState {
    fn remaining(&self) -> Option<Duration> {
        self.deadline.checked_duration_since(Instant::now())
    }
    fn log(&self, line: impl Into<String>) {
        let mut logs = self.logs.lock();
        if logs.len() < MAX_LOGS {
            logs.push(line.into());
        }
    }
}

const BOOTSTRAP_JS: &str = r#"
(function () {
  function unwrap(text) {
    var res;
    try { res = JSON.parse(text); } catch (e) { throw new Error(__LR_MSG_BRIDGE_INVALID_DATA__); }
    if (!res.ok) {
      var err = new Error(res.message || __LR_MSG_REQUEST_FAILED__);
      err.code = res.code || "UPSTREAM";
      throw err;
    }
    return res.data;
  }
  globalThis.__lr_make_ctx = function () {
    var ctx = {};
    ctx.fetch = function (url, init) {
      init = init || {};
      var headers = {};
      if (init.headers) {
        if (typeof init.headers.forEach === "function" && typeof init.headers.entries === "function") {
          init.headers.forEach(function (v, k) { headers[k] = String(v); });
        } else if (Array.isArray(init.headers)) {
          init.headers.forEach(function (pair) { headers[String(pair[0])] = String(pair[1]); });
        } else {
          Object.keys(init.headers).forEach(function (k) { headers[k] = String(init.headers[k]); });
        }
      }
      var body = init.body;
      if (body !== undefined && body !== null && typeof body !== "string") {
        throw new Error(__LR_MSG_FETCH_BODY_STRING__);
      }
      var res = unwrap(__lr_fetch(
        String(init.method || "GET").toUpperCase(),
        String(url),
        JSON.stringify(headers),
        body === undefined || body === null ? null : String(body)
      ));
      var text = res.body;
      var lowered = {};
      Object.keys(res.headers).forEach(function (k) { lowered[k.toLowerCase()] = res.headers[k]; });
      return {
        ok: res.status >= 200 && res.status < 300,
        status: res.status,
        statusText: res.statusText || "",
        url: res.url,
        headers: {
          get: function (name) {
            var key = String(name).toLowerCase();
            return Object.prototype.hasOwnProperty.call(lowered, key) ? lowered[key] : null;
          },
          has: function (name) { return Object.prototype.hasOwnProperty.call(lowered, String(name).toLowerCase()); },
          forEach: function (cb) { Object.keys(lowered).forEach(function (k) { cb(lowered[k], k); }); }
        },
        text: function () { return text; },
        json: function () { return JSON.parse(text); }
      };
    };
    ctx.crypto = {
      md5: function (input) { return __lr_crypto("md5", String(input), null); },
      sha1: function (input) { return __lr_crypto("sha1", String(input), null); },
      sha256: function (input) { return __lr_crypto("sha256", String(input), null); },
      hmacSha256: function (input, key) { return __lr_crypto("hmac-sha256", String(input), String(key)); },
      hex: function (input) { return __lr_crypto("hex", String(input), null); },
      base64Encode: function (input) { return __lr_b64("encode", String(input)); },
      base64Decode: function (input) { return __lr_b64("decode", String(input)); }
    };
    ctx.log = function () {
      var parts = [];
      for (var i = 0; i < arguments.length; i++) {
        var a = arguments[i];
        if (typeof a === "string") parts.push(a);
        else { try { parts.push(JSON.stringify(a)); } catch (e) { parts.push(String(a)); } }
      }
      __lr_log(parts.join(" "));
    };
    ctx.fail = function (code, message) {
      var err = new Error(String(message || code));
      err.code = String(code || "PLUGIN_ERROR");
      throw err;
    };
    return ctx;
  };
})();
"#;

fn bootstrap_js() -> String {
    BOOTSTRAP_JS
        .replace(
            "__LR_MSG_BRIDGE_INVALID_DATA__",
            &js_string_literal(&t!("plugins.runtime.bridge_invalid_data")),
        )
        .replace(
            "__LR_MSG_REQUEST_FAILED__",
            &js_string_literal(&t!("plugins.runtime.bridge_request_failed")),
        )
        .replace(
            "__LR_MSG_FETCH_BODY_STRING__",
            &js_string_literal(&t!("plugins.runtime.bridge_fetch_body_string")),
        )
}

fn error_envelope(code: &str, message: &str) -> String {
    json!({ "ok": false, "code": code, "message": message }).to_string()
}

fn data_envelope(data: JsonValue) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

fn host_fetch(
    state: &BridgeState,
    method: &str,
    url: &str,
    headers_json: &str,
    body: Option<String>,
) -> String {
    let remaining = match state.remaining() {
        Some(r) if r > Duration::from_millis(50) => r,
        _ => return error_envelope("TIMEOUT", t!("plugins.runtime.resolve_timeout").as_ref()),
    };
    let count = state.requests.fetch_add(1, Ordering::SeqCst) + 1;
    if count > MAX_REQUESTS {
        return error_envelope(
            "PLUGIN_LIMIT",
            t!("plugins.runtime.request_limit_exceeded").as_ref(),
        );
    }
    let parsed = match url::Url::parse(url) {
        Ok(u) => u,
        Err(e) => {
            return error_envelope(
                "INVALID_URL",
                t!("plugins.runtime.invalid_request_url", error = e).as_ref(),
            )
        }
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return error_envelope(
            "PLUGIN_PERMISSION",
            t!("plugins.runtime.fetch_scheme_not_allowed").as_ref(),
        );
    }
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    if !host_matches(&state.approved_network, &host) {
        let msg = t!(
            "plugins.runtime.host_not_approved",
            plugin = state.plugin_id,
            host = host
        )
        .to_string();
        state.log(format!("DENIED {method} {url}"));
        return error_envelope("PLUGIN_PERMISSION", &msg);
    }
    let req_method = match reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes()) {
        Ok(m)
            if matches!(
                m,
                reqwest::Method::GET
                    | reqwest::Method::POST
                    | reqwest::Method::PUT
                    | reqwest::Method::PATCH
                    | reqwest::Method::DELETE
                    | reqwest::Method::HEAD
                    | reqwest::Method::OPTIONS
            ) =>
        {
            m
        }
        _ => {
            return error_envelope(
                "INVALID_INPUT",
                t!("plugins.runtime.unsupported_http_method").as_ref(),
            )
        }
    };
    let mut headers = HeaderMap::new();
    let header_values: std::collections::BTreeMap<String, String> =
        serde_json::from_str(headers_json).unwrap_or_default();
    for (name, value) in header_values {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "connection" | "transfer-encoding" | "upgrade" | "proxy"
        ) {
            return error_envelope(
                "INVALID_HEADER",
                t!("plugins.runtime.header_not_allowed", header = name).as_ref(),
            );
        }
        let hname = match HeaderName::from_bytes(name.as_bytes()) {
            Ok(n) => n,
            Err(_) => {
                return error_envelope(
                    "INVALID_HEADER",
                    t!("plugins.runtime.invalid_header_name", header = name).as_ref(),
                )
            }
        };
        let hvalue = match HeaderValue::from_str(&value) {
            Ok(v) => v,
            Err(_) => {
                return error_envelope(
                    "INVALID_HEADER",
                    t!("plugins.runtime.invalid_header_value", header = name).as_ref(),
                )
            }
        };
        headers.insert(hname, hvalue);
    }
    let mut builder = state
        .client
        .request(req_method.clone(), parsed.clone())
        .headers(headers)
        .timeout(remaining.min(Duration::from_secs(12)));
    if let Some(body) = body {
        if req_method != reqwest::Method::GET && req_method != reqwest::Method::HEAD {
            builder = builder.body(body);
        }
    }
    state.log(format!("{method} {url}"));
    let response = match builder.send() {
        Ok(r) => r,
        Err(e) => {
            let msg = if e.is_timeout() {
                t!("plugins.runtime.upstream_timeout").to_string()
            } else {
                t!("plugins.runtime.upstream_failed", error = e).to_string()
            };
            return error_envelope("UPSTREAM", &msg);
        }
    };
    let status = response.status();
    let final_url = response.url().to_string();
    let mut response_headers = serde_json::Map::new();
    for (k, v) in response.headers().iter() {
        let key = k.as_str().to_lowercase();
        let value = v.to_str().unwrap_or("").to_string();
        response_headers
            .entry(key)
            .and_modify(|existing: &mut JsonValue| {
                if let Some(s) = existing.as_str() {
                    *existing = JsonValue::String(format!("{s}, {value}"));
                }
            })
            .or_insert(JsonValue::String(value));
    }
    let mut body_bytes = Vec::new();
    {
        use std::io::Read;
        let mut reader = response.take((MAX_RESPONSE_BYTES + 1) as u64);
        if let Err(e) = reader.read_to_end(&mut body_bytes) {
            return error_envelope(
                "UPSTREAM",
                t!("plugins.runtime.read_response_failed", error = e).as_ref(),
            );
        }
    }
    if body_bytes.len() > MAX_RESPONSE_BYTES {
        return error_envelope(
            "PLUGIN_LIMIT",
            t!("plugins.runtime.response_too_large").as_ref(),
        );
    }
    let body_text = String::from_utf8_lossy(&body_bytes).to_string();
    data_envelope(json!({
        "status": status.as_u16(),
        "statusText": status.canonical_reason().unwrap_or(""),
        "url": final_url,
        "headers": JsonValue::Object(response_headers),
        "body": body_text
    }))
}

fn redirect_policy(approved_network: Vec<String>) -> Policy {
    Policy::custom(move |attempt| {
        if attempt.previous().len() >= 6 {
            return attempt.error(t!("plugins.runtime.too_many_redirects").to_string());
        }
        let url = attempt.url();
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        if !matches!(url.scheme(), "http" | "https") || !host_matches(&approved_network, &host) {
            return attempt
                .error(t!("plugins.runtime.redirect_host_not_approved", host = host).to_string());
        }
        attempt.follow()
    })
}

fn host_crypto(algo: &str, input: &str, key: Option<&str>) -> String {
    match algo {
        "md5" => hex::encode(Md5::digest(input.as_bytes())),
        "sha1" => hex::encode(Sha1::digest(input.as_bytes())),
        "sha256" => hex::encode(Sha256::digest(input.as_bytes())),
        "hmac-sha256" => {
            use hmac::{Hmac, Mac};
            let mut mac = Hmac::<Sha256>::new_from_slice(key.unwrap_or("").as_bytes())
                .expect("hmac accepts any key length");
            mac.update(input.as_bytes());
            hex::encode(mac.finalize().into_bytes())
        }
        "hex" => hex::encode(input.as_bytes()),
        _ => String::new(),
    }
}

fn host_b64(mode: &str, input: &str) -> String {
    match mode {
        "encode" => base64::engine::general_purpose::STANDARD.encode(input.as_bytes()),
        "decode" => base64::engine::general_purpose::STANDARD
            .decode(input.as_bytes())
            .map(|b| String::from_utf8_lossy(&b).to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn take_exception(ctx: &rquickjs::Ctx<'_>) -> (String, String, Option<String>) {
    let exc = ctx.catch();
    if let Some(obj) = exc.as_object() {
        let message: Option<String> = obj.get("message").ok();
        let code: Option<String> = obj.get("code").ok();
        let stack: Option<String> = obj.get("stack").ok();
        let name: Option<String> = obj.get("name").ok();
        let msg = message.unwrap_or_else(|| {
            if let Ok(s) = exc.get::<String>() {
                s
            } else {
                format!("{:?}", name.unwrap_or_else(|| "Error".into()))
            }
        });
        return (code.unwrap_or_else(|| "PLUGIN_ERROR".into()), msg, stack);
    }
    if let Ok(s) = exc.get::<String>() {
        return ("PLUGIN_ERROR".into(), s, None);
    }
    (
        "PLUGIN_ERROR".into(),
        t!("plugins.runtime.plugin_execution_failed").to_string(),
        None,
    )
}

fn format_logs(logs: &[String], stack: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(stack) = stack {
        if !stack.trim().is_empty() {
            parts.push(stack.trim().to_string());
        }
    }
    if !logs.is_empty() {
        parts.push(
            t!(
                "plugins.runtime.plugin_logs_section",
                logs = logs.join("\n")
            )
            .to_string(),
        );
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

fn declare_module<'js>(
    ctx: &rquickjs::Ctx<'js>,
    source: &str,
    logs: &[String],
) -> Result<Module<'js, rquickjs::module::Evaluated>, PluginRuntimeError> {
    let declared = Module::declare(ctx.clone(), "plugin", source).map_err(|e| {
        let _ = ctx.catch();
        PluginRuntimeError::new(
            "PLUGIN_LOAD",
            t!("plugins.runtime.entry_compile_failed", error = e).to_string(),
        )
    })?;
    // `eval` returns (module, promise). The promise resolves after module top-level execution.
    let (module, eval_promise) = declared.eval().map_err(|_| {
        let (_, message, stack) = take_exception(ctx);
        PluginRuntimeError::new(
            "PLUGIN_LOAD",
            t!("plugins.runtime.entry_execution_failed", error = message).to_string(),
        )
        .with_details(format_logs(logs, stack.as_deref()).unwrap_or_default())
    })?;
    if eval_promise.finish::<()>().is_err() {
        let (_, message, stack) = take_exception(ctx);
        return Err(PluginRuntimeError::new(
            "PLUGIN_LOAD",
            t!("plugins.runtime.entry_execution_failed", error = message).to_string(),
        )
        .with_details(format_logs(logs, stack.as_deref()).unwrap_or_default()));
    }
    Ok(module)
}

fn plugin_default_export<'js>(
    module: &Module<'js, rquickjs::module::Evaluated>,
    ctx: &rquickjs::Ctx<'js>,
) -> Result<Object<'js>, PluginRuntimeError> {
    module.get("default").map_err(|_| {
        let _ = ctx.catch();
        PluginRuntimeError::new(
            "PLUGIN_LOAD",
            t!("plugins.runtime.entry_missing_default").to_string(),
        )
    })
}

/// Compile the module and verify that `default.resolve` exists.
pub fn smoke_load(plugin: &LoadedPlugin) -> Result<(), PluginRuntimeError> {
    let runtime =
        Runtime::new().map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let deadline = Instant::now() + Duration::from_secs(5);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let context = Context::full(&runtime)
        .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    context.with(|ctx| {
        install_url_shim(&ctx)?;
        let module = declare_module(&ctx, &plugin.source_code, &[])?;
        let default_export = plugin_default_export(&module, &ctx)?;
        let resolve: Option<Function> = default_export.get("resolve").ok();
        if resolve.is_none() {
            return Err(PluginRuntimeError::new(
                "PLUGIN_LOAD",
                t!("plugins.runtime.missing_resolve_export").to_string(),
            ));
        }
        Ok(())
    })
}

/// Call the plugin's optional `match(url)`. Returns true when no match function exists.
pub fn run_match(plugin: &LoadedPlugin, url: &str) -> Result<bool, PluginRuntimeError> {
    let runtime =
        Runtime::new().map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let deadline = Instant::now() + Duration::from_secs(5);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let context = Context::full(&runtime)
        .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    context.with(|ctx| {
        install_url_shim(&ctx)?;
        let module = declare_module(&ctx, &plugin.source_code, &[])?;
        let default_export = plugin_default_export(&module, &ctx)?;
        let matcher: Option<Function> = default_export.get("match").ok();
        match matcher {
            None => Ok(true),
            Some(f) => {
                let result: Value = f.call((url.to_string(),)).map_err(|_| {
                    let (code, message, stack) = take_exception(&ctx);
                    PluginRuntimeError::new(&code, message)
                        .with_details(format_logs(&[], stack.as_deref()).unwrap_or_default())
                })?;
                Ok(result.get::<bool>().unwrap_or(false))
            }
        }
    })
}

pub fn run_resolve(
    plugin: &LoadedPlugin,
    url: &str,
    proxy: &crate::net::ProxyConfig,
) -> Result<ResolveOutput, PluginRuntimeError> {
    let runtime =
        Runtime::new().map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let approved_network = plugin.approved_network.clone();
    let builder = Client::builder()
        .cookie_store(true)
        .redirect(redirect_policy(approved_network.clone()))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15));
    let client = proxy
        .apply_blocking(builder)
        .map_err(|error| PluginRuntimeError::new("PLUGIN_RUNTIME", error.message))?
        .build()
        .map_err(|e| {
            PluginRuntimeError::new(
                "PLUGIN_RUNTIME",
                t!("plugins.runtime.http_client_failed", error = e).to_string(),
            )
        })?;
    let state = Arc::new(BridgeState {
        approved_network,
        plugin_id: plugin.manifest.id.clone(),
        logs: parking_lot::Mutex::new(Vec::new()),
        requests: AtomicU32::new(0),
        deadline: Instant::now() + RESOLVE_TIMEOUT,
        client,
    });
    let interrupt_state = state.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        interrupt_state.remaining().is_none()
    })));
    let context = Context::full(&runtime)
        .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
    let result = context.with(|ctx| -> Result<ResolveOutput, PluginRuntimeError> {
        {
            let s = state.clone();
            let f = Function::new(
                ctx.clone(),
                move |method: String,
                      url: String,
                      headers_json: String,
                      body: Option<String>|
                      -> rquickjs::Result<String> {
                    Ok(host_fetch(&s, &method, &url, &headers_json, body))
                },
            )
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
            ctx.globals()
                .set("__lr_fetch", f)
                .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        }
        {
            let f = Function::new(
                ctx.clone(),
                |algo: String, input: String, key: Option<String>| -> rquickjs::Result<String> {
                    Ok(host_crypto(&algo, &input, key.as_deref()))
                },
            )
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
            ctx.globals()
                .set("__lr_crypto", f)
                .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        }
        {
            let f = Function::new(
                ctx.clone(),
                |mode: String, input: String| -> rquickjs::Result<String> {
                    Ok(host_b64(&mode, &input))
                },
            )
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
            ctx.globals()
                .set("__lr_b64", f)
                .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        }
        {
            let s = state.clone();
            let f = Function::new(ctx.clone(), move |line: String| {
                s.log(format!("[log] {line}"));
            })
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
            ctx.globals()
                .set("__lr_log", f)
                .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        }
        ctx.eval::<(), _>(bootstrap_js()).map_err(|_| {
            let (code, message, _) = take_exception(&ctx);
            PluginRuntimeError::new(&code, message)
        })?;
        install_url_shim(&ctx)?;

        let module = declare_module(&ctx, &plugin.source_code, &state.logs.lock())?;
        let default_export = plugin_default_export(&module, &ctx)?;
        let resolve_fn: Function = default_export.get("resolve").map_err(|_| {
            let _ = ctx.catch();
            PluginRuntimeError::new(
                "PLUGIN_LOAD",
                t!("plugins.runtime.missing_resolve_export").to_string(),
            )
        })?;

        let make_ctx: Function = ctx
            .globals()
            .get("__lr_make_ctx")
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        let ctx_obj: Object = make_ctx.call(()).map_err(|_| {
            let (code, message, _) = take_exception(&ctx);
            PluginRuntimeError::new(&code, message)
        })?;
        let input_obj = Object::new(ctx.clone())
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;
        input_obj
            .set("url", url.to_string())
            .map_err(|e| PluginRuntimeError::new("PLUGIN_RUNTIME", e.to_string()))?;

        let raw: Value = resolve_fn.call((ctx_obj, input_obj)).map_err(|_| {
            let (code, message, stack) = take_exception(&ctx);
            PluginRuntimeError::new(&code, message)
                .with_details(format_logs(&state.logs.lock(), stack.as_deref()).unwrap_or_default())
        })?;

        let resolved_value: Value = if raw.is_promise() {
            let promise = raw.into_promise().ok_or_else(|| {
                PluginRuntimeError::new(
                    "PLUGIN_ERROR",
                    t!("plugins.runtime.unhandled_promise").to_string(),
                )
            })?;
            promise.finish::<Value>().map_err(|_| {
                let (code, message, stack) = take_exception(&ctx);
                PluginRuntimeError::new(&code, message).with_details(
                    format_logs(&state.logs.lock(), stack.as_deref()).unwrap_or_default(),
                )
            })?
        } else {
            raw
        };

        let json_string = ctx
            .json_stringify(resolved_value)
            .map_err(|_| {
                let (code, message, _) = take_exception(&ctx);
                PluginRuntimeError::new(&code, message)
            })?
            .ok_or_else(|| {
                PluginRuntimeError::new(
                    "PLUGIN_RESULT",
                    t!("plugins.runtime.resolve_no_result").to_string(),
                )
            })?;
        let text: String = json_string.to_string().map_err(|e| {
            PluginRuntimeError::new(
                "PLUGIN_RESULT",
                t!("plugins.runtime.read_result_failed", error = e).to_string(),
            )
        })?;
        let value: JsonValue = serde_json::from_str(&text).map_err(|e| {
            PluginRuntimeError::new(
                "PLUGIN_RESULT",
                t!("plugins.runtime.result_invalid_json", error = e).to_string(),
            )
        })?;
        Ok(ResolveOutput {
            value,
            logs: state.logs.lock().clone(),
        })
    });
    match result {
        Ok(mut output) => {
            output.logs = state.logs.lock().clone();
            Ok(output)
        }
        Err(mut err) => {
            if err.code == "INTERNAL" || err.code.is_empty() {
                err.code = "PLUGIN_ERROR".into();
            }
            let logs = state.logs.lock().clone();
            if !logs.is_empty() {
                let log_text = t!(
                    "plugins.runtime.plugin_logs_section",
                    logs = logs.join("\n")
                )
                .to_string();
                err.details = Some(match err.details.take() {
                    Some(d) if !d.is_empty() => format!("{d}\n\n{log_text}"),
                    _ => log_text,
                });
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::manifest::{PluginManifest, PluginPermissions};
    use crate::plugins::models::{LoadedPlugin, PluginSource};
    use std::path::PathBuf;

    fn plugin_with(source: &str, approved: &[&str]) -> LoadedPlugin {
        LoadedPlugin {
            manifest: PluginManifest {
                schema_version: 1,
                id: "dev.test.plugin".into(),
                name: "Test".into(),
                version: "1.0.0".into(),
                api_version: 1,
                entry: "dist/index.js".into(),
                icon: None,
                description: None,
                author: None,
                homepage: None,
                match_patterns: vec!["https://example.com/*".into()],
                permissions: PluginPermissions {
                    network: approved.iter().map(|s| s.to_string()).collect(),
                },
            },
            approved_network: approved.iter().map(|s| s.to_string()).collect(),
            source_code: source.to_string(),
            base_dir: PathBuf::from("."),
            icon_data_url: None,
            generation: 1,
            content_hash: "test".into(),
            enabled: true,
            order: 0,
            source: PluginSource::default(),
        }
    }

    #[test]
    fn resolves_sync_plugin() {
        let plugin = plugin_with(
            r#"export default {
                resolve(ctx, input) {
                    ctx.log("hello " + input.url);
                    return {
                        title: "Demo",
                        qualities: [{ id: "720p", label: "720P", url: "https://cdn.example.com/live.m3u8", protocol: "hls" }]
                    };
                }
            };"#,
            &["cdn.example.com"],
        );
        let output = run_resolve(&plugin, "https://example.com/live", &crate::net::ProxyConfig::Direct).unwrap();
        assert_eq!(output.value["title"], "Demo");
        assert_eq!(
            output.value["qualities"][0]["url"],
            "https://cdn.example.com/live.m3u8"
        );
        assert!(output
            .logs
            .iter()
            .any(|l| l.contains("hello https://example.com/live")));
    }

    #[test]
    fn resolves_async_plugin_through_promise_microtasks() {
        let plugin = plugin_with(
            r#"export default {
                async resolve(ctx, input) {
                    return {
                        title: "Async Demo",
                        author: input.url,
                        qualities: [{ id: "q", label: "Q", url: "https://cdn.example.com/x.m3u8" }]
                    };
                }
            };"#,
            &["cdn.example.com"],
        );
        let output = run_resolve(&plugin, "https://example.com/live", &crate::net::ProxyConfig::Direct).unwrap();
        assert_eq!(output.value["title"], "Async Demo");
    }

    #[test]
    fn ctx_fail_preserves_code_and_message() {
        let plugin = plugin_with(
            r#"export default {
                resolve(ctx) { ctx.fail("NOT_LIVE", "主播当前未开播"); }
            };"#,
            &[],
        );
        let err = run_resolve(&plugin, "https://example.com/live", &crate::net::ProxyConfig::Direct).unwrap_err();
        assert_eq!(err.code, "NOT_LIVE");
        assert!(err.message.contains("未开播"));
    }

    #[test]
    fn fetch_rejects_unapproved_domains_before_network() {
        let plugin = plugin_with(
            r#"export default {
                resolve(ctx) {
                    ctx.fetch("https://evil.example.org/secret");
                    return { title: "never", qualities: [] };
                }
            };"#,
            &["cdn.example.com"],
        );
        let err = run_resolve(&plugin, "https://example.com/live", &crate::net::ProxyConfig::Direct).unwrap_err();
        assert_eq!(err.code, "PLUGIN_PERMISSION");
        assert!(err.message.contains("evil.example.org"));
    }

    #[test]
    fn direct_native_bridge_cannot_bypass_permissions() {
        let plugin = plugin_with(
            r#"export default {
                resolve(ctx) {
                    var res = JSON.parse(__lr_fetch("GET", "https://evil.example.org/", "{}", null));
                    if (!res.ok) { var e = new Error(res.message); e.code = res.code; throw e; }
                    return { title: "hacked", qualities: [] };
                }
            };"#,
            &["cdn.example.com"],
        );
        let err = run_resolve(&plugin, "https://example.com/live", &crate::net::ProxyConfig::Direct).unwrap_err();
        assert_eq!(err.code, "PLUGIN_PERMISSION");
    }

    #[test]
    fn smoke_load_catches_broken_bundles() {
        let bad = plugin_with("export default {", &[]);
        assert!(smoke_load(&bad).is_err());
        let missing_resolve = plugin_with("export default { match() { return true; } };", &[]);
        assert!(smoke_load(&missing_resolve).is_err());
        let good = plugin_with("export default { resolve(ctx) { return {}; } };", &[]);
        assert!(smoke_load(&good).is_ok());
    }

    #[test]
    fn provides_url_and_url_search_params_shims() {
        let plugin = plugin_with(
            r#"export default {
                resolve(ctx, input) {
                    var u = new URL(input.url);
                    var q = u.searchParams;
                    return {
                        title: u.origin + u.pathname,
                        author: q.get("name") + ":" + q.get("x"),
                        qualities: [{ id: "q", label: "Q", url: u.origin + "/live.m3u8" }]
                    };
                }
            };"#,
            &["cdn.example.com"],
        );
        let output = run_resolve(&plugin, "https://example.com/watch?name=abc&x=1", &crate::net::ProxyConfig::Direct).unwrap();
        assert_eq!(output.value["title"], "https://example.com/watch");
        assert_eq!(output.value["author"], "abc:1");
    }

    #[test]
    fn crypto_helpers_are_deterministic() {
        assert_eq!(
            host_crypto("md5", "abc", None),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            host_crypto("sha256", "abc", None),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let encoded = host_b64("encode", "hello");
        assert_eq!(
            encoded,
            base64::engine::general_purpose::STANDARD.encode("hello")
        );
        assert_eq!(host_b64("decode", &encoded), "hello");
    }
}
