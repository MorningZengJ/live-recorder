use parking_lot::RwLock;
use reqwest::blocking::ClientBuilder;
use reqwest::Proxy;

/// Network proxy configured in the app settings. Shared by all Rust HTTP clients
/// (plugin sandbox fetches, store requests and ffmpeg downloads) and the recorder.
static PROXY: RwLock<Option<String>> = RwLock::new(None);

/// Update the active proxy. Empty values disable the explicit proxy.
pub fn set_proxy(value: Option<String>) {
    let normalized = value
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty());
    *PROXY.write() = normalized;
}

pub fn proxy() -> Option<String> {
    PROXY.read().clone()
}

/// Attach the configured HTTP proxy to a blocking reqwest client builder.
/// When no proxy is configured the builder is returned unchanged, preserving
/// reqwest's automatic system-proxy behavior.
pub fn with_proxy(builder: ClientBuilder) -> ClientBuilder {
    if let Some(url) = proxy() {
        if let Ok(parsed) = Proxy::all(url.as_str()) {
            return builder.proxy(parsed);
        }
    }
    builder
}
