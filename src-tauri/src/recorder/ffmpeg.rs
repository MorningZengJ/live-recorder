use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::net::FfmpegProxyPlan;
use crate::plugins::models::StreamQuality;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Container choice for the single-file capture used by finite-length qualities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectCaptureKind {
    /// Audio-only media saved directly into an MP4/M4A audio container.
    AudioM4a,
    /// Audio-only media in a permissive Matroska audio container (codecs MP4 cannot hold).
    AudioMka,
    /// Video (or unprobeable) media in a single MPEG-TS file.
    VideoTs,
}

impl DirectCaptureKind {
    /// File name inside the run directory. Audio files use the `.m4a` / `.mka` extensions and
    /// are remuxed from the file directly; the TS variant is read through the HLS playlist.
    pub fn file_name(self) -> &'static str {
        match self {
            DirectCaptureKind::AudioM4a => "seg_000000.m4a",
            DirectCaptureKind::AudioMka => "seg_000000.mka",
            DirectCaptureKind::VideoTs => "seg_000000.ts",
        }
    }
}

/// ffmpeg's HLS demuxer defaults `seg_max_retry` to 0, so a single failed segment fetch (5xx,
/// connection reset, read timeout) makes it skip the whole source segment and move on. Retrying
/// a few times closes transient gaps instead of shortening the recording by a few seconds.
const HLS_SEG_MAX_RETRY: u32 = 5;

/// Whether ffmpeg will open `input_url` with the HLS demuxer. HLS demuxer options must not be
/// passed for other inputs: ffmpeg rejects unknown input options with "Option not found".
pub(crate) fn is_hls_input(quality: &StreamQuality, input_url: &str) -> bool {
    if quality.segment_decrypt.is_some() {
        return true;
    }
    let path = input_url
        .split(['?', '#'])
        .next()
        .unwrap_or(input_url)
        .to_ascii_lowercase();
    if path.ends_with(".m3u8") || path.ends_with(".m3u") {
        return true;
    }
    if let Some((_, ext)) = path.rsplit_once('.') {
        // A concrete media extension means ffmpeg picks a non-HLS demuxer even when the plugin
        // labels the quality as "hls" (e.g. a finite `.aac`/`.mp4` capture).
        if matches!(
            ext,
            "aac"
                | "mp3"
                | "mp4"
                | "m4a"
                | "m4s"
                | "mka"
                | "mkv"
                | "ts"
                | "flac"
                | "ogg"
                | "wav"
                | "flv"
        ) {
            return false;
        }
    }
    quality.protocol.eq_ignore_ascii_case("hls")
}

/// Compose the `-headers` value (Referer/Origin only) accepted by ffmpeg and ffprobe.
pub(crate) fn header_lines(headers: &std::collections::BTreeMap<String, String>) -> String {
    let mut header_lines = String::new();
    for (name, value) in headers {
        if matches!(name.as_str(), "Referer" | "Origin") {
            header_lines.push_str(name);
            header_lines.push_str(": ");
            header_lines.push_str(value);
            header_lines.push_str("\r\n");
        }
    }
    header_lines
}

/// Append the shared input policy (protocol whitelist, proxy, reconnect, headers) and the input
/// URL to a capture command.
fn push_input_args(
    cmd: &mut Command,
    quality: &StreamQuality,
    proxy: &FfmpegProxyPlan,
    input_url: &str,
    live_start_index: Option<i32>,
) {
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
    if input_url.starts_with("http://") || input_url.starts_with("https://") {
        cmd.arg("-reconnect").arg("1");
        cmd.arg("-reconnect_streamed").arg("1");
        cmd.arg("-reconnect_delay_max").arg("5");
        cmd.arg("-rw_timeout").arg("15000000");
    }
    if let Some(ua) = quality.headers.get("User-Agent") {
        cmd.arg("-user_agent").arg(ua);
    }
    let headers = header_lines(&quality.headers);
    if !headers.is_empty() {
        cmd.arg("-headers").arg(headers);
    }
    // Normalize timestamp jumps while copying: close forward gaps larger than 1.5s (skipped live
    // segments or source hiccups) and let ffmpeg's discontinuity handling close backward jumps.
    // The recorded TS segments then stay contiguous, which also keeps the live preview smooth.
    cmd.arg("-dts_delta_threshold").arg("1.5");
    if is_hls_input(quality, input_url) {
        cmd.arg("-seg_max_retry")
            .arg(HLS_SEG_MAX_RETRY.to_string());
        if let Some(index) = live_start_index {
            // Negative values count back from the live edge; the app picks the segment covering
            // the previous run's last captured progress so a reconnect overlaps instead of
            // skipping ahead of the live window.
            cmd.arg("-live_start_index").arg(index.to_string());
        }
    }
    cmd.arg("-i").arg(input_url);
}

/// Build the ffmpeg command for one capture run. It never re-encodes and never accepts raw
/// ffmpeg arguments from plugins: headers and protocol hints are allowlisted by the core.
pub fn build_hls_command(
    tools: &FfmpegTools,
    quality: &StreamQuality,
    segment_seconds: u32,
    run_dir: &Path,
    proxy: &FfmpegProxyPlan,
    input_override: Option<&str>,
    live_start_index: Option<i32>,
) -> Command {
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-nostats")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-y");
    let input_url = input_override.unwrap_or(&quality.url);
    push_input_args(&mut cmd, quality, proxy, input_url, live_start_index);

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

/// Build the ffmpeg command for a finite-length quality (e.g. a replay): download the whole
/// media into one file instead of cutting it into HLS segments. Audio-only media is written
/// straight into an audio container (`.m4a` / `.mka`); video media goes to a single MPEG-TS
/// file. The caller writes the run playlist once the download ends.
pub fn build_download_command(
    tools: &FfmpegTools,
    quality: &StreamQuality,
    run_dir: &Path,
    proxy: &FfmpegProxyPlan,
    input_override: Option<&str>,
    kind: DirectCaptureKind,
) -> Command {
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("warning")
        .arg("-nostats")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-y");
    let input_url = input_override.unwrap_or(&quality.url);
    push_input_args(&mut cmd, quality, proxy, input_url, None);
    match kind {
        DirectCaptureKind::AudioM4a | DirectCaptureKind::AudioMka => {
            cmd.arg("-vn").arg("-map").arg("0:a:0?");
            cmd.arg("-c").arg("copy");
            cmd.arg("-sn").arg("-dn");
            cmd.arg("-f").arg(match kind {
                DirectCaptureKind::AudioM4a => "ipod",
                _ => "matroska",
            });
        }
        DirectCaptureKind::VideoTs => {
            cmd.arg("-map").arg("0:v?").arg("-map").arg("0:a?");
            cmd.arg("-c").arg("copy");
            cmd.arg("-sn").arg("-dn");
            cmd.arg("-f").arg("mpegts");
        }
    }
    cmd.arg(run_dir.join(kind.file_name()));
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
            finite: false,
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
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            &plan,
            None,
            None,
        );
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
        let retry_idx = a.iter().position(|x| x == "-seg_max_retry").unwrap();
        assert!(retry_idx < input_idx, "retry must apply to the input");
        assert_eq!(a[retry_idx + 1], HLS_SEG_MAX_RETRY.to_string());
        assert!(!a.iter().any(|x| x == "-live_start_index"));
        // No transcoding flags are ever generated.
        assert!(!a.iter().any(|x| x == "-c:v" || x == "-c:a" || x == "-vf"));
        assert!(!a.iter().any(|x| x == "-http_proxy"));
    }

    #[test]
    fn download_command_captures_video_as_one_mpegts_file_without_hls_segmentation() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "UA/1".to_string());
        headers.insert("Referer".to_string(), "https://example.com/".to_string());
        let quality = quality("https://cdn.example.com/replay.m3u8", headers);
        let plan = proxy_plan(&ProxyConfig::Direct, &quality.url);
        let cmd = build_download_command(
            &tools(),
            &quality,
            Path::new("C:/work/run1"),
            &plan,
            None,
            DirectCaptureKind::VideoTs,
        );
        let a = args(&cmd);
        let joined = a.join(" ");
        assert!(a.contains(&"-f".to_string()));
        assert!(a.contains(&"mpegts".to_string()));
        assert!(joined.contains("-c copy"));
        assert!(joined.contains("-map 0:v?"));
        assert!(joined.contains("-map 0:a?"));
        assert!(joined.contains("seg_000000.ts"));
        assert!(!joined.contains("-hls_time"));
        assert!(!joined.contains("-hls_segment_filename"));
        assert!(!joined.contains("-hls_flags"));
        assert!(joined.contains("-protocol_whitelist http,https,tcp,tls,crypto,data"));
        assert!(a.contains(&"-user_agent".to_string()));
        assert!(a.contains(&"UA/1".to_string()));
        assert!(a.contains(&"-headers".to_string()));
        let input_idx = a.iter().position(|x| x == "-i").unwrap();
        let output_idx = a.iter().position(|x| x.ends_with("seg_000000.ts")).unwrap();
        assert!(input_idx < output_idx, "output path must follow the input");
        let retry_idx = a.iter().position(|x| x == "-seg_max_retry").unwrap();
        assert!(retry_idx < input_idx, "HLS replay must retry failed segments");
        assert!(!a.iter().any(|x| x == "-live_start_index"));
        assert_eq!(
            a.last().unwrap(),
            &Path::new("C:/work/run1")
                .join(DirectCaptureKind::VideoTs.file_name())
                .to_string_lossy()
        );
    }

    #[test]
    fn download_command_saves_audio_directly_in_an_audio_container() {
        let quality = quality("https://cdn.example.com/replay.aac", BTreeMap::new());
        let plan = proxy_plan(&ProxyConfig::Direct, &quality.url);
        for (kind, format, file) in [
            (DirectCaptureKind::AudioM4a, "ipod", "seg_000000.m4a"),
            (DirectCaptureKind::AudioMka, "matroska", "seg_000000.mka"),
        ] {
            let cmd = build_download_command(
                &tools(),
                &quality,
                Path::new("C:/work/run1"),
                &plan,
                None,
                kind,
            );
            let a = args(&cmd);
            let joined = a.join(" ");
            assert!(joined.contains("-map 0:a:0?"));
            assert!(joined.contains("-vn"));
            assert!(!joined.contains("0:v?"));
            assert!(!joined.contains("mpegts"));
            assert!(joined.contains("-c copy"));
            assert!(a.iter().any(|arg| arg == format));
            assert!(a.iter().any(|arg| arg.ends_with(file)), "output: {joined}");
            assert!(
                !joined.contains("-hls_time") && !joined.contains("-hls_segment_filename"),
                "audio download must not be segmented"
            );
            assert!(
                !a.iter().any(|arg| arg == "-seg_max_retry"),
                "non-HLS input must not receive HLS demuxer options"
            );
        }
    }

    #[test]
    fn command_passes_proxy_to_ffmpeg() {
        let quality = quality("https://cdn.example.com/live.m3u8", BTreeMap::new());
        let plan = proxy_plan(&custom_proxy("http://127.0.0.1:7897"), &quality.url);
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            &plan,
            None,
            None,
        );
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
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            &plan,
            None,
            None,
        );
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
            None,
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

    #[test]
    fn live_start_index_is_forwarded_for_hls_inputs_only() {
        let quality = quality("https://cdn.example.com/live.m3u8", BTreeMap::new());
        let plan = proxy_plan(&ProxyConfig::Direct, &quality.url);
        let cmd = build_hls_command(
            &tools(),
            &quality,
            4,
            Path::new("C:/work/run1"),
            &plan,
            None,
            Some(-2),
        );
        let a = args(&cmd);
        let input_idx = a.iter().position(|x| x == "-i").unwrap();
        let start_idx = a.iter().position(|x| x == "-live_start_index").unwrap();
        assert!(start_idx < input_idx);
        assert_eq!(a[start_idx + 1], "-2");

        let mut audio = quality.clone();
        audio.url = "https://cdn.example.com/audio.aac".into();
        audio.protocol = "hls".into();
        let plan = proxy_plan(&ProxyConfig::Direct, &audio.url);
        let cmd = build_hls_command(
            &tools(),
            &audio,
            4,
            Path::new("C:/work/run1"),
            &plan,
            None,
            Some(-2),
        );
        let a = args(&cmd);
        assert!(
            !a.iter().any(|x| x == "-live_start_index" || x == "-seg_max_retry"),
            "non-HLS input must not receive HLS demuxer options"
        );
    }

    #[test]
    fn hls_input_detection_handles_extensions_and_protocol() {
        let mut q = quality("https://cdn.example.com/live.m3u8?token=abc", BTreeMap::new());
        assert!(is_hls_input(&q, &q.url));
        q.protocol = "auto".into();
        q.url = "https://cdn.example.com/stream?token=abc".into();
        assert!(!is_hls_input(&q, &q.url));
        q.protocol = "hls".into();
        assert!(is_hls_input(&q, &q.url));
        q.protocol = "auto".into();
        q.url = "https://cdn.example.com/replay.aac?token=abc".into();
        assert!(!is_hls_input(&q, &q.url));
        q.url = "http://127.0.0.1:43210/hls/token/live.m3u8".into();
        assert!(is_hls_input(&q, &q.url));
        q.segment_decrypt = Some(crate::plugins::models::SegmentDecryptSpec {
            scheme: "mouflon-v2".into(),
            pairs: Vec::new(),
        });
        q.url = "https://cdn.example.com/variant".into();
        assert!(is_hls_input(&q, &q.url));
    }
}
