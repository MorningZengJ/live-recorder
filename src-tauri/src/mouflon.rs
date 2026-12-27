use crate::error::{AppError, AppResult};
use crate::plugins::models::SegmentDecryptPair;
use crate::util;
use base64::Engine as _;
use parking_lot::{Mutex, RwLock};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_SYNC_URL: &str = "https://mouflon.chantrail.com";
const KEYRING_SERVICE: &str = "live-recorder";
const KEYRING_USER: &str = "mouflon-sync-token";
const MIN_KEYSTREAM_BYTES: usize = 16;
const SYNC_SUCCESS_INTERVAL: Duration = Duration::from_secs(10 * 60);
const SYNC_FAILURE_INTERVAL: Duration = Duration::from_secs(60);
const MAX_SYNC_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StoredKey {
    #[serde(skip_serializing_if = "Option::is_none")]
    pdkey: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keystream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MouflonData {
    sync_url: String,
    keys: BTreeMap<String, StoredKey>,
    synced_hash: Option<String>,
    auto_synced_at: Option<String>,
    manual_updated_at: Option<String>,
}

impl Default for MouflonData {
    fn default() -> Self {
        Self {
            sync_url: DEFAULT_SYNC_URL.to_string(),
            keys: BTreeMap::new(),
            synced_hash: None,
            auto_synced_at: None,
            manual_updated_at: None,
        }
    }
}

#[derive(Default)]
struct SyncRuntime {
    last_attempt: Option<Instant>,
    last_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MouflonStatus {
    pub sync_url: String,
    pub sync_enabled: bool,
    pub has_sync_token: bool,
    pub key_count: usize,
    pub auto_synced_at: Option<String>,
    pub manual_updated_at: Option<String>,
    pub last_sync_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MouflonKeyView {
    pub pkey: String,
    pub has_pdkey: bool,
    pub has_keystream: bool,
    pub source: String,
    pub updated_at: Option<String>,
}

pub struct MouflonStore {
    path: PathBuf,
    data: RwLock<MouflonData>,
    runtime: Mutex<SyncRuntime>,
    sync_lock: Mutex<()>,
}

impl MouflonStore {
    pub fn new(path: PathBuf) -> Self {
        let mut data: MouflonData = util::read_json(&path).unwrap_or_default();
        // Never fail startup on a partially invalid file; normalize invalid key entries away.
        data.keys.retain(|pkey, key| {
            valid_token(pkey)
                && (key
                    .pdkey
                    .as_deref()
                    .map(|v| valid_pdkey(v))
                    .unwrap_or(false)
                    || key
                        .keystream
                        .as_deref()
                        .map(|v| parse_keystream_hex(v).is_ok())
                        .unwrap_or(false))
        });
        if !data.sync_url.trim().is_empty() && !valid_sync_url(&data.sync_url) {
            data.sync_url = DEFAULT_SYNC_URL.to_string();
        }
        Self {
            path,
            data: RwLock::new(data),
            runtime: Mutex::new(SyncRuntime::default()),
            sync_lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn save(&self, data: &MouflonData) -> AppResult<()> {
        util::write_json(&self.path, data)
    }

    pub fn status(&self) -> MouflonStatus {
        let data = self.data.read().clone();
        MouflonStatus {
            sync_enabled: !data.sync_url.trim().is_empty(),
            sync_url: data.sync_url,
            has_sync_token: load_sync_token().is_some(),
            key_count: data.keys.len(),
            auto_synced_at: data.auto_synced_at,
            manual_updated_at: data.manual_updated_at,
            last_sync_error: self.runtime.lock().last_error.clone(),
        }
    }

    pub fn list_keys(&self) -> Vec<MouflonKeyView> {
        self.data
            .read()
            .keys
            .iter()
            .map(|(pkey, key)| MouflonKeyView {
                pkey: pkey.clone(),
                has_pdkey: key
                    .pdkey
                    .as_deref()
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false),
                has_keystream: key
                    .keystream
                    .as_deref()
                    .map(|v| parse_keystream_hex(v).is_ok())
                    .unwrap_or(false),
                source: key.source.clone().unwrap_or_else(|| "synced".to_string()),
                updated_at: key.updated_at.clone(),
            })
            .collect()
    }

    pub fn key_stream(&self, pkey: &str) -> Option<Vec<u8>> {
        let data = self.data.read();
        data.keys.get(pkey).and_then(key_stream_from_stored)
    }

    /// Pick the first master-declared pair with usable local key material.
    pub fn select_pair(&self, pairs: &[SegmentDecryptPair]) -> Option<SegmentDecryptPair> {
        let data = self.data.read();
        pairs
            .iter()
            .find(|pair| {
                data.keys
                    .get(&pair.pkey)
                    .and_then(key_stream_from_stored)
                    .is_some()
            })
            .cloned()
    }

    pub fn add_key(
        &self,
        pkey: &str,
        pdkey: Option<&str>,
        keystream: Option<&str>,
    ) -> AppResult<()> {
        let pkey = pkey.trim();
        if !valid_token(pkey) {
            return Err(AppError::invalid_input("pkey 格式无效"));
        }
        let pdkey = pdkey.map(str::trim).filter(|s| !s.is_empty());
        let keystream = keystream.map(str::trim).filter(|s| !s.is_empty());
        if pdkey.is_none() && keystream.is_none() {
            return Err(AppError::invalid_input("pdkey 与 keystream 至少填写一项"));
        }
        if let Some(pdkey) = pdkey {
            if !valid_pdkey(pdkey) {
                return Err(AppError::invalid_input("pdkey 格式无效"));
            }
        }
        let normalized_ks = match keystream {
            Some(text) => {
                let bytes = parse_keystream_hex(text)
                    .map_err(|e| AppError::invalid_input(format!("keystream 无效：{e}")))?;
                Some(hex::encode(bytes))
            }
            None => None,
        };
        let now = util::now_iso();
        let mut data = self.data.write().clone();
        let entry = data.keys.entry(pkey.to_string()).or_default();
        if let Some(pdkey) = pdkey {
            entry.pdkey = Some(pdkey.to_string());
        }
        if let Some(ks) = normalized_ks {
            entry.keystream = Some(ks);
        }
        entry.source = Some("manual".to_string());
        entry.updated_at = Some(now.clone());
        data.manual_updated_at = Some(now);
        self.save(&data)?;
        *self.data.write() = data;
        Ok(())
    }

    pub fn remove_key(&self, pkey: &str) -> AppResult<()> {
        let pkey = pkey.trim();
        if pkey.is_empty() {
            return Err(AppError::invalid_input("pkey 不能为空"));
        }
        let mut data = self.data.write().clone();
        if data.keys.remove(pkey).is_none() {
            return Err(AppError::not_found("Mouflon 密钥"));
        }
        data.manual_updated_at = Some(util::now_iso());
        self.save(&data)?;
        *self.data.write() = data;
        Ok(())
    }

    pub fn set_sync_config(
        &self,
        sync_url: &str,
        token: Option<&str>,
        clear_token: bool,
    ) -> AppResult<()> {
        let normalized = sync_url.trim().trim_end_matches('/').to_string();
        if !normalized.is_empty() && !valid_sync_url(&normalized) {
            return Err(AppError::invalid_input(
                "同步地址必须为空或以 http:// / https:// 开头的有效 URL",
            ));
        }
        if clear_token {
            save_sync_token(None)?;
        } else if let Some(token) = token.map(str::trim).filter(|t| !t.is_empty()) {
            if token.len() > 2048 || token.chars().any(|c| c.is_control()) {
                return Err(AppError::invalid_input("同步 Token 格式无效"));
            }
            save_sync_token(Some(token))?;
        }
        let mut data = self.data.write().clone();
        data.sync_url = normalized;
        self.save(&data)?;
        *self.data.write() = data;
        {
            let mut runtime = self.runtime.lock();
            runtime.last_attempt = None;
            runtime.last_error = None;
        }
        Ok(())
    }

    /// Best-effort refresh used before choosing a key. Never blocks recording on network errors.
    pub fn ensure_fresh(&self) {
        if self.data.read().sync_url.trim().is_empty() {
            return;
        }
        let _ = self.sync(false);
    }

    pub fn sync_now(&self) -> AppResult<bool> {
        self.sync(true)
    }

    fn sync(&self, force: bool) -> AppResult<bool> {
        let _guard = self.sync_lock.lock();
        let (sync_url, token) = {
            let data = self.data.read();
            (
                data.sync_url.trim().trim_end_matches('/').to_string(),
                load_sync_token(),
            )
        };
        if sync_url.is_empty() {
            return if force {
                Err(AppError::invalid_input("尚未配置 Mouflon 同步地址"))
            } else {
                Ok(false)
            };
        }
        if !force {
            let runtime = self.runtime.lock();
            if let Some(last) = runtime.last_attempt {
                let wait = if runtime.last_error.is_some() {
                    SYNC_FAILURE_INTERVAL
                } else {
                    SYNC_SUCCESS_INTERVAL
                };
                if last.elapsed() < wait {
                    return Ok(false);
                }
            }
        }
        let result = self.fetch_and_merge(&sync_url, token.as_deref());
        match result {
            Ok(changed) => {
                let mut runtime = self.runtime.lock();
                runtime.last_attempt = Some(Instant::now());
                runtime.last_error = None;
                Ok(changed)
            }
            Err(e) => {
                let message = e.message.clone();
                let mut runtime = self.runtime.lock();
                runtime.last_attempt = Some(Instant::now());
                runtime.last_error = Some(message);
                Err(e)
            }
        }
    }

    fn fetch_and_merge(&self, sync_url: &str, token: Option<&str>) -> AppResult<bool> {
        let client = crate::net::with_proxy(
            Client::builder()
                .timeout(Duration::from_secs(15))
                .user_agent(format!("LiveRecorder/{}", env!("CARGO_PKG_VERSION"))),
        )
        .build()
        .map_err(|e| AppError::internal(format!("无法创建 Mouflon 同步客户端: {e}")))?;
        let mut request = client.get(sync_url);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let response = request.send().map_err(|e| {
            AppError::new(
                "MOULFON_SYNC_FAILED",
                format!("无法访问 Mouflon 同步地址: {e}"),
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::new(
                "MOULFON_SYNC_FAILED",
                format!("Mouflon 同步地址返回 HTTP {}", status.as_u16()),
            ));
        }
        let bytes = response.bytes().map_err(|e| {
            AppError::new(
                "MOULFON_SYNC_FAILED",
                format!("读取 Mouflon 同步响应失败: {e}"),
            )
        })?;
        if bytes.len() > MAX_SYNC_RESPONSE_BYTES {
            return Err(AppError::new("MOULFON_SYNC_FAILED", "Mouflon 同步响应过大"));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| AppError::new("MOULFON_SYNC_FAILED", "Mouflon 同步响应不是 UTF-8"))?;
        self.apply_sync_payload(text)
    }

    fn apply_sync_payload(&self, payload: &str) -> AppResult<bool> {
        #[derive(Deserialize)]
        struct SyncResponse {
            #[serde(default, alias = "keys")]
            pkey2pdkey: BTreeMap<String, String>,
            #[serde(default)]
            pkey2keystream: BTreeMap<String, String>,
            #[serde(default)]
            updated_at: Option<String>,
        }
        let resp: SyncResponse = serde_json::from_str(payload).map_err(|e| {
            AppError::new(
                "MOULFON_SYNC_FAILED",
                format!("Mouflon 同步响应解析失败: {e}"),
            )
        })?;
        let now_iso = util::now_iso();
        let mut data = self.data.write().clone();
        let hash_changed = resp.updated_at.is_some() && data.synced_hash != resp.updated_at;
        let mut changed = false;
        for (pkey, pdkey) in resp.pkey2pdkey {
            let pkey = pkey.trim();
            let pdkey = pdkey.trim();
            if !valid_token(pkey) || !valid_pdkey(pdkey) {
                continue;
            }
            let entry = data.keys.entry(pkey.to_string()).or_default();
            if entry
                .pdkey
                .as_deref()
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
            {
                entry.pdkey = Some(pdkey.to_string());
                entry.updated_at = Some(now_iso.clone());
                if entry.source.is_none() {
                    entry.source = Some("synced".to_string());
                }
                changed = true;
            }
        }
        for (pkey, keystream) in resp.pkey2keystream {
            let pkey = pkey.trim();
            let Ok(bytes) = parse_keystream_hex(&keystream) else {
                continue;
            };
            if !valid_token(pkey) {
                continue;
            }
            let entry = data.keys.entry(pkey.to_string()).or_default();
            let existing_valid = entry.keystream.as_deref().is_some_and(|v| {
                parse_keystream_hex(v)
                    .map(|existing| existing.len() >= bytes.len())
                    .unwrap_or(false)
            });
            if !existing_valid {
                entry.keystream = Some(hex::encode(bytes));
                entry.updated_at = Some(now_iso.clone());
                if entry.source.is_none() {
                    entry.source = Some("synced".to_string());
                }
                changed = true;
            }
        }
        if hash_changed {
            data.synced_hash = resp.updated_at;
            data.auto_synced_at = Some(now_iso);
            changed = true;
        }
        if changed {
            self.save(&data)?;
            *self.data.write() = data;
        }
        Ok(changed)
    }
}

fn key_stream_from_stored(key: &StoredKey) -> Option<Vec<u8>> {
    if let Some(pdkey) = key
        .pdkey
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(Sha256::digest(pdkey.as_bytes()).to_vec());
    }
    key.keystream
        .as_deref()
        .and_then(|text| parse_keystream_hex(text).ok())
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn valid_pdkey(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value.len() <= 512 && !value.chars().any(|c| c.is_control())
}

fn valid_sync_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
}

pub fn parse_keystream_hex(text: &str) -> std::result::Result<Vec<u8>, String> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return Err("keystream 十六进制长度必须为偶数".to_string());
    }
    let bytes = hex::decode(text).map_err(|_| "keystream 不是合法十六进制".to_string())?;
    if bytes.len() < MIN_KEYSTREAM_BYTES {
        return Err(format!(
            "keystream 至少需要 {MIN_KEYSTREAM_BYTES} 字节（当前 {} 字节）",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// Find the encrypted filename token and its byte range inside a Mouflon v2 segment URL.
fn encrypted_token_range(encoded_url: &str) -> Option<(&str, std::ops::Range<usize>)> {
    let suffix_end = encoded_url
        .find('?')
        .or_else(|| encoded_url.find('#'))
        .unwrap_or(encoded_url.len());
    let before_suffix = &encoded_url[..suffix_end];
    let mp4_end = before_suffix.strip_suffix(".mp4")?;
    let end = mp4_end.len();
    let seq_sep = mp4_end.rfind('_')?;
    let seq = &mp4_end[seq_sep + 1..];
    let seq_ok = !seq.is_empty()
        && seq
            .split("_part")
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !seq_ok {
        return None;
    }
    let before_seq = &mp4_end[..seq_sep];
    let token_sep = before_seq.rfind('_')?;
    let token_start = token_sep + 1;
    if token_start >= end - 1 || token_start >= seq_sep {
        return None;
    }
    let token = &encoded_url[token_start..seq_sep];
    if token.is_empty() {
        return None;
    }
    Some((token, token_start..seq_sep))
}

pub fn decrypt_mouflon_url(encoded_url: &str, keystream: &[u8]) -> AppResult<String> {
    if keystream.is_empty() {
        return Err(AppError::new("MOULFON_KEY_MISSING", "Mouflon 密钥流为空"));
    }
    let (token, range) = encrypted_token_range(encoded_url)
        .ok_or_else(|| AppError::new("MOULFON_DECRYPT_FAILED", "无法识别 Mouflon 加密分片 URL"))?;
    let mut reversed: String = token.chars().rev().collect();
    while reversed.len() % 4 != 0 {
        reversed.push('=');
    }
    let cipher = base64::engine::general_purpose::STANDARD
        .decode(reversed.as_bytes())
        .map_err(|_| AppError::new("MOULFON_DECRYPT_FAILED", "Mouflon 分片 URL 令牌解码失败"))?;
    let plain: Vec<u8> = cipher
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ keystream[i % keystream.len()])
        .collect();
    let plain = String::from_utf8(plain).map_err(|_| {
        AppError::new(
            "MOULFON_DECRYPT_FAILED",
            "Mouflon 分片 URL 解密结果不是有效文本",
        )
    })?;
    if plain.is_empty()
        || plain
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            "Mouflon 分片 URL 解密结果无效（密钥不匹配）",
        ));
    }
    let mut out = String::with_capacity(encoded_url.len() + plain.len());
    out.push_str(&encoded_url[..range.start]);
    out.push_str(&plain);
    out.push_str(&encoded_url[range.end..]);
    Ok(out)
}

pub fn append_mouflon_pair(url: &str, psch: &str, pkey: &str) -> AppResult<String> {
    if !valid_token(psch) || !valid_token(pkey) {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            "Mouflon 参数格式无效",
        ));
    }
    let Ok(mut parsed) = url::Url::parse(url) else {
        let sep = if url.contains('?') { '&' } else { '?' };
        return Ok(format!("{url}{sep}psch={psch}&pkey={pkey}"));
    };
    // Replace any existing psch/pkey while retaining all other query parameters.
    let retained: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| key != "psch" && key != "pkey")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    parsed.set_query(None);
    {
        let mut query = parsed.query_pairs_mut();
        for (key, value) in retained {
            query.append_pair(&key, &value);
        }
        query.append_pair("psch", psch);
        query.append_pair("pkey", pkey);
    }
    Ok(parsed.to_string())
}

fn load_sync_token() -> Option<String> {
    if let Ok(token) = std::env::var("LIVE_RECORDER_MOUFLON_TOKEN") {
        let token = token.trim().to_string();
        if !token.is_empty() {
            return Some(token);
        }
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).ok()?;
    entry
        .get_password()
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn save_sync_token(token: Option<&str>) -> AppResult<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| AppError::internal(format!("无法访问系统凭据管理器: {e}")))?;
    match token {
        Some(token) => entry
            .set_password(token)
            .map_err(|e| AppError::internal(format!("保存 Mouflon 同步 Token 失败: {e}"))),
        None => match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::internal(format!(
                "清除 Mouflon 同步 Token 失败: {e}"
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_for_pdkey(pdkey: &str) -> Vec<u8> {
        Sha256::digest(pdkey.as_bytes()).to_vec()
    }

    fn encrypt_token(plain: &str, keystream: &[u8]) -> String {
        let xor: Vec<u8> = plain
            .as_bytes()
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ keystream[i % keystream.len()])
            .collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(xor);
        b64.trim_end_matches('=').chars().rev().collect()
    }

    #[test]
    fn decrypts_mouflon_v2_token_and_rejects_bad_key() {
        let ks = key_for_pdkey("test-pdkey-123");
        let token = encrypt_token("SegmentPlainToken", &ks);
        let url =
            format!("https://media-hls.example/197467228/197467228_297_{token}_1798338090.mp4");
        let out = decrypt_mouflon_url(&url, &ks).unwrap();
        assert!(out.contains("_297_SegmentPlainToken_1798338090.mp4"));
        let err = decrypt_mouflon_url(&url, &key_for_pdkey("wrong-key")).unwrap_err();
        assert_eq!(err.code, "MOULFON_DECRYPT_FAILED");
    }

    #[test]
    fn parses_hooks_and_derives_key_streams() {
        let ks_hex = "00112233445566778899aabbccddeeff";
        let ks = parse_keystream_hex(ks_hex).unwrap();
        assert_eq!(ks.len(), 16);
        assert!(parse_keystream_hex("abcd").is_err());
        assert!(parse_keystream_hex("zz").is_err());
        let store = StoredKey {
            pdkey: Some("plain-key".into()),
            keystream: Some(ks_hex.into()),
            source: None,
            updated_at: None,
        };
        assert_eq!(
            key_stream_from_stored(&store).unwrap(),
            Sha256::digest(b"plain-key").to_vec()
        );
        let only_ks = StoredKey {
            pdkey: None,
            keystream: Some(ks_hex.into()),
            source: None,
            updated_at: None,
        };
        assert_eq!(key_stream_from_stored(&only_ks).unwrap(), ks);
    }

    #[test]
    fn appends_pair_and_preserves_existing_query() {
        let url =
            "https://media-hls.example/live.m3u8?playlistType=standard&preferredVideoCodec=h264";
        let out = append_mouflon_pair(url, "v2", "abc123").unwrap();
        assert!(out.contains("playlistType=standard"));
        assert!(out.contains("preferredVideoCodec=h264"));
        assert!(out.contains("psch=v2"));
        assert!(out.contains("pkey=abc123"));
        assert_eq!(
            append_mouflon_pair(url, "v2", "abc123")
                .unwrap()
                .matches("psch=")
                .count(),
            1
        );
    }

    #[test]
    fn store_sync_merge_and_manual_priority() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MouflonStore::new(tmp.path().join("mouflon_keys.json"));
        store
            .add_key("manualKey", Some("manual-pdkey"), None)
            .unwrap();
        let payload = r#"{
            "pkey2pdkey": {
                "manualKey": "synced-should-not-overwrite",
                "syncKey": "sync-pdkey"
            },
            "pkey2keystream": {
                "ksKey": "00112233445566778899aabbccddeeff",
                "badKey": "zz"
            },
            "updated_at": "hash-1"
        }"#;
        assert!(store.apply_sync_payload(payload).unwrap());
        assert_eq!(
            store.key_stream("manualKey").unwrap(),
            Sha256::digest(b"manual-pdkey").to_vec()
        );
        assert_eq!(
            store.key_stream("syncKey").unwrap(),
            Sha256::digest(b"sync-pdkey").to_vec()
        );
        assert!(store.key_stream("ksKey").is_some());
        assert!(store.key_stream("badKey").is_none());
        // Second application only updates the hash timestamp, not keys.
        let changed = store
            .apply_sync_payload(payload.replace("hash-1", "hash-2").as_str())
            .unwrap();
        assert!(changed);
        assert_eq!(store.status().key_count, 3);
        let reloaded = MouflonStore::new(tmp.path().join("mouflon_keys.json"));
        assert!(reloaded.key_stream("syncKey").is_some());
        assert_eq!(
            reloaded
                .list_keys()
                .iter()
                .find(|k| k.pkey == "manualKey")
                .unwrap()
                .source,
            "manual"
        );
    }

    #[test]
    fn select_pair_prefers_master_order_with_available_key() {
        let tmp = tempfile::tempdir().unwrap();
        let store = MouflonStore::new(tmp.path().join("mouflon_keys.json"));
        store.add_key("second", Some("pdkey-2"), None).unwrap();
        let pairs = vec![
            SegmentDecryptPair {
                psch: "v2".into(),
                pkey: "first".into(),
            },
            SegmentDecryptPair {
                psch: "v2".into(),
                pkey: "second".into(),
            },
        ];
        assert_eq!(store.select_pair(&pairs).unwrap().pkey, "second");
        assert!(store
            .select_pair(&[SegmentDecryptPair {
                psch: "v2".into(),
                pkey: "none".into()
            }])
            .is_none());
    }
}
