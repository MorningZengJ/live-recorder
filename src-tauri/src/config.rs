use crate::error::{AppError, AppResult};
use crate::net::ProxySettings;
use crate::util;
use serde::{Deserialize, Deserializer, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub managed_ffmpeg_dir: PathBuf,
    pub thumbnails_dir: PathBuf,
    pub covers_dir: PathBuf,
    pub editor_tmp_dir: PathBuf,
    pub db_path: PathBuf,
    pub settings_path: PathBuf,
    pub plugins_registry_path: PathBuf,
    pub store_cache_path: PathBuf,
    pub logs_dir: PathBuf,
    pub default_output_dir: PathBuf,
}

impl AppPaths {
    pub fn new(data_dir: PathBuf, default_output_dir: PathBuf) -> Self {
        Self {
            plugins_dir: data_dir.join("plugins"),
            staging_dir: data_dir.join("staging"),
            managed_ffmpeg_dir: data_dir.join("ffmpeg"),
            thumbnails_dir: data_dir.join("thumbnails"),
            covers_dir: data_dir.join("covers"),
            editor_tmp_dir: data_dir.join("editor_tmp"),
            db_path: data_dir.join("library.db"),
            settings_path: data_dir.join("settings.json"),
            plugins_registry_path: data_dir.join("plugins.json"),
            store_cache_path: data_dir.join("store-cache.json"),
            logs_dir: data_dir.join("logs"),
            data_dir,
            default_output_dir,
        }
    }

    pub fn ensure_dirs(&self) -> AppResult<()> {
        for dir in [
            &self.data_dir,
            &self.plugins_dir,
            &self.staging_dir,
            &self.managed_ffmpeg_dir,
            &self.thumbnails_dir,
            &self.covers_dir,
            &self.editor_tmp_dir,
            &self.logs_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub output_dir: String,
    pub filename_template: String,
    pub folder_by_plugin: bool,
    pub folder_by_streamer: bool,
    pub max_concurrent: usize,
    pub auto_reconnect: bool,
    /// How long a finished or interrupted live session waits for the stream to resume
    /// before it is automatically finalized. 0 finalizes immediately. Stored in seconds
    /// so callers/tests can use short windows; the settings UI edits minutes.
    pub resume_wait_seconds: u32,
    pub close_to_tray: bool,
    pub autostart: bool,
    pub notifications: bool,
    pub prevent_sleep: bool,
    pub ffmpeg_custom_path: Option<String>,
    pub active_managed_ffmpeg: Option<String>,
    pub segment_seconds: u32,
    #[serde(default, deserialize_with = "deserialize_proxy_settings")]
    pub proxy: ProxySettings,
    pub language: String,
    pub auto_install_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            output_dir: String::new(),
            filename_template: "{date}-{time}-{title}".to_string(),
            folder_by_plugin: true,
            folder_by_streamer: true,
            max_concurrent: 3,
            auto_reconnect: true,
            resume_wait_seconds: 120,
            close_to_tray: true,
            autostart: false,
            notifications: true,
            prevent_sleep: true,
            ffmpeg_custom_path: None,
            active_managed_ffmpeg: None,
            segment_seconds: 4,
            proxy: ProxySettings::default(),
            language: crate::i18n::PREFERENCE_SYSTEM.to_string(),
            auto_install_updates: false,
        }
    }
}

/// Legacy settings files stored `proxy` as a plain string. The old value is intentionally
/// not migrated, but it must not invalidate the rest of the settings file.
fn deserialize_proxy_settings<'de, D>(deserializer: D) -> Result<ProxySettings, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match serde_json::from_value::<ProxySettings>(value) {
        Ok(settings) => Ok(settings),
        Err(_) => {
            tracing::warn!("ignoring legacy or invalid proxy settings");
            Ok(ProxySettings::default())
        }
    }
}

impl Settings {
    pub fn validate_and_normalize(&mut self) -> AppResult<()> {
        self.output_dir = self.output_dir.trim().to_string();
        if self.output_dir.is_empty() {
            return Err(AppError::invalid_input(
                t!("settings_validation.output_dir_required").to_string(),
            ));
        }
        if self.filename_template.trim().is_empty() {
            self.filename_template = Settings::default().filename_template;
        }
        self.max_concurrent = self.max_concurrent.clamp(1, 8);
        self.segment_seconds = self.segment_seconds.clamp(2, 10);
        self.resume_wait_seconds = self.resume_wait_seconds.min(7200);
        self.ffmpeg_custom_path = self
            .ffmpeg_custom_path
            .take()
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty());
        self.language = crate::i18n::normalize_preference(&self.language).to_string();
        self.proxy.validate_and_normalize()?;
        Ok(())
    }
}

pub fn load_settings(paths: &AppPaths) -> Settings {
    let mut settings: Settings = util::read_json(&paths.settings_path).unwrap_or_default();
    if settings.output_dir.trim().is_empty() {
        settings.output_dir = paths.default_output_dir.to_string_lossy().to_string();
    }
    if let Err(error) = settings.validate_and_normalize() {
        tracing::warn!(message = %error.message, "persisted settings failed validation");
    }
    settings.proxy.refresh_passwords(&crate::net::KeyringStore);
    settings
}

pub fn save_settings(paths: &AppPaths, settings: &Settings) -> AppResult<()> {
    util::write_json(&paths.settings_path, settings)
}

/// Resolve the directory a recording should be written to, applying the optional
/// plugin and streamer sub-folder settings in a stable order:
/// `<output_dir>/<plugin>/<streamer>/`.
///
/// The streamer level is skipped when the stream has no author so that no
/// placeholder folder is created. Folder names are sanitized with the same rules
/// as recording file names (illegal characters, reserved device names).
pub fn recording_output_dir(
    settings: &Settings,
    plugin_name: &str,
    plugin_id: &str,
    author: Option<&str>,
) -> PathBuf {
    let mut dir = PathBuf::from(settings.output_dir.trim());
    if settings.folder_by_plugin {
        let name = if plugin_name.trim().is_empty() {
            plugin_id.trim()
        } else {
            plugin_name.trim()
        };
        dir.push(util::sanitize_filename(name, "plugin"));
    }
    if settings.folder_by_streamer {
        if let Some(author) = author.map(str::trim).filter(|a| !a.is_empty()) {
            dir.push(util::sanitize_filename(author, "unknown"));
        }
    }
    dir
}

/// Create the recording directory for an output path, creating the folder when missing.
pub fn ensure_output_dir(path: &str) -> AppResult<PathBuf> {
    let dir = Path::new(path);
    if path.trim().is_empty() {
        return Err(AppError::invalid_input(
            t!("settings_validation.output_dir_required").to_string(),
        ));
    }
    fs::create_dir_all(dir).map_err(|e| {
        AppError::invalid_input(
            t!(
                "settings_validation.create_output_dir_failed",
                path = path,
                error = e.to_string()
            )
            .to_string(),
        )
    })?;
    Ok(dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let mut s = Settings {
            output_dir: "C:/tmp".into(),
            max_concurrent: 99,
            ..Settings::default()
        };
        s.validate_and_normalize().unwrap();
        assert_eq!(s.max_concurrent, 8);
        assert_eq!(s.segment_seconds, 4);
    }

    #[test]
    fn folder_settings_default_to_enabled() {
        let settings = Settings::default();
        assert!(settings.folder_by_plugin);
        assert!(settings.folder_by_streamer);

        // Existing settings.json files predate the folder options: missing fields
        // must fall back to the default (enabled), not false.
        let legacy: Settings = serde_json::from_str(r#"{"outputDir":"C:/tmp"}"#).unwrap();
        assert!(legacy.folder_by_plugin);
        assert!(legacy.folder_by_streamer);
    }

    #[test]
    fn recording_output_dir_applies_folder_switches() {
        let base = PathBuf::from("C:/tmp");
        let mut settings = Settings {
            output_dir: "C:/tmp".into(),
            ..Settings::default()
        };

        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", Some("Streamer")),
            base.join("Plugin").join("Streamer")
        );

        settings.folder_by_plugin = false;
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", Some("Streamer")),
            base.join("Streamer")
        );

        settings.folder_by_plugin = true;
        settings.folder_by_streamer = false;
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", Some("Streamer")),
            base.join("Plugin")
        );

        settings.folder_by_plugin = false;
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", Some("Streamer")),
            base
        );
    }

    #[test]
    fn recording_output_dir_handles_missing_and_unsafe_names() {
        let settings = Settings {
            output_dir: "C:/tmp".into(),
            ..Settings::default()
        };

        // Missing author skips the streamer level instead of creating a placeholder folder.
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", None),
            PathBuf::from("C:/tmp").join("Plugin")
        );
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "plugin-id", Some("   ")),
            PathBuf::from("C:/tmp").join("Plugin")
        );

        // Empty plugin name falls back to the plugin id.
        assert_eq!(
            recording_output_dir(&settings, "  ", "plugin-id", Some("Streamer")),
            PathBuf::from("C:/tmp").join("plugin-id").join("Streamer")
        );

        // Illegal characters and Windows reserved names are sanitized.
        assert_eq!(
            recording_output_dir(&settings, "My/Plugin:Name", "id", Some("CON")),
            PathBuf::from("C:/tmp").join("My_Plugin_Name").join("_CON")
        );
        assert_eq!(
            recording_output_dir(&settings, "Plugin", "id", Some("a<b>c")),
            PathBuf::from("C:/tmp").join("Plugin").join("a_b_c")
        );
    }

    #[test]
    fn resume_wait_defaults_and_clamps() {
        let mut s = Settings {
            output_dir: "C:/tmp".into(),
            resume_wait_seconds: 99999,
            ..Settings::default()
        };
        assert_eq!(Settings::default().resume_wait_seconds, 120);
        s.validate_and_normalize().unwrap();
        assert_eq!(s.resume_wait_seconds, 7200);

        let legacy: Settings = serde_json::from_str(r#"{"outputDir":"C:/tmp"}"#).unwrap();
        assert_eq!(legacy.resume_wait_seconds, 120);
    }

    #[test]
    fn validates_proxy_setting() {
        use crate::net::{ProxyMode, ProxyProfile};
        let mut s = Settings {
            output_dir: "C:/tmp".into(),
            proxy: ProxySettings {
                default: ProxyProfile {
                    mode: ProxyMode::Custom,
                    url: "http://127.0.0.1:7897/".into(),
                    ..ProxyProfile::default()
                },
                ..ProxySettings::default()
            },
            ..Settings::default()
        };
        s.validate_and_normalize().unwrap();
        assert_eq!(s.proxy.default.url, "http://127.0.0.1:7897".to_string());
        for bad in ["127.0.0.1:7897", "socks://127.0.0.1:7897", "http://"] {
            let mut s = Settings {
                output_dir: "C:/tmp".into(),
                proxy: ProxySettings {
                    default: ProxyProfile {
                        mode: ProxyMode::Custom,
                        url: bad.into(),
                        ..ProxyProfile::default()
                    },
                    ..ProxySettings::default()
                },
                ..Settings::default()
            };
            assert!(s.validate_and_normalize().is_err());
        }
    }

    #[test]
    fn legacy_proxy_string_is_ignored_without_losing_other_settings() {
        let legacy: Settings =
            serde_json::from_str(r#"{"outputDir":"C:/tmp","proxy":"http://127.0.0.1:7897"}"#)
                .unwrap();
        assert_eq!(legacy.output_dir, "C:/tmp");
        assert_eq!(legacy.proxy, ProxySettings::default());
    }
}
