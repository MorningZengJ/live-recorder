use crate::error::{AppError, AppResult};
use crate::media::MediaServer;
use crate::mouflon::{append_mouflon_pair, decrypt_mouflon_url, parse_keystream_hex};
use crate::plugins::models::{SegmentDecryptPair, StreamQuality};
use parking_lot::Mutex;
use reqwest::blocking::Client;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
const REWRITE_INTERVAL: Duration = Duration::from_secs(1);

/// Rewrite a Mouflon-protected media playlist into a plain HLS playlist with decrypted,
/// absolute segment URLs and no Mouflon tags. `base_url` is the final URL of the upstream
/// playlist (after redirects) and is used to resolve relative URIs. `keystream` is the
/// key material supplied by the plugin for the selected pkey.
pub fn rewrite_media_playlist(text: &str, base_url: &str, keystream: &[u8]) -> AppResult<String> {
    let base = url::Url::parse(base_url).map_err(|_| {
        AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.playlist_url_invalid").to_string(),
        )
    })?;
    if text
        .lines()
        .any(|line| line.trim() == "#EXT-X-MOUFLON-ADVERT")
    {
        return Err(AppError::new(
            "MOULFON_ADVERT",
            t!("hls.advert_stream").to_string(),
        ));
    }

    let mut out: Vec<String> = Vec::new();
    let mut current_pkey: Option<String> = None;
    let mut skip_next_plain = false;
    let mut segment_count = 0usize;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MOUFLON:PSCH:") {
            if let Some((_scheme, pkey)) = rest.split_once(':') {
                let pkey = pkey.trim();
                if !pkey.is_empty() {
                    current_pkey = Some(pkey.to_string());
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MOUFLON:URI:") {
            let encoded_url = resolve_uri(&base, rest.trim())?;
            if current_pkey.is_none() {
                return Err(AppError::new(
                    "MOULFON_KEY_MISSING",
                    t!("hls.missing_pkey").to_string(),
                ));
            }
            let decrypted = decrypt_mouflon_url(&encoded_url, keystream)?;
            let decrypted = normalize_http_url(&decrypted)?;
            out.push(decrypted);
            // The next plain URI line is a placeholder (`media.mp4`) for clients that do not
            // understand the Mouflon tag.
            skip_next_plain = true;
            segment_count += 1;
            continue;
        }
        if line.starts_with("#EXT-X-MOUFLON:") {
            continue;
        }
        if skip_next_plain {
            if line.starts_with('#') {
                out.push(line.to_string());
                continue;
            }
            skip_next_plain = false;
            continue;
        }
        if line.starts_with("#EXT-X-MAP:") {
            out.push(rewrite_uri_attribute(line, &base)?);
            continue;
        }
        if line.starts_with('#') {
            out.push(line.to_string());
            continue;
        }
        let resolved = resolve_uri(&base, line)?;
        out.push(constrain_http_url(&resolved)?);
        segment_count += 1;
    }

    if segment_count == 0 {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.no_decryptable_segments").to_string(),
        ));
    }
    let mut result = out.join("\n");
    result.push('\n');
    Ok(result)
}

fn resolve_uri(base: &url::Url, raw: &str) -> AppResult<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.empty_uri").to_string(),
        ));
    }
    let joined = base
        .join(raw)
        .map_err(|_| AppError::new("MOULFON_PLAYLIST", t!("hls.uri_resolve_failed").to_string()))?;
    if !matches!(joined.scheme(), "http" | "https") {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.uri_scheme_not_allowed").to_string(),
        ));
    }
    Ok(joined.to_string())
}

fn normalize_http_url(raw: &str) -> AppResult<String> {
    let parsed = url::Url::parse(raw).map_err(|_| {
        AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("hls.decrypted_url_invalid").to_string(),
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("hls.decrypted_url_not_http").to_string(),
        ));
    }
    Ok(parsed.to_string())
}

fn constrain_http_url(raw: &str) -> AppResult<String> {
    normalize_http_url(raw)
}

fn rewrite_uri_attribute(line: &str, base: &url::Url) -> AppResult<String> {
    let marker = "URI=\"";
    let Some(start) = line.find(marker) else {
        return Ok(line.to_string());
    };
    let value_start = start + marker.len();
    let Some(rel_end) = line[value_start..].find('"') else {
        return Ok(line.to_string());
    };
    let value_end = value_start + rel_end;
    let resolved = resolve_uri(base, &line[value_start..value_end])?;
    let mut out = String::with_capacity(line.len() + 64);
    out.push_str(&line[..value_start]);
    out.push_str(&resolved);
    out.push_str(&line[value_end..]);
    Ok(out)
}

struct WorkerShared {
    stop: AtomicBool,
    last_error: Mutex<Option<String>>,
}

pub struct MouflonInputWorker {
    shared: Arc<WorkerShared>,
    handle: Option<JoinHandle<()>>,
    playlist_url: String,
    token: String,
    media: Arc<MediaServer>,
}

impl MouflonInputWorker {
    pub fn start(
        quality: &StreamQuality,
        pair: &SegmentDecryptPair,
        media: Arc<MediaServer>,
        proxy: &crate::net::ProxyConfig,
    ) -> AppResult<Self> {
        let spec = quality.segment_decrypt.as_ref().ok_or_else(|| {
            AppError::internal(t!("hls.worker_requires_segment_decrypt").to_string())
        })?;
        if spec.scheme != "mouflon-v2" {
            return Err(AppError::new(
                "MOULFON_DECRYPT_FAILED",
                t!(
                    "mouflon.unsupported_decrypt_scheme",
                    scheme = spec.scheme.clone()
                )
                .to_string(),
            ));
        }
        let keystream = pair
            .keystream
            .as_deref()
            .map(parse_keystream_hex)
            .transpose()
            .map_err(|e| {
                AppError::new(
                    "MOULFON_KEY_MISSING",
                    t!("hls.keystream_invalid", pkey = pair.pkey.clone(), error = e).to_string(),
                )
            })?
            .ok_or_else(|| {
                AppError::new(
                    "MOULFON_KEY_MISSING",
                    t!("hls.keystream_missing", pkey = pair.pkey.clone()).to_string(),
                )
            })?;
        let upstream_url = append_mouflon_pair(&quality.url, &pair.psch, &pair.pkey)?;
        let headers = quality.headers.clone();
        let client = build_client(proxy)?;

        let initial = fetch_and_rewrite(&client, &upstream_url, &headers, &keystream)?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let playlist_url = media.register_hls_rewrite(&token, &initial);

        let shared = Arc::new(WorkerShared {
            stop: AtomicBool::new(false),
            last_error: Mutex::new(None),
        });
        let shared_for_thread = shared.clone();
        let media_for_thread = media.clone();
        let token_for_thread = token.clone();
        let handle = thread::Builder::new()
            .name("mouflon-hls-rewrite".into())
            .spawn(move || {
                let mut last_written = initial;
                while !shared_for_thread.stop.load(Ordering::SeqCst) {
                    match fetch_and_rewrite(&client, &upstream_url, &headers, &keystream) {
                        Ok(rewritten) => {
                            *shared_for_thread.last_error.lock() = None;
                            if rewritten != last_written {
                                if !media_for_thread
                                    .update_hls_rewrite(&token_for_thread, &rewritten)
                                {
                                    break;
                                }
                                last_written = rewritten;
                            }
                        }
                        Err(e) => {
                            *shared_for_thread.last_error.lock() = Some(e.message);
                        }
                    }
                    let deadline = Instant::now() + REWRITE_INTERVAL;
                    while !shared_for_thread.stop.load(Ordering::SeqCst)
                        && Instant::now() < deadline
                    {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .map_err(|e| {
                AppError::internal(
                    t!("hls.rewrite_thread_spawn_failed", error = e.to_string()).to_string(),
                )
            })?;

        Ok(Self {
            shared,
            handle: Some(handle),
            playlist_url,
            token,
            media,
        })
    }

    pub fn playlist_url(&self) -> &str {
        &self.playlist_url
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.last_error.lock().clone()
    }

    /// Latest rewritten playlist served to ffmpeg for this run.
    pub fn current_playlist(&self) -> Option<String> {
        self.media.hls_rewrite_playlist(&self.token)
    }
}

impl Drop for MouflonInputWorker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.media.unregister_hls_rewrite(&self.token);
    }
}

pub(crate) fn build_client(proxy: &crate::net::ProxyConfig) -> AppResult<Client> {
    let builder = Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::limited(6));
    proxy
        .apply_blocking(builder)
        .map_err(|e| AppError::internal(t!("hls.client_build_failed", error = e.message).to_string()))?
        .build()
        .map_err(|e| {
            AppError::internal(t!("hls.client_build_failed", error = e.to_string()).to_string())
        })
}

/// Fetch a source live playlist with the recording headers and proxy, returning its raw text.
/// Bounded by a short timeout so a reconnect never waits long for this best-effort hint.
pub(crate) fn fetch_playlist_text(
    client: &Client,
    url: &str,
    headers: &BTreeMap<String, String>,
) -> Option<String> {
    let mut request = client.get(url).timeout(Duration::from_secs(5));
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().ok()?;
    if bytes.len() > MAX_PLAYLIST_BYTES {
        return None;
    }
    std::str::from_utf8(&bytes).ok().map(str::to_string)
}

fn fetch_and_rewrite(
    client: &Client,
    upstream_url: &str,
    headers: &BTreeMap<String, String>,
    keystream: &[u8],
) -> AppResult<String> {
    let mut request = client.get(upstream_url);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().map_err(|e| {
        AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.playlist_fetch_failed", error = e.to_string()).to_string(),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            t!(
                "hls.playlist_http_status",
                status = status.as_u16().to_string()
            )
            .to_string(),
        ));
    }
    let final_url = response.url().to_string();
    let bytes = response.bytes().map_err(|e| {
        AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.playlist_read_failed", error = e.to_string()).to_string(),
        )
    })?;
    if bytes.len() > MAX_PLAYLIST_BYTES {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            t!("hls.playlist_too_large").to_string(),
        ));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| AppError::new("MOULFON_PLAYLIST", t!("hls.playlist_not_utf8").to_string()))?;
    rewrite_media_playlist(text, &final_url, keystream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystream(pdkey: &str) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        Sha256::digest(pdkey.as_bytes()).to_vec()
    }

    fn encrypt(plain: &str, keystream: &[u8]) -> String {
        use base64::Engine as _;
        let bytes: Vec<u8> = plain
            .as_bytes()
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ keystream[i % keystream.len()])
            .collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        b64.trim_end_matches('=').chars().rev().collect()
    }

    fn encrypted_url(plain_token: &str, keystream: &[u8]) -> String {
        format!(
            "https://media-hls.example/1/197467228_297_{}_1798338090.mp4",
            encrypt(plain_token, keystream)
        )
    }

    #[test]
    fn rewrites_mouflon_playlist_and_keeps_other_tags() {
        let ks = keystream("pdkeyA");
        let enc = encrypted_url("plainToken", &ks);
        let input = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-MOUFLON:PSCH:v2:pkeyA\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:297\n#EXT-X-MAP:URI=\"https://media-hls.example/1/init.mp4\"\n#EXTINF:1.984,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://media-hls.example/1/media.mp4\n#EXTINF:1.984,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://media-hls.example/1/media.mp4\n"
        );
        let out =
            rewrite_media_playlist(&input, "https://media-hls.example/1/live.m3u8", &ks).unwrap();
        assert!(!out.contains("MOUFLON"));
        assert!(!out.contains("media.mp4"));
        assert!(out.contains("#EXT-X-MAP:URI=\"https://media-hls.example/1/init.mp4\""));
        assert!(out.contains("197467228_297_plainToken_1798338090.mp4"));
        assert!(out.contains("#EXT-X-MEDIA-SEQUENCE:297"));
        assert_eq!(out.matches("#EXTINF:1.984,").count(), 2);
    }

    #[test]
    fn rejects_advert_and_missing_keys() {
        let ks = keystream("pdkeyA");
        let advert = "#EXTM3U\n#EXT-X-MOUFLON-ADVERT\n#EXT-X-VERSION:7\n";
        let err =
            rewrite_media_playlist(advert, "https://media-hls.example/cpa/v4/stream.m3u8", &ks)
                .unwrap_err();
        assert_eq!(err.code, "MOULFON_ADVERT");

        let enc = encrypted_url("plainToken", &ks);
        let input = format!("#EXTM3U\n#EXT-X-MOUFLON:PSCH:v2:missing\n#EXTINF:2.0,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://x/media.mp4\n");
        let err = rewrite_media_playlist(
            &input,
            "https://media-hls.example/1/live.m3u8",
            &keystream("wrong-key"),
        )
        .unwrap_err();
        assert_eq!(err.code, "MOULFON_DECRYPT_FAILED");

        let no_pkey = "#EXTM3U\n#EXTINF:2.0,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://x/media.mp4\n";
        let err = rewrite_media_playlist(no_pkey, "https://media-hls.example/1/live.m3u8", &ks)
            .unwrap_err();
        assert_eq!(err.code, "MOULFON_KEY_MISSING");
    }

    #[test]
    fn resolves_relative_plain_uris_to_absolute_http() {
        let ks = keystream("pdkeyA");
        let input = "#EXTM3U\n#EXTINF:2.0,\nseg_000.ts\n";
        let out =
            rewrite_media_playlist(input, "https://media-hls.example/1/live.m3u8", &ks).unwrap();
        assert!(out.contains("https://media-hls.example/1/seg_000.ts"));
        let bad = "#EXTM3U\n#EXTINF:2.0,\nfile:///etc/passwd\n";
        assert!(rewrite_media_playlist(bad, "https://media-hls.example/1/live.m3u8", &ks).is_err());
    }
}
