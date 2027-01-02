use crate::ffmpeg::manager::hidden_command;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProbeInfo {
    #[serde(default)]
    pub duration_ms: i64,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub streams: usize,
}

#[derive(Deserialize)]
struct FfprobeOut {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: FfprobeFormat,
}

#[derive(Deserialize, Default)]
struct FfprobeStream {
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    avg_frame_rate: Option<String>,
    #[serde(default)]
    r_frame_rate: Option<String>,
    #[serde(default)]
    sample_rate: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    disposition: FfprobeDisposition,
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize, Default)]
struct FfprobeDisposition {
    #[serde(default)]
    attached_pic: i32,
}

#[derive(Deserialize, Default)]
struct FfprobeSideData {
    #[serde(default)]
    rotation: Option<f64>,
}

#[derive(Deserialize, Default)]
struct FfprobeFormat {
    #[serde(default)]
    duration: Option<String>,
}

fn parse_fps(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let fps = if let Some((num, den)) = trimmed.split_once('/') {
        let n: f64 = num.parse().ok()?;
        let d: f64 = den.parse().ok()?;
        if d == 0.0 {
            return None;
        }
        n / d
    } else {
        trimmed.parse().ok()?
    };
    if fps.is_finite() && fps > 0.0 {
        Some(fps)
    } else {
        None
    }
}

fn stream_rotation(stream: &FfprobeStream) -> f64 {
    if let Some(rot) = stream
        .side_data_list
        .iter()
        .filter_map(|s| s.rotation)
        .find(|r| r.is_finite())
    {
        return rot;
    }
    stream
        .tags
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("rotate"))
        .and_then(|(_, v)| v.parse::<f64>().ok())
        .filter(|r| r.is_finite())
        .unwrap_or(0.0)
}

/// Probe a media file with ffprobe and extract the fields needed by recording finalization
/// and the library editor.
pub fn probe_media(ffprobe: &Path, path: &Path) -> Result<ProbeInfo, String> {
    let output = hidden_command(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| t!("ffmpeg.ffprobe_run_failed", error = e).to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    parse_probe_output(&output.stdout)
}

/// Probe a remote URL with the same input policy (protocol whitelist, proxy, headers, timeout)
/// as the capture ffmpeg process. Returns None on any failure so callers can fall back to the
/// generic capture path.
pub fn probe_remote_media(
    ffprobe: &Path,
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
    proxy: &crate::net::FfmpegProxyPlan,
) -> Option<ProbeInfo> {
    let mut cmd = hidden_command(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]);
    let protocol_whitelist = if proxy.allow_httpproxy {
        "http,https,tcp,tls,crypto,data,httpproxy"
    } else {
        "http,https,tcp,tls,crypto,data"
    };
    cmd.arg("-protocol_whitelist").arg(protocol_whitelist);
    if let Some(proxy_url) = &proxy.http_proxy {
        cmd.arg("-http_proxy").arg(proxy_url);
    }
    for name in &proxy.env_remove {
        cmd.env_remove(name);
    }
    for (name, value) in &proxy.env_set {
        cmd.env(name, value);
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        cmd.arg("-rw_timeout").arg("15000000");
    }
    if let Some(ua) = headers.get("User-Agent") {
        cmd.arg("-user_agent").arg(ua);
    }
    let header_arg = crate::recorder::ffmpeg::header_lines(headers);
    if !header_arg.is_empty() {
        cmd.arg("-headers").arg(header_arg);
    }
    // Keep the pre-download probe cheap: only enough data to identify the streams.
    cmd.arg("-probesize")
        .arg("524288")
        .arg("-analyzeduration")
        .arg("2000000");
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_probe_output(&output.stdout).ok()
}

fn parse_probe_output(stdout: &[u8]) -> Result<ProbeInfo, String> {
    let parsed: FfprobeOut = serde_json::from_slice(stdout)
        .map_err(|e| t!("ffmpeg.ffprobe_parse_failed", error = e).to_string())?;
    let mut info = ProbeInfo {
        streams: parsed.streams.len(),
        ..Default::default()
    };
    let mut max_stream_dur = 0f64;
    for s in &parsed.streams {
        if let Some(d) = s.duration.as_ref().and_then(|d| d.parse::<f64>().ok()) {
            if d.is_finite() && d > max_stream_dur {
                max_stream_dur = d;
            }
        }
        match s.codec_type.as_str() {
            "video" => {
                // Cover art is reported as a video stream with disposition attached_pic; it must
                // not make an audio-only file look like a video.
                if s.disposition.attached_pic != 0 {
                    continue;
                }
                info.has_video = true;
                if info.video_codec.is_none() {
                    info.video_codec = Some(s.codec_name.clone());
                }
                let (mut w, mut h) = (s.width.unwrap_or(0), s.height.unwrap_or(0));
                let rotation = stream_rotation(s);
                if (rotation.round() as i64).rem_euclid(180) == 90 {
                    std::mem::swap(&mut w, &mut h);
                }
                if info.width.is_none() && w > 0 && h > 0 {
                    info.width = Some(w);
                    info.height = Some(h);
                }
                if info.fps.is_none() {
                    info.fps = s
                        .avg_frame_rate
                        .as_deref()
                        .and_then(parse_fps)
                        .or_else(|| s.r_frame_rate.as_deref().and_then(parse_fps));
                }
            }
            "audio" => {
                info.has_audio = true;
                if info.audio_codec.is_none() {
                    info.audio_codec = Some(s.codec_name.clone());
                }
                if info.sample_rate.is_none() {
                    info.sample_rate = s
                        .sample_rate
                        .as_deref()
                        .and_then(|v| v.parse::<u32>().ok())
                        .filter(|v| *v > 0);
                }
                if info.channels.is_none() {
                    info.channels = s.channels.filter(|v| *v > 0);
                }
            }
            _ => {}
        }
    }
    let format_dur = parsed
        .format
        .duration
        .as_ref()
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(0.0);
    let dur = format_dur.max(max_stream_dur);
    info.duration_ms = (dur * 1000.0).round() as i64;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frame_rates() {
        assert_eq!(parse_fps("30/1"), Some(30.0));
        assert!((parse_fps("24000/1001").unwrap() - 23.976).abs() < 0.01);
        assert_eq!(parse_fps("0/0"), None);
        assert_eq!(parse_fps(""), None);
        assert_eq!(parse_fps("not-a-rate"), None);
    }
}
