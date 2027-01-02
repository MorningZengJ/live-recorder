//! End-to-end recording pipeline test using a local HTTP HLS source and a test plugin.
//! Skipped automatically when ffmpeg/ffprobe are not available.

use live_recorder_lib::config::{AppPaths, Settings};
use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegManager, FfmpegTools};
use live_recorder_lib::follows::FollowService;
use live_recorder_lib::library::Library;
use live_recorder_lib::media::MediaServer;
use live_recorder_lib::net::NetworkConfig;
use live_recorder_lib::plugins::manager::PluginManager;
use live_recorder_lib::recorder::auto_record::AutoRecordService;
use live_recorder_lib::recorder::finalize::{finalize_session, FinalizeMeta};
use live_recorder_lib::recorder::manager::RecorderManager;
use live_recorder_lib::recorder::models::{
    FinalizePhase, RecoveryAction, RemuxModeKind, RunRecord, SessionFile, SessionStatus,
    SessionView, StopReason,
};
use parking_lot::RwLock;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct StaticHlsServer {
    port: u16,
}

impl StaticHlsServer {
    fn start(root: PathBuf) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let mut buffer = [0u8; 4096];
                let Ok(n) = stream.read(&mut buffer) else {
                    continue;
                };
                let req = String::from_utf8_lossy(&buffer[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let file = root.join(path.trim_start_matches('/'));
                if file.is_file() && file.starts_with(&root) {
                    let bytes = fs::read(&file).unwrap_or_default();
                    let content_type = if path.ends_with(".m3u8") {
                        "application/vnd.apple.mpegurl"
                    } else {
                        "video/mp2t"
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(&bytes);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        Self { port }
    }
}

fn generate_hls(ffmpeg: &Path, dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let output = hidden_command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "8",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "30",
            "-keyint_min",
            "30",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
            "-f",
            "hls",
            "-hls_time",
            "2",
            "-hls_list_size",
            "0",
            "-hls_flags",
            "independent_segments",
            "-hls_segment_filename",
        ])
        .arg(dir.join("seg_%06d.ts"))
        .arg(dir.join("live.m3u8"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "fixture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Generate a short ADTS AAC audio-only fixture.
fn generate_adts(ffmpeg: &Path, path: &Path) {
    let output = hidden_command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100",
            "-t",
            "8",
            "-c:a",
            "aac",
            "-b:a",
            "64k",
            "-f",
            "adts",
        ])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "fixture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_test_plugin(dir: &Path) {
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(
        dir.join("live-recorder-plugin.json"),
        r#"{
            "schemaVersion": 1,
            "id": "dev.test.integration",
            "name": "Integration Test",
            "version": "1.0.0",
            "apiVersion": 1,
            "entry": "dist/index.js",
            "match": ["http://127.0.0.1*/*"],
            "permissions": { "network": ["127.0.0.1"] }
        }"#,
    )
    .unwrap();
    fs::write(
        dir.join("dist/index.js"),
        r#"export default {
            resolve(ctx, input) {
                return {
                    title: "Integration Live",
                    author: "Test Runner",
                    live: true,
                    qualities: [
                        { id: "source", label: "Source", url: input.url, protocol: "hls" },
                        { id: "replay", label: "Replay", url: input.url, protocol: "hls", finite: true }
                    ],
                    defaultQualityId: "source"
                };
            }
        };"#,
    )
    .unwrap();
}

struct HlsStageState {
    current: Option<usize>,
    end_requested: bool,
    next: Option<usize>,
}

/// Serves HLS stages as a live playlist (without ENDLIST) until `end_current` is called;
/// that response carries ENDLIST and the server advances to `next` (or 404 when `None`).
/// Segment URLs carry the stage index so in-flight requests stay isolated.
struct ControllableHlsServer {
    port: u16,
    state: Arc<Mutex<HlsStageState>>,
    segment_requests: Arc<AtomicUsize>,
    stage_segment_requests: Arc<Vec<AtomicUsize>>,
}

impl ControllableHlsServer {
    fn start(dirs: Vec<PathBuf>) -> Self {
        Self::start_inner(dirs, None)
    }

    /// Like `start`, but the given segment path (e.g. `s0/seg_000001.ts`) always returns 404.
    fn start_with_failing_segment(dirs: Vec<PathBuf>, fail_segment: &str) -> Self {
        Self::start_inner(dirs, Some(fail_segment.to_string()))
    }

    fn start_inner(dirs: Vec<PathBuf>, fail_segment: Option<String>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(HlsStageState {
            current: Some(0),
            end_requested: false,
            next: None,
        }));
        let segment_requests = Arc::new(AtomicUsize::new(0));
        let stage_segment_requests: Arc<Vec<AtomicUsize>> = Arc::new(
            (0..dirs.len())
                .map(|_| AtomicUsize::new(0))
                .collect::<Vec<_>>(),
        );
        let shared_state = state.clone();
        let shared_segments = segment_requests.clone();
        let shared_stage_segments = stage_segment_requests.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let mut buffer = [0u8; 4096];
                let Ok(n) = stream.read(&mut buffer) else {
                    continue;
                };
                let req = String::from_utf8_lossy(&buffer[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let (bytes, content_type) = if path == "/live.m3u8" {
                    let selected = {
                        let mut st = shared_state.lock().unwrap();
                        match st.current {
                            Some(idx) => {
                                let serve_end = st.end_requested;
                                if serve_end {
                                    st.current = st.next.take();
                                    st.end_requested = false;
                                }
                                Some((idx, serve_end))
                            }
                            None => None,
                        }
                    };
                    match selected
                        .and_then(|(idx, serve_end)| dirs.get(idx).map(|dir| (idx, dir, serve_end)))
                    {
                        Some((idx, dir, serve_end)) => {
                            let playlist =
                                fs::read_to_string(dir.join("live.m3u8")).unwrap_or_default();
                            let mut body = playlist.replace("seg_", &format!("s{idx}/seg_"));
                            if !serve_end {
                                body = body
                                    .lines()
                                    .filter(|line| {
                                        !line.trim().eq_ignore_ascii_case("#EXT-X-ENDLIST")
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                body.push('\n');
                            }
                            (body.into_bytes(), "application/vnd.apple.mpegurl")
                        }
                        None => (Vec::new(), ""),
                    }
                } else if let Some(rest) = path.strip_prefix("/s") {
                    let mut parts = rest.splitn(2, '/');
                    let idx = parts.next().and_then(|v| v.parse::<usize>().ok());
                    let file = parts.next().unwrap_or("");
                    if fail_segment.as_deref() == Some(path.trim_start_matches('/')) {
                        (Vec::new(), "")
                    } else {
                        match idx.and_then(|i| dirs.get(i).map(|d| (i, d))) {
                            Some((i, dir)) if path.starts_with(&format!("/s{i}/")) => {
                                let file_path = dir.join(file);
                                if file_path.is_file() {
                                    shared_segments.fetch_add(1, Ordering::SeqCst);
                                    if let Some(counter) = shared_stage_segments.get(i) {
                                        counter.fetch_add(1, Ordering::SeqCst);
                                    }
                                    (fs::read(&file_path).unwrap_or_default(), "video/mp2t")
                                } else {
                                    (Vec::new(), "")
                                }
                            }
                            _ => (Vec::new(), ""),
                        }
                    }
                } else {
                    (Vec::new(), "")
                };
                if content_type.is_empty() {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(&bytes);
            }
        });
        Self {
            port,
            state,
            segment_requests,
            stage_segment_requests,
        }
    }

    /// Segment requests served for one stage. The pre-spawn resume-index fetch only reads the
    /// playlist, so a stage's segment requests come from the capture run's ffmpeg process.
    fn stage_segment_requests(&self, stage: usize) -> usize {
        self.stage_segment_requests
            .get(stage)
            .map(|counter| counter.load(Ordering::SeqCst))
            .unwrap_or(0)
    }

    fn end_current(&self, next: Option<usize>) {
        let mut st = self.state.lock().unwrap();
        st.end_requested = true;
        st.next = next;
    }
}

/// Serves one file in a few slow chunks so a finite download stays in the recording state long
/// enough for the test to inspect the run directory.
fn start_slow_file_server(path: PathBuf, chunks: usize, delay: Duration) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let mut buffer = [0u8; 4096];
            let Ok(n) = stream.read(&mut buffer) else {
                continue;
            };
            let req = String::from_utf8_lossy(&buffer[..n]);
            let wants_file = req
                .lines()
                .next()
                .map(|line| line.contains("/replay.ts"))
                .unwrap_or(false);
            let bytes = fs::read(&path).unwrap_or_default();
            if !wants_file || bytes.is_empty() {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            let count = chunks.max(1);
            let chunk_len = (bytes.len() + count - 1) / count;
            for part in bytes.chunks(chunk_len.max(1)) {
                if stream.write_all(part).is_err() {
                    break;
                }
                let _ = stream.flush();
                std::thread::sleep(delay);
            }
        }
    });
    port
}

fn setup_recorder(
    tmp: &tempfile::TempDir,
    mut settings: Settings,
) -> (
    Arc<RecorderManager>,
    Arc<Library>,
    AppPaths,
    Arc<PluginManager>,
) {
    let data_dir = tmp.path().join("appdata");
    let output_dir = tmp.path().join("recordings");
    let paths = AppPaths::new(data_dir, output_dir.clone());
    paths.ensure_dirs().unwrap();
    settings.output_dir = output_dir.to_string_lossy().to_string();
    let settings = Arc::new(RwLock::new(settings));
    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    let library =
        Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).expect("library"));
    let media = MediaServer::start(library.clone()).expect("media server");
    let plugins = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).expect("plugin manager");
    let plugin_source = tmp.path().join("test-plugin");
    write_test_plugin(&plugin_source);
    let staged = plugins
        .inspect_local_folder(&plugin_source)
        .expect("stage plugin");
    let approved = staged.network_permissions.clone();
    plugins
        .activate_staged(&staged.staging_id, approved)
        .expect("activate plugin");
    let recorder = RecorderManager::new(
        paths.clone(),
        settings,
        plugins.clone(),
        ffmpeg_manager,
        library.clone(),
        media,
        NetworkConfig::direct(),
    );
    (recorder, library, paths, plugins)
}

fn wait_session<F: Fn(&SessionView) -> bool>(
    recorder: &Arc<RecorderManager>,
    session_id: &str,
    timeout: Duration,
    predicate: F,
) -> SessionView {
    let deadline = Instant::now() + timeout;
    loop {
        let sessions = recorder.sessions_snapshot();
        let view = sessions
            .iter()
            .find(|s| s.id == session_id)
            .cloned()
            .expect("session present");
        if predicate(&view) {
            return view;
        }
        if Instant::now() > deadline {
            panic!(
                "recording did not reach expected state in time: status={:?} runs={} error={:?} details={:?}",
                view.status, view.runs, view.error, view.error_details
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_terminal(
    recorder: &Arc<RecorderManager>,
    session_id: &str,
    timeout: Duration,
) -> SessionView {
    wait_session(recorder, session_id, timeout, |view| {
        view.status.is_terminal()
    })
}

fn require_ffmpeg() -> Option<(PathBuf, PathBuf)> {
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
    if probe_version(&ffmpeg).is_none() || probe_version(&ffprobe).is_none() {
        eprintln!("SKIP: ffmpeg/ffprobe not usable");
        return None;
    }
    Some((ffmpeg, ffprobe))
}

#[test]
fn records_live_hls_and_saves_mp4() {
    let ffmpeg = match which::which(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }) {
        Ok(p) => p,
        Err(_) => {
            eprintln!("SKIP: ffmpeg not found");
            return;
        }
    };
    let ffprobe = match which::which(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    }) {
        Ok(p) => p,
        Err(_) => {
            eprintln!("SKIP: ffprobe not found");
            return;
        }
    };
    assert!(probe_version(&ffmpeg).is_some());
    assert!(probe_version(&ffprobe).is_some());

    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("source-hls");
    generate_hls(&ffmpeg, &media_dir);
    let server = StaticHlsServer::start(media_dir);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);

    let data_dir = tmp.path().join("appdata");
    let output_dir = tmp.path().join("recordings");
    let paths = AppPaths::new(data_dir, output_dir.clone());
    paths.ensure_dirs().unwrap();
    let settings = Settings {
        output_dir: output_dir.to_string_lossy().to_string(),
        filename_template: "it-{title}".to_string(),
        auto_reconnect: true,
        resume_wait_seconds: 0,
        max_concurrent: 3,
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));

    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    let library =
        Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).expect("library"));
    let media = MediaServer::start(library.clone()).expect("media server");
    let plugins = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).expect("plugin manager");

    let plugin_source = tmp.path().join("test-plugin");
    write_test_plugin(&plugin_source);
    let staged = plugins
        .inspect_local_folder(&plugin_source)
        .expect("stage plugin");
    assert!(staged
        .network_permissions
        .contains(&"127.0.0.1".to_string()));
    let approved = staged.network_permissions.clone();
    plugins
        .activate_staged(&staged.staging_id, approved)
        .expect("activate plugin");

    let recorder = RecorderManager::new(
        paths.clone(),
        settings,
        plugins.clone(),
        ffmpeg_manager,
        library.clone(),
        media,
        NetworkConfig::direct(),
    );

    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("source"))
        .expect("start recording");
    assert_eq!(started.status, SessionStatus::Starting);

    let deadline = Instant::now() + Duration::from_secs(90);
    let final_view = loop {
        let sessions = recorder.sessions_snapshot();
        let view = sessions
            .iter()
            .find(|s| s.id == started.id)
            .cloned()
            .expect("session present");
        if view.status.is_terminal() {
            break view;
        }
        if Instant::now() > deadline {
            panic!(
                "recording did not finish in time: status={:?} error={:?} details={:?}",
                view.status, view.error, view.error_details
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    };

    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    let recordings = library.list(None).expect("library list");
    assert_eq!(recordings.len(), 1, "expected exactly one recording");
    let rec = &recordings[0];
    let output = PathBuf::from(&rec.output_path);
    assert!(
        output.is_file(),
        "output file missing: {}",
        output.display()
    );
    assert_eq!(rec.container, "mp4");
    assert!(rec.duration_ms > 0, "duration should be greater than zero");
    assert!(rec.size_bytes > 0, "file should not be empty");
    assert_eq!(rec.title, "Integration Live");
    assert!(output
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("it-Integration Live"));

    // Stop the worker threads cleanly; all sessions are terminal at this point.
    assert_eq!(recorder.active_count(), 0);
}

#[test]
fn merges_resumed_runs_into_one_recording() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let first_dir = tmp.path().join("hls-first");
    let second_dir = tmp.path().join("hls-second");
    generate_hls(&ffmpeg, &first_dir);
    generate_hls(&ffmpeg, &second_dir);
    let server = ControllableHlsServer::start(vec![first_dir, second_dir]);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let (recorder, library, _paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "merge-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 5,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("source"))
        .expect("start recording");
    // Let the first run consume some segments from stage 0, then end it and advance to stage 1.
    wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording && server.segment_requests.load(Ordering::SeqCst) > 0
    });
    server.end_current(Some(1));
    // Wait until the resumed run has pulled its first segment from stage 1 before ending the
    // stage: the recorder reads the playlist itself to pick the resume start index, so ending
    // the stage too early would leave the resumed ffmpeg with nothing to capture.
    wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording
            && v.runs >= 2
            && server.stage_segment_requests(1) > 0
    });
    // End the resumed run; the next resolve gets a 404 and times out into finalization.
    server.end_current(None);
    let final_view = wait_terminal(&recorder, &started.id, Duration::from_secs(60));
    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    assert!(
        final_view.runs >= 2,
        "resumed stream should append a second run to the same session"
    );
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1, "expected one merged recording");
    // One full fixture is 8s; the resumed run starts near the live edge by design, so the
    // merged duration must exceed a single fixture to prove both runs were included.
    assert!(
        recordings[0].duration_ms > 8_000,
        "merged duration should cover both runs: {}",
        recordings[0].duration_ms
    );
    assert!(recorder.list_recoveries().is_empty());
}

#[test]
fn reports_source_segments_skipped_during_capture() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-flaky");
    generate_hls(&ffmpeg, &media_dir);
    let server =
        ControllableHlsServer::start_with_failing_segment(vec![media_dir], "s0/seg_000001.ts");
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let (recorder, library, _paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "flaky-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 1,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("source"))
        .expect("start recording");
    let skipped = wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording && v.skipped_segments > 0
    });
    assert_eq!(skipped.skipped_segments, 1);
    // End the live playlist; the next resolve 404s and the session finalizes.
    server.end_current(None);
    let final_view = wait_terminal(&recorder, &started.id, Duration::from_secs(60));
    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    assert_eq!(final_view.skipped_segments, 1);
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].skipped_segments, 1);
}

#[test]
fn finalizes_automatically_when_stream_does_not_resume() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-only");
    generate_hls(&ffmpeg, &media_dir);
    let server = ControllableHlsServer::start(vec![media_dir]);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let (recorder, library, _paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "timeout-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 1,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("source"))
        .expect("start recording");
    wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording && server.segment_requests.load(Ordering::SeqCst) > 0
    });
    server.end_current(None);
    let final_view = wait_terminal(&recorder, &started.id, Duration::from_secs(60));
    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    assert!(final_view.runs >= 1);
    assert_eq!(library.list(None).unwrap().len(), 1);
    assert!(
        recorder.list_recoveries().is_empty(),
        "timed-out sessions must not be left for manual recovery"
    );
}

#[test]
fn finite_quality_downloads_one_file_and_finalizes_immediately() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("finite-source");
    generate_hls(&ffmpeg, &media_dir);
    let port = start_slow_file_server(
        media_dir.join("seg_000000.ts"),
        8,
        Duration::from_millis(150),
    );
    let stream_url = format!("http://127.0.0.1:{port}/replay.ts");
    let (recorder, library, paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "finite-{title}".to_string(),
            auto_reconnect: true,
            // Long enough that a session which waits for a resume would fail this test.
            resume_wait_seconds: 30,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("replay"))
        .expect("start recording");
    assert_eq!(started.quality_id, "replay");
    assert!(
        started.preview_url.is_none(),
        "finite streams have no live preview"
    );
    let work_dir = paths.data_dir.join("work").join(&started.id);
    let run_dir = work_dir.join("runs").join("0001");
    // While the slow download is running, the run must contain one growing TS file instead of
    // ffmpeg-generated HLS segments.
    wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording
            && fs::metadata(run_dir.join("seg_000000.ts"))
                .map(|m| m.len() > 0)
                .unwrap_or(false)
    });
    let entries: Vec<String> = fs::read_dir(&run_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(entries.contains(&"seg_000000.ts".to_string()));
    assert!(
        !entries.iter().any(|name| name == "seg_000001.ts"),
        "finite download must not be segmented: {entries:?}"
    );
    let playlist = fs::read_to_string(run_dir.join("live.m3u8")).unwrap();
    assert!(playlist.contains("seg_000000.ts"));
    let persisted = fs::read_to_string(work_dir.join("session.json")).unwrap();
    let session: SessionFile = serde_json::from_str(&persisted).unwrap();
    assert!(session.quality_finite, "finite flag must be persisted");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut saw_waiting = false;
    let final_view = loop {
        let view = recorder
            .sessions_snapshot()
            .into_iter()
            .find(|s| s.id == started.id)
            .expect("session present");
        if view.status == SessionStatus::Waiting {
            saw_waiting = true;
        }
        if view.status.is_terminal() {
            break view;
        }
        assert!(
            Instant::now() < deadline,
            "finite recording did not finalize immediately: status={:?}",
            view.status
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!saw_waiting, "finite recording must not wait for a resume");
    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    assert_eq!(final_view.runs, 1, "finite stream must be downloaded once");
    assert_eq!(final_view.stop_reason, Some(StopReason::Natural));
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].container, "mp4");
    assert!(
        recordings[0].duration_ms >= 1500,
        "recorded duration too short: {}",
        recordings[0].duration_ms
    );
    assert!(recorder.list_recoveries().is_empty());
}

#[test]
fn finite_audio_quality_downloads_directly_as_audio_container() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let audio_path = tmp.path().join("replay.aac");
    generate_adts(&ffmpeg, &audio_path);
    let port = start_slow_file_server(audio_path, 8, Duration::from_millis(150));
    let stream_url = format!("http://127.0.0.1:{port}/replay.ts");
    let (recorder, library, paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "finite-audio-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 30,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let started = recorder
        .start_recording(&stream_url, "dev.test.integration", Some("replay"))
        .expect("start recording");
    let work_dir = paths.data_dir.join("work").join(&started.id);
    let run_dir = work_dir.join("runs").join("0001");
    // Audio-only finite streams are saved straight into an audio container while downloading.
    wait_session(&recorder, &started.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording
            && fs::metadata(run_dir.join("seg_000000.m4a"))
                .map(|m| m.len() > 0)
                .unwrap_or(false)
    });
    let entries: Vec<String> = fs::read_dir(&run_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        entries.contains(&"seg_000000.m4a".to_string()),
        "expected audio capture file: {entries:?}"
    );
    assert!(
        !entries.iter().any(|name| name.ends_with(".ts")),
        "audio download must not be wrapped into MPEG-TS: {entries:?}"
    );
    let playlist = fs::read_to_string(run_dir.join("live.m3u8")).unwrap();
    assert!(playlist.contains("seg_000000.m4a"));
    let final_view = wait_terminal(&recorder, &started.id, Duration::from_secs(20));
    assert_eq!(
        final_view.status,
        SessionStatus::Completed,
        "recording failed: {:?} / {:?}",
        final_view.error,
        final_view.error_details
    );
    assert_eq!(final_view.runs, 1);
    assert_eq!(final_view.stop_reason, Some(StopReason::Natural));
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].container, "m4a");
    assert!(recordings[0].output_path.ends_with(".m4a"));
    assert!(
        recordings[0].duration_ms >= 7000,
        "recorded duration too short: {}",
        recordings[0].duration_ms
    );
    assert!(recorder.list_recoveries().is_empty());
}

#[test]
fn finalizes_orphaned_work_directory_on_startup() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-orphan");
    generate_hls(&ffmpeg, &media_dir);
    let (recorder, library, paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "orphan-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 0,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let session_id = "orphan-session";
    let work_dir = paths.data_dir.join("work").join(session_id);
    let run_dir = work_dir.join("runs").join("0001");
    fs::create_dir_all(&run_dir).unwrap();
    for entry in fs::read_dir(&media_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            fs::copy(entry.path(), run_dir.join(entry.file_name())).unwrap();
        }
    }
    let now = live_recorder_lib::util::now_iso();
    let session = SessionFile {
        id: session_id.to_string(),
        url: "http://127.0.0.1/live.m3u8".to_string(),
        title: "Orphan Live".to_string(),
        author: Some("Test Runner".to_string()),
        plugin_id: "dev.test.integration".to_string(),
        plugin_name: "Integration Test".to_string(),
        plugin_version: "1.0.0".to_string(),
        quality_id: "source".to_string(),
        quality_label: "Source".to_string(),
        started_at: now.clone(),
        started_at_ms: 0,
        output_dir: paths.default_output_dir.to_string_lossy().to_string(),
        filename_template: "orphan-{title}".to_string(),
        status: SessionStatus::Interrupted,
        error: Some("simulated crash".to_string()),
        error_details: None,
        recording_id: None,
        ended_at: Some(now.clone()),
        runs: vec![RunRecord {
            index: 1,
            started_at: now.clone(),
            ended_at: Some(now),
            exit_code: Some(0),
            reason: Some("ended".to_string()),
        }],
        segment_seconds: 2,
        elapsed_ms: 0,
        follow_id: None,
        auto_started: false,
        stop_reason: None,
        quality_finite: false,
        skipped_segments: 0,
    };
    fs::write(
        work_dir.join("session.json"),
        serde_json::to_string_pretty(&session).unwrap(),
    )
    .unwrap();

    recorder.start_orphan_recovery();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let recordings = library.list(None).unwrap();
        if recordings.len() == 1 {
            assert_eq!(recordings[0].title, "Orphan Live");
            assert!(Path::new(&recordings[0].output_path).is_file());
            if !work_dir.exists() {
                break;
            }
        }
        if Instant::now() > deadline {
            panic!(
                "orphan recording was not finalized; recoveries: {:?}",
                recorder.list_recoveries()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !work_dir.exists(),
        "orphan work directory should be removed"
    );
    assert!(recorder.list_recoveries().is_empty());
}

#[test]
fn manual_recovery_finalize_runs_asynchronously() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-recover");
    generate_hls(&ffmpeg, &media_dir);
    let (recorder, library, paths, _plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "recovered-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 0,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let session_id = "recover-session";
    let work_dir = paths.data_dir.join("work").join(session_id);
    let run_dir = work_dir.join("runs").join("0001");
    fs::create_dir_all(&run_dir).unwrap();
    for entry in fs::read_dir(&media_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            fs::copy(entry.path(), run_dir.join(entry.file_name())).unwrap();
        }
    }
    let now = live_recorder_lib::util::now_iso();
    let session = SessionFile {
        id: session_id.to_string(),
        url: "http://127.0.0.1/live.m3u8".to_string(),
        title: "Recovered Live".to_string(),
        author: Some("Test Runner".to_string()),
        plugin_id: "dev.test.integration".to_string(),
        plugin_name: "Integration Test".to_string(),
        plugin_version: "1.0.0".to_string(),
        quality_id: "source".to_string(),
        quality_label: "Source".to_string(),
        started_at: now.clone(),
        started_at_ms: 0,
        output_dir: paths.default_output_dir.to_string_lossy().to_string(),
        filename_template: "recovered-{title}".to_string(),
        status: SessionStatus::Interrupted,
        error: Some("simulated finalize failure".to_string()),
        error_details: None,
        recording_id: None,
        ended_at: Some(now.clone()),
        runs: vec![RunRecord {
            index: 1,
            started_at: now.clone(),
            ended_at: Some(now),
            exit_code: Some(0),
            reason: Some("ended".to_string()),
        }],
        segment_seconds: 2,
        elapsed_ms: 0,
        follow_id: None,
        auto_started: false,
        stop_reason: None,
        quality_finite: false,
        skipped_segments: 0,
    };
    fs::write(
        work_dir.join("session.json"),
        serde_json::to_string_pretty(&session).unwrap(),
    )
    .unwrap();

    assert_eq!(recorder.list_recoveries().len(), 1);
    recorder
        .recover(session_id, RecoveryAction::Finalize)
        .expect("recovery finalize starts");
    // The recovery action returns immediately with a registered finalizing session so the UI
    // can render its progress on the regular session card.
    let registered = recorder
        .sessions_snapshot()
        .into_iter()
        .find(|view| view.id == session_id)
        .expect("finalizing session registered");
    assert!(
        matches!(
            registered.status,
            SessionStatus::Finalizing | SessionStatus::Completed
        ),
        "unexpected status: {:?}",
        registered.status
    );
    assert!(
        recorder.list_recoveries().is_empty(),
        "an active finalize hides the recovery item"
    );

    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let view = recorder
            .sessions_snapshot()
            .into_iter()
            .find(|view| view.id == session_id)
            .expect("session present");
        if view.status.is_terminal() {
            assert_eq!(
                view.status,
                SessionStatus::Completed,
                "recovery finalize failed: {:?} / {:?}",
                view.error,
                view.error_details
            );
            assert!(view.finalize_progress.is_none());
            break;
        }
        if Instant::now() > deadline {
            panic!("recovery finalize did not finish in time: {view:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].title, "Recovered Live");
    assert!(Path::new(&recordings[0].output_path).is_file());
    assert!(!work_dir.exists(), "recovered work directory should be removed");
    assert!(recorder.list_recoveries().is_empty());
}

#[test]
fn finalize_session_reports_phase_and_merge_progress() {
    let Some((ffmpeg, ffprobe)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-progress");
    generate_hls(&ffmpeg, &media_dir);
    let work_dir = tmp.path().join("work");
    let run_dir = work_dir.join("runs").join("0001");
    fs::create_dir_all(&run_dir).unwrap();
    for entry in fs::read_dir(&media_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_file() {
            fs::copy(entry.path(), run_dir.join(entry.file_name())).unwrap();
        }
    }
    let runs = vec![RunRecord {
        index: 1,
        started_at: String::new(),
        ended_at: None,
        exit_code: None,
        reason: None,
    }];
    let tools = FfmpegTools {
        ffmpeg,
        ffprobe,
        version: "test".into(),
        source: "test".into(),
        managed_version: None,
    };
    let output_dir = tmp.path().join("out");
    let meta = FinalizeMeta {
        title: "Progress Live",
        author: Some("Tester"),
        source_url: "http://127.0.0.1/live.m3u8",
    };
    let mut events = Vec::new();
    let result = finalize_session(
        &tools,
        &work_dir,
        &runs,
        &output_dir,
        "progress-test",
        &meta,
        &mut |progress| events.push(progress),
    )
    .expect("finalize succeeds");
    assert!(Path::new(&result.output_path).is_file());
    assert_eq!(
        events.first().map(|p| p.phase.clone()),
        Some(FinalizePhase::Preparing)
    );
    let merging: Vec<_> = events
        .iter()
        .filter(|p| p.phase == FinalizePhase::Merging)
        .collect();
    assert!(!merging.is_empty(), "expected merging progress events");
    assert_eq!(merging[0].mode, Some(RemuxModeKind::Copy));
    assert_eq!(merging[0].attempt, 1);
    assert!(
        merging.iter().any(|p| p.progress > 0.02),
        "expected ffmpeg progress samples beyond the initial value, got {merging:?}"
    );
    assert!(merging
        .iter()
        .all(|p| (0.0..=0.950_001).contains(&p.progress)));
}

#[test]
fn auto_record_starts_on_live_and_suppresses_after_manual_stop() {
    let Some((ffmpeg, _)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let media_dir = tmp.path().join("hls-auto");
    generate_hls(&ffmpeg, &media_dir);
    let server = ControllableHlsServer::start(vec![media_dir]);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let (recorder, library, paths, plugins) = setup_recorder(
        &tmp,
        Settings {
            filename_template: "auto-{title}".to_string(),
            auto_reconnect: true,
            resume_wait_seconds: 0,
            max_concurrent: 3,
            ..Settings::default()
        },
    );
    let follows = Arc::new(FollowService::new(
        plugins,
        library.clone(),
        paths.covers_dir.clone(),
        NetworkConfig::direct(),
    ));
    let added = follows.add(&stream_url).expect("add live follow");
    assert_eq!(
        added.follow.status, "live",
        "resolve failed: {:?} / {:?}",
        added.follow.last_error, added.warning
    );
    let auto = AutoRecordService::new(follows.clone(), library.clone(), recorder.clone());
    let auto_for_finish = auto.clone();
    recorder.set_callbacks(
        Arc::new(|| {}),
        Arc::new(|_| {}),
        Arc::new(move |view| {
            auto_for_finish.on_session_finished(&view);
        }),
    );

    let armed = follows
        .set_auto_record(&added.follow.id, true)
        .expect("arm auto-record");
    auto.on_follow_refreshed(&armed);
    let session = recorder
        .sessions_snapshot()
        .into_iter()
        .find(|s| s.follow_id.as_deref() == Some(added.follow.id.as_str()))
        .expect("auto-record should start a session for a live follow");
    assert!(session.auto_started);
    wait_session(&recorder, &session.id, Duration::from_secs(30), |v| {
        v.status == SessionStatus::Recording
    });

    // Turning the switch off does not stop the active recording.
    let off = follows.set_auto_record(&added.follow.id, false).unwrap();
    assert!(!off.auto_record);
    auto.on_follow_disabled(&added.follow.id);
    assert!(recorder
        .sessions_snapshot()
        .iter()
        .any(|s| s.id == session.id && s.status.is_active()));

    // Re-enabling while that session is active must not create a duplicate.
    let on = follows.set_auto_record(&added.follow.id, true).unwrap();
    auto.on_follow_refreshed(&on);
    let matching: Vec<_> = recorder
        .sessions_snapshot()
        .into_iter()
        .filter(|s| s.follow_id.as_deref() == Some(added.follow.id.as_str()))
        .collect();
    assert_eq!(matching.len(), 1);

    // Manually stopping suppresses auto-record for the rest of this broadcast.
    recorder.stop_recording(&session.id).unwrap();
    let final_view = wait_terminal(&recorder, &session.id, Duration::from_secs(60));
    assert!(final_view.status.is_terminal());
    assert_eq!(final_view.stop_reason, Some(StopReason::User));
    assert!(
        library
            .follow_get(&added.follow.id)
            .unwrap()
            .unwrap()
            .auto_record_suppressed
    );

    // Seeing the streamer offline re-arms the next broadcast.
    let mut offline = library.follow_get(&added.follow.id).unwrap().unwrap();
    offline.status = "offline".to_string();
    auto.on_follow_refreshed(&offline);
    assert!(
        !library
            .follow_get(&added.follow.id)
            .unwrap()
            .unwrap()
            .auto_record_suppressed
    );
}

#[test]
fn preview_server_serves_event_playlist_and_segments() {
    use live_recorder_lib::recorder::playlist::PreviewState;

    let tmp = tempfile::tempdir().unwrap();
    let library = Arc::new(
        Library::new(&tmp.path().join("lib.db"), tmp.path().join("thumbs")).expect("library"),
    );
    let media = MediaServer::start(library).expect("media server");

    let work = tmp.path().join("work");
    let run = work.join("runs/0001");
    fs::create_dir_all(&run).unwrap();
    let seg_bytes = b"fake-mpeg-ts-segment-for-preview-server";
    fs::write(run.join("seg_000000.ts"), seg_bytes).unwrap();
    fs::write(run.join("seg_000001.ts"), b"second-segment").unwrap();
    fs::write(
        run.join("live.m3u8"),
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.000,\nseg_000000.ts\n#EXTINF:4.000,\nseg_000001.ts\n",
    )
    .unwrap();
    let state = Arc::new(PreviewState::new("job1", "preview-token", &work));
    state.add_run(run);
    let playlist_url = media.register_preview(state);

    let resp = reqwest::blocking::get(&playlist_url).expect("playlist request");
    assert!(resp.status().is_success());
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(content_type.contains("mpegurl"));
    let playlist = resp.text().unwrap();
    assert!(playlist.contains("#EXTM3U"));
    assert!(playlist.contains("#EXT-X-PLAYLIST-TYPE:EVENT"));
    assert!(playlist.contains("#EXTINF:4.000,\nseg/1/seg_000000.ts"));
    assert!(playlist.contains("seg/1/seg_000001.ts"));
    assert!(!playlist.contains("#EXT-X-ENDLIST"));

    let base = playlist_url.replace("/live.m3u8", "");
    let segment = reqwest::blocking::get(format!("{base}/seg/1/seg_000000.ts")).expect("segment");
    assert!(segment.status().is_success());
    assert_eq!(segment.bytes().unwrap().as_ref(), seg_bytes);

    let missing = reqwest::blocking::get(format!("{base}/seg/1/notasegment.ts")).expect("missing");
    assert_eq!(missing.status(), 400);

    media.unregister_preview("preview-token");
    let gone = reqwest::blocking::get(&playlist_url).expect("after unregister");
    assert_eq!(gone.status(), 404);
}
