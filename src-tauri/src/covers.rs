use crate::error::{AppError, AppResult};
use crate::plugins::manifest::host_matches;
use crate::util;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, CONTENT_TYPE, REFERER};
use reqwest::redirect::Policy;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_COVER_BYTES: usize = 2 * 1024 * 1024;
pub const COVER_TTL_MS: i64 = 24 * 60 * 60 * 1000;

const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const IMAGE_ACCEPT: &str = "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.8";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageKind {
    Jpeg,
    Png,
    Webp,
    Gif,
}

impl ImageKind {
    fn ext(self) -> &'static str {
        match self {
            ImageKind::Jpeg => "jpg",
            ImageKind::Png => "png",
            ImageKind::Webp => "webp",
            ImageKind::Gif => "gif",
        }
    }
}

/// True when a cached cover should be refreshed because it was never checked or is older than 24h.
pub fn cover_due(cover_checked_ms: i64, now_ms: i64) -> bool {
    cover_checked_ms <= 0 || now_ms.saturating_sub(cover_checked_ms) >= COVER_TTL_MS
}

fn image_kind(content_type: &str, bytes: &[u8]) -> Option<ImageKind> {
    // Prefer magic bytes so a generic/missing Content-Type still works, and a mislabeled SVG is rejected.
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(ImageKind::Jpeg);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageKind::Png);
    }
    if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && bytes.get(8..12) == Some(&b"WEBP"[..]) {
        return Some(ImageKind::Webp);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageKind::Gif);
    }
    let ct = content_type.trim().to_ascii_lowercase();
    if ct.starts_with("image/jpeg") || ct.starts_with("image/jpg") {
        Some(ImageKind::Jpeg)
    } else if ct.starts_with("image/png") {
        Some(ImageKind::Png)
    } else if ct.starts_with("image/webp") {
        Some(ImageKind::Webp)
    } else if ct.starts_with("image/gif") {
        Some(ImageKind::Gif)
    } else {
        None
    }
}

/// Download a raster cover image from an avatar URL. The target host (and every redirect target)
/// must be in the plugin's approved network list; responses are capped at 2 MiB.
/// The file is stored at `<covers_dir>/<follow_id>.<ext>`; old extensions for the same id are removed.
pub fn fetch_cover(
    avatar_url: &str,
    approved_network: &[String],
    referer_url: Option<&str>,
    covers_dir: &Path,
    follow_id: &str,
    proxy: &crate::net::ProxyConfig,
) -> AppResult<PathBuf> {
    let parsed = url::Url::parse(avatar_url).map_err(|e| {
        AppError::new(
            "COVER_URL",
            t!("covers.invalid_url", error = e.to_string()).to_string(),
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::new(
            "COVER_URL",
            t!("covers.scheme_not_allowed").to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::new("COVER_URL", t!("covers.missing_host").to_string()))?
        .to_ascii_lowercase();
    if !host_matches(approved_network, &host) {
        return Err(AppError::new(
            "COVER_PERMISSION",
            t!("covers.host_not_allowed", host = host).to_string(),
        ));
    }

    let approved = approved_network.to_vec();
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= 4 {
            return attempt.error(t!("covers.too_many_redirects").to_string());
        }
        let url = attempt.url();
        let target_host = url.host_str().unwrap_or("").to_ascii_lowercase();
        if !matches!(url.scheme(), "http" | "https") || !host_matches(&approved, &target_host) {
            return attempt
                .error(t!("covers.redirect_host_not_allowed", host = target_host).to_string());
        }
        attempt.follow()
    });

    let builder = Client::builder()
        .user_agent(DESKTOP_USER_AGENT)
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(20))
        .redirect(policy);
    let client = proxy
        .apply_blocking(builder)
        .map_err(|e| {
            AppError::new(
                "COVER_CLIENT",
                t!("covers.client_failed", error = e.message).to_string(),
            )
        })?
        .build()
        .map_err(|e| {
            AppError::new(
                "COVER_CLIENT",
                t!("covers.client_failed", error = e.to_string()).to_string(),
            )
        })?;

    let mut req = client.get(parsed).header(ACCEPT, IMAGE_ACCEPT);
    if let Some(referer) = referer_url {
        if let Ok(referer_parsed) = url::Url::parse(referer) {
            if matches!(referer_parsed.scheme(), "http" | "https") {
                let value = format!("{}/", referer_parsed.origin().ascii_serialization());
                req = req.header(REFERER, value.as_str());
            }
        }
    }
    let mut resp = req.send().map_err(|e| {
        AppError::new(
            "COVER_NETWORK",
            t!("covers.download_failed", error = e.to_string()).to_string(),
        )
    })?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::new(
            "COVER_NETWORK",
            t!("covers.download_http_failed", status = status.to_string()).to_string(),
        ));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_COVER_BYTES as u64 {
            return Err(AppError::new(
                "COVER_TOO_LARGE",
                t!("covers.too_large").to_string(),
            ));
        }
    }
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut bytes = Vec::new();
    {
        let mut limited = (&mut resp).take((MAX_COVER_BYTES + 1) as u64);
        limited.read_to_end(&mut bytes).map_err(|e| {
            AppError::new(
                "COVER_NETWORK",
                t!("covers.read_failed", error = e.to_string()).to_string(),
            )
        })?;
    }
    if bytes.len() > MAX_COVER_BYTES {
        return Err(AppError::new(
            "COVER_TOO_LARGE",
            t!("covers.too_large").to_string(),
        ));
    }
    if bytes.is_empty() {
        return Err(AppError::new(
            "COVER_TYPE",
            t!("covers.empty_response").to_string(),
        ));
    }
    let kind = image_kind(&content_type, &bytes)
        .ok_or_else(|| AppError::new("COVER_TYPE", t!("covers.unsupported_type").to_string()))?;

    fs::create_dir_all(covers_dir)?;
    let ext = kind.ext();
    for other in ["jpg", "png", "webp", "gif"] {
        if other != ext {
            let old = covers_dir.join(format!("{follow_id}.{other}"));
            if old.is_file() {
                let _ = fs::remove_file(&old);
            }
        }
    }
    let dest = covers_dir.join(format!("{follow_id}.{ext}"));
    util::write_atomic(&dest, &bytes)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_due_uses_24h_ttl() {
        let now = 100_000_000_000i64;
        assert!(cover_due(0, now));
        assert!(!cover_due(now - COVER_TTL_MS + 1000, now));
        assert!(cover_due(now - COVER_TTL_MS, now));
        assert!(!cover_due(now + 5000, now));
    }

    #[test]
    fn image_kind_sniffs_rasters_and_rejects_svg() {
        assert_eq!(
            image_kind("image/webp", b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(ImageKind::Webp)
        );
        assert_eq!(
            image_kind("application/octet-stream", &[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(ImageKind::Jpeg)
        );
        assert_eq!(
            image_kind("image/png", b"\x89PNG\r\n\x1a\nrest"),
            Some(ImageKind::Png)
        );
        assert_eq!(image_kind("image/gif", b"GIF89a"), Some(ImageKind::Gif));
        assert_eq!(
            image_kind(
                "image/svg+xml",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"
            ),
            None
        );
        assert_eq!(image_kind("text/html", b"<html></html>"), None);
    }

    #[test]
    fn fetch_cover_rejects_unapproved_host_before_network() {
        let tmp = tempfile::tempdir().unwrap();
        let approved = vec!["static-proxy.strpst.com".to_string()];
        let err = fetch_cover(
            "https://evil.example/a.webp",
            &approved,
            Some("https://zh.stripchat.com/model"),
            tmp.path(),
            "f1",
            &crate::net::ProxyConfig::Direct,
        )
        .unwrap_err();
        assert_eq!(err.code, "COVER_PERMISSION");
    }
}
