use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginSource {
    /// store | local | linked
    pub kind: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub release_tag: Option<String>,
    #[serde(default)]
    pub original_path: Option<String>,
}

impl PluginSource {
    pub fn store(repo: &str, tag: &str) -> Self {
        Self {
            kind: "store".into(),
            repo: Some(repo.to_string()),
            release_tag: Some(tag.to_string()),
            original_path: None,
        }
    }

    pub fn local(path: &str) -> Self {
        Self {
            kind: "local".into(),
            repo: None,
            release_tag: None,
            original_path: Some(path.to_string()),
        }
    }

    pub fn linked(path: &str) -> Self {
        Self {
            kind: "linked".into(),
            repo: None,
            release_tag: None,
            original_path: Some(path.to_string()),
        }
    }
}

/// Persisted registration stored in plugins.json. Permissions live outside the plugin package.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRegistration {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub approved_network: Vec<String>,
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub source: PluginSource,
    /// Sub-directory name under <data>/plugins/<id>/ for managed installs.
    #[serde(default)]
    pub install_dir: Option<String>,
    /// Absolute directory for linked developer installs.
    #[serde(default)]
    pub linked_path: Option<String>,
    #[serde(default)]
    pub installed_version: String,
    #[serde(default)]
    pub installed_at: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginRegistryFile {
    #[serde(default)]
    pub plugins: Vec<PluginRegistration>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginIssue {
    /// error | pending_permissions
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default)]
    pub pending_network: Vec<String>,
    pub at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedPluginView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub description: Option<String>,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub icon_data_url: Option<String>,
    pub match_patterns: Vec<String>,
    /// Permissions requested by the currently loaded version.
    pub network_permissions: Vec<String>,
    /// Network permissions the user has approved.
    pub approved_network: Vec<String>,
    pub enabled: bool,
    pub order: u32,
    pub source: PluginSource,
    pub generation: u64,
    pub loaded: bool,
    pub issue: Option<PluginIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedPluginInfo {
    /// Opaque token used to activate the staged copy.
    pub staging_id: String,
    pub manifest: crate::plugins::manifest::PluginManifest,
    pub network_permissions: Vec<String>,
    pub icon_data_url: Option<String>,
    pub source: PluginSource,
    pub replaces_version: Option<String>,
    pub new_permissions: Vec<String>,
    pub needs_approval: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginReloadResult {
    pub id: String,
    pub reloaded: bool,
    pub generation: Option<u64>,
    pub version: Option<String>,
    pub changed: bool,
    pub issue: Option<PluginIssue>,
}

/// Immutable loaded plugin generation. Active recordings pin an Arc to this value, so plugin
/// reloads, updates and uninstalls never affect in-flight recordings.
#[derive(Clone, Debug)]
pub struct LoadedPlugin {
    pub manifest: crate::plugins::manifest::PluginManifest,
    pub approved_network: Vec<String>,
    pub source_code: String,
    pub base_dir: PathBuf,
    pub icon_data_url: Option<String>,
    pub generation: u64,
    pub content_hash: String,
    pub enabled: bool,
    pub order: u32,
    pub source: PluginSource,
}

#[derive(Clone, Debug)]
pub struct PluginSnapshot {
    pub plugins: Vec<Arc<LoadedPlugin>>,
    pub issues: HashMap<String, PluginIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentDecryptPair {
    pub psch: String,
    pub pkey: String,
    /// Hex keystream supplied by the plugin (at least 16 bytes). Optional: the plugin may
    /// declare a pair without key material, in which case the recorder fails with
    /// MOULFON_KEY_MISSING instead of consulting a built-in key store.
    #[serde(default, skip_serializing)]
    pub keystream: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentDecryptSpec {
    pub scheme: String,
    #[serde(default)]
    pub pairs: Vec<SegmentDecryptPair>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamQuality {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing)]
    pub url: String,
    pub protocol: String,
    #[serde(skip_serializing)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Plugins may return a protected HLS variant URL without protection query parameters.
    /// The recorder selects a pkey and rewrites the media playlist before ffmpeg reads it.
    #[serde(default, skip_serializing)]
    pub segment_decrypt: Option<SegmentDecryptSpec>,
    /// True when the quality is a finite-length file (e.g. a replay) instead of a live stream.
    /// Once ffmpeg reaches EOF the session is finalized instead of waiting for a resume.
    #[serde(default)]
    pub finite: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedStream {
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_version: String,
    pub title: String,
    pub author: Option<String>,
    pub avatar_url: Option<String>,
    pub is_live: bool,
    pub qualities: Vec<StreamQuality>,
    pub default_quality_id: Option<String>,
    pub source_url: String,
    pub resolved_at: String,
    #[serde(skip_serializing)]
    pub logs: Vec<String>,
}
