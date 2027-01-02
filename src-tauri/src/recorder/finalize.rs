use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::ffmpeg::progress::{ProgressParser, ProgressSample};
use crate::recorder::models::{FinalizePhase, FinalizeProgress, RemuxModeKind, RunRecord};
use crate::recorder::playlist::{is_safe_segment_name, parse_ffmpeg_playlist};
use crate::util;
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub use crate::ffmpeg::probe::{probe_media, ProbeInfo};

/// Collect segment files for all runs in order and write a VOD HLS playlist for the finalize
/// ffmpeg to read with the HLS demuxer. Feeding the recorded segments back through the HLS
/// demuxer keeps their original, continuous timestamps instead of re-offsetting every segment
/// like the concat demuxer does (which leaves gaps at every segment boundary because audio and
/// video do not end at the same instant inside a TS segment). Relative URIs are used so Windows
/// drive letters are never mistaken for URL schemes.
/// Returns (playlist path, number of segments, expected total duration in milliseconds).
pub fn build_finalize_playlist(
    work_dir: &Path,
    runs: &[RunRecord],
) -> AppResult<(PathBuf, usize, i64)> {
    let runs_root = work_dir.join("runs");
    let mut sorted: Vec<&RunRecord> = runs.iter().collect();
    sorted.sort_by_key(|r| r.index);
    let mut entries: Vec<(String, f64, bool)> = Vec::new();
    let mut duration_ms = 0i64;
    let mut last_run: Option<u32> = None;
    for run in sorted {
        let run_dir = runs_root.join(format!("{:04}", run.index));
        let parsed = parse_ffmpeg_playlist(&run_dir.join("live.m3u8"));
        let run_changed = last_run.is_some_and(|prev| prev != run.index);
        let mut first_entry_in_run = true;
        let mut listed: HashSet<String> = HashSet::new();
        let mut fallback_duration = 1.0;
        for seg in parsed.segments {
            let seg_path = run_dir.join(&seg.name);
            if !seg_path.is_file() {
                continue;
            }
            let valid_duration = seg.duration.is_finite() && seg.duration > 0.0;
            if valid_duration {
                duration_ms += (seg.duration * 1000.0).round() as i64;
                fallback_duration = seg.duration;
            }
            entries.push((
                format!("runs/{:04}/{}", run.index, seg.name),
                if valid_duration { seg.duration } else { 1.0 },
                (run_changed && first_entry_in_run) || seg.discontinuity,
            ));
            listed.insert(seg.name);
            first_entry_in_run = false;
            last_run = Some(run.index);
        }
        // Recover complete segments ffmpeg already renamed on disk but had not yet written into
        // `live.m3u8` when the process was killed (temp_file only renames finished segments).
        let mut orphans: Vec<(u64, String)> = Vec::new();
        if let Ok(read_dir) = fs::read_dir(&run_dir) {
            for entry in read_dir.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if listed.contains(&name)
                    || !is_safe_segment_name(&name)
                    || !entry.path().is_file()
                {
                    continue;
                }
                orphans.push((segment_number(&name).unwrap_or(u64::MAX), name));
            }
        }
        orphans.sort();
        for (_, name) in orphans {
            duration_ms += (fallback_duration * 1000.0).round() as i64;
            entries.push((
                format!("runs/{:04}/{}", run.index, name),
                fallback_duration,
                run_changed && first_entry_in_run,
            ));
            first_entry_in_run = false;
            last_run = Some(run.index);
        }
    }
    if entries.is_empty() {
        return Err(AppError::new(
            "NO_SEGMENTS",
            t!("finalize.no_segments").to_string(),
        ));
    }
    let max_duration = entries
        .iter()
        .map(|(_, duration, _)| *duration)
        .fold(1.0_f64, f64::max);
    let target_duration = max_duration.ceil().max(1.0) as u64;
    let mut playlist = String::new();
    playlist.push_str("#EXTM3U\n");
    playlist.push_str("#EXT-X-VERSION:3\n");
    playlist.push_str(&format!("#EXT-X-TARGETDURATION:{target_duration}\n"));
    playlist.push_str("#EXT-X-MEDIA-SEQUENCE:0\n");
    playlist.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");
    playlist.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
    for (uri, duration, discontinuity) in &entries {
        if *discontinuity {
            playlist.push_str("#EXT-X-DISCONTINUITY\n");
        }
        playlist.push_str(&format!("#EXTINF:{duration:.3},\n{uri}\n"));
    }
    playlist.push_str("#EXT-X-ENDLIST\n");
    let playlist_path = work_dir.join("finalize.m3u8");
    fs::write(&playlist_path, playlist)?;
    Ok((playlist_path, entries.len(), duration_ms))
}

/// Numeric index of an ffmpeg HLS segment file (`seg_000012.ts` -> 12).
fn segment_number(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("seg_")?;
    let digits = rest.split('.').next()?;
    digits.parse::<u64>().ok()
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

fn hls_input_args(playlist_path: &Path) -> Vec<std::ffi::OsString> {
    // The HLS demuxer resolves relative segment URIs against the playlist URL; passing forward
    // slashes keeps that resolution working on Windows regardless of DOS path handling.
    let playlist_arg = playlist_path.to_string_lossy().replace('\\', "/");
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        // Close forward timestamp gaps left by skipped live segments or source hiccups, and let
        // ffmpeg's discontinuity handling join reconnected runs seamlessly. The HLS demuxer is
        // flagged AVFMT_TS_DISCONT, so this option applies to the recorded TS packets.
        "-dts_delta_threshold".into(),
        "1.5".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-f".into(),
        "hls".into(),
        "-i".into(),
        playlist_arg.into(),
    ]
}

/// Input args for a finite audio download: the single `.m4a` / `.mka` file is read directly
/// instead of through the HLS demuxer.
fn direct_input_args(file_path: &Path) -> Vec<std::ffi::OsString> {
    let file_arg = file_path.to_string_lossy().replace('\\', "/");
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        file_arg.into(),
    ]
}

fn finalize_input_args(path: &Path, direct_file: bool) -> Vec<std::ffi::OsString> {
    if direct_file {
        direct_input_args(path)
    } else {
        hls_input_args(path)
    }
}

/// Where the finalize ffmpeg reads its input from.
enum FinalizeInput {
    /// VOD HLS playlist built from recorded TS segments.
    Playlist(PathBuf),
    /// A single downloaded audio file read directly.
    File(PathBuf),
}

impl FinalizeInput {
    fn path(&self) -> &Path {
        match self {
            FinalizeInput::Playlist(path) | FinalizeInput::File(path) => path,
        }
    }

    fn is_direct_file(&self) -> bool {
        matches!(self, FinalizeInput::File(_))
    }
}

/// A finite audio download is stored as a single `.m4a` / `.mka` file listed in the run
/// playlist. Returns that file when the captured runs are exactly one such file; TS captures
/// keep using the HLS playlist path.
fn direct_capture_source(work_dir: &Path, runs: &[RunRecord]) -> Option<PathBuf> {
    let runs_root = work_dir.join("runs");
    let mut sorted: Vec<&RunRecord> = runs.iter().collect();
    sorted.sort_by_key(|r| r.index);
    let mut source: Option<PathBuf> = None;
    for run in sorted {
        let run_dir = runs_root.join(format!("{:04}", run.index));
        for seg in parse_ffmpeg_playlist(&run_dir.join("live.m3u8")).segments {
            if !(seg.name.ends_with(".m4a") || seg.name.ends_with(".mka")) {
                return None;
            }
            let path = run_dir.join(&seg.name);
            if !path.is_file() {
                continue;
            }
            if source.is_some() {
                return None;
            }
            source = Some(path);
        }
    }
    source
}

fn probe_first_segment(
    tools: &FfmpegTools,
    work_dir: &Path,
    runs: &[RunRecord],
) -> Option<ProbeInfo> {
    let mut sorted: Vec<&RunRecord> = runs.iter().collect();
    sorted.sort_by_key(|r| r.index);
    for run in sorted {
        let run_dir = work_dir.join("runs").join(format!("{:04}", run.index));
        for seg in parse_ffmpeg_playlist(&run_dir.join("live.m3u8")).segments {
            let seg_path = run_dir.join(&seg.name);
            if seg_path.is_file() {
                if let Ok(info) = probe_media(&tools.ffprobe, &seg_path) {
                    if info.has_video || info.has_audio {
                        return Some(info);
                    }
                }
            }
        }
    }
    None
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

    fn kind(self) -> RemuxModeKind {
        match self {
            RemuxMode::Copy => RemuxModeKind::Copy,
            RemuxMode::RepairAudio => RemuxModeKind::RepairAudio,
            RemuxMode::VideoOnly => RemuxModeKind::VideoOnly,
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

/// Progress weights: merging occupies 0.02..0.95 of the overall bar; thumbnail and saving fill
/// the remainder in `commit_finalized`.
const MERGE_START: f64 = 0.02;
const MERGE_SPAN: f64 = 0.93;

#[derive(Clone, Copy)]
struct RemuxJob<'a> {
    input_path: &'a Path,
    /// True when `input_path` is a single downloaded audio file read directly.
    direct_file: bool,
    tmp_out: &'a Path,
    format: &'a str,
    mode: RemuxMode,
    expected_ms: i64,
    timeout: Duration,
}

fn run_remux(
    tools: &FfmpegTools,
    job: &RemuxJob,
    meta: &FinalizeMeta,
    on_progress: &mut dyn FnMut(ProgressSample),
) -> Result<(), String> {
    let RemuxJob {
        input_path,
        direct_file,
        tmp_out,
        format,
        mode,
        expected_ms,
        timeout,
    } = *job;
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.args(finalize_input_args(input_path, direct_file))
        .args(remux_mode_args(mode))
        .args(["-nostats", "-progress", "pipe:1"])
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| t!("finalize.spawn_failed", error = e.to_string()).to_string())?;
    let _guard = crate::recorder::process_guard::ProcessGuard::attach(&child);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| t!("finalize.wait_failed", error = "stdout unavailable").to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| t!("finalize.wait_failed", error = "stderr unavailable").to_string())?;

    // Drain both pipes on dedicated threads so ffmpeg never blocks on a full pipe buffer while
    // the main loop polls the child process.
    let (tx, rx) = mpsc::channel::<String>();
    let stdout_handle = thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_handle = thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut buf = String::new();
        let _ = reader.read_to_string(&mut buf);
        buf
    });

    let mut parser = ProgressParser::new(expected_ms);
    let drain = |rx: &mpsc::Receiver<String>,
                 parser: &mut ProgressParser,
                 on_progress: &mut dyn FnMut(ProgressSample)| {
        while let Ok(line) = rx.try_recv() {
            if let Some(sample) = parser.feed(&line) {
                on_progress(sample);
            }
        }
    };
    let start = Instant::now();
    loop {
        drain(&rx, &mut parser, on_progress);
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = stdout_handle.join();
                drain(&rx, &mut parser, on_progress);
                let err = stderr_handle.join().unwrap_or_default();
                if status.success() {
                    return Ok(());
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
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(t!("finalize.remux_timeout").to_string());
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(t!("finalize.wait_failed", error = e.to_string()).to_string());
            }
        }
    }
}

/// Concatenate all complete HLS segments, remux without re-encoding, validate with ffprobe,
/// and atomically move the result into the output directory.
///
/// `on_progress` receives phase/progress updates; it is called from the calling thread.
pub fn finalize_session(
    tools: &FfmpegTools,
    work_dir: &Path,
    runs: &[RunRecord],
    output_dir: &Path,
    stem: &str,
    meta: &FinalizeMeta,
    on_progress: &mut dyn FnMut(FinalizeProgress),
) -> AppResult<FinalizeResult> {
    on_progress(FinalizeProgress::new(FinalizePhase::Preparing, 0.0));
    let (input, expected_ms, probed) = match direct_capture_source(work_dir, runs) {
        Some(path) => {
            let probed = probe_media(&tools.ffprobe, &path)
                .ok()
                .filter(|info| info.has_video || info.has_audio);
            let expected_ms = probed.as_ref().map(|info| info.duration_ms).unwrap_or(0);
            (FinalizeInput::File(path), expected_ms, probed)
        }
        None => {
            let (playlist_path, _count, expected_ms) = build_finalize_playlist(work_dir, runs)?;
            let probed = probe_first_segment(tools, work_dir, runs);
            (FinalizeInput::Playlist(playlist_path), expected_ms, probed)
        }
    };
    fs::create_dir_all(output_dir).map_err(|e| {
        AppError::internal(
            t!("finalize.create_output_dir_failed", error = e.to_string()).to_string(),
        )
    })?;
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
    let mut attempt: u32 = 0;
    for (format, ext) in attempts {
        let final_path = util::unique_output_path(output_dir, stem, ext);
        for &mode in &modes {
            attempt += 1;
            let kind = mode.kind();
            on_progress(FinalizeProgress {
                phase: FinalizePhase::Merging,
                progress: if expected_ms > 0 { MERGE_START } else { 0.0 },
                speed: None,
                mode: Some(kind),
                attempt,
            });
            let tmp_name = format!(
                ".{}.{}.tmp.{}",
                util::sanitize_filename(stem, "recording"),
                &uuid::Uuid::new_v4().simple().to_string()[..8],
                ext
            );
            let tmp_out = output_dir.join(tmp_name);
            let mut on_sample = |sample: ProgressSample| {
                let progress = if expected_ms > 0 {
                    MERGE_START + MERGE_SPAN * sample.progress
                } else {
                    0.0
                };
                on_progress(FinalizeProgress {
                    phase: FinalizePhase::Merging,
                    progress,
                    speed: sample.speed,
                    mode: Some(kind),
                    attempt,
                });
            };
            let result = run_remux(
                tools,
                &RemuxJob {
                    input_path: input.path(),
                    direct_file: input.is_direct_file(),
                    tmp_out: &tmp_out,
                    format,
                    mode,
                    expected_ms,
                    timeout: Duration::from_secs(900),
                },
                meta,
                &mut on_sample,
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
    fn finalize_playlist_orders_runs_skips_missing_and_keeps_discontinuity() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path();
        let run1 = work.join("runs/0001");
        let run2 = work.join("runs/0002");
        fs::create_dir_all(&run1).unwrap();
        fs::create_dir_all(&run2).unwrap();
        fs::write(run1.join("seg_000000.ts"), b"data").unwrap();
        fs::write(run1.join("seg_000001.ts"), b"data").unwrap();
        fs::write(run2.join("seg_000001.ts"), b"data").unwrap();
        fs::write(
            run1.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4.0,\nseg_000000.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:4.0,\nseg_000001.ts\n",
        )
        .unwrap();
        // run 2 lists seg_000000.ts without a file on disk: it must be skipped.
        fs::write(
            run2.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4.0,\nseg_000000.ts\n#EXTINF:4.0,\nseg_000001.ts\n",
        )
        .unwrap();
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
        let (playlist_path, count, duration_ms) = build_finalize_playlist(work, &runs).unwrap();
        assert_eq!(count, 3);
        assert_eq!(duration_ms, 12_000);
        assert_eq!(playlist_path.file_name().unwrap(), "finalize.m3u8");
        let content = fs::read_to_string(&playlist_path).unwrap();
        assert!(content.starts_with("#EXTM3U\n#EXT-X-VERSION:3\n"));
        assert!(content.contains("#EXT-X-TARGETDURATION:4\n"));
        assert!(content.contains("#EXT-X-PLAYLIST-TYPE:VOD\n"));
        assert!(content.ends_with("#EXT-X-ENDLIST\n"));
        let seg_lines: Vec<&str> = content
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(
            seg_lines,
            vec![
                "runs/0001/seg_000000.ts",
                "runs/0001/seg_000001.ts",
                "runs/0002/seg_000001.ts"
            ]
        );
        // Discontinuity is emitted for the in-run tag and for the run change.
        assert_eq!(content.matches("#EXT-X-DISCONTINUITY\n").count(), 2);
        assert!(content.contains("#EXT-X-DISCONTINUITY\n#EXTINF:4.000,\nruns/0001/seg_000001.ts\n"));
        assert!(content.contains("#EXT-X-DISCONTINUITY\n#EXTINF:4.000,\nruns/0002/seg_000001.ts\n"));
        assert!(
            !content.contains("#EXT-X-DISCONTINUITY\n#EXTINF:4.000,\nruns/0001/seg_000000.ts\n")
        );
    }

    #[test]
    fn finalize_playlist_requires_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let err = build_finalize_playlist(tmp.path(), &[]).unwrap_err();
        assert_eq!(err.code, "NO_SEGMENTS");
    }

    #[test]
    fn finalize_playlist_recovers_unlisted_complete_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path();
        let run1 = work.join("runs/0001");
        let run2 = work.join("runs/0002");
        fs::create_dir_all(&run1).unwrap();
        fs::create_dir_all(&run2).unwrap();
        // run 1: playlist stops at seg_000001 while seg_000002 was already renamed complete;
        // the in-progress .tmp file must be ignored.
        for name in ["seg_000000.ts", "seg_000001.ts", "seg_000002.ts"] {
            fs::write(run1.join(name), b"data").unwrap();
        }
        fs::write(run1.join("seg_000003.ts.tmp"), b"partial").unwrap();
        fs::write(
            run1.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4.0,\nseg_000000.ts\n#EXTINF:4.0,\nseg_000001.ts\n",
        )
        .unwrap();
        // run 2: killed before its playlist was written; complete segments only on disk.
        fs::write(run2.join("seg_000000.ts"), b"data").unwrap();
        fs::write(run2.join("seg_000001.ts"), b"data").unwrap();
        let runs = vec![
            RunRecord {
                index: 1,
                started_at: String::new(),
                ended_at: None,
                exit_code: None,
                reason: None,
            },
            RunRecord {
                index: 2,
                started_at: String::new(),
                ended_at: None,
                exit_code: None,
                reason: None,
            },
        ];
        let (playlist_path, count, _duration_ms) = build_finalize_playlist(work, &runs).unwrap();
        assert_eq!(count, 5);
        let content = fs::read_to_string(&playlist_path).unwrap();
        let seg_lines: Vec<&str> = content
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(
            seg_lines,
            vec![
                "runs/0001/seg_000000.ts",
                "runs/0001/seg_000001.ts",
                "runs/0001/seg_000002.ts",
                "runs/0002/seg_000000.ts",
                "runs/0002/seg_000001.ts"
            ]
        );
        assert!(!content.contains(".tmp"));
        // Only the first entry of the second run carries the run-change discontinuity.
        assert_eq!(content.matches("#EXT-X-DISCONTINUITY\n").count(), 1);
        assert!(content.contains("#EXT-X-DISCONTINUITY\n#EXTINF:1.000,\nruns/0002/seg_000000.ts\n"));
        assert!(!content.contains("#EXT-X-DISCONTINUITY\n#EXTINF:1.000,\nruns/0002/seg_000001.ts\n"));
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

    #[test]
    fn remux_mode_kinds_serialize_as_snake_case() {
        let json = serde_json::to_string(&RemuxMode::RepairAudio.kind()).unwrap();
        assert_eq!(json, "\"repair_audio\"");
    }

    #[test]
    fn direct_capture_source_detects_single_audio_file_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let run1 = tmp.path().join("runs/0001");
        fs::create_dir_all(&run1).unwrap();
        fs::write(run1.join("seg_000000.m4a"), b"data").unwrap();
        fs::write(
            run1.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4.0,\nseg_000000.m4a\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        let run = RunRecord {
            index: 1,
            started_at: String::new(),
            ended_at: None,
            exit_code: None,
            reason: None,
        };
        assert_eq!(
            direct_capture_source(tmp.path(), std::slice::from_ref(&run)),
            Some(run1.join("seg_000000.m4a"))
        );

        // TS segment runs keep using the HLS playlist path.
        let run2 = tmp.path().join("runs/0002");
        fs::create_dir_all(&run2).unwrap();
        fs::write(run2.join("seg_000000.ts"), b"data").unwrap();
        fs::write(
            run2.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4.0,\nseg_000000.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        let ts_run = RunRecord { index: 2, ..run };
        assert_eq!(
            direct_capture_source(tmp.path(), std::slice::from_ref(&ts_run)),
            None
        );
    }

    #[test]
    fn direct_file_input_args_read_the_file_without_hls_demuxer() {
        let direct = finalize_input_args(Path::new("C:/work/runs/0001/seg_000000.m4a"), true)
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(direct.contains("-i C:/work/runs/0001/seg_000000.m4a"));
        assert!(!direct.contains("-f hls"));
        let playlist = finalize_input_args(Path::new("C:/work/finalize.m3u8"), false)
            .iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(playlist.contains("-f hls"));
        assert!(playlist.contains("-i C:/work/finalize.m3u8"));
    }
}
