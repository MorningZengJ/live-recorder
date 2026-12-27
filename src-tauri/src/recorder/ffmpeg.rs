use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::plugins::models::StreamQuality;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Build the ffmpeg command for one capture run. It never re-encodes and never accepts raw
/// ffmpeg arguments from plugins: headers and protocol hints are allowlisted by the core.
pub fn build_hls_command(
    tools: &FfmpegTools,
    quality: &StreamQuality,
    segment_seconds: u32,
    run_dir: &Path,
    proxy: Option<&str>,
    input_override: Option<&str>,
) -> Command {
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-nostats")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-y");
    // Input network policy. The Mouflon rewrite input is a localhost HTTP URL served by the
    // app's media server; its rewritten segment URLs are validated http/https by the rewriter.
    let protocol_whitelist = if proxy.is_some() {
        "http,https,tcp,tls,crypto,data,httpproxy"
    } else {
        "http,https,tcp,tls,crypto,data"
    };
    cmd.arg("-protocol_whitelist").arg(protocol_whitelist);
    if let Some(proxy) = proxy {
        cmd.arg("-http_proxy").arg(proxy);
    }
    let input_url = input_override.unwrap_or(&quality.url);
    if input_url.starts_with("http://") || input_url.starts_with("https://") {
        cmd.arg("-reconnect").arg("1");
        cmd.arg("-reconnect_streamed").arg("1");
        cmd.arg("-reconnect_delay_max").arg("5");
        cmd.arg("-rw_timeout").arg("15000000");
    }
    if let Some(ua) = quality.headers.get("User-Agent") {
        cmd.arg("-user_agent").arg(ua);
    }
    let mut header_lines = String::new();
    for (name, value) in &quality.headers {
        if name == "User-Agent" {
            continue;
        }
        if matches!(name.as_str(), "Referer" | "Origin") {
            header_lines.push_str(name);
            header_lines.push_str(": ");
            header_lines.push_str(value);
            header_lines.push_str("\r\n");
        }
    }
    if !header_lines.is_empty() {
        cmd.arg("-headers").arg(header_lines);
    }
    cmd.arg("-i").arg(input_url);

    let playlist = run_dir.join("live.m3u8");
    let segment_pattern = run_dir.join("seg_%06d.ts");
    cmd.arg("-map").arg("0:v?").arg("-map").arg("0:a?");
    cmd.arg("-c").arg("copy");
    cmd.arg("-sn").arg("-dn");
    cmd.arg("-f").arg("hls");
    cmd.arg("-hls_time")
        .arg(segment_seconds.clamp(2, 10).to_string());
    cmd.arg("-hls_list_size").arg("0");
    cmd.arg("-hls_flags").arg("temp_file+independent_segments");
    cmd.arg("-hls_segment_type").arg("mpegts");
    cmd.arg("-hls_segment_filename").arg(&segment_pattern);
    cmd.arg(&playlist);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub fn spawn_child(mut cmd: Command) -> std::io::Result<Child> {
    cmd.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::manager::FfmpegTools;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn tools() -> FfmpegTools {
        FfmpegTools {
            ffmpeg: PathBuf::from("ffmpeg"),
            ffprobe: PathBuf::from("ffprobe"),
            version: "test".into(),
            source: "test".into(),
            managed_version: None,
        }
    }

    fn args(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn command_is_copy_only_and_allowlists_headers() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "UA/1".to_string());
        headers.insert("Referer".to_string(), "https://example.com/".to_string());
        headers.insert("Origin".to_string(), "https://example.com".to_string());
        let quality = StreamQuality {
            id: "1080p".into(),
            label: "1080P".into(),
            url: "https://cdn.example.com/live.m3u8".into(),
            protocol: "hls".into(),
            headers,
            segment_decrypt: None,
        };
        let cmd = build_hls_command(&tools(), &quality, 4, Path::new("C:/work/run1"), None, None);
        let a = args(&cmd);
        let joined = a.join(" ");
        assert!(joined.contains("-c copy"));
        assert!(joined.contains("-protocol_whitelist http,https,tcp,tls,crypto,data"));
        assert!(!joined.contains("file,"));
        assert!(a.contains(&"-user_agent".to_string()));
        assert!(a.contains(&"UA/1".to_string()));
        let headers_arg_idx = a.iter().position(|x| x == "-headers").unwrap();
        let header_arg = &a[headers_arg_idx + 1];
        assert!(header_arg.contains("Referer: https://example.com/\r\n"));
        assert!(header_arg.contains("Origin: https://example.com\r\n"));
        assert!(joined.contains("-hls_list_size 0"));
        assert!(joined.contains("-hls_flags temp_file+independent_segments"));
        // No transcoding flags are ever generated.
        assert!(!a.iter().any(|x| x == "-c:v" || x == "-c:a" || x == "-vf"));
    }

    #[test]
    fn command_passes_proxy_to_ffmpeg() {
        let quality = StreamQuality {
            id: "q".into(),
            label: "Q".into(),
            url: "https://cdn.example.com/live.m3u8".into(),
            protocol: "hls".into(),
            headers: BTreeMap::new(),
            segment_decrypt: None,
        };
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            Some("http://127.0.0.1:7897"),
            None,
        );
        let a = args(&cmd);
        let joined = a.join(" ");
        assert!(joined.contains("-protocol_whitelist http,https,tcp,tls,crypto,data,httpproxy"));
        let http_idx = a.iter().position(|x| x == "-http_proxy").unwrap();
        assert_eq!(a[http_idx + 1], "http://127.0.0.1:7897".to_string());
        assert!(!a.iter().any(|x| x == "-https_proxy"));
    }

    #[test]
    fn input_override_switches_ffmpeg_to_local_rewritten_playlist() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "UA/1".to_string());
        headers.insert("Referer".to_string(), "https://example.com/".to_string());
        let quality = StreamQuality {
            id: "source".into(),
            label: "Source".into(),
            url: "https://cdn.example.com/live.m3u8".into(),
            protocol: "hls".into(),
            headers,
            segment_decrypt: None,
        };
        let local = "http://127.0.0.1:43210/hls/token/live.m3u8";
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            Some("http://127.0.0.1:7897"),
            Some(local),
        );
        let a = args(&cmd);
        let joined = a.join(" ");
        assert!(joined.contains("-protocol_whitelist http,https,tcp,tls,crypto,data,httpproxy"));
        let input_idx = a.iter().position(|x| x == "-i").unwrap();
        assert_eq!(a[input_idx + 1], local.to_string());
        assert!(!a.contains(&"https://cdn.example.com/live.m3u8".to_string()));
        assert!(!joined.contains("file,"));
        assert!(joined.contains("-http_proxy http://127.0.0.1:7897"));
        assert!(joined.contains("-user_agent UA/1"));
        assert!(joined.contains("-reconnect 1"));
    }
}
