use crate::config::AppPaths;
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{is_safe_version, probe_version, FfmpegManager};
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

const FFMPEG_REPO: &str = "GyanD/codexffmpeg";
const MAX_DOWNLOAD_BYTES: u64 = 400 * 1024 * 1024;

/// Phases reported while installing a managed ffmpeg release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallProgress {
    Downloading { downloaded: u64, total: u64 },
    Extracting { done: usize, total: usize },
    Verifying,
}

#[derive(Clone, Debug)]
pub struct FfmpegRelease {
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256_url: String,
    pub expected_sha256: Option<String>,
    pub html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn client(proxy: &crate::net::ProxyConfig) -> AppResult<Client> {
    let builder = Client::builder()
        .user_agent("live-recorder/0.1 (+https://github.com)")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60));
    proxy
        .apply_blocking(builder)
        .map_err(|e| AppError::internal(t!("ffmpeg.client_init_failed", error = e.message).to_string()))?
        .build()
        .map_err(|e| AppError::internal(t!("ffmpeg.client_init_failed", error = e).to_string()))
}

pub fn fetch_latest_release(proxy: &crate::net::ProxyConfig) -> AppResult<FfmpegRelease> {
    let client = client(proxy)?;
    let mut req = client
        .get(format!(
            "https://api.github.com/repos/{FFMPEG_REPO}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json");
    if let Some(token) = crate::store::github::github_token_for_api() {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let resp = req.send().map_err(|e| {
        AppError::new(
            "FFMPEG_NETWORK",
            t!("ffmpeg.github_connect_failed", error = e).to_string(),
        )
    })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::new(
            "FFMPEG_NETWORK",
            t!("ffmpeg.latest_version_failed", status = status).to_string(),
        ));
    }
    let release: GhRelease = resp.json().map_err(|e| {
        AppError::new(
            "FFMPEG_NETWORK",
            t!("ffmpeg.release_parse_failed", error = e).to_string(),
        )
    })?;
    let tag = release.tag_name.trim().trim_start_matches('v').to_string();
    if !is_safe_version(&tag) {
        return Err(AppError::new(
            "FFMPEG_NETWORK",
            t!("ffmpeg.invalid_version_upstream").to_string(),
        ));
    }
    let expected_name = format!("ffmpeg-{tag}-essentials_build.zip");
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == expected_name)
        .or_else(|| {
            release.assets.iter().find(|a| {
                a.name.starts_with("ffmpeg-") && a.name.ends_with("-essentials_build.zip")
            })
        })
        .ok_or_else(|| {
            AppError::new(
                "FFMPEG_NETWORK",
                t!("ffmpeg.essentials_asset_missing").to_string(),
            )
        })?;
    let embedded_sha = release
        .assets
        .iter()
        .find(|a| a.name == format!("{}.sha256", asset.name))
        .map(|a| a.browser_download_url.clone());
    let sha256_url = embedded_sha.unwrap_or_else(|| {
        format!(
            "https://www.gyan.dev/ffmpeg/builds/packages/{}.sha256",
            asset.name
        )
    });
    Ok(FfmpegRelease {
        tag,
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256_url,
        expected_sha256: None,
        html_url: release.html_url,
    })
}

fn fetch_checksum(client: &Client, release: &FfmpegRelease) -> AppResult<String> {
    let resp = client
        .get(&release.sha256_url)
        .timeout(Duration::from_secs(30))
        .send()
        .map_err(|e| {
            AppError::new(
                "FFMPEG_CHECKSUM",
                t!("ffmpeg.checksum_download_failed", error = e).to_string(),
            )
        })?;
    if !resp.status().is_success() {
        return Err(AppError::new(
            "FFMPEG_CHECKSUM",
            t!(
                "ffmpeg.checksum_download_http_failed",
                status = resp.status()
            )
            .to_string(),
        ));
    }
    let body = resp.text().unwrap_or_default();
    let digest = body
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::new(
            "FFMPEG_CHECKSUM",
            t!("ffmpeg.checksum_invalid_format").to_string(),
        ));
    }
    Ok(digest)
}

/// Download, verify and install a specific ffmpeg release side-by-side, then activate it.
/// Existing versions stay on disk so running recordings keep using their own binaries.
pub fn install_release<P: FnMut(InstallProgress)>(
    paths: &AppPaths,
    manager: &FfmpegManager,
    mut release: FfmpegRelease,
    mut progress: P,
    proxy: &crate::net::ProxyConfig,
) -> AppResult<String> {
    let version = release.tag.clone();
    if !is_safe_version(&version) {
        return Err(AppError::invalid_input(
            t!("ffmpeg.invalid_version").to_string(),
        ));
    }
    let final_dir = paths.managed_ffmpeg_dir.join(&version);
    let exe = |name: &str| {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    };
    let final_ffmpeg = final_dir.join(exe("ffmpeg"));
    let final_ffprobe = final_dir.join(exe("ffprobe"));
    if final_ffmpeg.is_file() && final_ffprobe.is_file() && probe_version(&final_ffmpeg).is_some() {
        manager.set_active_managed(Some(version.clone()));
        manager.invalidate();
        progress(InstallProgress::Downloading {
            downloaded: release.size,
            total: release.size,
        });
        return Ok(version);
    }

    fs::create_dir_all(&paths.managed_ffmpeg_dir)?;
    let work = paths
        .managed_ffmpeg_dir
        .join(format!(".work-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&work)?;
    let cleanup = |work: &Path| {
        let _ = fs::remove_dir_all(work);
    };
    let result = (|| -> AppResult<String> {
        let builder = Client::builder()
            .user_agent("live-recorder/0.1 (+https://github.com)")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(600));
        let client = proxy
            .apply_blocking(builder)
            .map_err(|e| {
                AppError::internal(t!("ffmpeg.client_init_failed", error = e.message).to_string())
            })?
            .build()
            .map_err(|e| AppError::internal(t!("ffmpeg.client_init_failed", error = e).to_string()))?;
        let expected_sha = match release.expected_sha256.clone() {
            Some(s) if s.len() == 64 => s.to_ascii_lowercase(),
            _ => {
                let sha = fetch_checksum(&client, &release)?;
                release.expected_sha256 = Some(sha.clone());
                sha
            }
        };
        // Asset downloads are public; never forward API tokens to asset hosts.

        // 1. Download to a temp zip while hashing.
        let zip_path = work.join("ffmpeg.zip");
        let mut resp = client.get(&release.download_url).send().map_err(|e| {
            AppError::new(
                "FFMPEG_DOWNLOAD",
                t!("ffmpeg.download_failed", error = e).to_string(),
            )
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(AppError::new(
                "FFMPEG_DOWNLOAD",
                t!("ffmpeg.download_http_failed", status = status).to_string(),
            ));
        }
        let total = resp.content_length().unwrap_or(release.size);
        if total > MAX_DOWNLOAD_BYTES {
            return Err(AppError::new(
                "FFMPEG_DOWNLOAD",
                t!("ffmpeg.package_too_large").to_string(),
            ));
        }
        let mut file = File::create(&zip_path)?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut buf = vec![0u8; 256 * 1024];
        let mut last_report = 0u64;
        loop {
            let n = resp.read(&mut buf).map_err(|e| {
                AppError::new(
                    "FFMPEG_DOWNLOAD",
                    t!("ffmpeg.download_interrupted", error = e).to_string(),
                )
            })?;
            if n == 0 {
                break;
            }
            downloaded += n as u64;
            if downloaded > MAX_DOWNLOAD_BYTES {
                return Err(AppError::new(
                    "FFMPEG_DOWNLOAD",
                    t!("ffmpeg.package_too_large").to_string(),
                ));
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n])?;
            if downloaded - last_report >= 1024 * 1024 || downloaded == total {
                last_report = downloaded;
                progress(InstallProgress::Downloading {
                    downloaded,
                    total: total.max(release.size),
                });
            }
        }
        file.flush()?;
        drop(file);
        let actual = hex::encode(hasher.finalize());
        if actual != expected_sha {
            return Err(AppError::new(
                "FFMPEG_CHECKSUM",
                t!(
                    "ffmpeg.checksum_mismatch",
                    expected = expected_sha,
                    actual = actual
                )
                .to_string(),
            ));
        }

        // 2. Extract only the files we need.
        let extract_dir = work.join("extract");
        fs::create_dir_all(&extract_dir)?;
        let zip_file = File::open(&zip_path)?;
        let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| {
            AppError::new(
                "FFMPEG_EXTRACT",
                t!("ffmpeg.archive_corrupt", error = e).to_string(),
            )
        })?;
        let mut found_ffmpeg = false;
        let mut found_ffprobe = false;
        let mut found_license = false;
        let entry_total = archive.len();
        let mut extract_throttle = crate::util::EmitThrottle::new(Duration::from_millis(120));
        for i in 0..entry_total {
            let mut entry = archive.by_index(i).map_err(|e| {
                AppError::new(
                    "FFMPEG_EXTRACT",
                    t!("ffmpeg.archive_read_failed", error = e).to_string(),
                )
            })?;
            let name = entry.name().replace('\\', "/");
            let lower = name.to_ascii_lowercase();
            let target: Option<(&str, u64)> =
                if lower.ends_with("/bin/ffmpeg.exe") || lower == "bin/ffmpeg.exe" {
                    Some(("ffmpeg.exe", 300 * 1024 * 1024))
                } else if lower.ends_with("/bin/ffprobe.exe") || lower == "bin/ffprobe.exe" {
                    Some(("ffprobe.exe", 300 * 1024 * 1024))
                } else if lower.ends_with("/license") || lower == "license" {
                    Some(("LICENSE.txt", 2 * 1024 * 1024))
                } else {
                    None
                };
            let Some((file_name, limit)) = target else {
                if extract_throttle.ready(i + 1 == entry_total) {
                    progress(InstallProgress::Extracting {
                        done: i + 1,
                        total: entry_total,
                    });
                }
                continue;
            };
            if entry.size() > limit {
                return Err(AppError::new(
                    "FFMPEG_EXTRACT",
                    t!("ffmpeg.archive_entry_too_large", name = name).to_string(),
                ));
            }
            let out_path = extract_dir.join(file_name);
            let mut out = File::create(&out_path)?;
            let mut limited = (&mut entry).take(limit + 1);
            let written = std::io::copy(&mut limited, &mut out)?;
            if written > limit {
                return Err(AppError::new(
                    "FFMPEG_EXTRACT",
                    t!("ffmpeg.archive_entry_too_large", name = name).to_string(),
                ));
            }
            match file_name {
                "ffmpeg.exe" => found_ffmpeg = true,
                "ffprobe.exe" => found_ffprobe = true,
                "LICENSE.txt" => found_license = true,
                _ => {}
            }
            if extract_throttle.ready(i + 1 == entry_total) {
                progress(InstallProgress::Extracting {
                    done: i + 1,
                    total: entry_total,
                });
            }
        }
        if !found_ffmpeg || !found_ffprobe {
            return Err(AppError::new(
                "FFMPEG_EXTRACT",
                t!("ffmpeg.missing_binaries").to_string(),
            ));
        }
        if !found_license {
            let _ = fs::write(
                extract_dir.join("LICENSE.txt"),
                "FFmpeg is licensed under the GPL/LGPL. Source and license: https://ffmpeg.org/ and https://github.com/GyanD/codexffmpeg\n",
            );
        }
        let extracted_ffmpeg = extract_dir.join("ffmpeg.exe");
        progress(InstallProgress::Verifying);
        if probe_version(&extracted_ffmpeg).is_none() {
            return Err(AppError::new(
                "FFMPEG_EXTRACT",
                t!("ffmpeg.extracted_ffmpeg_unrunnable").to_string(),
            ));
        }

        // 3. Move into the versioned directory and activate.
        if final_dir.exists() {
            fs::remove_dir_all(&final_dir).map_err(|e| {
                AppError::new(
                    "FFMPEG_INSTALL",
                    t!("ffmpeg.replace_dir_failed", error = e).to_string(),
                )
            })?;
        }
        if fs::rename(&extract_dir, &final_dir).is_err() {
            copy_dir_all(&extract_dir, &final_dir)?;
        }
        manager.set_active_managed(Some(version.clone()));
        manager.invalidate();
        Ok(version)
    })();
    cleanup(&work);
    result
}

fn copy_dir_all(src: &Path, dst: &Path) -> AppResult<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_directory_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("a.txt"), b"hello").unwrap();
        fs::write(src.join("nested/b.txt"), b"world").unwrap();
        let dest = tmp.path().join("dst");
        copy_dir_all(&src, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello");
        assert_eq!(
            fs::read_to_string(dest.join("nested/b.txt")).unwrap(),
            "world"
        );
    }
}
