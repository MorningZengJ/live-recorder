use crate::error::{AppError, AppResult};
use crate::media::MediaServer;
use crate::mouflon::{append_mouflon_pair, decrypt_mouflon_url, MouflonStore};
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
/// playlist (after redirects) and is used to resolve relative URIs.
pub fn rewrite_media_playlist(
    text: &str,
    base_url: &str,
    store: &MouflonStore,
    fallback_pkey: Option<&str>,
) -> AppResult<String> {
    let base = url::Url::parse(base_url)
        .map_err(|_| AppError::new("MOULFON_PLAYLIST", "上游播放列表地址无效"))?;
    if text
        .lines()
        .any(|line| line.trim() == "#EXT-X-MOUFLON-ADVERT")
    {
        return Err(AppError::new(
            "MOULFON_ADVERT",
            "上游返回了广告占位流，未获取到主播真实直播流",
        ));
    }

    let mut out: Vec<String> = Vec::new();
    let mut current_pkey: Option<String> = fallback_pkey.map(|s| s.to_string());
    let mut skip_next_plain = false;
    let mut segment_count = 0usize;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-MOUFLON:PSCH:") {
            let rest = &line["#EXT-X-MOUFLON:PSCH:".len()..];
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
            let pkey = current_pkey.as_deref().ok_or_else(|| {
                AppError::new(
                    "MOULFON_KEY_MISSING",
                    "Mouflon 清单缺少 pkey，请在 设置 → 插件 配置密钥",
                )
            })?;
            let keystream = store.key_stream(pkey).ok_or_else(|| {
                AppError::new(
                    "MOULFON_KEY_MISSING",
                    format!(
                        "缺少 Mouflon 解密密钥（pkey {pkey}），请在 设置 → 插件 同步或手动配置密钥"
                    ),
                )
            })?;
            let decrypted = decrypt_mouflon_url(&encoded_url, &keystream)?;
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
            "上游播放列表不包含可解密的分片",
        ));
    }
    let mut result = out.join("\n");
    result.push('\n');
    Ok(result)
}

fn resolve_uri(base: &url::Url, raw: &str) -> AppResult<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(AppError::new("MOULFON_PLAYLIST", "播放列表包含空 URI"));
    }
    let joined = base
        .join(raw)
        .map_err(|_| AppError::new("MOULFON_PLAYLIST", "播放列表 URI 无法解析"))?;
    if !matches!(joined.scheme(), "http" | "https") {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            "播放列表 URI 只允许 http/https",
        ));
    }
    Ok(joined.to_string())
}

fn normalize_http_url(raw: &str) -> AppResult<String> {
    let parsed = url::Url::parse(raw)
        .map_err(|_| AppError::new("MOULFON_DECRYPT_FAILED", "解密后的分片 URL 无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            "解密后的分片 URL 非 http/https",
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
        store: Arc<MouflonStore>,
        media: Arc<MediaServer>,
    ) -> AppResult<Self> {
        let spec = quality.segment_decrypt.as_ref().ok_or_else(|| {
            AppError::internal("MouflonInputWorker 只能用于声明了 segmentDecrypt 的画质")
        })?;
        if spec.scheme != "mouflon-v2" {
            return Err(AppError::new(
                "MOULFON_DECRYPT_FAILED",
                format!("不支持的分片解密方案 `{}`", spec.scheme),
            ));
        }
        let upstream_url = append_mouflon_pair(&quality.url, &pair.psch, &pair.pkey)?;
        let headers = quality.headers.clone();
        let fallback_pkey = pair.pkey.clone();
        let client = build_client()?;

        let initial = fetch_and_rewrite(&client, &upstream_url, &headers, &store, &fallback_pkey)?;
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
                let mut last_refresh = Instant::now();
                while !shared_for_thread.stop.load(Ordering::SeqCst) {
                    match fetch_and_rewrite(
                        &client,
                        &upstream_url,
                        &headers,
                        &store,
                        &fallback_pkey,
                    ) {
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
                            if e.code == "MOULFON_KEY_MISSING"
                                && last_refresh.elapsed() >= Duration::from_secs(30)
                            {
                                last_refresh = Instant::now();
                                let _ = store.sync_now();
                            }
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
            .map_err(|e| AppError::internal(format!("无法启动 HLS 重写线程: {e}")))?;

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

fn build_client() -> AppResult<Client> {
    crate::net::with_proxy(
        Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(6)),
    )
    .build()
    .map_err(|e| AppError::internal(format!("无法创建 HLS 改写信道: {e}")))
}

fn fetch_and_rewrite(
    client: &Client,
    upstream_url: &str,
    headers: &BTreeMap<String, String>,
    store: &MouflonStore,
    fallback_pkey: &str,
) -> AppResult<String> {
    let mut request = client.get(upstream_url);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().map_err(|e| {
        AppError::new(
            "MOULFON_PLAYLIST",
            format!("无法获取 Mouflon 媒体播放列表: {e}"),
        )
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(AppError::new(
            "MOULFON_PLAYLIST",
            format!("Mouflon 媒体播放列表返回 HTTP {}", status.as_u16()),
        ));
    }
    let final_url = response.url().to_string();
    let bytes = response
        .bytes()
        .map_err(|e| AppError::new("MOULFON_PLAYLIST", format!("读取播放列表失败: {e}")))?;
    if bytes.len() > MAX_PLAYLIST_BYTES {
        return Err(AppError::new("MOULFON_PLAYLIST", "Mouflon 播放列表过大"));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| AppError::new("MOULFON_PLAYLIST", "Mouflon 播放列表不是 UTF-8"))?;
    rewrite_media_playlist(text, &final_url, store, Some(fallback_pkey))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_key(pkey: &str, pdkey: &str) -> (tempfile::TempDir, MouflonStore) {
        let tmp = tempfile::tempdir().unwrap();
        let store = MouflonStore::new(tmp.path().join("mouflon_keys.json"));
        store.add_key(pkey, Some(pdkey), None).unwrap();
        (tmp, store)
    }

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
        let (_tmp, store) = store_with_key("pkeyA", "pdkeyA");
        let ks = keystream("pdkeyA");
        let enc = encrypted_url("plainToken", &ks);
        let input = format!(
            "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-MOUFLON:PSCH:v2:pkeyA\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:297\n#EXT-X-MAP:URI=\"https://media-hls.example/1/init.mp4\"\n#EXTINF:1.984,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://media-hls.example/1/media.mp4\n#EXTINF:1.984,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://media-hls.example/1/media.mp4\n"
        );
        let out = rewrite_media_playlist(
            &input,
            "https://media-hls.example/1/live.m3u8",
            &store,
            Some("pkeyA"),
        )
        .unwrap();
        assert!(!out.contains("MOUFLON"));
        assert!(!out.contains("media.mp4"));
        assert!(out.contains("#EXT-X-MAP:URI=\"https://media-hls.example/1/init.mp4\""));
        assert!(out.contains("197467228_297_plainToken_1798338090.mp4"));
        assert!(out.contains("#EXT-X-MEDIA-SEQUENCE:297"));
        assert_eq!(out.matches("#EXTINF:1.984,").count(), 2);
    }

    #[test]
    fn rejects_advert_and_missing_keys() {
        let (_tmp, store) = store_with_key("pkeyA", "pdkeyA");
        let advert = "#EXTM3U\n#EXT-X-MOUFLON-ADVERT\n#EXT-X-VERSION:7\n";
        let err = rewrite_media_playlist(
            advert,
            "https://media-hls.example/cpa/v4/stream.m3u8",
            &store,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, "MOULFON_ADVERT");

        let ks = keystream("pdkeyA");
        let enc = encrypted_url("plainToken", &ks);
        let input = format!("#EXTM3U\n#EXT-X-MOUFLON:PSCH:v2:missing\n#EXTINF:2.0,\n#EXT-X-MOUFLON:URI:{enc}\nhttps://x/media.mp4\n");
        let err = rewrite_media_playlist(
            &input,
            "https://media-hls.example/1/live.m3u8",
            &store,
            Some("pkeyA"),
        )
        .unwrap_err();
        assert_eq!(err.code, "MOULFON_KEY_MISSING");
    }

    #[test]
    fn resolves_relative_plain_uris_to_absolute_http() {
        let (_tmp, store) = store_with_key("pkeyA", "pdkeyA");
        let input = "#EXTM3U\n#EXTINF:2.0,\nseg_000.ts\n";
        let out =
            rewrite_media_playlist(input, "https://media-hls.example/1/live.m3u8", &store, None)
                .unwrap();
        assert!(out.contains("https://media-hls.example/1/seg_000.ts"));
        let bad = "#EXTM3U\n#EXTINF:2.0,\nfile:///etc/passwd\n";
        assert!(
            rewrite_media_playlist(bad, "https://media-hls.example/1/live.m3u8", &store, None)
                .is_err()
        );
    }
}
