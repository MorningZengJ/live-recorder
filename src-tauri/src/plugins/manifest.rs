use crate::error::{AppError, AppResult};
use crate::util;
use globset::{Glob, GlobMatcher};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::Path;

pub const MANIFEST_FILE: &str = "live-recorder-plugin.json";
pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;
pub const SUPPORTED_API_VERSION: u32 = 1;
pub const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ICON_BYTES: usize = 1024 * 1024;
pub const MAX_PACKAGE_FILES: usize = 200;
pub const MAX_PACKAGE_BYTES: u64 = 40 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginPermissions {
    #[serde(default)]
    pub network: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    #[serde(default = "default_schema")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default = "default_api")]
    pub api_version: u32,
    pub entry: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default, rename = "match")]
    pub match_patterns: Vec<String>,
    #[serde(default)]
    pub permissions: PluginPermissions,
}

fn default_schema() -> u32 {
    SUPPORTED_SCHEMA_VERSION
}
fn default_api() -> u32 {
    SUPPORTED_API_VERSION
}

impl PluginManifest {
    pub fn normalized_permissions(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .permissions
            .network
            .iter()
            .map(|h| normalize_host_pattern(h))
            .filter(|h| !h.is_empty())
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!(
                    "plugins.manifest.unsupported_schema_version",
                    version = self.schema_version,
                    supported = SUPPORTED_SCHEMA_VERSION
                )
                .to_string(),
            ));
        }
        if self.api_version != SUPPORTED_API_VERSION {
            return Err(AppError::new(
                "PLUGIN_API",
                t!(
                    "plugins.manifest.incompatible_api_version",
                    version = self.api_version,
                    supported = SUPPORTED_API_VERSION
                )
                .to_string(),
            ));
        }
        validate_plugin_id(&self.id)?;
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.name_invalid").to_string(),
            ));
        }
        semver::Version::parse(&self.version).map_err(|_| {
            AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.invalid_version", version = self.version).to_string(),
            )
        })?;
        validate_relative_file(&self.entry, &t!("plugins.manifest.label_entry"))?;
        if !self.entry.ends_with(".js") && !self.entry.ends_with(".mjs") {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.entry_must_be_js").to_string(),
            ));
        }
        if let Some(icon) = &self.icon {
            validate_relative_file(icon, &t!("plugins.manifest.label_icon"))?;
        }
        if self.match_patterns.is_empty() {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.match_pattern_required").to_string(),
            ));
        }
        for pattern in &self.match_patterns {
            Glob::new(pattern).map_err(|e| {
                AppError::new(
                    "PLUGIN_MANIFEST",
                    t!(
                        "plugins.manifest.invalid_match_pattern",
                        pattern = pattern,
                        error = e
                    )
                    .to_string(),
                )
            })?;
        }
        if !self.match_patterns.iter().any(|p| !p.trim().is_empty()) {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.match_pattern_empty").to_string(),
            ));
        }
        for host in &self.permissions.network {
            validate_host_pattern(host)?;
        }
        if let Some(homepage) = &self.homepage {
            if !homepage.is_empty()
                && !homepage.starts_with("https://")
                && !homepage.starts_with("http://")
            {
                return Err(AppError::new(
                    "PLUGIN_MANIFEST",
                    t!("plugins.manifest.invalid_homepage").to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn url_matches(&self, url: &str) -> bool {
        let lower = url.to_lowercase();
        self.match_patterns.iter().any(|pattern| {
            Glob::new(pattern)
                .map(|g| g.compile_matcher().is_match(&lower))
                .unwrap_or(false)
        })
    }
}

pub fn validate_plugin_id(id: &str) -> AppResult<()> {
    if id.is_empty() || id.len() > 80 || !id.contains('.') {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.invalid_id_format").to_string(),
        ));
    }
    for segment in id.split('.') {
        if segment.is_empty() || segment.len() > 32 {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.invalid_id_segment_length").to_string(),
            ));
        }
        if !segment
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.invalid_id_chars").to_string(),
            ));
        }
        if segment.starts_with('-') || segment.ends_with('-') {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.invalid_id_segment_hyphen").to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_relative_file(value: &str, label: &str) -> AppResult<()> {
    if value.trim().is_empty() {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.path_empty", label = label).to_string(),
        ));
    }
    if value.contains('\\') {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.path_use_forward_slashes", label = label).to_string(),
        ));
    }
    if util::safe_join(Path::new("plugin-root"), value).is_none() {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.path_invalid", label = label).to_string(),
        ));
    }
    Ok(())
}

pub fn normalize_host_pattern(input: &str) -> String {
    input.trim().trim_end_matches('.').to_lowercase()
}

pub fn validate_host_pattern(input: &str) -> AppResult<()> {
    let host = normalize_host_pattern(input);
    if host.is_empty() {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_empty").to_string(),
        ));
    }
    if host.contains('/')
        || host.contains('@')
        || host.contains(' ')
        || host.contains(':') && host != "::1"
    {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_invalid", host = input).to_string(),
        ));
    }
    if host == "localhost" || host == "127.0.0.1" || host == "::1" {
        return Ok(());
    }
    if let Err(_ip) = host.parse::<IpAddr>() {
        // Not an IP literal; continue with DNS validation.
    } else {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_ip_not_allowed", host = input).to_string(),
        ));
    }
    if let Some(suffix) = host.strip_prefix("*.") {
        if suffix.is_empty() || suffix.starts_with('.') || suffix.contains('*') {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.wildcard_invalid", host = input).to_string(),
            ));
        }
        let labels: Vec<&str> = suffix.split('.').collect();
        if labels.len() < 2 {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.wildcard_too_broad", host = input).to_string(),
            ));
        }
        for label in labels {
            validate_dns_label(label, input)?;
        }
        return Ok(());
    }
    if host.contains('*') {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.wildcard_position", host = input).to_string(),
        ));
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_not_fully_qualified", host = input).to_string(),
        ));
    }
    for label in labels {
        validate_dns_label(label, input)?;
    }
    Ok(())
}

fn validate_dns_label(label: &str, original: &str) -> AppResult<()> {
    if label.is_empty() || label.len() > 63 {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_label_length", host = original).to_string(),
        ));
    }
    if label.starts_with('-') || label.ends_with('-') {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_label_hyphen", host = original).to_string(),
        ));
    }
    if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.host_label_chars", host = original).to_string(),
        ));
    }
    Ok(())
}

/// Does `host` match one of the approved host patterns?
/// `*.example.com` matches subdomains only, not the apex domain.
pub fn host_matches(patterns: &[String], host: &str) -> bool {
    let host = normalize_host_pattern(host);
    patterns.iter().any(|raw| {
        let pattern = normalize_host_pattern(raw);
        if let Some(suffix) = pattern.strip_prefix("*.") {
            host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}"))
        } else {
            host == pattern
        }
    })
}

/// Check an outbound media URL against protocol rules and host allowlist.
pub fn validate_stream_url(url: &str, approved_network: &[String]) -> AppResult<url::Url> {
    let parsed = url::Url::parse(url).map_err(|e| {
        AppError::invalid_input(t!("plugins.manifest.invalid_stream_url", error = e).to_string())
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::invalid_input(
            t!("plugins.manifest.stream_url_scheme").to_string(),
        ));
    }
    let host = parsed.host_str().ok_or_else(|| {
        AppError::invalid_input(t!("plugins.manifest.stream_url_missing_host").to_string())
    })?;
    if !host_matches(approved_network, host) {
        return Err(AppError::new(
            "PLUGIN_PERMISSION",
            t!("plugins.manifest.stream_host_not_approved", host = host).to_string(),
        ));
    }
    Ok(parsed)
}

pub fn icon_to_data_url(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_ICON_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    icon_bytes_to_data_url(&bytes, path)
}

/// Encode already-fetched icon bytes as a data URL. The MIME type is derived from
/// `path`'s extension; unsupported extensions and oversized payloads return `None`.
pub fn icon_bytes_to_data_url(bytes: &[u8], path: &Path) -> Option<String> {
    if bytes.len() > MAX_ICON_BYTES {
        return None;
    }
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        _ => return None,
    };
    use base64::Engine;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

pub fn validate_manifest_file(root: &Path) -> AppResult<PluginManifest> {
    let manifest_path = root.join(MANIFEST_FILE);
    let raw = std::fs::read_to_string(&manifest_path).map_err(|_| {
        AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.missing_manifest", file = MANIFEST_FILE).to_string(),
        )
    })?;
    let manifest: PluginManifest = serde_json::from_str(&raw).map_err(|e| {
        AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.invalid_json", error = e).to_string(),
        )
    })?;
    manifest.validate()?;
    let entry_path = util::safe_join(root, &manifest.entry).ok_or_else(|| {
        AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.invalid_entry_path").to_string(),
        )
    })?;
    let entry_meta = std::fs::metadata(&entry_path).map_err(|_| {
        AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.entry_missing", path = manifest.entry).to_string(),
        )
    })?;
    if !entry_meta.is_file() {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.entry_not_file").to_string(),
        ));
    }
    if entry_meta.len() as usize > MAX_ENTRY_BYTES {
        return Err(AppError::new(
            "PLUGIN_MANIFEST",
            t!("plugins.manifest.entry_too_large").to_string(),
        ));
    }
    if let Some(icon) = &manifest.icon {
        let icon_path = util::safe_join(root, icon).ok_or_else(|| {
            AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.invalid_icon_path").to_string(),
            )
        })?;
        let icon_meta = std::fs::metadata(&icon_path).map_err(|_| {
            AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.icon_missing", path = icon).to_string(),
            )
        })?;
        if icon_meta.len() as usize > MAX_ICON_BYTES {
            return Err(AppError::new(
                "PLUGIN_MANIFEST",
                t!("plugins.manifest.icon_too_large").to_string(),
            ));
        }
    }
    Ok(manifest)
}

/// Public URL match helpers for tests and plugin summaries.
pub fn compile_url_matcher(pattern: &str) -> Option<GlobMatcher> {
    Glob::new(pattern).ok().map(|g| g.compile_matcher())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> PluginManifest {
        PluginManifest {
            schema_version: 1,
            id: "com.example.demo".into(),
            name: "Demo".into(),
            version: "1.0.0".into(),
            api_version: 1,
            entry: "dist/index.js".into(),
            icon: None,
            description: None,
            author: None,
            homepage: None,
            match_patterns: vec!["https://example.com/*".into()],
            permissions: PluginPermissions {
                network: vec!["api.example.com".into(), "*.cdn.example.com".into()],
            },
        }
    }

    #[test]
    fn validates_good_manifest() {
        manifest().validate().unwrap();
    }

    #[test]
    fn rejects_bad_ids_versions_and_paths() {
        let mut m = manifest();
        m.id = "Bad_ID".into();
        assert!(m.validate().is_err());
        let mut m = manifest();
        m.version = "abc".into();
        assert!(m.validate().is_err());
        let mut m = manifest();
        m.entry = "../evil.js".into();
        assert!(m.validate().is_err());
        let mut m = manifest();
        m.match_patterns.clear();
        assert!(m.validate().is_err());
        let mut m = manifest();
        m.permissions.network = vec!["*".into()];
        assert!(m.validate().is_err());
        let mut m = manifest();
        m.permissions.network = vec!["192.168.1.5".into()];
        assert!(m.validate().is_err());
    }

    #[test]
    fn host_matching_rules() {
        let allowed = vec![
            "api.example.com".to_string(),
            "*.cdn.example.com".to_string(),
            "127.0.0.1".to_string(),
        ];
        assert!(host_matches(&allowed, "api.example.com"));
        assert!(host_matches(&allowed, "API.Example.com."));
        assert!(host_matches(&allowed, "a.cdn.example.com"));
        assert!(!host_matches(&allowed, "cdn.example.com"));
        assert!(host_matches(&allowed, "a.b.cdn.example.com"));
        assert!(!host_matches(&allowed, "evilcdn.example.com"));
        assert!(!host_matches(&allowed, "example.com.evil.io"));
        assert!(host_matches(&allowed, "127.0.0.1"));
        assert!(!host_matches(&allowed, "127.0.0.2"));
    }

    #[test]
    fn url_patterns_match() {
        let m = manifest();
        assert!(m.url_matches("https://example.com/live/123"));
        assert!(!m.url_matches("https://example.org/live/123"));
    }

    #[test]
    fn stream_url_requires_allowlist_and_http() {
        let allowed = vec!["*.cdn.example.com".to_string()];
        assert!(validate_stream_url("https://a.cdn.example.com/live.m3u8", &allowed).is_ok());
        assert!(validate_stream_url("file:///C:/secret.mp4", &allowed).is_err());
        assert!(validate_stream_url("https://evil.test/live.m3u8", &allowed).is_err());
    }
}
