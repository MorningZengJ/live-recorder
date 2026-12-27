use crate::error::{AppError, AppResult};
use crate::plugins::manager::PluginManager;
use crate::plugins::models::StagedPluginInfo;
use parking_lot::RwLock;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::time::Duration;

pub const PLUGIN_TOPIC: &str = "live-recorder-plugin";
pub const RELEASE_ASSET_NAME: &str = "live-recorder-plugin.zip";
const KEYRING_SERVICE: &str = "live-recorder";
const KEYRING_USER: &str = "github-token";
const MAX_ASSET_BYTES: u64 = 40 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreListing {
    pub repo: String,
    pub name: String,
    pub owner: String,
    pub description: Option<String>,
    pub stars: u64,
    pub updated_at: Option<String>,
    pub url: String,
    pub avatar_url: Option<String>,
    pub topics: Vec<String>,
    #[serde(default)]
    pub is_private: bool,
    // Filled in by the command layer from installed plugin state.
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub latest_tag: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreUpdate {
    pub repo: String,
    pub plugin_id: String,
    pub current_tag: Option<String>,
    pub latest_tag: Option<String>,
    pub update_available: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct ApiRepo {
    full_name: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    pushed_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    owner: Option<ApiOwner>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    fork: bool,
    #[serde(default, rename = "private")]
    is_private: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct ApiOwner {
    #[serde(default)]
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

impl ApiRepo {
    fn into_listing(self) -> StoreListing {
        let owner = self
            .owner
            .as_ref()
            .map(|o| o.login.clone())
            .unwrap_or_else(|| self.full_name.split('/').next().unwrap_or("").to_string());
        StoreListing {
            url: self
                .html_url
                .unwrap_or_else(|| format!("https://github.com/{}", self.full_name)),
            avatar_url: self.owner.and_then(|o| o.avatar_url),
            repo: self.full_name,
            name: self.name,
            owner,
            description: self.description,
            stars: self.stargazers_count,
            updated_at: self.pushed_at.or(self.updated_at),
            topics: self.topics,
            is_private: self.is_private,
            installed: false,
            installed_version: None,
            update_available: false,
            latest_tag: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct ApiSearch {
    #[serde(default)]
    items: Vec<ApiRepo>,
    #[serde(default)]
    total_count: u64,
}

#[derive(Clone, Debug, Deserialize)]
struct ApiAsset {
    name: String,
    #[serde(default)]
    id: Option<u64>,
    /// API URL of the asset. Required to download assets from private repositories.
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Debug, Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    pub tag: String,
    pub name: Option<String>,
    pub html_url: Option<String>,
    pub published_at: Option<String>,
    /// Public browser download URL (no auth headers are ever sent to it).
    pub asset_url: Option<String>,
    /// GitHub API asset URL, used with authentication for private repositories.
    pub asset_api_url: Option<String>,
    pub asset_size: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSearchResult {
    pub items: Vec<StoreListing>,
    pub total: u64,
    pub page: u32,
    pub has_more: bool,
}

pub struct StoreService {
    api_base: String,
    token: RwLock<Option<String>>,
}

fn build_client() -> AppResult<Client> {
    crate::net::with_proxy(
        Client::builder()
            .user_agent("live-recorder/0.1 (+https://github.com)")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(30)),
    )
    .build()
    .map_err(|e| AppError::internal(format!("初始化 GitHub 客户端失败: {e}")))
}

/// Client for the first asset API request. Redirects are followed manually so the
/// Authorization header is only ever sent to the GitHub API host, never to the signed
/// storage URL GitHub redirects to.
fn build_no_redirect_client() -> AppResult<Client> {
    crate::net::with_proxy(
        Client::builder()
            .user_agent("live-recorder/0.1 (+https://github.com)")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(180))
            .redirect(Policy::none()),
    )
    .build()
    .map_err(|e| AppError::internal(format!("初始化 GitHub 下载客户端失败: {e}")))
}

impl StoreService {
    pub fn new() -> AppResult<Self> {
        let api_base = std::env::var("LIVE_RECORDER_GITHUB_API")
            .unwrap_or_else(|_| "https://api.github.com".to_string())
            .trim_end_matches('/')
            .to_string();
        let token = github_token_for_api();
        Ok(Self {
            api_base,
            token: RwLock::new(token.filter(|t| !t.trim().is_empty())),
        })
    }

    #[cfg(test)]
    pub fn with_api(api_base: &str, token: Option<&str>) -> Self {
        Self {
            api_base: api_base.trim_end_matches('/').to_string(),
            token: RwLock::new(token.map(|s| s.to_string())),
        }
    }

    pub fn has_token(&self) -> bool {
        self.token.read().is_some()
    }

    pub fn set_token(&self, token: Option<&str>) -> AppResult<()> {
        let cleaned = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        save_github_token(cleaned.as_deref())?;
        *self.token.write() = cleaned;
        Ok(())
    }

    fn api_get(&self, path_or_url: &str) -> AppResult<reqwest::blocking::Response> {
        let url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            path_or_url.to_string()
        } else {
            format!("{}{}", self.api_base, path_or_url)
        };
        let client = build_client()?;
        let mut req = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self.token.read().as_ref() {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let resp = req
            .send()
            .map_err(|e| AppError::new("GITHUB_NETWORK", format!("无法连接 GitHub：{e}")))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let reset = resp
            .headers()
            .get("x-ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok());
        let remaining_zero = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            == Some("0");
        let body = resp.text().unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("message")
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| format!("GitHub 返回 {status}"));
        let msg_lower = msg.to_ascii_lowercase();
        let rate_limited = status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN
                && (remaining_zero || msg_lower.contains("rate limit")));
        if rate_limited {
            let reset_hint = reset
                .map(|ts| {
                    chrono::DateTime::from_timestamp(ts, 0)
                        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let hint = if reset_hint.is_empty() {
                String::new()
            } else {
                format!("，预计 {reset_hint} 重置")
            };
            return Err(AppError::new(
                "GITHUB_RATE_LIMIT",
                format!(
                    "GitHub API 触发限流{hint}。可在设置中填写 GitHub Token 提高限额。（{msg}）"
                ),
            ));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(AppError::new(
                "GITHUB_AUTH",
                format!("GitHub Token 无效或已过期，请重新配置 Token。（{msg}）"),
            ));
        }
        if status == StatusCode::FORBIDDEN {
            return Err(AppError::new(
                "GITHUB_FORBIDDEN",
                format!(
                    "GitHub 拒绝访问：Token 可能没有读取该仓库的权限。访问私有仓库需要 Contents: Read 权限（classic PAT 需 repo scope，fine-grained PAT 需授权该仓库并授予 Contents: Read）。（{msg}）"
                ),
            ));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(AppError::new(
                "GITHUB_NOT_FOUND",
                "GitHub 上找不到该仓库、Release，或当前 Token 无权访问。如果是私有仓库，请在“插件商店”中配置对该仓库有读取权限的 GitHub Token。",
            ));
        }
        Err(AppError::new(
            "GITHUB_API",
            format!("GitHub 请求失败（{status}）：{msg}"),
        ))
    }

    pub fn search(&self, query: &str, page: u32) -> AppResult<StoreSearchResult> {
        let page = page.clamp(1, 50);
        let q = query.trim();
        // Accept a direct repository URL.
        if let Some((owner, repo)) = parse_repo_url(q) {
            let listing = self.repo_listing(&format!("{owner}/{repo}"))?;
            return Ok(StoreSearchResult {
                items: vec![listing],
                total: 1,
                page: 1,
                has_more: false,
            });
        }
        let mut terms = vec![format!("topic:{PLUGIN_TOPIC}")];
        if !q.is_empty() {
            let sanitized: String = q
                .chars()
                .filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r'))
                .collect();
            if !sanitized.trim().is_empty() {
                terms.push(format!(
                    "\"{}\" in:name,description,readme",
                    sanitized.trim()
                ));
            }
        }
        let url = format!(
            "{}/search/repositories?q={}&sort=updated&order=desc&per_page=20&page={}",
            self.api_base,
            urlencode(&terms.join(" ")),
            page
        );
        let resp = self.api_get(&url)?;
        let parsed: ApiSearch = resp
            .json()
            .map_err(|e| AppError::new("GITHUB_API", format!("解析 GitHub 搜索结果失败: {e}")))?;
        let items: Vec<StoreListing> = parsed
            .items
            .into_iter()
            .filter(|r| !r.archived && !r.fork)
            .map(|r| r.into_listing())
            .collect();
        let total = parsed.total_count;
        let has_more = (page as u64) * 20 < total && !items.is_empty();
        Ok(StoreSearchResult {
            items,
            total,
            page,
            has_more,
        })
    }

    pub fn repo_listing(&self, repo: &str) -> AppResult<StoreListing> {
        let repo = normalize_repo(repo)?;
        let resp = self.api_get(&format!("/repos/{repo}"))?;
        let parsed: ApiRepo = resp
            .json()
            .map_err(|e| AppError::new("GITHUB_API", format!("解析仓库信息失败: {e}")))?;
        Ok(parsed.into_listing())
    }

    pub fn latest_release(&self, repo: &str) -> AppResult<ReleaseInfo> {
        let repo = normalize_repo(repo)?;
        let resp = self.api_get(&format!("/repos/{repo}/releases/latest"))?;
        let release: ApiRelease = resp
            .json()
            .map_err(|e| AppError::new("GITHUB_API", format!("解析 Release 失败: {e}")))?;
        let asset = release.assets.iter().find(|a| a.name == RELEASE_ASSET_NAME);
        let asset_url = asset
            .map(|a| a.browser_download_url.trim().to_string())
            .filter(|u| !u.is_empty());
        let asset_api_url = asset.and_then(|a| {
            a.url
                .clone()
                .map(|u| u.trim().to_string())
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                .or_else(|| {
                    a.id.map(|id| {
                        format!(
                            "{}/repos/{repo}/releases/assets/{id}",
                            self.api_base.trim_end_matches('/')
                        )
                    })
                })
        });
        Ok(ReleaseInfo {
            tag: release.tag_name,
            name: release.name,
            html_url: release.html_url,
            published_at: release.published_at,
            asset_url,
            asset_api_url,
            asset_size: asset.map(|a| a.size).unwrap_or(0),
        })
    }

    /// Download a release asset through the GitHub API asset endpoint. This path works for
    /// private repositories. The Authorization header is only sent to the API URL; GitHub
    /// answers with a redirect to a short-lived signed storage URL which is fetched separately
    /// without any credentials.
    fn download_asset_from_api(&self, api_url: &str, token: Option<&str>) -> AppResult<Vec<u8>> {
        let client = build_no_redirect_client()?;
        let mut req = client
            .get(api_url)
            .header("Accept", "application/octet-stream")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .timeout(Duration::from_secs(180));
        if let Some(token) = token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let resp = req
            .send()
            .map_err(|e| AppError::new("GITHUB_NETWORK", format!("下载插件发布包失败：{e}")))?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .ok_or_else(|| {
                    AppError::new(
                        "STORE_DOWNLOAD",
                        "GitHub 资源下载重定向缺少 Location 响应头",
                    )
                })?;
            let base = url::Url::parse(api_url)
                .map_err(|e| AppError::new("STORE_DOWNLOAD", format!("无效的下载地址：{e}")))?;
            let target = base.join(&location).map_err(|e| {
                AppError::new("STORE_DOWNLOAD", format!("无效的 GitHub 重定向地址：{e}"))
            })?;
            if !matches!(target.scheme(), "http" | "https") {
                return Err(AppError::new(
                    "STORE_DOWNLOAD",
                    "GitHub 返回了不受支持的重定向协议",
                ));
            }
            // Signed storage URL: use a separate client with no Authorization header.
            let client = build_client()?;
            let resp = client
                .get(target.as_str())
                .timeout(Duration::from_secs(180))
                .send()
                .map_err(|e| AppError::new("GITHUB_NETWORK", format!("下载插件发布包失败：{e}")))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(asset_download_error(status, token.is_some()));
            }
            return read_limited_asset(resp);
        }
        if !status.is_success() {
            return Err(asset_download_error(status, token.is_some()));
        }
        read_limited_asset(resp)
    }

    /// Download a public browser_download_url without sending any credentials.
    fn download_public_asset(&self, url: &str) -> AppResult<Vec<u8>> {
        let client = build_client()?;
        let resp = client
            .get(url)
            .timeout(Duration::from_secs(180))
            .send()
            .map_err(|e| AppError::new("GITHUB_NETWORK", format!("下载插件发布包失败：{e}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(asset_download_error(status, false));
        }
        read_limited_asset(resp)
    }

    /// Download the plugin zip from the latest release. Returns (bytes, release info).
    pub fn download_latest_plugin(&self, repo: &str) -> AppResult<(Vec<u8>, ReleaseInfo)> {
        let release = self.latest_release(repo)?;
        if release.asset_url.is_none() && release.asset_api_url.is_none() {
            return Err(AppError::new(
                "STORE_NO_ASSET",
                format!(
                    "最新 Release（{}）没有提供 {RELEASE_ASSET_NAME} 资产",
                    release.tag
                ),
            ));
        }
        if release.asset_size > MAX_ASSET_BYTES {
            return Err(AppError::new(
                "STORE_ASSET_TOO_LARGE",
                "插件发布包超过 40 MB 上限",
            ));
        }
        let token = self.token.read().clone();
        let bytes = match (
            token,
            release.asset_api_url.clone(),
            release.asset_url.clone(),
        ) {
            // Private (or authenticated) download: API asset endpoint + Bearer token.
            (Some(tok), Some(api_url), _) => self.download_asset_from_api(&api_url, Some(&tok))?,
            // No token: public browser URL if available, otherwise the API asset endpoint anonymously.
            (_, Some(api_url), None) => self.download_asset_from_api(&api_url, None)?,
            (_, _, Some(browser_url)) => self.download_public_asset(&browser_url)?,
            _ => {
                return Err(AppError::new(
                    "STORE_NO_ASSET",
                    "Release 中没有可下载的插件资产",
                ))
            }
        };
        Ok((bytes, release))
    }

    /// Inspect (stage + validate) the latest release of a GitHub repo as an installable plugin.
    pub fn inspect_repo(&self, manager: &PluginManager, repo: &str) -> AppResult<StagedPluginInfo> {
        let repo = normalize_repo(repo)?;
        let (bytes, release) = self.download_latest_plugin(&repo)?;
        let info = manager.inspect_store_bytes(&bytes, &repo, &release.tag)?;
        Ok(info)
    }

    pub fn check_updates(
        &self,
        _manager: &PluginManager,
        installed: &[(String, String, Option<String>, Option<String>)],
    ) -> Vec<StoreUpdate> {
        // installed tuples: (plugin_id, repo, current_tag, installed_version)
        let mut updates = Vec::new();
        for (plugin_id, repo, current_tag, _installed_version) in installed {
            match self.latest_release(repo) {
                Ok(release) => {
                    let has_asset = release.asset_url.is_some() || release.asset_api_url.is_some();
                    let update_available =
                        has_asset && current_tag.as_deref() != Some(release.tag.as_str());
                    updates.push(StoreUpdate {
                        repo: repo.clone(),
                        plugin_id: plugin_id.clone(),
                        current_tag: current_tag.clone(),
                        latest_tag: Some(release.tag),
                        update_available,
                        error: None,
                    });
                }
                Err(e) => updates.push(StoreUpdate {
                    repo: repo.clone(),
                    plugin_id: plugin_id.clone(),
                    current_tag: current_tag.clone(),
                    latest_tag: None,
                    update_available: false,
                    error: Some(e.message),
                }),
            }
        }
        updates
    }
}

fn read_limited_asset(mut resp: reqwest::blocking::Response) -> AppResult<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > MAX_ASSET_BYTES {
            return Err(AppError::new(
                "STORE_ASSET_TOO_LARGE",
                "插件发布包超过 40 MB 上限",
            ));
        }
    }
    let mut bytes = Vec::new();
    let mut limited = (&mut resp).take(MAX_ASSET_BYTES + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| AppError::new("STORE_DOWNLOAD", format!("读取插件发布包失败：{e}")))?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(AppError::new(
            "STORE_ASSET_TOO_LARGE",
            "插件发布包超过 40 MB 上限",
        ));
    }
    Ok(bytes)
}

fn asset_download_error(status: StatusCode, used_token: bool) -> AppError {
    let hint = if matches!(
        status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ) {
        if used_token {
            "请确认 Token 未过期，并且对该私有仓库具有 Contents: Read 权限（classic PAT 需 repo scope）。"
        } else {
            "如果这是私有仓库，请先在“插件商店”中配置对该仓库有读取权限的 GitHub Token。"
        }
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        "GitHub 下载触发限流，请稍后重试或配置 GitHub Token。"
    } else {
        ""
    };
    AppError::new(
        "STORE_DOWNLOAD",
        format!("下载插件发布包失败（HTTP {status}）。{hint}"),
    )
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn normalize_repo(input: &str) -> AppResult<String> {
    let s = input.trim().trim_end_matches('/');
    let s = s.strip_prefix("https://github.com/").unwrap_or(s);
    let s = s.strip_prefix("http://github.com/").unwrap_or(s);
    let s = s.strip_prefix("github.com/").unwrap_or(s);
    let mut parts = s.split('/');
    let owner = parts.next().unwrap_or("");
    let repo = parts.next().unwrap_or("");
    let repo = repo.trim_end_matches(".git");
    if owner.is_empty()
        || repo.is_empty()
        || parts.next().is_some()
        || !owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        || !repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(AppError::invalid_input("GitHub 仓库格式应为 owner/repo"));
    }
    Ok(format!("{owner}/{repo}"))
}

pub fn parse_repo_url(input: &str) -> Option<(String, String)> {
    let s = input.trim();
    if !(s.starts_with("https://github.com/") || s.starts_with("http://github.com/")) {
        return None;
    }
    let normalized = normalize_repo(s).ok()?;
    let (owner, repo) = normalized.split_once('/')?;
    Some((owner.to_string(), repo.to_string()))
}

/// Token from the OS credential store (or the env override for development / tests).
pub fn github_token_for_api() -> Option<String> {
    load_github_token()
        .or_else(|| std::env::var("LIVE_RECORDER_GITHUB_TOKEN").ok())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn load_github_token() -> Option<String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).ok()?;
    entry.get_password().ok()
}

fn save_github_token(token: Option<&str>) -> AppResult<()> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|e| AppError::internal(format!("无法访问系统凭据管理器: {e}")))?;
    match token {
        Some(t) => entry
            .set_password(t)
            .map_err(|e| AppError::internal(format!("保存 GitHub Token 失败: {e}"))),
        None => match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::internal(format!("清除 GitHub Token 失败: {e}"))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        #[allow(dead_code)]
        method: String,
        path: String,
        headers: HashMap<String, String>,
    }

    struct MockResponse {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    }

    impl MockResponse {
        fn json(status: u16, body: String) -> Self {
            Self {
                status,
                headers: vec![("Content-Type", "application/json".into())],
                body: body.into_bytes(),
            }
        }

        fn bytes(status: u16, body: &[u8]) -> Self {
            Self {
                status,
                headers: vec![("Content-Type", "application/octet-stream".into())],
                body: body.to_vec(),
            }
        }
    }

    struct MockServer {
        port: u16,
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
    }

    impl MockServer {
        fn start<F>(max_requests: usize, handler: F) -> Self
        where
            F: Fn(u16, &RecordedRequest) -> MockResponse + Send + Sync + 'static,
        {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let handler = Arc::new(handler);
            std::thread::spawn(move || {
                for _ in 0..max_requests {
                    let Ok((stream, _)) = listener.accept() else {
                        break;
                    };
                    let Ok(clone) = stream.try_clone() else {
                        continue;
                    };
                    let mut reader = BufReader::new(clone);
                    let mut request_line = String::new();
                    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut headers = HashMap::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }
                    let request = RecordedRequest {
                        method,
                        path,
                        headers,
                    };
                    recorded.lock().unwrap().push(request.clone());
                    let response = handler(port, &request);
                    let reason = match response.status {
                        200 => "OK",
                        302 => "Found",
                        403 => "Forbidden",
                        404 => "Not Found",
                        _ => "Response",
                    };
                    let mut stream = stream;
                    let mut head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        response.status,
                        reason,
                        response.body.len()
                    );
                    for (k, v) in &response.headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&response.body);
                    let _ = stream.flush();
                }
            });
            Self { port, requests }
        }

        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn requests(&self) -> Vec<RecordedRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[test]
    fn downloads_private_repo_asset_with_token_and_strips_auth_on_redirect() {
        let payload = b"PRIVATE-PLUGIN-ZIP".to_vec();
        let payload_for_handler = payload.clone();
        let server = MockServer::start(3, move |port, req| {
            let authorized =
                req.headers.get("authorization").map(String::as_str) == Some("Bearer secret-token");
            match req.path.as_str() {
                "/repos/acme/private-plugin/releases/latest" => {
                    if !authorized {
                        return MockResponse::json(404, r#"{"message":"Not Found"}"#.into());
                    }
                    MockResponse::json(
                        200,
                        json!({
                            "tag_name": "v1.2.0",
                            "assets": [{
                                "name": "live-recorder-plugin.zip",
                                "id": 42,
                                "url": format!("http://127.0.0.1:{port}/repos/acme/private-plugin/releases/assets/42"),
                                "browser_download_url": format!("http://127.0.0.1:{port}/browser.zip"),
                                "size": payload_for_handler.len()
                            }]
                        })
                        .to_string(),
                    )
                }
                "/repos/acme/private-plugin/releases/assets/42" => {
                    let accept = req.headers.get("accept").map(String::as_str);
                    if !authorized || accept != Some("application/octet-stream") {
                        return MockResponse::json(403, r#"{"message":"Forbidden"}"#.into());
                    }
                    MockResponse {
                        status: 302,
                        headers: vec![(
                            "Location",
                            format!("http://127.0.0.1:{port}/signed/asset?token=abc"),
                        )],
                        body: Vec::new(),
                    }
                }
                path if path.starts_with("/signed/asset") => {
                    MockResponse::bytes(200, &payload_for_handler)
                }
                _ => MockResponse::json(404, r#"{"message":"Not Found"}"#.into()),
            }
        });

        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let (bytes, release) = service
            .download_latest_plugin("acme/private-plugin")
            .expect("private download should succeed");
        assert_eq!(bytes, payload);
        assert_eq!(release.tag, "v1.2.0");
        assert!(release.asset_api_url.is_some());

        let reqs = server.requests();
        assert_eq!(
            reqs.len(),
            3,
            "expected release + asset API + signed storage"
        );
        let api_asset = reqs
            .iter()
            .find(|r| r.path.ends_with("/releases/assets/42"))
            .expect("asset API request");
        assert_eq!(
            api_asset.headers.get("authorization").map(String::as_str),
            Some("Bearer secret-token")
        );
        assert_eq!(
            api_asset.headers.get("accept").map(String::as_str),
            Some("application/octet-stream")
        );
        let signed = reqs
            .iter()
            .find(|r| r.path.starts_with("/signed/asset"))
            .expect("signed storage request");
        assert!(
            !signed.headers.contains_key("authorization"),
            "Authorization must never be forwarded to the signed storage URL"
        );
        let browser = reqs.iter().find(|r| r.path == "/browser.zip");
        assert!(
            browser.is_none(),
            "private download must use the API asset endpoint"
        );
    }

    #[test]
    fn private_repo_without_token_returns_actionable_error() {
        let server = MockServer::start(1, |_port, _req| {
            MockResponse::json(404, r#"{"message":"Not Found"}"#.into())
        });
        let service = StoreService::with_api(&server.base_url(), None);
        let err = service
            .download_latest_plugin("acme/private-plugin")
            .unwrap_err();
        assert_eq!(err.code, "GITHUB_NOT_FOUND");
        assert!(err.message.contains("私有仓库"));
        assert!(err.message.contains("GitHub Token"));
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn public_repo_without_token_still_uses_browser_asset_url_without_auth() {
        let server = MockServer::start(2, |port, req| match req.path.as_str() {
            "/repos/acme/public-plugin/releases/latest" => MockResponse::json(
                200,
                json!({
                    "tag_name": "v0.3.0",
                    "assets": [{
                        "name": "live-recorder-plugin.zip",
                        "browser_download_url": format!("http://127.0.0.1:{port}/browser.zip"),
                        "size": 4
                    }]
                })
                .to_string(),
            ),
            "/browser.zip" => MockResponse::bytes(200, b"PUB!"),
            _ => MockResponse::json(404, r#"{"message":"Not Found"}"#.into()),
        });
        let service = StoreService::with_api(&server.base_url(), None);
        let (bytes, release) = service
            .download_latest_plugin("acme/public-plugin")
            .expect("public download should succeed");
        assert_eq!(bytes, b"PUB!");
        assert_eq!(release.tag, "v0.3.0");
        assert!(release.asset_api_url.is_none());
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        let download = reqs.iter().find(|r| r.path == "/browser.zip").unwrap();
        assert!(!download.headers.contains_key("authorization"));
    }

    #[test]
    fn direct_private_repo_lookup_uses_token_and_marks_private() {
        let server = MockServer::start(1, |_port, req| {
            let authorized =
                req.headers.get("authorization").map(String::as_str) == Some("Bearer secret-token");
            if !authorized {
                return MockResponse::json(404, r#"{"message":"Not Found"}"#.into());
            }
            MockResponse::json(
                200,
                json!({
                    "full_name": "acme/private-plugin",
                    "name": "private-plugin",
                    "private": true,
                    "description": "Internal plugin",
                    "stargazers_count": 0,
                    "owner": { "login": "acme" }
                })
                .to_string(),
            )
        });
        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let result = service
            .search("https://github.com/acme/private-plugin", 1)
            .expect("private repo lookup");
        assert_eq!(result.items.len(), 1);
        assert!(result.items[0].is_private);
        assert_eq!(result.items[0].repo, "acme/private-plugin");
        assert_eq!(
            server.requests()[0]
                .headers
                .get("authorization")
                .map(String::as_str),
            Some("Bearer secret-token")
        );
    }

    #[test]
    fn normalizes_repo_inputs() {
        assert_eq!(normalize_repo("owner/repo").unwrap(), "owner/repo");
        assert_eq!(
            normalize_repo("https://github.com/owner/repo/").unwrap(),
            "owner/repo"
        );
        assert_eq!(
            normalize_repo("https://github.com/owner/repo.git").unwrap(),
            "owner/repo"
        );
        assert!(normalize_repo("not a repo").is_err());
        assert!(normalize_repo("owner/repo/extra").is_err());
        assert!(parse_repo_url("https://github.com/foo/bar").is_some());
        assert!(parse_repo_url("foo/bar").is_none());
    }

    #[test]
    fn urlencodes_query() {
        assert_eq!(
            urlencode("topic:live-recorder-plugin \"中文\""),
            "topic%3Alive-recorder-plugin%20%22%E4%B8%AD%E6%96%87%22"
        );
    }
}
