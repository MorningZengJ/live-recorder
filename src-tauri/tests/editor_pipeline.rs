//! End-to-end editor export tests using real ffmpeg/ffprobe.
//! Skipped automatically when ffmpeg/ffprobe are not available.

use live_recorder_lib::config::{AppPaths, Settings};
use live_recorder_lib::editor::manager::EditorManager;
use live_recorder_lib::editor::models::{
    AudioFormat, EditClip, EditProject, EditTrack, ExportRequest, JobStatus, OutputKind, SaveMode,
    TrackKind, TrimMode, TrimRequest,
};
use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegManager};
use live_recorder_lib::ffmpeg::probe::probe_media;
use live_recorder_lib::library::{Library, Recording};
use parking_lot::RwLock;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ffmpeg_tools() -> Option<(PathBuf, PathBuf)> {
    let ffmpeg = which::which(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    })
    .ok()?;
    let ffprobe = which::which(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    })
    .ok()?;
    probe_version(&ffmpeg)?;
    probe_version(&ffprobe)?;
    Some((ffmpeg, ffprobe))
}

fn run_ffmpeg(ffmpeg: &Path, args: &[&str]) {
    let output = hidden_command(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "fixture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn generate_video(ffmpeg: &Path, dest: &Path, _source: &str, fps: u32, color: &str, freq: u32) {
    let video = format!("testsrc2=size=640x360:rate={fps},{color}");
    let audio = format!("sine=frequency={freq}:sample_rate=48000");
    let gop = fps.to_string();
    let duration = "4";
    let fps_s = fps.to_string();
    run_ffmpeg(
        ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            &video,
            "-f",
            "lavfi",
            "-i",
            &audio,
            "-t",
            duration,
            "-r",
            &fps_s,
            "-g",
            &gop,
            "-keyint_min",
            &gop,
            "-sc_threshold",
            "0",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-shortest",
            dest.to_str().unwrap(),
        ],
    );
}

fn generate_audio(ffmpeg: &Path, dest: &Path, freq: u32) {
    let audio = format!("sine=frequency={freq}:sample_rate=48000");
    run_ffmpeg(
        ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            &audio,
            "-t",
            "4",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
            "-ac",
            "2",
            "-ar",
            "48000",
            dest.to_str().unwrap(),
        ],
    );
}

fn generate_silent_video(ffmpeg: &Path, dest: &Path) {
    run_ffmpeg(
        ffmpeg,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=24",
            "-t",
            "4",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-an",
            dest.to_str().unwrap(),
        ],
    );
}

fn insert_record(library: &Library, id: &str, title: &str, path: &Path, container: &str) {
    let rec = Recording {
        id: id.into(),
        title: title.into(),
        author: Some("主播A".into()),
        source_url: "https://example.invalid/live".into(),
        plugin_id: "demo".into(),
        plugin_name: "Demo Live".into(),
        plugin_version: "1.0.0".into(),
        quality_label: "360P".into(),
        output_path: path.to_string_lossy().to_string(),
        container: container.into(),
        duration_ms: 4000,
        size_bytes: fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0),
        started_at: "2026-01-01T00:00:00.000Z".into(),
        ended_at: "2026-01-01T00:00:04.000Z".into(),
        status: "completed".into(),
        thumbnail_path: None,
        error: None,
        created_at: "2026-01-01T00:00:04.000Z".into(),
        skipped_segments: 0,
        thumbnail_url: None,
    };
    library.insert(&rec).unwrap();
}

fn wait_job(
    manager: &EditorManager,
    id: &str,
    timeout: Duration,
) -> live_recorder_lib::editor::models::EditJobView {
    let deadline = Instant::now() + timeout;
    loop {
        let job = manager
            .list_jobs()
            .into_iter()
            .find(|j| j.id == id)
            .expect("job present");
        if job.status.is_terminal() {
            return job;
        }
        if Instant::now() > deadline {
            panic!(
                "job did not finish in time: status={:?} message={:?} error={:?}",
                job.status, job.message, job.error
            );
        }
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn clip(
    id: &str,
    source_id: &str,
    source_start: i64,
    source_end: i64,
    timeline_start: i64,
) -> EditClip {
    EditClip {
        id: id.into(),
        source_id: source_id.into(),
        source_start_ms: source_start,
        source_end_ms: source_end,
        timeline_start_ms: timeline_start,
        volume: 1.0,
        muted: false,
        opacity: 1.0,
    }
}

fn track(id: &str, kind: TrackKind, clips: Vec<EditClip>) -> EditTrack {
    EditTrack {
        id: id.into(),
        kind,
        muted: false,
        volume: 1.0,
        clips,
    }
}

struct TestEnv {
    _tmp: tempfile::TempDir,
    recordings_dir: PathBuf,
    library: Arc<Library>,
    manager: Arc<EditorManager>,
    _ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

fn setup() -> Option<TestEnv> {
    let (ffmpeg, ffprobe) = match ffmpeg_tools() {
        Some(t) => t,
        None => {
            eprintln!("SKIP: ffmpeg/ffprobe not found");
            return None;
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let recordings_dir = tmp.path().join("recordings");
    fs::create_dir_all(&recordings_dir).unwrap();

    let src_a = recordings_dir.join("src_a.mp4");
    let src_b = recordings_dir.join("src_b.mp4");
    let src_audio = recordings_dir.join("src_audio.m4a");
    let src_silent = recordings_dir.join("src_silent.mp4");
    generate_video(&ffmpeg, &src_a, "v", 24, "hue=h=0", 440);
    generate_video(&ffmpeg, &src_b, "v", 30, "hue=h=120", 660);
    generate_audio(&ffmpeg, &src_audio, 880);
    generate_silent_video(&ffmpeg, &src_silent);

    let data_dir = tmp.path().join("appdata");
    let paths = AppPaths::new(data_dir, recordings_dir.clone());
    paths.ensure_dirs().unwrap();
    let settings = Settings {
        output_dir: recordings_dir.to_string_lossy().to_string(),
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));
    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    let library = Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).unwrap());
    insert_record(&library, "a", "素材A", &src_a, "mp4");
    insert_record(&library, "b", "素材B", &src_b, "mp4");
    insert_record(&library, "audio", "素材音频", &src_audio, "m4a");
    insert_record(&library, "silent", "无声素材", &src_silent, "mp4");

    let manager = EditorManager::new(paths, ffmpeg_manager, library.clone(), settings);
    Some(TestEnv {
        _tmp: tmp,
        recordings_dir,
        library,
        manager,
        _ffmpeg: ffmpeg,
        ffprobe,
    })
}

#[test]
fn timeline_export_multi_track_video_with_audio() {
    let Some(env) = setup() else { return };
    let mut v2_clip = clip("c3", "a", 500, 1500, 500);
    v2_clip.opacity = 0.5;
    let mut audio_clip = clip("c4", "audio", 0, 1500, 1000);
    audio_clip.volume = 0.5;
    let mut a1 = track("a1", TrackKind::Audio, vec![audio_clip]);
    a1.volume = 0.8;
    let project = EditProject {
        name: "多轨导出测试".into(),
        width: 640,
        height: 360,
        fps: 24,
        tracks: vec![
            track(
                "v1",
                TrackKind::Video,
                vec![clip("c1", "a", 0, 2000, 0), clip("c2", "b", 0, 2000, 2000)],
            ),
            track("v2", TrackKind::Video, vec![v2_clip]),
            a1,
        ],
    };
    let job = env
        .manager
        .start_export(ExportRequest {
            project,
            output_kind: OutputKind::Video,
            audio_format: None,
            save_mode: SaveMode::New,
            title: Some("多轨导出测试".into()),
        })
        .expect("enqueue export");
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "export failed: {:?} / {:?}",
        done.error,
        done.message
    );
    assert!(done.progress >= 0.99);
    let rec_id = done.recording_id.expect("new recording id");
    let rec = env.library.get(&rec_id).unwrap().expect("record inserted");
    assert_eq!(rec.title, "多轨导出测试");
    assert_eq!(rec.author.as_deref(), Some("主播A"));
    assert_eq!(rec.container, "mp4");
    let output = PathBuf::from(&rec.output_path);
    assert!(output.is_file());
    assert!(output.starts_with(&env.recordings_dir));
    let probe = probe_media(&env.ffprobe, &output).expect("probe output");
    assert!(
        probe.has_video && probe.has_audio,
        "expected video+audio: {probe:?}"
    );
    assert_eq!(probe.width, Some(640));
    assert_eq!(probe.height, Some(360));
    assert!(
        (probe.duration_ms - 4000).abs() <= 300,
        "unexpected duration {}",
        probe.duration_ms
    );
    assert_eq!(rec.duration_ms, probe.duration_ms);
    assert!(rec.size_bytes > 0);
    let thumb = rec.thumbnail_path.expect("thumbnail generated");
    assert!(Path::new(&thumb).is_file());

    // No hidden temp or backup files should remain in the output directory.
    let leftovers: Vec<String> = fs::read_dir(&env.recordings_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".lredit-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}

#[test]
fn trim_audio_extract_replace_and_fast_copy() {
    let Some(env) = setup() else { return };

    // 1. Extract audio (MP3) from a video source as a new library item.
    let job = env
        .manager
        .start_trim(TrimRequest {
            source_id: "a".into(),
            start_ms: 500,
            end_ms: 2500,
            output_kind: OutputKind::Audio,
            audio_format: Some(AudioFormat::Mp3),
            mode: TrimMode::Precise,
            save_mode: SaveMode::New,
            title: Some("提取音频".into()),
        })
        .expect("enqueue audio trim");
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "audio trim failed: {:?}",
        done.error
    );
    let audio_id = done.recording_id.expect("audio recording id");
    let audio_rec = env.library.get(&audio_id).unwrap().expect("audio record");
    assert_eq!(audio_rec.container, "mp3");
    assert_eq!(audio_rec.title, "提取音频");
    let audio_probe = probe_media(&env.ffprobe, Path::new(&audio_rec.output_path)).unwrap();
    assert!(!audio_probe.has_video && audio_probe.has_audio);
    assert!((audio_probe.duration_ms - 2000).abs() <= 300);
    assert!(audio_rec.thumbnail_path.is_none());

    // 2. Single-clip video trim replacing the original recording.
    let before = env.library.get("b").unwrap().unwrap();
    let before_thumb = before.thumbnail_path.clone();
    let job = env
        .manager
        .start_trim(TrimRequest {
            source_id: "b".into(),
            start_ms: 500,
            end_ms: 2500,
            output_kind: OutputKind::Video,
            audio_format: None,
            mode: TrimMode::Precise,
            save_mode: SaveMode::Replace,
            title: None,
        })
        .expect("enqueue replace trim");
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "replace trim failed: {:?}",
        done.error
    );
    assert!(done.replaced);
    assert_eq!(done.recording_id.as_deref(), Some("b"));
    let after = env.library.get("b").unwrap().unwrap();
    assert_eq!(after.output_path, before.output_path);
    assert_eq!(after.title, before.title);
    let after_probe = probe_media(&env.ffprobe, Path::new(&after.output_path)).unwrap();
    assert!(after_probe.has_video && after_probe.has_audio);
    assert!((after_probe.duration_ms - 2000).abs() <= 300);
    assert_eq!(after.duration_ms, after_probe.duration_ms);
    assert_ne!(after.thumbnail_path, before_thumb);
    assert!(after
        .thumbnail_path
        .as_deref()
        .map(|p| Path::new(p).is_file())
        .unwrap_or(false));
    if let Some(old) = before_thumb {
        assert!(!Path::new(&old).exists(), "old thumbnail should be removed");
    }
    let leftovers: Vec<String> = fs::read_dir(&env.recordings_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".lredit-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    // 3. Fast stream-copy trim saved as a new recording.
    let job = env
        .manager
        .start_trim(TrimRequest {
            source_id: "a".into(),
            start_ms: 0,
            end_ms: 2000,
            output_kind: OutputKind::Video,
            audio_format: None,
            mode: TrimMode::Fast,
            save_mode: SaveMode::New,
            title: Some("快速裁剪".into()),
        })
        .expect("enqueue fast trim");
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "fast trim failed: {:?}",
        done.error
    );
    assert!(
        !done.used_fallback,
        "fast copy should not fall back for mp4 h264"
    );
    let fast_rec = env
        .library
        .get(&done.recording_id.unwrap())
        .unwrap()
        .unwrap();
    let fast_probe = probe_media(&env.ffprobe, Path::new(&fast_rec.output_path)).unwrap();
    assert!(fast_probe.has_video && fast_probe.has_audio);
    assert!(fast_probe.duration_ms > 0);

    // 4. Replace an audio-only recording with a trimmed audio copy.
    let before_audio = env.library.get("audio").unwrap().unwrap();
    let job = env
        .manager
        .start_trim(TrimRequest {
            source_id: "audio".into(),
            start_ms: 0,
            end_ms: 1500,
            output_kind: OutputKind::Audio,
            audio_format: None,
            mode: TrimMode::Precise,
            save_mode: SaveMode::Replace,
            title: None,
        })
        .expect("enqueue audio replace");
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "audio replace failed: {:?}",
        done.error
    );
    assert!(done.replaced);
    let after_audio = env.library.get("audio").unwrap().unwrap();
    assert_eq!(after_audio.output_path, before_audio.output_path);
    assert_eq!(after_audio.container, "m4a");
    assert!(after_audio.thumbnail_path.is_none());
    let after_audio_probe = probe_media(&env.ffprobe, Path::new(&after_audio.output_path)).unwrap();
    assert!(!after_audio_probe.has_video && after_audio_probe.has_audio);
    assert!((after_audio_probe.duration_ms - 1500).abs() <= 300);

    // 5. Video extraction cannot replace the original video.
    let err = env
        .manager
        .start_trim(TrimRequest {
            source_id: "a".into(),
            start_ms: 0,
            end_ms: 1000,
            output_kind: OutputKind::Audio,
            audio_format: Some(AudioFormat::M4a),
            mode: TrimMode::Precise,
            save_mode: SaveMode::Replace,
            title: None,
        })
        .expect("enqueue invalid replace");
    let done = wait_job(&env.manager, &err.id, Duration::from_secs(30));
    assert_eq!(done.status, JobStatus::Failed);
    assert!(done
        .error
        .unwrap_or_default()
        .contains("Replacing the original recording is not supported"));
}

#[test]
fn muted_video_export_has_no_audio_stream() {
    let Some(env) = setup() else { return };
    let mut c = clip("c1", "a", 0, 1500, 0);
    c.muted = true;
    let project = EditProject {
        name: "静音视频".into(),
        width: 640,
        height: 360,
        fps: 24,
        tracks: vec![track("v1", TrackKind::Video, vec![c])],
    };
    let job = env
        .manager
        .start_export(ExportRequest {
            project,
            output_kind: OutputKind::Video,
            audio_format: None,
            save_mode: SaveMode::New,
            title: Some("静音视频".into()),
        })
        .unwrap();
    let done = wait_job(&env.manager, &job.id, Duration::from_secs(120));
    assert_eq!(
        done.status,
        JobStatus::Succeeded,
        "export failed: {:?}",
        done.error
    );
    let rec = env
        .library
        .get(&done.recording_id.unwrap())
        .unwrap()
        .unwrap();
    let probe = probe_media(&env.ffprobe, Path::new(&rec.output_path)).unwrap();
    assert!(probe.has_video);
    assert!(
        !probe.has_audio,
        "muted video export should not contain audio"
    );
}
