use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::net::FfmpegProxyPlan;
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
    proxy: &FfmpegProxyPlan,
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
    let protocol_whitelist = if proxy.allow_httpproxy {
        "http,https,tcp,tls,crypto,data,httpproxy"
    } else {
        "http,https,tcp,tls,crypto,data"
    };
    cmd.arg("-protocol_whitelist").arg(protocol_whitelist);
    if let Some(proxy_url) = &proxy.http_proxy {
        cmd.arg("-http_proxy").arg(proxy_url);
    }
    // The child's proxy environment is fully controlled by the plan so inherited
    // variables can neither leak into Direct mode nor override the configured proxy.
    for name in &proxy.env_remove {
        cmd.env_remove(name);
    }
    for (name, value) in &proxy.env_set {
        cmd.env(name, value);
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
    // Normalize timestamp jumps while copying: close forward gaps larger than 1.5s (skipped live
    // segments or source hiccups) and let ffmpeg's discontinuity handling close backward jumps.
    // The recorded TS segments then stay contiguous, which also keeps the live preview smooth.
    cmd.arg("-dts_delta_threshold").arg("1.5");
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
    use crate::net::ffmpeg::plan as proxy_plan;
    use crate::net::{CustomProxy, ProxyConfig, ProxyMode, ProxyProfile};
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

    fn quality(url: &str, headers: BTreeMap<String, String>) -> StreamQuality {
        StreamQuality {
            id: "q".into(),
            label: "Q".into(),
            url: url.into(),
            protocol: "hls".into(),
            headers,
            segment_decrypt: None,
        }
    }

    fn custom_proxy(url: &str) -> ProxyConfig {
        ProxyConfig::Custom(
            CustomProxy::from_profile(
                &ProxyProfile {
                    mode: ProxyMode::Custom,
                    url: url.into(),
                    ..ProxyProfile::default()
                },
                None,
            )
            .unwrap(),
        )
    }

    // Windows environment variables are case-insensitive, so compare names accordingly.
    fn env_value(cmd: &Command, name: &str) -> Option<String> {
        cmd.get_envs().find_map(|(key, value)| {
            if key.to_string_lossy().eq_ignore_ascii_case(name) {
                value.map(|value| value.to_string_lossy().to_string())
            } else {
                None
            }
        })
    }

    fn env_removed(cmd: &Command, name: &str) -> bool {
        cmd.get_envs().any(|(key, value)| {
            key.to_string_lossy().eq_ignore_ascii_case(name) && value.is_none()
        })
    }

    #[test]
    fn command_is_copy_only_and_allowlists_headers() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "UA/1".to_string());
        headers.insert("Referer".to_string(), "https://example.com/".to_string());
        headers.insert("Origin".to_string(), "https://example.com".to_string());
        let quality = quality("https://cdn.example.com/live.m3u8", headers);
        let plan = proxy_plan(&ProxyConfig::Direct, &quality.url);
        let cmd = build_hls_command(&tools(), &quality, 4, Path::new("C:/work/run1"), &plan, None);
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
        let input_idx = a.iter().position(|x| x == "-i").unwrap();
        let threshold_idx = a.iter().position(|x| x == "-dts_delta_threshold").unwrap();
        assert!(
            threshold_idx < input_idx,
            "threshold must apply to the input"
        );
        assert_eq!(a[threshold_idx + 1], "1.5");
        // No transcoding flags are ever generated.
        assert!(!a.iter().any(|x| x == "-c:v" || x == "-c:a" || x == "-vf"));
        assert!(!a.iter().any(|x| x == "-http_proxy"));
    }

    #[test]
    fn command_passes_proxy_to_ffmpeg() {
        let quality = quality("https://cdn.example.com/live.m3u8", BTreeMap::new());
        let plan = proxy_plan(&custom_proxy("http://127.0.0.1:7897"), &quality.url);
        let cmd = build_hls_command(&tools(), &quality, 4, Path::new("C:/work/run1"), &plan, None);
        let a = args(&cmd);
        let joined = a.join(" ");
        assert!(joined.contains("-protocol_whitelist http,https,tcp,tls,crypto,data,httpproxy"));
        let http_idx = a.iter().position(|x| x == "-http_proxy").unwrap();
        assert_eq!(a[http_idx + 1], "http://127.0.0.1:7897".to_string());
        assert!(!a.iter().any(|x| x == "-https_proxy"));
        assert_eq!(
            env_value(&cmd, "no_proxy").as_deref(),
            Some("localhost,127.0.0.1,::1")
        );
        assert!(env_removed(&cmd, "http_proxy"));
        assert!(env_removed(&cmd, "HTTP_PROXY"));
    }

    #[test]
    fn command_direct_removes_inherited_proxy_environment() {
        let quality = quality("https://cdn.example.com/live.m3u8", BTreeMap::new());
        let plan = proxy_plan(&ProxyConfig::Direct, &quality.url);
        let cmd = build_hls_command(&tools(), &quality, 4, Path::new("C:/work/run1"), &plan, None);
        let a = args(&cmd);
        assert!(!a.iter().any(|x| x == "-http_proxy"));
        for name in [
            "http_proxy",
            "HTTP_PROXY",
            "https_proxy",
            "HTTPS_PROXY",
            "no_proxy",
            "NO_PROXY",
        ] {
            assert!(env_removed(&cmd, name), "{name} should be removed");
            assert!(env_value(&cmd, name).is_none(), "{name} should not be set");
        }
    }

    #[test]
    fn input_override_switches_ffmpeg_to_local_rewritten_playlist() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "UA/1".to_string());
        headers.insert("Referer".to_string(), "https://example.com/".to_string());
        let quality = quality("https://cdn.example.com/live.m3u8", headers);
        let local = "http://127.0.0.1:43210/hls/token/live.m3u8";
        let plan = proxy_plan(&custom_proxy("http://127.0.0.1:7897"), local);
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            &plan,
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
        // The local playlist must bypass the proxy while remote segments still use it.
        assert_eq!(
            env_value(&cmd, "no_proxy").as_deref(),
            Some("localhost,127.0.0.1,::1")
        );
    }
}
