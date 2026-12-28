use crate::error::{AppError, AppResult};
use crate::plugins::manager::PluginManager;
use crate::plugins::models::StagedPluginInfo;
use crate::store::cache::{CacheKey, StoreCache};
use crate::util;
use parking_lot::RwLock;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

pub const PLUGIN_TOPIC: &str = "live-recorder-plugin";
pub const RELEASE_ASSET_NAME: &str = "live-recorder-plugin.zip";
const KEYRING_SERVICE: &str = "live-recorder";
const KEYRING_USER: &str = "github-token";
const MAX_ASSET_BYTES: u64 = 40 * 1024 * 1024;
const SEARCH_PAGE_SIZE: u32 = 20;
const MAX_SEARCH_CANDIDATES: usize = 100;
const GRAPHQL_BATCH_SIZE: usize = 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreListing {
    pub repo: String,
    pub name: String,
    pub owner: String,
    pub description: Option<String>,
    pub stars: u64,
    #[serde(default)]
    pub downloads: Option<u64>,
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
            downloads: None,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSearchResult {
    /// Private repositories accessible to the configured token, pinned above the public list.
    pub private_items: Vec<StoreListing>,
    pub private_total: u64,
    /// Current page of public repositories.
    pub items: Vec<StoreListing>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub total_pages: u32,
    pub has_more: bool,
    /// Whether public/private items are ordered by release asset download count.
    pub downloads_ranked: bool,
    /// True when the candidate pool hit the per-search cap and ordering may omit older matches.
    pub limited: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct GraphqlResponse {
    #[serde(default)]
    data: Option<HashMap<String, Option<GraphqlRepo>>>,
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GraphqlRepo {
    #[serde(default)]
    releases: GraphqlReleases,
}

#[derive(Clone, Debug, Deserialize, Default)]
struct GraphqlReleases {
    #[serde(default)]
    nodes: Vec<GraphqlRelease>,
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GraphqlRelease {
    #[serde(default)]
    release_assets: GraphqlAssets,
}

#[derive(Clone, Debug, Deserialize, Default)]
struct GraphqlAssets {
    #[serde(default)]
    nodes: Vec<GraphqlAsset>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphqlAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    download_count: u64,
}

pub struct StoreService {
    api_base: String,
    token: RwLock<Option<String>>,
    cache: StoreCache,
}

fn build_client() -> AppResult<Client> {
    crate::net::with_proxy(
        Client::builder()
            .user_agent("live-recorder/0.1 (+https://github.com)")
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(30)),
    )
    .build()
    .map_err(|e| AppError::internal(t!("store.client_init_failed", error = e).to_string()))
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
    .map_err(|e| AppError::internal(t!("store.download_client_init_failed", error = e).to_string()))
}

impl StoreService {
    pub fn new(cache_path: PathBuf) -> AppResult<Self> {
        let api_base = std::env::var("LIVE_RECORDER_GITHUB_API")
            .unwrap_or_else(|_| "https://api.github.com".to_string())
            .trim_end_matches('/')
            .to_string();
        let token = github_token_for_api().filter(|t| !t.trim().is_empty());
        let cache = StoreCache::new(Some(cache_path), &auth_scope_for(token.as_deref()));
        Ok(Self {
            api_base,
            token: RwLock::new(token),
            cache,
        })
    }

    #[cfg(test)]
    pub fn with_api(api_base: &str, token: Option<&str>) -> Self {
        let token = token.map(|s| s.to_string());
        let cache = StoreCache::new(None, &auth_scope_for(token.as_deref()));
        Self {
            api_base: api_base.trim_end_matches('/').to_string(),
            token: RwLock::new(token),
            cache,
        }
    }

    pub fn has_token(&self) -> bool {
        self.token.read().is_some()
    }

    /// Non-secret partition key for cached results. Raw tokens never reach the cache file.
    pub fn auth_scope(&self) -> String {
        auth_scope_for(self.token.read().as_deref())
    }

    pub fn set_token(&self, token: Option<&str>) -> AppResult<()> {
        let cleaned = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let changed = self.token.read().as_deref() != cleaned.as_deref();
        save_github_token(cleaned.as_deref())?;
        if changed {
            // Hold the token lock across the clear so concurrent calls observe either the old
            // token with its old cache, or the new token with an empty cache.
            let mut current = self.token.write();
            *current = cleaned;
            self.cache.clear();
        }
        Ok(())
    }

    pub fn cached_search(&self, query: &str, page: u32) -> Option<StoreSearchResult> {
        let key = CacheKey::new(&self.auth_scope(), query, page);
        self.cache.cached(&key)
    }

    /// Returns cached store data when allowed, otherwise refreshes it through GitHub.
    /// `force` bypasses the per-key refresh throttle (still joining an in-flight refresh).
    pub fn search_with_cache(
        &self,
        query: &str,
        page: u32,
        force: bool,
    ) -> AppResult<StoreSearchResult> {
        let key = CacheKey::new(&self.auth_scope(), query, page);
        let search_query = key.query.clone();
        let search_page = key.page;
        self.cache.get_or_refresh(&key, force, util::now_ms(), || {
            self.search(&search_query, search_page)
        })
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
        let resp = req.send().map_err(|e| {
            AppError::new(
                "GITHUB_NETWORK",
                t!("store.network_failed", error = e).to_string(),
            )
        })?;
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
            .unwrap_or_else(|| t!("store.status_fallback", status = status).to_string());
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
            let message = if reset_hint.is_empty() {
                t!("store.rate_limited", msg = msg)
            } else {
                t!("store.rate_limited_reset", time = reset_hint, msg = msg)
            };
            return Err(AppError::new("GITHUB_RATE_LIMIT", message.to_string()));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(AppError::new(
                "GITHUB_AUTH",
                t!("store.token_invalid", msg = msg).to_string(),
            ));
        }
        if status == StatusCode::FORBIDDEN {
            return Err(AppError::new(
                "GITHUB_FORBIDDEN",
                t!("store.forbidden", msg = msg).to_string(),
            ));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(AppError::new(
                "GITHUB_NOT_FOUND",
                t!("store.not_found").to_string(),
            ));
        }
        Err(AppError::new(
            "GITHUB_API",
            t!("store.api_request_failed", status = status, msg = msg).to_string(),
        ))
    }

    fn search_repos(&self, visibility: &str, keyword: &str) -> AppResult<ApiSearch> {
        let mut terms = vec![format!("topic:{PLUGIN_TOPIC}"), format!("is:{visibility}")];
        if !keyword.is_empty() {
            terms.push(format!("\"{keyword}\" in:name,description,readme"));
        }
        let url = format!(
            "{}/search/repositories?q={}&sort=stars&order=desc&per_page={MAX_SEARCH_CANDIDATES}&page=1",
            self.api_base,
            urlencode(&terms.join(" ")),
        );
        let resp = self.api_get(&url)?;
        resp.json().map_err(|e| {
            AppError::new(
                "GITHUB_API",
                t!("store.search_parse_failed", error = e).to_string(),
            )
        })
    }

    fn graphql_download_counts(
        &self,
        repos: &[String],
        token: &str,
    ) -> Option<HashMap<String, u64>> {
        if repos.is_empty() {
            return Some(HashMap::new());
        }
        let mut fields = String::new();
        for (idx, repo) in repos.iter().enumerate() {
            let (owner, name) = repo.split_once('/')?;
            fields.push_str(&format!(
                " r{idx}: repository(owner: \"{}\", name: \"{}\") {{ releases(first: 100) {{ nodes {{ releaseAssets(first: 10, name: \"{}\") {{ nodes {{ name downloadCount }} }} }} }} }}",
                graphql_escape(owner),
                graphql_escape(name),
                RELEASE_ASSET_NAME,
            ));
        }
        let query = format!("query {{ {fields} }}");
        let client = build_client().ok()?;
        let resp = client
            .post(format!("{}/graphql", self.api_base))
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .json(&serde_json::json!({ "query": query }))
            .send()
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed: GraphqlResponse = resp.json().ok()?;
        let data = parsed.data?;
        let mut counts = HashMap::with_capacity(repos.len());
        for (idx, repo) in repos.iter().enumerate() {
            let mut total = 0u64;
            if let Some(Some(repo_data)) = data.get(&format!("r{idx}")) {
                for release in &repo_data.releases.nodes {
                    for asset in &release.release_assets.nodes {
                        if asset.name == RELEASE_ASSET_NAME {
                            total = total.saturating_add(asset.download_count);
                        }
                    }
                }
            }
            counts.insert(repo.clone(), total);
        }
        Some(counts)
    }

    fn fetch_download_counts(&self, repos: &[String], token: &str) -> Option<HashMap<String, u64>> {
        let mut counts = HashMap::with_capacity(repos.len());
        for chunk in repos.chunks(GRAPHQL_BATCH_SIZE) {
            let batch = self.graphql_download_counts(chunk, token)?;
            counts.extend(batch);
        }
        Some(counts)
    }

    pub fn search(&self, query: &str, page: u32) -> AppResult<StoreSearchResult> {
        let q = query.trim();
        // Accept a direct repository URL or owner/repo identifier.
        if let Some((owner, repo)) = parse_repo_url(q) {
            let listing = self.repo_listing(&format!("{owner}/{repo}"))?;
            let is_private = listing.is_private;
            return Ok(StoreSearchResult {
                private_items: if is_private {
                    vec![listing.clone()]
                } else {
                    Vec::new()
                },
                private_total: u64::from(is_private),
                items: if is_private {
                    Vec::new()
                } else {
                    vec![listing]
                },
                total: u64::from(!is_private),
                page: 1,
                page_size: SEARCH_PAGE_SIZE,
                total_pages: u32::from(!is_private),
                has_more: false,
                downloads_ranked: false,
                limited: false,
            });
        }

        let keyword: String = q
            .chars()
            .filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r'))
            .collect();
        let keyword = keyword.trim();
        let token = self.token.read().clone();

        let public_raw = self.search_repos("public", keyword)?;
        let public_raw_total = public_raw.total_count;
        let mut public_all: Vec<StoreListing> = public_raw
            .items
            .into_iter()
            .filter(|r| !r.archived && !r.fork)
            .map(ApiRepo::into_listing)
            .collect();
        public_all.truncate(MAX_SEARCH_CANDIDATES);

        let (mut private_all, private_raw_total) = if token.is_some() {
            let private_raw = self.search_repos("private", keyword)?;
            let raw_total = private_raw.total_count;
            let mut all: Vec<StoreListing> = private_raw
                .items
                .into_iter()
                .filter(|r| !r.archived && !r.fork)
                .map(ApiRepo::into_listing)
                .collect();
            all.truncate(MAX_SEARCH_CANDIDATES);
            (all, raw_total)
        } else {
            (Vec::new(), 0)
        };

        let mut downloads_ranked = false;
        if let Some(token) = token.as_deref() {
            let mut repos: Vec<String> = public_all
                .iter()
                .chain(private_all.iter())
                .map(|item| item.repo.clone())
                .collect();
            repos.sort_unstable();
            repos.dedup();
            if repos.is_empty() {
                downloads_ranked = true;
            } else if let Some(counts) = self.fetch_download_counts(&repos, token) {
                for item in public_all.iter_mut().chain(private_all.iter_mut()) {
                    item.downloads = counts.get(&item.repo).copied();
                }
                downloads_ranked = true;
            }
        }

        sort_listings(&mut public_all, downloads_ranked);
        sort_listings(&mut private_all, downloads_ranked);

        let total = public_all.len() as u64;
        let total_pages = total.div_ceil(SEARCH_PAGE_SIZE as u64) as u32;
        let page = page.clamp(1, total_pages.max(1));
        let start = ((page - 1) * SEARCH_PAGE_SIZE) as usize;
        let end = (start + SEARCH_PAGE_SIZE as usize).min(public_all.len());
        let items = if start < public_all.len() {
            public_all[start..end].to_vec()
        } else {
            Vec::new()
        };
        let has_more = page < total_pages;
        let private_total = private_all.len() as u64;
        let limited = public_raw_total > MAX_SEARCH_CANDIDATES as u64
            || private_raw_total > MAX_SEARCH_CANDIDATES as u64;

        Ok(StoreSearchResult {
            private_items: private_all,
            private_total,
            items,
            total,
            page,
            page_size: SEARCH_PAGE_SIZE,
            total_pages,
            has_more,
            downloads_ranked,
            limited,
        })
    }

    pub fn repo_listing(&self, repo: &str) -> AppResult<StoreListing> {
        let repo = normalize_repo(repo)?;
        let resp = self.api_get(&format!("/repos/{repo}"))?;
        let parsed: ApiRepo = resp.json().map_err(|e| {
            AppError::new(
                "GITHUB_API",
                t!("store.repo_parse_failed", error = e).to_string(),
            )
        })?;
        Ok(parsed.into_listing())
    }

    pub fn latest_release(&self, repo: &str) -> AppResult<ReleaseInfo> {
        let repo = normalize_repo(repo)?;
        let resp = match self.api_get(&format!("/repos/{repo}/releases/latest")) {
            Ok(resp) => resp,
            Err(err) if err.code == "GITHUB_NOT_FOUND" => {
                // `/releases/latest` returns 404 both for an inaccessible repository and for a
                // repository that simply has no published release. Distinguish the two so an
                // empty private repository gets an actionable message.
                if self.repo_listing(&repo).is_ok() {
                    return Err(AppError::new(
                        "STORE_NO_RELEASE",
                        t!("store.no_release", repo = repo, asset = RELEASE_ASSET_NAME).to_string(),
                    ));
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        };
        let release: ApiRelease = resp.json().map_err(|e| {
            AppError::new(
                "GITHUB_API",
                t!("store.release_parse_failed", error = e).to_string(),
            )
        })?;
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
        let resp = req.send().map_err(|e| {
            AppError::new(
                "GITHUB_NETWORK",
                t!("store.download_failed", error = e).to_string(),
            )
        })?;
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
                        t!("store.redirect_missing_location").to_string(),
                    )
                })?;
            let base = url::Url::parse(api_url).map_err(|e| {
                AppError::new(
                    "STORE_DOWNLOAD",
                    t!("store.invalid_download_url", error = e).to_string(),
                )
            })?;
            let target = base.join(&location).map_err(|e| {
                AppError::new(
                    "STORE_DOWNLOAD",
                    t!("store.invalid_redirect_url", error = e).to_string(),
                )
            })?;
            if !matches!(target.scheme(), "http" | "https") {
                return Err(AppError::new(
                    "STORE_DOWNLOAD",
                    t!("store.unsupported_redirect_scheme").to_string(),
                ));
            }
            // Signed storage URL: use a separate client with no Authorization header.
            let client = build_client()?;
            let resp = client
                .get(target.as_str())
                .timeout(Duration::from_secs(180))
                .send()
                .map_err(|e| {
                    AppError::new(
                        "GITHUB_NETWORK",
                        t!("store.download_failed", error = e).to_string(),
                    )
                })?;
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
            .map_err(|e| {
                AppError::new(
                    "GITHUB_NETWORK",
                    t!("store.download_failed", error = e).to_string(),
                )
            })?;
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
                t!(
                    "store.no_asset_in_latest_release",
                    tag = release.tag.as_str(),
                    asset = RELEASE_ASSET_NAME
                )
                .to_string(),
            ));
        }
        if release.asset_size > MAX_ASSET_BYTES {
            return Err(AppError::new(
                "STORE_ASSET_TOO_LARGE",
                t!("store.asset_too_large").to_string(),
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
                    t!("store.no_downloadable_asset").to_string(),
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

fn auth_scope_for(token: Option<&str>) -> String {
    match token.map(str::trim).filter(|t| !t.is_empty()) {
        None => "anon".to_string(),
        Some(token) => {
            let mut hasher = Sha256::new();
            hasher.update(b"live-recorder-store-scope:");
            hasher.update(token.as_bytes());
            let digest = hasher.finalize();
            format!("token:{}", hex::encode(&digest[..16]))
        }
    }
}

fn sort_listings(items: &mut [StoreListing], by_downloads: bool) {
    items.sort_by(|a, b| {
        let primary = if by_downloads {
            b.downloads
                .unwrap_or(0)
                .cmp(&a.downloads.unwrap_or(0))
                .then_with(|| b.stars.cmp(&a.stars))
        } else {
            b.stars.cmp(&a.stars)
        };
        primary.then_with(|| {
            a.repo
                .to_ascii_lowercase()
                .cmp(&b.repo.to_ascii_lowercase())
        })
    });
}

fn graphql_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn read_limited_asset(mut resp: reqwest::blocking::Response) -> AppResult<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > MAX_ASSET_BYTES {
            return Err(AppError::new(
                "STORE_ASSET_TOO_LARGE",
                t!("store.asset_too_large").to_string(),
            ));
        }
    }
    let mut bytes = Vec::new();
    let mut limited = (&mut resp).take(MAX_ASSET_BYTES + 1);
    limited.read_to_end(&mut bytes).map_err(|e| {
        AppError::new(
            "STORE_DOWNLOAD",
            t!("store.read_package_failed", error = e).to_string(),
        )
    })?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(AppError::new(
            "STORE_ASSET_TOO_LARGE",
            t!("store.asset_too_large").to_string(),
        ));
    }
    Ok(bytes)
}

fn asset_download_error(status: StatusCode, used_token: bool) -> AppError {
    let message = if matches!(
        status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
    ) {
        if used_token {
            t!(
                "store.download_http_failed_with_hint",
                status = status,
                hint = t!("store.download_auth_hint_token")
            )
        } else {
            t!(
                "store.download_http_failed_with_hint",
                status = status,
                hint = t!("store.download_auth_hint_no_token")
            )
        }
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        t!(
            "store.download_http_failed_with_hint",
            status = status,
            hint = t!("store.download_rate_limit_hint")
        )
    } else {
        t!("store.download_http_failed", status = status)
    };
    AppError::new("STORE_DOWNLOAD", message.to_string())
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
        return Err(AppError::invalid_input(
            t!("store.invalid_repo_format").to_string(),
        ));
    }
    Ok(format!("{owner}/{repo}"))
}

pub fn parse_repo_url(input: &str) -> Option<(String, String)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    const URL_PREFIXES: [&str; 6] = [
        "https://github.com/",
        "http://github.com/",
        "https://www.github.com/",
        "http://www.github.com/",
        "github.com/",
        "www.github.com/",
    ];
    let candidate = if let Some(rest) = URL_PREFIXES
        .iter()
        .find_map(|prefix| s.strip_prefix(prefix))
    {
        rest
    } else if !s.contains("://")
        && !s.chars().any(char::is_whitespace)
        && s.matches('/').count() == 1
    {
        // Also accept a bare `owner/repo` (and `owner/repo.git`) so users can paste a
        // repository identifier without the full URL. Requiring exactly one slash and no
        // whitespace keeps normal search keywords from being mistaken for a repository.
        s
    } else {
        return None;
    };
    let normalized = normalize_repo(candidate).ok()?;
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
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|e| {
        AppError::internal(t!("store.credential_manager_unavailable", error = e).to_string())
    })?;
    match token {
        Some(t) => entry
            .set_password(t)
            .map_err(|e| AppError::internal(t!("store.save_token_failed", error = e).to_string())),
        None => match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::internal(
                t!("store.clear_token_failed", error = e).to_string(),
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        #[allow(dead_code)]
        method: String,
        path: String,
        headers: HashMap<String, String>,
        #[allow(dead_code)]
        body: String,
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
                    let content_length = headers
                        .get("content-length")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    let mut body = vec![0u8; content_length];
                    if content_length > 0 {
                        let _ = reader.read_exact(&mut body);
                    }
                    let request = RecordedRequest {
                        method,
                        path,
                        headers,
                        body: String::from_utf8_lossy(&body).into_owned(),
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

    fn repo_json(full_name: &str, is_private: bool, stars: u64, fork: bool) -> serde_json::Value {
        let (owner, name) = full_name.split_once('/').unwrap();
        json!({
            "full_name": full_name,
            "name": name,
            "private": is_private,
            "fork": fork,
            "description": format!("{name} description"),
            "stargazers_count": stars,
            "topics": [PLUGIN_TOPIC],
            "owner": { "login": owner }
        })
    }

    fn graphql_downloads(repos: &[(u64, u64)]) -> String {
        let mut data = serde_json::Map::new();
        for (idx, (first, second)) in repos.iter().enumerate() {
            data.insert(
                format!("r{idx}"),
                json!({
                    "releases": {
                        "nodes": [
                            {
                                "releaseAssets": {
                                    "nodes": [
                                        { "name": RELEASE_ASSET_NAME, "downloadCount": first },
                                        { "name": "other-asset.zip", "downloadCount": 9999 }
                                    ]
                                }
                            },
                            {
                                "releaseAssets": {
                                    "nodes": [
                                        { "name": RELEASE_ASSET_NAME, "downloadCount": second }
                                    ]
                                }
                            }
                        ]
                    }
                }),
            );
        }
        json!({ "data": serde_json::Value::Object(data) }).to_string()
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
        let server = MockServer::start(2, |_port, _req| {
            MockResponse::json(404, r#"{"message":"Not Found"}"#.into())
        });
        let service = StoreService::with_api(&server.base_url(), None);
        let err = service
            .download_latest_plugin("acme/private-plugin")
            .unwrap_err();
        assert_eq!(err.code, "GITHUB_NOT_FOUND");
        assert!(err.message.contains("private repository"));
        assert!(err.message.contains("GitHub Token"));
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs
            .iter()
            .all(|r| !r.headers.contains_key("authorization")));
    }

    #[test]
    fn accessible_repo_without_release_returns_actionable_error() {
        let server = MockServer::start(2, |_port, req| match req.path.as_str() {
            "/repos/acme/private-plugin/releases/latest" => {
                MockResponse::json(404, r#"{"message":"Not Found"}"#.into())
            }
            "/repos/acme/private-plugin" => MockResponse::json(
                200,
                json!({
                    "full_name": "acme/private-plugin",
                    "name": "private-plugin",
                    "private": true,
                    "owner": { "login": "acme" }
                })
                .to_string(),
            ),
            _ => MockResponse::json(404, r#"{"message":"Not Found"}"#.into()),
        });
        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let err = service
            .download_latest_plugin("acme/private-plugin")
            .unwrap_err();
        assert_eq!(err.code, "STORE_NO_RELEASE");
        assert!(err.message.contains("no published release"));
        assert!(err.message.contains(RELEASE_ASSET_NAME));
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs
            .iter()
            .all(|r| r.headers.get("authorization").map(String::as_str)
                == Some("Bearer secret-token")));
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
        assert!(result.items.is_empty());
        assert_eq!(result.private_items.len(), 1);
        assert!(result.private_items[0].is_private);
        assert_eq!(result.private_items[0].repo, "acme/private-plugin");
        assert_eq!(result.private_total, 1);
        assert_eq!(result.total, 0);
        assert_eq!(result.total_pages, 0);
        assert_eq!(
            server.requests()[0]
                .headers
                .get("authorization")
                .map(String::as_str),
            Some("Bearer secret-token")
        );
    }

    #[test]
    fn authenticated_search_splits_private_and_public_and_ranks_downloads() {
        let server = MockServer::start(3, |_port, req| {
            if req.method == "POST" && req.path == "/graphql" {
                assert_eq!(
                    req.headers.get("authorization").map(String::as_str),
                    Some("Bearer secret-token")
                );
                assert!(req.body.contains("releases(first: 100)"));
                assert!(req.body.contains(RELEASE_ASSET_NAME));
                // Repos are queried in alphabetical order:
                // r0 acme/high-downloads, r1 acme/low-downloads,
                // r2 acme/private-a, r3 acme/private-b.
                return MockResponse::json(
                    200,
                    graphql_downloads(&[(60, 40), (5, 0), (50, 0), (10, 0)]),
                );
            }
            if req.path.contains("is%3Apublic") {
                assert!(req.path.contains("%22demo%22"));
                return MockResponse::json(
                    200,
                    json!({
                        "total_count": 3,
                        "items": [
                            repo_json("acme/low-downloads", false, 50, false),
                            repo_json("acme/high-downloads", false, 10, false),
                            repo_json("acme/forked", false, 999, true)
                        ]
                    })
                    .to_string(),
                );
            }
            if req.path.contains("is%3Aprivate") {
                assert!(req.path.contains("%22demo%22"));
                return MockResponse::json(
                    200,
                    json!({
                        "total_count": 2,
                        "items": [
                            repo_json("acme/private-b", true, 100, false),
                            repo_json("acme/private-a", true, 2, false)
                        ]
                    })
                    .to_string(),
                );
            }
            MockResponse::json(404, r#"{"message":"Not Found"}"#.into())
        });
        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let result = service.search("demo", 1).expect("store search");

        assert!(result.downloads_ranked);
        assert!(!result.limited);
        assert_eq!(result.total, 2);
        assert_eq!(result.total_pages, 1);
        assert_eq!(result.page, 1);
        assert_eq!(result.page_size, 20);
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.items[0].repo, "acme/high-downloads");
        assert_eq!(result.items[0].downloads, Some(100));
        assert_eq!(result.items[1].repo, "acme/low-downloads");
        assert_eq!(result.items[1].downloads, Some(5));

        // Private repos are pinned outside public pagination and sorted by downloads/stars too.
        assert_eq!(result.private_total, 2);
        assert_eq!(result.private_items.len(), 2);
        assert_eq!(result.private_items[0].repo, "acme/private-a");
        assert_eq!(result.private_items[0].downloads, Some(50));
        assert_eq!(result.private_items[1].repo, "acme/private-b");
        assert_eq!(result.private_items[1].downloads, Some(10));

        let reqs = server.requests();
        assert_eq!(reqs.len(), 3);
        assert!(reqs.iter().filter(|r| r.method == "GET").all(|r| r
            .headers
            .get("authorization")
            .map(String::as_str)
            == Some("Bearer secret-token")));
        assert!(reqs.iter().filter(|r| r.method == "GET").any(|r| r
            .path
            .contains("q=topic%3Alive-recorder-plugin%20is%3Apublic")));
        assert!(reqs.iter().filter(|r| r.method == "GET").any(|r| r
            .path
            .contains("q=topic%3Alive-recorder-plugin%20is%3Aprivate")));
    }

    #[test]
    fn search_without_token_sorts_public_by_stars_and_paginates() {
        let items: Vec<serde_json::Value> = (0..25)
            .map(|i| repo_json(&format!("acme/plugin-{i:02}"), false, i, false))
            .collect();
        let server = MockServer::start(2, move |_port, req| {
            assert!(req.path.contains("is%3Apublic"));
            assert!(!req.headers.contains_key("authorization"));
            MockResponse::json(
                200,
                json!({ "total_count": 25, "items": items }).to_string(),
            )
        });
        let service = StoreService::with_api(&server.base_url(), None);

        let first = service.search("", 1).expect("first page");
        assert!(!first.downloads_ranked);
        assert!(first.private_items.is_empty());
        assert_eq!(first.private_total, 0);
        assert_eq!(first.total, 25);
        assert_eq!(first.total_pages, 2);
        assert_eq!(first.page, 1);
        assert_eq!(first.items.len(), 20);
        assert!(first.has_more);
        assert_eq!(first.items[0].repo, "acme/plugin-24");
        assert_eq!(first.items[0].downloads, None);
        assert_eq!(first.items[19].stars, 5);

        let second = service.search("", 2).expect("second page");
        assert_eq!(second.page, 2);
        assert_eq!(second.items.len(), 5);
        assert!(!second.has_more);
        assert_eq!(second.items[0].repo, "acme/plugin-04");
        assert_eq!(second.items[4].stars, 0);

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs
            .iter()
            .all(|r| r.method == "GET" && r.path.contains("sort=stars")));
    }

    #[test]
    fn graphql_failure_falls_back_to_star_sort() {
        let server = MockServer::start(3, |_port, req| {
            if req.method == "POST" && req.path == "/graphql" {
                return MockResponse::json(500, r#"{"message":"boom"}"#.into());
            }
            if req.path.contains("is%3Aprivate") {
                return MockResponse::json(
                    200,
                    json!({
                        "total_count": 1,
                        "items": [repo_json("acme/private-plugin", true, 3, false)]
                    })
                    .to_string(),
                );
            }
            MockResponse::json(
                200,
                json!({
                    "total_count": 2,
                    "items": [
                        repo_json("acme/low", false, 1, false),
                        repo_json("acme/high", false, 99, false)
                    ]
                })
                .to_string(),
            )
        });
        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let result = service.search("", 1).expect("search with graphql failure");

        assert!(!result.downloads_ranked);
        assert!(result.items.iter().all(|item| item.downloads.is_none()));
        assert!(result
            .private_items
            .iter()
            .all(|item| item.downloads.is_none()));
        assert_eq!(result.items[0].repo, "acme/high");
        assert_eq!(result.items[1].repo, "acme/low");
        assert_eq!(result.private_items[0].repo, "acme/private-plugin");
    }

    #[test]
    fn bare_owner_repo_input_does_direct_lookup() {
        let server = MockServer::start(2, |_port, _req| {
            MockResponse::json(
                200,
                json!({
                    "full_name": "acme/private-plugin",
                    "name": "private-plugin",
                    "private": true,
                    "description": "Internal plugin",
                    "topics": [],
                    "owner": { "login": "acme" }
                })
                .to_string(),
            )
        });
        let service = StoreService::with_api(&server.base_url(), Some("secret-token"));
        let bare = service
            .search("acme/private-plugin", 1)
            .expect("bare repo lookup");
        assert!(bare.items.is_empty());
        assert_eq!(bare.private_items.len(), 1);
        assert_eq!(bare.private_items[0].repo, "acme/private-plugin");
        let url = service
            .search("https://www.github.com/acme/private-plugin", 1)
            .expect("www repo URL lookup");
        assert_eq!(url.private_items[0].repo, "acme/private-plugin");
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert!(reqs.iter().all(|r| r.path == "/repos/acme/private-plugin"));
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
        assert!(parse_repo_url("https://www.github.com/foo/bar").is_some());
        assert!(parse_repo_url("github.com/foo/bar").is_some());
        assert!(parse_repo_url("foo/bar").is_some());
        assert!(parse_repo_url("foo/bar.git").is_some());
        assert!(parse_repo_url("foo/bar baz").is_none());
        assert!(parse_repo_url("topic:live-recorder-plugin").is_none());
        assert!(parse_repo_url("live-recorder-plugin").is_none());
    }

    #[test]
    fn search_with_cache_reuses_fresh_result_and_force_refreshes() {
        let server = MockServer::start(2, |_port, req| {
            assert!(req.path.contains("is%3Apublic"));
            MockResponse::json(
                200,
                json!({
                    "total_count": 1,
                    "items": [repo_json("acme/demo", false, 1, false)]
                })
                .to_string(),
            )
        });
        let service = StoreService::with_api(&server.base_url(), None);

        let first = service
            .search_with_cache("demo", 1, false)
            .expect("initial search");
        assert_eq!(first.items[0].repo, "acme/demo");
        assert_eq!(server.requests().len(), 1);

        let cached = service
            .search_with_cache("demo", 1, false)
            .expect("cached search");
        assert_eq!(cached.items[0].repo, "acme/demo");
        assert_eq!(server.requests().len(), 1);

        let forced = service
            .search_with_cache("demo", 1, true)
            .expect("forced refresh");
        assert_eq!(forced.items[0].repo, "acme/demo");
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn auth_scope_keeps_tokens_out_of_cache_keys() {
        assert_eq!(auth_scope_for(None), "anon");
        assert_eq!(auth_scope_for(Some("   ")), "anon");
        let scope = auth_scope_for(Some("secret-token"));
        assert_eq!(scope, auth_scope_for(Some(" secret-token ")));
        assert_ne!(scope, auth_scope_for(Some("other-token")));
        assert_ne!(scope, "secret-token");
        assert!(!scope.contains("secret-token"));
    }

    #[test]
    fn urlencodes_query() {
        assert_eq!(
            urlencode("topic:live-recorder-plugin \"中文\""),
            "topic%3Alive-recorder-plugin%20%22%E4%B8%AD%E6%96%87%22"
        );
    }
}
