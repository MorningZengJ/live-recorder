use crate::error::{AppError, AppResult};
use chrono::{Local, Utc};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Rate limiter for progress events: emits on the first call, whenever `interval` elapsed since
/// the last emitted event, or when `force` is set (phase change / terminal value).
pub struct EmitThrottle {
    last: Option<Instant>,
    interval: Duration,
}

impl EmitThrottle {
    pub fn new(interval: Duration) -> Self {
        Self {
            last: None,
            interval,
        }
    }

    pub fn ready(&mut self, force: bool) -> bool {
        let now = Instant::now();
        let due = match self.last {
            None => true,
            Some(last) => force || now.duration_since(last) >= self.interval,
        };
        if due {
            self.last = Some(now);
        }
        due
    }
}

impl Default for EmitThrottle {
    fn default() -> Self {
        Self::new(Duration::from_millis(250))
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn local_now() -> chrono::DateTime<Local> {
    Local::now()
}

/// Write a file by first writing a sibling temp file, then replacing the target.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::internal(
            t!("util.write_file_failed", error = err.to_string()).to_string(),
        ));
    }
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let data = fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> AppResult<()> {
    let data = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &data)
}

/// Replace characters that are illegal in Windows file names and trim trailing dots/spaces.
pub fn sanitize_filename(input: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let bad = matches!(
            ch,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'
        ) || ch.is_control();
        if bad {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_end_matches(['.', ' ']).trim();
    let mut result: String = trimmed.chars().take(120).collect();
    if result.is_empty() {
        result = fallback.to_string();
    }
    // Windows reserved device names.
    let upper = result.to_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&base) {
        result = format!("_{result}");
    }
    result
}

/// Render the output file stem template. Supported tokens:
/// {date} {time} {datetime} {title} {author} {quality} {plugin}
pub fn render_filename_template(
    template: &str,
    title: &str,
    author: &str,
    quality: &str,
    plugin: &str,
    at: chrono::DateTime<Local>,
) -> String {
    let mut out = template.to_string();
    let replacements = [
        ("{date}", at.format("%Y%m%d").to_string()),
        ("{time}", at.format("%H%M%S").to_string()),
        ("{datetime}", at.format("%Y%m%d-%H%M%S").to_string()),
        ("{title}", title.to_string()),
        ("{author}", author.to_string()),
        ("{quality}", quality.to_string()),
        ("{plugin}", plugin.to_string()),
    ];
    for (token, value) in replacements {
        out = out.replace(token, &value);
    }
    sanitize_filename(&out, &format!("recording-{}", at.format("%Y%m%d-%H%M%S")))
}

/// Pick a non-existing output path in `dir` by appending " (2)", " (3)" ...
pub fn unique_output_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    candidate
}

/// Resolve a path inside `root`, rejecting traversal and absolute paths.
pub fn safe_join(root: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() {
        return None;
    }
    let rel = Path::new(relative);
    if rel.is_absolute() {
        return None;
    }
    let mut out = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(part) => out.push(part),
            _ => return None,
        }
    }
    Some(out)
}

pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn sanitize_strips_illegal_chars_and_reserved_names() {
        assert_eq!(sanitize_filename("a/b:c*d?", "x"), "a_b_c_d_");
        assert_eq!(sanitize_filename("CON", "x"), "_CON");
        assert_eq!(sanitize_filename("  ...  ", "fallback"), "fallback");
        assert_eq!(sanitize_filename("标题 直播", "x"), "标题 直播");
    }

    #[test]
    fn template_renders_tokens() {
        let at = Local.with_ymd_and_hms(2026, 3, 4, 5, 6, 7).unwrap();
        let rendered = render_filename_template(
            "{date}-{time}-{author}-{title}-{quality}",
            "晚间/直播",
            "主播",
            "1080P",
            "Demo",
            at,
        );
        assert_eq!(rendered, "20260304-050607-主播-晚间_直播-1080P");
    }

    #[test]
    fn safe_join_rejects_traversal() {
        let root = Path::new("C:/plugins/x");
        assert!(safe_join(root, "../evil.js").is_none());
        assert!(safe_join(root, "C:/Windows/win.ini").is_none());
        assert!(safe_join(root, "dist/index.js").is_some());
    }

    #[test]
    fn emit_throttle_allows_first_forced_and_due_events() {
        let mut throttle = EmitThrottle::new(Duration::from_millis(200));
        assert!(throttle.ready(false));
        assert!(!throttle.ready(false));
        assert!(throttle.ready(true));
        assert!(!throttle.ready(false));
        std::thread::sleep(Duration::from_millis(220));
        assert!(throttle.ready(false));
    }
}
