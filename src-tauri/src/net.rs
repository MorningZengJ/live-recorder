use crate::error::{AppError, AppResult};
use parking_lot::RwLock;
use reqwest::blocking::ClientBuilder as BlockingClientBuilder;
use reqwest::{ClientBuilder as AsyncClientBuilder, NoProxy, Proxy};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub mod credentials;
pub mod ffmpeg;
pub mod probe;
pub mod system;

pub use credentials::{KeyringStore, MemoryStore, SecretStore};
pub use ffmpeg::FfmpegProxyPlan;
pub use probe::ProxyTestResult;

/// Loopback hosts that must never be sent through a proxy. The media server
/// (thumbnails, HLS rewrite playlists) is always bound to loopback.
pub const LOOPBACK_NO_PROXY: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// Only valid for per-service overrides: use the default proxy profile.
    #[default]
    Inherit,
    /// Follow the operating system / environment proxy configuration.
    System,
    /// Never use a proxy.
    Direct,
    /// Use the explicitly configured HTTP(S) proxy.
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScope {
    Default,
    Recording,
    Store,
    Updates,
}

impl ProxyScope {
    pub const ALL: [ProxyScope; 4] = [
        ProxyScope::Default,
        ProxyScope::Recording,
        ProxyScope::Store,
        ProxyScope::Updates,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ProxyScope::Default => "default",
            ProxyScope::Recording => "recording",
            ProxyScope::Store => "store",
            ProxyScope::Updates => "updates",
        }
    }
}

/// Persisted and IPC representation of one proxy configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxyProfile {
    pub mode: ProxyMode,
    /// Custom proxy address, e.g. `http://127.0.0.1:7897`. Never contains credentials.
    pub url: String,
    pub username: String,
    /// Comma-separated extra bypass entries (hosts, domains, IPs or CIDRs).
    pub no_proxy: String,
    /// Transient input only: `None` keeps the stored password, `Some("")` clears it,
    /// `Some(value)` replaces it. Never serialized to disk or IPC responses.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
    /// Whether a password is currently stored in the credential store.
    pub has_password: bool,
}

impl Default for ProxyProfile {
    fn default() -> Self {
        Self {
            mode: ProxyMode::Inherit,
            url: String::new(),
            username: String::new(),
            no_proxy: String::new(),
            password: None,
            has_password: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProxySettings {
    pub default: ProxyProfile,
    pub recording: ProxyProfile,
    pub store: ProxyProfile,
    pub updates: ProxyProfile,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            default: ProxyProfile {
                mode: ProxyMode::System,
                ..ProxyProfile::default()
            },
            recording: ProxyProfile::default(),
            store: ProxyProfile::default(),
            updates: ProxyProfile::default(),
        }
    }
}

impl ProxyProfile {
    /// Resolve this single profile into a runtime config. Used by the settings
    /// "test connection" action, which probes a draft profile without saving it.
    pub fn resolve(&self, scope: ProxyScope, secrets: &dyn SecretStore) -> AppResult<ProxyConfig> {
        ProxySettings::resolve_profile(scope, self, secrets)
    }
}

impl ProxySettings {
    pub fn profile(&self, scope: ProxyScope) -> &ProxyProfile {
        match scope {
            ProxyScope::Default => &self.default,
            ProxyScope::Recording => &self.recording,
            ProxyScope::Store => &self.store,
            ProxyScope::Updates => &self.updates,
        }
    }

    pub fn profile_mut(&mut self, scope: ProxyScope) -> &mut ProxyProfile {
        match scope {
            ProxyScope::Default => &mut self.default,
            ProxyScope::Recording => &mut self.recording,
            ProxyScope::Store => &mut self.store,
            ProxyScope::Updates => &mut self.updates,
        }
    }

    /// Normalize and validate every profile. Inactive profiles keep their draft values
    /// so switching modes back and forth in the UI does not lose the typed URL.
    pub fn validate_and_normalize(&mut self) -> AppResult<()> {
        if self.default.mode == ProxyMode::Inherit {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_default_mode_required").to_string(),
            ));
        }
        for scope in ProxyScope::ALL {
            let profile = self.profile_mut(scope);
            profile.username = profile.username.trim().to_string();
            if profile.mode == ProxyMode::Custom {
                let parsed = ProxyUrl::parse(&profile.url)?;
                profile.url = parsed.as_str();
                let password_set = match &profile.password {
                    Some(value) => !value.is_empty(),
                    None => profile.has_password,
                };
                if password_set && profile.username.is_empty() {
                    return Err(AppError::invalid_input(
                        t!("settings_validation.proxy_username_required").to_string(),
                    ));
                }
                let no_proxy = parse_no_proxy(&profile.no_proxy)?;
                profile.no_proxy = no_proxy.join(", ");
            } else {
                profile.url = profile.url.trim().trim_end_matches('/').to_string();
            }
        }
        Ok(())
    }

    /// Recompute `has_password` from the credential store for every scope.
    pub fn refresh_passwords(&mut self, secrets: &dyn SecretStore) {
        for scope in ProxyScope::ALL {
            self.profile_mut(scope).has_password = secrets.get(scope).is_some();
        }
    }

    /// Apply pending transient password updates to the credential store and clear
    /// them from the profiles. Callers should persist the settings afterwards.
    pub fn apply_password_updates(&mut self, secrets: &dyn SecretStore) -> AppResult<()> {
        for scope in ProxyScope::ALL {
            let profile = self.profile_mut(scope);
            if let Some(password) = profile.password.take() {
                if password.is_empty() {
                    secrets.delete(scope)?;
                } else {
                    secrets.set(scope, &password)?;
                }
            }
            profile.has_password = secrets.get(scope).is_some();
        }
        Ok(())
    }

    /// Resolve the effective runtime config for one scope. `Inherit` falls back to `default`.
    pub fn resolve(&self, scope: ProxyScope, secrets: &dyn SecretStore) -> AppResult<ProxyConfig> {
        let (effective_scope, profile) = self.effective_profile(scope);
        Self::resolve_profile(effective_scope, profile, secrets)
    }

    fn effective_profile(&self, scope: ProxyScope) -> (ProxyScope, &ProxyProfile) {
        let profile = self.profile(scope);
        if scope != ProxyScope::Default && profile.mode == ProxyMode::Inherit {
            (ProxyScope::Default, &self.default)
        } else {
            (scope, profile)
        }
    }

    fn resolve_profile(
        scope: ProxyScope,
        profile: &ProxyProfile,
        secrets: &dyn SecretStore,
    ) -> AppResult<ProxyConfig> {
        match profile.mode {
            ProxyMode::Inherit => Err(AppError::invalid_input(
                t!("settings_validation.proxy_default_mode_required").to_string(),
            )),
            ProxyMode::System => Ok(ProxyConfig::System),
            ProxyMode::Direct => Ok(ProxyConfig::Direct),
            ProxyMode::Custom => {
                let password = match &profile.password {
                    Some(value) => {
                        if value.is_empty() {
                            None
                        } else {
                            Some(value.clone())
                        }
                    }
                    None => secrets.get(scope),
                };
                Ok(ProxyConfig::Custom(CustomProxy::from_profile(
                    profile, password,
                )?))
            }
        }
    }
}

/// Validated, normalized HTTP(S) proxy URL without credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyUrl {
    url: url::Url,
}

impl ProxyUrl {
    pub fn parse(raw: &str) -> AppResult<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_url_required").to_string(),
            ));
        }
        let parsed = url::Url::parse(trimmed).map_err(|_| {
            AppError::invalid_input(t!("settings_validation.proxy_url_invalid").to_string())
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_url_invalid").to_string(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_credentials_in_url").to_string(),
            ));
        }
        if parsed.query().is_some()
            || parsed.fragment().is_some()
            || !matches!(parsed.path(), "" | "/")
        {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_url_invalid").to_string(),
            ));
        }
        Ok(Self { url: parsed })
    }

    pub fn as_url(&self) -> &url::Url {
        &self.url
    }

    /// Canonical string without a trailing slash on the root path.
    pub fn as_str(&self) -> String {
        self.url.as_str().trim_end_matches('/').to_string()
    }
}

impl std::fmt::Display for ProxyUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProxy {
    pub url: ProxyUrl,
    pub username: Option<String>,
    pub password: Option<String>,
    pub no_proxy: Vec<String>,
}

impl CustomProxy {
    pub fn from_profile(profile: &ProxyProfile, password: Option<String>) -> AppResult<Self> {
        let url = ProxyUrl::parse(&profile.url)?;
        let username = profile.username.trim().to_string();
        let password = password.filter(|value| !value.is_empty());
        if password.is_some() && username.is_empty() {
            return Err(AppError::invalid_input(
                t!("settings_validation.proxy_username_required").to_string(),
            ));
        }
        let no_proxy = parse_no_proxy(&profile.no_proxy)?;
        Ok(Self {
            url,
            username: if username.is_empty() {
                None
            } else {
                Some(username)
            },
            password,
            no_proxy,
        })
    }

    /// Bypass list for reqwest/ffmpeg: always includes loopback, then user entries.
    pub fn no_proxy_string(&self) -> String {
        let mut entries: Vec<String> = LOOPBACK_NO_PROXY
            .iter()
            .map(|entry| entry.to_string())
            .collect();
        for entry in &self.no_proxy {
            if !entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(entry))
            {
                entries.push(entry.clone());
            }
        }
        entries.join(",")
    }

    /// Proxy URL with credentials embedded (percent-encoded) for consumers that only
    /// accept a URL: ffmpeg `-http_proxy` and the Tauri updater builder.
    pub fn url_with_credentials(&self) -> url::Url {
        let mut url = self.url.as_url().clone();
        if let Some(username) = &self.username {
            let _ = url.set_username(username);
            let _ = url.set_password(Some(self.password.as_deref().unwrap_or("")));
        }
        url
    }

    pub fn redacted(&self) -> String {
        match (&self.username, &self.password) {
            (Some(username), Some(_)) => {
                format!("{} (user: {}, password: ***)", self.url.as_str(), username)
            }
            (Some(username), None) => format!("{} (user: {})", self.url.as_str(), username),
            _ => self.url.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyConfig {
    System,
    Direct,
    Custom(CustomProxy),
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdaterPlan {
    /// Leave the updater builder untouched so reqwest uses its system proxy handling.
    Default,
    /// Disable every proxy (including environment/system proxies).
    Disabled,
    /// Route update requests through the given proxy URL (credentials embedded).
    Proxy(url::Url),
}

impl ProxyConfig {
    fn reqwest_proxy(&self) -> AppResult<Option<Proxy>> {
        match self {
            ProxyConfig::System | ProxyConfig::Direct => Ok(None),
            ProxyConfig::Custom(custom) => {
                let mut proxy = Proxy::all(custom.url.as_str()).map_err(|error| {
                    AppError::invalid_input(
                        t!(
                            "settings_validation.proxy_url_invalid_detail",
                            error = error.to_string()
                        )
                        .to_string(),
                    )
                })?;
                if let Some(username) = &custom.username {
                    proxy = proxy.basic_auth(username, custom.password.as_deref().unwrap_or(""));
                }
                proxy = proxy.no_proxy(NoProxy::from_string(&custom.no_proxy_string()));
                Ok(Some(proxy))
            }
        }
    }

    pub fn apply_blocking(
        &self,
        builder: BlockingClientBuilder,
    ) -> AppResult<BlockingClientBuilder> {
        match self {
            ProxyConfig::System => Ok(builder),
            ProxyConfig::Direct => Ok(builder.no_proxy()),
            ProxyConfig::Custom(_) => Ok(builder.proxy(
                self.reqwest_proxy()?
                    .expect("custom proxy always yields a reqwest proxy"),
            )),
        }
    }

    pub fn apply_async(&self, builder: AsyncClientBuilder) -> AppResult<AsyncClientBuilder> {
        match self {
            ProxyConfig::System => Ok(builder),
            ProxyConfig::Direct => Ok(builder.no_proxy()),
            ProxyConfig::Custom(_) => Ok(builder.proxy(
                self.reqwest_proxy()?
                    .expect("custom proxy always yields a reqwest proxy"),
            )),
        }
    }

    pub fn updater_plan(&self) -> AppResult<UpdaterPlan> {
        match self {
            ProxyConfig::System => Ok(UpdaterPlan::Default),
            ProxyConfig::Direct => Ok(UpdaterPlan::Disabled),
            ProxyConfig::Custom(custom) => Ok(UpdaterPlan::Proxy(custom.url_with_credentials())),
        }
    }

    pub fn redacted(&self) -> String {
        match self {
            ProxyConfig::System => "system".to_string(),
            ProxyConfig::Direct => "direct".to_string(),
            ProxyConfig::Custom(custom) => custom.redacted(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedProxySet {
    pub default: ProxyConfig,
    pub recording: ProxyConfig,
    pub store: ProxyConfig,
    pub updates: ProxyConfig,
}

impl ResolvedProxySet {
    pub fn from_settings(settings: &ProxySettings, secrets: &dyn SecretStore) -> AppResult<Self> {
        Ok(Self {
            default: settings.resolve(ProxyScope::Default, secrets)?,
            recording: settings.resolve(ProxyScope::Recording, secrets)?,
            store: settings.resolve(ProxyScope::Store, secrets)?,
            updates: settings.resolve(ProxyScope::Updates, secrets)?,
        })
    }

    pub fn all(config: ProxyConfig) -> Self {
        Self {
            default: config.clone(),
            recording: config.clone(),
            store: config.clone(),
            updates: config,
        }
    }

    pub fn for_scope(&self, scope: ProxyScope) -> ProxyConfig {
        match scope {
            ProxyScope::Default => self.default.clone(),
            ProxyScope::Recording => self.recording.clone(),
            ProxyScope::Store => self.store.clone(),
            ProxyScope::Updates => self.updates.clone(),
        }
    }
}

/// Shared, injectable proxy state. Services hold a clone and read the current
/// configuration when they build a client or start a recording run.
#[derive(Clone)]
pub struct NetworkConfig {
    inner: Arc<RwLock<ResolvedProxySet>>,
}

impl NetworkConfig {
    pub fn new(set: ResolvedProxySet) -> Self {
        Self {
            inner: Arc::new(RwLock::new(set)),
        }
    }

    pub fn direct() -> Self {
        Self::new(ResolvedProxySet::all(ProxyConfig::Direct))
    }

    pub fn fixed(config: ProxyConfig) -> Self {
        Self::new(ResolvedProxySet::all(config))
    }

    pub fn for_scope(&self, scope: ProxyScope) -> ProxyConfig {
        self.inner.read().for_scope(scope)
    }

    pub fn set(&self, set: ResolvedProxySet) {
        *self.inner.write() = set;
    }

    pub fn apply_blocking(
        &self,
        scope: ProxyScope,
        builder: BlockingClientBuilder,
    ) -> AppResult<BlockingClientBuilder> {
        self.for_scope(scope).apply_blocking(builder)
    }

    pub fn apply_async(
        &self,
        scope: ProxyScope,
        builder: AsyncClientBuilder,
    ) -> AppResult<AsyncClientBuilder> {
        self.for_scope(scope).apply_async(builder)
    }
}

/// Parse a comma-separated bypass list: trim entries, drop empty ones, reject
/// entries containing whitespace and de-duplicate case-insensitively.
pub fn parse_no_proxy(raw: &str) -> AppResult<Vec<String>> {
    let mut entries: Vec<String> = Vec::new();
    for item in raw.split(',') {
        let entry = item.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.chars().any(char::is_whitespace) {
            return Err(AppError::invalid_input(
                t!(
                    "settings_validation.proxy_no_proxy_invalid",
                    entry = entry.to_string()
                )
                .to_string(),
            ));
        }
        if !entries
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(entry))
        {
            entries.push(entry.to_string());
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom_profile(url: &str) -> ProxyProfile {
        ProxyProfile {
            mode: ProxyMode::Custom,
            url: url.to_string(),
            ..ProxyProfile::default()
        }
    }

    #[test]
    fn proxy_url_normalizes_and_validates() {
        let url = ProxyUrl::parse("  http://127.0.0.1:7897/ ").unwrap();
        assert_eq!(url.as_str(), "http://127.0.0.1:7897");
        let https = ProxyUrl::parse("https://proxy.example:8443").unwrap();
        assert_eq!(https.as_str(), "https://proxy.example:8443");

        for bad in [
            "",
            "127.0.0.1:7897",
            "socks5://127.0.0.1:1080",
            "http://",
            "http://host:notaport",
            "http://host/path",
            "http://host/?query=1",
            "http://host/#frag",
            "http://user:pass@host:7897",
        ] {
            assert!(ProxyUrl::parse(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn proxy_settings_validate_default_and_custom_profiles() {
        let mut settings = ProxySettings::default();
        settings.validate_and_normalize().unwrap();

        settings.default.mode = ProxyMode::Inherit;
        assert!(settings.validate_and_normalize().is_err());

        let mut settings = ProxySettings::default();
        settings.default = custom_profile("http://127.0.0.1:7897/");
        settings.recording.mode = ProxyMode::Inherit;
        settings.validate_and_normalize().unwrap();
        assert_eq!(settings.default.url, "http://127.0.0.1:7897");
        assert_eq!(settings.recording.mode, ProxyMode::Inherit);

        // Password requires a username.
        let mut settings = ProxySettings::default();
        settings.default = ProxyProfile {
            password: Some("secret".into()),
            ..custom_profile("http://127.0.0.1:7897")
        };
        assert!(settings.validate_and_normalize().is_err());
        settings.default.username = "user".into();
        settings.validate_and_normalize().unwrap();
    }

    #[test]
    fn no_proxy_list_is_normalized_and_deduplicated() {
        assert_eq!(
            parse_no_proxy(" example.com, , .foo.test ,example.com ").unwrap(),
            vec!["example.com".to_string(), ".foo.test".to_string()]
        );
        assert!(parse_no_proxy("bad entry").is_err());
    }

    #[test]
    fn scope_inherit_resolves_to_default() {
        let secrets = MemoryStore::default();
        let settings = ProxySettings {
            default: ProxyProfile {
                mode: ProxyMode::Direct,
                ..ProxyProfile::default()
            },
            ..ProxySettings::default()
        };
        assert_eq!(
            settings.resolve(ProxyScope::Recording, &secrets).unwrap(),
            ProxyConfig::Direct
        );
        assert_eq!(
            settings.resolve(ProxyScope::Store, &secrets).unwrap(),
            ProxyConfig::Direct
        );
    }

    #[test]
    fn passwords_are_not_serialized_and_come_from_the_secret_store() {
        let secrets = MemoryStore::default();
        let mut settings = ProxySettings::default();
        settings.default = ProxyProfile {
            username: "user".into(),
            password: Some("s3cret".into()),
            ..custom_profile("http://127.0.0.1:7897")
        };
        settings.validate_and_normalize().unwrap();
        let json = serde_json::to_value(&settings).unwrap();
        assert!(json["default"].get("password").is_none());
        assert!(json["default"].get("hasPassword").is_some());

        settings.apply_password_updates(&secrets).unwrap();
        assert!(settings.default.has_password);
        assert!(settings.default.password.is_none());
        assert_eq!(secrets.get(ProxyScope::Default).as_deref(), Some("s3cret"));

        let resolved = settings.resolve(ProxyScope::Default, &secrets).unwrap();
        match resolved {
            ProxyConfig::Custom(custom) => {
                assert_eq!(custom.password.as_deref(), Some("s3cret"));
                assert_eq!(custom.username.as_deref(), Some("user"));
                assert!(custom.redacted().contains("***"));
                assert!(!custom.redacted().contains("s3cret"));
                let url = custom.url_with_credentials();
                assert_eq!(url.username(), "user");
                assert_eq!(url.password(), Some("s3cret"));
            }
            other => panic!("expected custom proxy, got {other:?}"),
        }

        // Some("") clears the stored password.
        settings.default.password = Some(String::new());
        settings.apply_password_updates(&secrets).unwrap();
        assert!(!settings.default.has_password);
        assert!(secrets.get(ProxyScope::Default).is_none());
    }

    #[test]
    fn custom_no_proxy_always_includes_loopback() {
        let profile = ProxyProfile {
            no_proxy: "example.com, 127.0.0.1".into(),
            ..custom_profile("http://127.0.0.1:7897")
        };
        let custom = CustomProxy::from_profile(&profile, None).unwrap();
        assert_eq!(
            custom.no_proxy_string(),
            "localhost,127.0.0.1,::1,example.com"
        );
    }

    #[test]
    fn updater_plan_maps_modes() {
        assert_eq!(
            ProxyConfig::System.updater_plan().unwrap(),
            UpdaterPlan::Default
        );
        assert_eq!(
            ProxyConfig::Direct.updater_plan().unwrap(),
            UpdaterPlan::Disabled
        );
        let profile = ProxyProfile {
            username: "user".into(),
            password: Some("p@ss".into()),
            ..custom_profile("http://127.0.0.1:7897")
        };
        let custom = ProxyConfig::Custom(CustomProxy::from_profile(&profile, Some("p@ss".into())).unwrap());
        match custom.updater_plan().unwrap() {
            UpdaterPlan::Proxy(url) => {
                assert_eq!(url.host_str(), Some("127.0.0.1"));
                assert_eq!(url.port(), Some(7897));
                assert_eq!(url.username(), "user");
                // `Url::password` returns the percent-encoded form.
                assert_eq!(url.password(), Some("p%40ss"));
            }
            other => panic!("expected proxy url, got {other:?}"),
        }
    }
}
