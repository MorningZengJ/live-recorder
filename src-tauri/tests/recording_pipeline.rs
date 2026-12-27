//! End-to-end recording pipeline test using a local HTTP HLS source and a test plugin.
//! Skipped automatically when ffmpeg/ffprobe are not available.

use live_recorder_lib::config::{AppPaths, Settings};
use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegManager};
use live_recorder_lib::library::Library;
use live_recorder_lib::media::MediaServer;
use live_recorder_lib::plugins::manager::PluginManager;
use live_recorder_lib::recorder::manager::RecorderManager;
use live_recorder_lib::recorder::models::SessionStatus;
use parking_lot::RwLock;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
            "match": ["http://127.0.0.1/*"],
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
                    qualities: [{ id: "source", label: "Source", url: input.url, protocol: "hls" }],
                    defaultQualityId: "source"
                };
            }
        };"#,
    )
    .unwrap();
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
        max_concurrent: 3,
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));

    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    let library =
        Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).expect("library"));
    let media = MediaServer::start(library.clone()).expect("media server");
    let plugins = PluginManager::new(paths.clone(), false).expect("plugin manager");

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
        Arc::new(live_recorder_lib::mouflon::MouflonStore::new(
            paths.mouflon_keys_path.clone(),
        )),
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
