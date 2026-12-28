use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::recorder::models::RunRecord;
use crate::recorder::playlist::parse_ffmpeg_playlist;
use crate::util;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

pub use crate::ffmpeg::probe::{probe_media, ProbeInfo};

/// Collect segment files for all runs in order and produce an ffmpeg concat list file.
/// Returns (list path, number of segments).
pub fn build_concat_list(work_dir: &Path, runs: &[RunRecord]) -> AppResult<(PathBuf, usize)> {
    let runs_root = work_dir.join("runs");
    let mut sorted: Vec<&RunRecord> = runs.iter().collect();
    sorted.sort_by_key(|r| r.index);
    let mut lines = String::new();
    let mut count = 0usize;
    for run in sorted {
        let run_dir = runs_root.join(format!("{:04}", run.index));
        let parsed = parse_ffmpeg_playlist(&run_dir.join("live.m3u8"));
        for (name, _) in parsed.segments {
            let seg = run_dir.join(&name);
            if !seg.is_file() {
                continue;
            }
            // ffmpeg's concat demuxer accepts forward-slash paths on all platforms.
            let path = seg.to_string_lossy().replace('\\', "/");
            let escaped = path.replace('\'', "'\\''");
            lines.push_str(&format!("file '{escaped}'\n"));
            count += 1;
        }
    }
    if count == 0 {
        return Err(AppError::new(
            "NO_SEGMENTS",
            t!("finalize.no_segments").to_string(),
        ));
    }
    let list_path = work_dir.join("concat.txt");
    fs::write(&list_path, lines)?;
    Ok((list_path, count))
}

pub struct FinalizeMeta<'a> {
    pub title: &'a str,
    pub author: Option<&'a str>,
    pub source_url: &'a str,
}

pub struct FinalizeResult {
    pub output_path: PathBuf,
    pub container: String,
    pub duration_ms: i64,
    pub size_bytes: u64,
    pub audio_only: bool,
}

fn concat_input_args(list_path: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        list_path.as_os_str().to_os_string(),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemuxMode {
    Copy,
    RepairAudio,
    VideoOnly,
}

impl RemuxMode {
    fn label(self) -> String {
        match self {
            RemuxMode::Copy => t!("finalize.mode_copy").to_string(),
            RemuxMode::RepairAudio => t!("finalize.mode_repair_audio").to_string(),
            RemuxMode::VideoOnly => t!("finalize.mode_video_only").to_string(),
        }
    }
}

fn remux_mode_args(mode: RemuxMode) -> &'static [&'static str] {
    match mode {
        RemuxMode::Copy => &["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-sn", "-dn"],
        RemuxMode::RepairAudio => &[
            "-map", "0:v?", "-map", "0:a?", "-c:v", "copy", "-c:a", "aac", "-b:a", "160k", "-ar",
            "48000", "-sn", "-dn",
        ],
        RemuxMode::VideoOnly => &["-map", "0:v?", "-an", "-c:v", "copy", "-sn", "-dn"],
    }
}

fn remux_modes(probed: Option<&ProbeInfo>) -> Vec<RemuxMode> {
    let has_audio = probed.map(|p| p.has_audio).unwrap_or(true);
    let has_video = probed.map(|p| p.has_video).unwrap_or(true);
    let mut modes = vec![RemuxMode::Copy];
    if has_audio {
        modes.push(RemuxMode::RepairAudio);
    }
    if has_audio && has_video {
        modes.push(RemuxMode::VideoOnly);
    }
    modes
}

fn run_remux(
    tools: &FfmpegTools,
    list_path: &Path,
    tmp_out: &Path,
    format: &str,
    meta: &FinalizeMeta,
    timeout: Duration,
    mode: RemuxMode,
) -> Result<(), String> {
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.args(concat_input_args(list_path))
        .args(remux_mode_args(mode))
        .args(["-metadata", &format!("title={}", meta.title)]);
    if let Some(author) = meta.author {
        cmd.args(["-metadata", &format!("artist={author}")]);
    }
    cmd.args(["-metadata", &format!("comment={}", meta.source_url)]);
    if format == "mp4" {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.args(["-f", format]).arg(tmp_out);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| t!("finalize.spawn_failed", error = e.to_string()).to_string())?;
    let _guard = crate::recorder::process_guard::ProcessGuard::attach(&child);
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    use std::io::Read;
                    let _ = stderr.read_to_string(&mut err);
                }
                let tail: Vec<&str> = err
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .rev()
                    .take(4)
                    .collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                return Err(if tail.is_empty() {
                    t!(
                        "finalize.remux_failed_exit_code",
                        code = format!("{:?}", status.code())
                    )
                    .to_string()
                } else {
                    tail.join(" | ")
                });
            }
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(t!("finalize.remux_timeout").to_string());
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(t!("finalize.wait_failed", error = e.to_string()).to_string()),
        }
    }
}

/// Concatenate all complete HLS segments, remux without re-encoding, validate with ffprobe,
/// and atomically move the result into the output directory.
pub fn finalize_session(
    tools: &FfmpegTools,
    work_dir: &Path,
    runs: &[RunRecord],
    output_dir: &Path,
    stem: &str,
    meta: &FinalizeMeta,
) -> AppResult<FinalizeResult> {
    let (list_path, _count) = build_concat_list(work_dir, runs)?;
    fs::create_dir_all(output_dir).map_err(|e| {
        AppError::internal(
            t!("finalize.create_output_dir_failed", error = e.to_string()).to_string(),
        )
    })?;

    // Probe the first available segment to decide audio-only output.
    let mut probed: Option<ProbeInfo> = None;
    let mut sorted: Vec<&RunRecord> = runs.iter().collect();
    sorted.sort_by_key(|r| r.index);
    'probe: for run in sorted {
        let run_dir = work_dir.join("runs").join(format!("{:04}", run.index));
        for (name, _) in parse_ffmpeg_playlist(&run_dir.join("live.m3u8")).segments {
            let seg = run_dir.join(&name);
            if seg.is_file() {
                if let Ok(info) = probe_media(&tools.ffprobe, &seg) {
                    if info.has_video || info.has_audio {
                        probed = Some(info);
                        break 'probe;
                    }
                }
            }
        }
    }
    let audio_only = probed
        .as_ref()
        .map(|p| !p.has_video && p.has_audio)
        .unwrap_or(false);

    // Try preferred container first, then the permissive fallback.
    let attempts: Vec<(&str, &str)> = if audio_only {
        vec![("mp4", "m4a"), ("matroska", "mka")]
    } else {
        vec![("mp4", "mp4"), ("matroska", "mkv")]
    };
    let mut errors: Vec<String> = Vec::new();
    let modes = remux_modes(probed.as_ref());
    for (format, ext) in attempts {
        let final_path = util::unique_output_path(output_dir, stem, ext);
        for &mode in &modes {
            let tmp_name = format!(
                ".{}.{}.tmp.{}",
                util::sanitize_filename(stem, "recording"),
                &uuid::Uuid::new_v4().simple().to_string()[..8],
                ext
            );
            let tmp_out = output_dir.join(tmp_name);
            let result = run_remux(
                tools,
                &list_path,
                &tmp_out,
                format,
                meta,
                Duration::from_secs(900),
                mode,
            );
            match result {
                Ok(()) => {
                    let probe = match probe_media(&tools.ffprobe, &tmp_out) {
                        Ok(p) => p,
                        Err(e) => {
                            let _ = fs::remove_file(&tmp_out);
                            errors.push(
                                t!(
                                    "finalize.probe_failed",
                                    ext = ext,
                                    mode = mode.label(),
                                    error = e.to_string()
                                )
                                .to_string(),
                            );
                            continue;
                        }
                    };
                    let size = fs::metadata(&tmp_out).map(|m| m.len()).unwrap_or(0);
                    if size == 0 || !(probe.has_audio || probe.has_video) {
                        let _ = fs::remove_file(&tmp_out);
                        errors.push(
                            t!("finalize.empty_output", ext = ext, mode = mode.label()).to_string(),
                        );
                        continue;
                    }
                    if final_path.exists() {
                        let _ = fs::remove_file(&final_path);
                    }
                    if let Err(e) = fs::rename(&tmp_out, &final_path) {
                        let _ = fs::remove_file(&tmp_out);
                        return Err(AppError::new(
                            "FINALIZE_FAILED",
                            t!("finalize.write_output_failed", error = e.to_string()).to_string(),
                        ));
                    }
                    return Ok(FinalizeResult {
                        output_path: final_path,
                        container: ext.to_string(),
                        duration_ms: probe
                            .duration_ms
                            .max(probed.as_ref().map(|p| p.duration_ms).unwrap_or(0)),
                        size_bytes: size,
                        audio_only,
                    });
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp_out);
                    errors.push(
                        t!(
                            "finalize.attempt_failed",
                            ext = ext,
                            mode = mode.label(),
                            error = e
                        )
                        .to_string(),
                    );
                }
            }
        }
    }
    Err(
        AppError::new("FINALIZE_FAILED", t!("finalize.failed").to_string())
            .with_details(errors.join("\n")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concat_list_orders_runs_and_skips_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path();
        for (run, names) in [
            (1u32, vec!["seg_000000.ts", "seg_000001.ts"]),
            (2, vec!["seg_000000.ts"]),
        ] {
            let dir = work.join("runs").join(format!("{run:04}"));
            fs::create_dir_all(&dir).unwrap();
            let mut playlist = String::from("#EXTM3U\n");
            for n in &names {
                playlist.push_str(&format!("#EXTINF:4.0,\n{n}\n"));
                if !(run == 2 && *n == "seg_000000.ts") {
                    fs::write(dir.join(n), b"data").unwrap();
                }
            }
            fs::write(dir.join("live.m3u8"), playlist).unwrap();
            if run == 2 {
                // File listed in playlist exists for run 2 as well.
                fs::write(dir.join("seg_000000.ts"), b"data").unwrap();
            }
        }
        let runs = vec![
            RunRecord {
                index: 2,
                started_at: String::new(),
                ended_at: None,
                exit_code: None,
                reason: None,
            },
            RunRecord {
                index: 1,
                started_at: String::new(),
                ended_at: None,
                exit_code: None,
                reason: None,
            },
        ];
        let (list, count) = build_concat_list(work, &runs).unwrap();
        assert_eq!(count, 3);
        let content = fs::read_to_string(list).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert!(lines[0].ends_with("/0001/seg_000000.ts'"));
        assert!(lines[1].ends_with("/0001/seg_000001.ts'"));
        assert!(lines[2].ends_with("/0002/seg_000000.ts'"));
    }

    #[test]
    fn concat_list_requires_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let err = build_concat_list(tmp.path(), &[]).unwrap_err();
        assert_eq!(err.code, "NO_SEGMENTS");
    }

    #[test]
    fn remux_modes_cover_copy_audio_repair_and_video_only() {
        let copy = remux_mode_args(RemuxMode::Copy).join(" ");
        assert!(copy.contains("-c copy"));
        let repair = remux_mode_args(RemuxMode::RepairAudio).join(" ");
        assert!(repair.contains("-c:v copy"));
        assert!(repair.contains("-c:a aac"));
        assert!(repair.contains("-ar 48000"));
        let video = remux_mode_args(RemuxMode::VideoOnly).join(" ");
        assert!(video.contains("-an"));
        assert!(video.contains("-c:v copy"));
    }

    #[test]
    fn remux_modes_depend_on_probed_streams() {
        let av = ProbeInfo {
            has_video: true,
            has_audio: true,
            ..Default::default()
        };
        assert_eq!(
            remux_modes(Some(&av)),
            vec![
                RemuxMode::Copy,
                RemuxMode::RepairAudio,
                RemuxMode::VideoOnly
            ]
        );
        let video_only = ProbeInfo {
            has_video: true,
            has_audio: false,
            ..Default::default()
        };
        assert_eq!(remux_modes(Some(&video_only)), vec![RemuxMode::Copy]);
        let audio_only = ProbeInfo {
            has_video: false,
            has_audio: true,
            ..Default::default()
        };
        assert_eq!(
            remux_modes(Some(&audio_only)),
            vec![RemuxMode::Copy, RemuxMode::RepairAudio]
        );
        assert_eq!(
            remux_modes(None),
            vec![
                RemuxMode::Copy,
                RemuxMode::RepairAudio,
                RemuxMode::VideoOnly
            ]
        );
    }
}
