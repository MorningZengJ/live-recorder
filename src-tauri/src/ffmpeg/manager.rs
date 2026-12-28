use crate::config::AppPaths;
use crate::error::{AppError, AppResult};
use crate::util;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Build a Command that never flashes a console window on Windows.
pub fn hidden_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[derive(Clone, Debug)]
pub struct FfmpegTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub version: String,
    pub source: String,
    pub managed_version: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFfmpeg {
    pub version: String,
    pub path: String,
    pub ffmpeg_version: String,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegStatus {
    pub available: bool,
    pub ffmpeg_path: Option<String>,
    pub ffprobe_path: Option<String>,
    pub version: Option<String>,
    pub source: String,
    pub custom_path: Option<String>,
    pub active_managed: Option<String>,
    pub managed_versions: Vec<ManagedFfmpeg>,
    pub message: Option<String>,
}

pub struct FfmpegManager {
    paths: AppPaths,
    config: RwLock<FfmpegConfig>,
    cache: RwLock<Option<FfmpegStatus>>,
}

#[derive(Clone, Debug, Default)]
struct FfmpegConfig {
    custom_path: Option<String>,
    active_managed: Option<String>,
}

impl FfmpegManager {
    pub fn new(
        paths: AppPaths,
        custom_path: Option<String>,
        active_managed: Option<String>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&paths.managed_ffmpeg_dir);
        Self {
            paths,
            config: RwLock::new(FfmpegConfig {
                custom_path: custom_path.filter(|s| !s.trim().is_empty()),
                active_managed,
            }),
            cache: RwLock::new(None),
        }
    }

    pub fn set_custom_path(&self, path: Option<String>) {
        self.config.write().custom_path = path.filter(|s| !s.trim().is_empty());
        *self.cache.write() = None;
    }

    pub fn set_active_managed(&self, version: Option<String>) {
        self.config.write().active_managed = version;
        *self.cache.write() = None;
    }

    pub fn invalidate(&self) {
        *self.cache.write() = None;
    }

    pub fn managed_dir_for(&self, version: &str) -> PathBuf {
        self.paths.managed_ffmpeg_dir.join(version)
    }

    fn exe_name(base: &str) -> String {
        if cfg!(windows) {
            format!("{base}.exe")
        } else {
            base.to_string()
        }
    }

    pub fn list_managed(&self) -> Vec<ManagedFfmpeg> {
        let active = self.config.read().active_managed.clone();
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.paths.managed_ffmpeg_dir) else {
            return out;
        };
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let version = entry.file_name().to_string_lossy().to_string();
            let ffmpeg = entry.path().join(Self::exe_name("ffmpeg"));
            let ffprobe = entry.path().join(Self::exe_name("ffprobe"));
            if !ffmpeg.is_file() || !ffprobe.is_file() {
                continue;
            }
            let ffmpeg_version = probe_version(&ffmpeg).unwrap_or_default();
            if ffmpeg_version.is_empty() {
                continue;
            }
            out.push(ManagedFfmpeg {
                active: active.as_deref() == Some(version.as_str()),
                version,
                path: ffmpeg.to_string_lossy().to_string(),
                ffmpeg_version,
            });
        }
        out.sort_by(|a, b| compare_versions(&a.version, &b.version));
        out.reverse();
        out
    }

    fn candidate_from_path(
        &self,
        ffmpeg_path: &Path,
        source: &str,
        managed_version: Option<String>,
    ) -> Option<FfmpegTools> {
        if !ffmpeg_path.is_file() {
            return None;
        }
        let parent = ffmpeg_path.parent()?;
        let file_name = ffmpeg_path.file_name()?.to_string_lossy().to_string();
        let probe_name = if let Some(stem) = file_name.strip_suffix(".exe") {
            format!("{}.exe", stem.replace("ffmpeg", "ffprobe"))
        } else {
            file_name.replace("ffmpeg", "ffprobe")
        };
        let mut ffprobe = parent.join(&probe_name);
        if !ffprobe.is_file() {
            // Handle custom file names pointing at ffmpeg but with a standard ffprobe next to it.
            let standard = parent.join(Self::exe_name("ffprobe"));
            if standard.is_file() {
                ffprobe = standard;
            }
        }
        let version = probe_version(ffmpeg_path)?;
        // ffprobe must at least run; fall back to ffmpeg itself for probing is not supported.
        if !ffprobe.is_file() || probe_version(&ffprobe).is_none() {
            return None;
        }
        Some(FfmpegTools {
            ffmpeg: ffmpeg_path.to_path_buf(),
            ffprobe,
            version,
            source: source.to_string(),
            managed_version,
        })
    }

    fn resolve_custom_input(input: &str) -> Option<PathBuf> {
        let p = PathBuf::from(input.trim().trim_matches('"'));
        if p.is_file() {
            return Some(p);
        }
        if p.is_dir() {
            for candidate in [
                p.join(Self::exe_name("ffmpeg")),
                p.join("bin").join(Self::exe_name("ffmpeg")),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn detect(&self) -> FfmpegStatus {
        let cfg = self.config.read().clone();
        let managed = self.list_managed();
        let mut tools: Option<FfmpegTools> = None;
        let mut message: Option<String> = None;

        if let Some(custom) = &cfg.custom_path {
            if let Some(path) = Self::resolve_custom_input(custom) {
                tools = self.candidate_from_path(&path, "custom", None);
                if tools.is_none() {
                    message = Some(t!("ffmpeg.custom_path_invalid").to_string());
                }
            } else {
                message = Some(t!("ffmpeg.custom_path_missing").to_string());
            }
        }
        if tools.is_none() {
            // Explicitly selected managed version first, then latest installed managed version.
            if let Some(active) = &cfg.active_managed {
                let path = self.managed_dir_for(active).join(Self::exe_name("ffmpeg"));
                tools = self.candidate_from_path(&path, "managed", Some(active.clone()));
            }
            if tools.is_none() {
                for m in &managed {
                    let path = PathBuf::from(&m.path);
                    if let Some(t) =
                        self.candidate_from_path(&path, "managed", Some(m.version.clone()))
                    {
                        tools = Some(t);
                        break;
                    }
                }
            }
        }
        if tools.is_none() {
            if let Ok(path) = which::which(Self::exe_name("ffmpeg")) {
                tools = self.candidate_from_path(&path, "system", None);
            }
        }
        if tools.is_none() {
            for fallback in self.common_system_paths() {
                if let Some(t) = self.candidate_from_path(&fallback, "system", None) {
                    tools = Some(t);
                    break;
                }
            }
        }

        match &tools {
            Some(t) => {
                if !managed
                    .iter()
                    .any(|m| m.version == t.managed_version.clone().unwrap_or_default())
                {
                    // managed_version None for non-managed tool; fine
                }
                let active_managed = t.managed_version.clone();
                let mut versions = managed;
                for m in versions.iter_mut() {
                    m.active = active_managed.as_deref() == Some(m.version.as_str());
                }
                FfmpegStatus {
                    available: true,
                    ffmpeg_path: Some(t.ffmpeg.to_string_lossy().to_string()),
                    ffprobe_path: Some(t.ffprobe.to_string_lossy().to_string()),
                    version: Some(t.version.clone()),
                    source: t.source.clone(),
                    custom_path: cfg.custom_path,
                    active_managed,
                    managed_versions: versions,
                    message,
                }
            }
            None => {
                if message.is_none() {
                    message = Some(t!("ffmpeg.not_detected").to_string());
                }
                FfmpegStatus {
                    available: false,
                    ffmpeg_path: None,
                    ffprobe_path: None,
                    version: None,
                    source: "none".into(),
                    custom_path: cfg.custom_path,
                    active_managed: cfg.active_managed,
                    managed_versions: managed,
                    message,
                }
            }
        }
    }

    fn common_system_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        #[cfg(windows)]
        {
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                paths.push(
                    PathBuf::from(&local)
                        .join("Microsoft")
                        .join("WinGet")
                        .join("Links")
                        .join("ffmpeg.exe"),
                );
            }
            paths.push(PathBuf::from("C:/ffmpeg/bin/ffmpeg.exe"));
            if let Ok(pf) = std::env::var("ProgramFiles") {
                paths.push(
                    PathBuf::from(pf)
                        .join("ffmpeg")
                        .join("bin")
                        .join("ffmpeg.exe"),
                );
            }
        }
        #[cfg(target_os = "macos")]
        {
            paths.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
            paths.push(PathBuf::from("/usr/local/bin/ffmpeg"));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            paths.push(PathBuf::from("/usr/bin/ffmpeg"));
            paths.push(PathBuf::from("/usr/local/bin/ffmpeg"));
        }
        paths
    }

    pub fn status(&self) -> FfmpegStatus {
        if let Some(cached) = self.cache.read().clone() {
            return cached;
        }
        let detected = self.detect();
        *self.cache.write() = Some(detected.clone());
        detected
    }

    /// Resolve the ffmpeg/ffprobe pair to use for a new recording job.
    pub fn tools(&self) -> AppResult<FfmpegTools> {
        let status = self.status();
        match (status.ffmpeg_path, status.ffprobe_path, status.version) {
            (Some(f), Some(p), Some(v)) => Ok(FfmpegTools {
                ffmpeg: PathBuf::from(f),
                ffprobe: PathBuf::from(p),
                version: v,
                source: status.source,
                managed_version: status.active_managed,
            }),
            _ => Err(AppError::new(
                "FFMPEG_MISSING",
                t!("ffmpeg.missing").to_string(),
            )),
        }
    }
}

/// Run `ffmpeg -version` / `ffprobe -version` and extract the version token.
pub fn probe_version(exe: &Path) -> Option<String> {
    let output = hidden_command(exe)
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first_line = text.lines().next().unwrap_or("");
    // "ffmpeg version 8.1-full_build-www.gyan.dev Copyright ..." / "ffprobe version 8.1 ..."
    let mut parts = first_line.split_whitespace();
    let _name = parts.next()?;
    let _keyword = parts.next()?;
    let version = parts.next()?;
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let (va, vb) = (parse(a), parse(b));
    for i in 0..va.len().max(vb.len()) {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

pub fn is_safe_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 40
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !version.starts_with('.')
}

/// Write a small placeholder note for a managed version directory, used before binaries exist.
pub fn managed_dir(paths: &AppPaths, version: &str) -> AppResult<PathBuf> {
    if !is_safe_version(version) {
        return Err(AppError::invalid_input(
            t!("ffmpeg.invalid_version").to_string(),
        ));
    }
    Ok(paths.managed_ffmpeg_dir.join(version))
}

#[allow(dead_code)]
fn _unused(_: &Path) {
    let _ = util::now_ms();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_handles_numeric_parts() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("9.1", "8.1"), Greater);
        assert_eq!(compare_versions("8.1", "8.1"), Equal);
        assert_eq!(compare_versions("8.10", "8.2"), Greater);
        assert_eq!(compare_versions("v9.1", "9.1"), Equal);
    }

    #[test]
    fn safe_version_rejects_traversal() {
        assert!(is_safe_version("9.1"));
        assert!(!is_safe_version("../9.1"));
        assert!(!is_safe_version(""));
        assert!(!is_safe_version("9.1/evil"));
    }
}
