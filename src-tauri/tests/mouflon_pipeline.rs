//! Deterministic Mouflon-protected HLS recording test using a local HTTP server and mock plugin.
//! Skipped automatically when ffmpeg/ffprobe are not available.

use base64::Engine as _;
use live_recorder_lib::config::{AppPaths, Settings};
use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegManager};
use live_recorder_lib::library::Library;
use live_recorder_lib::media::MediaServer;
use live_recorder_lib::net::NetworkConfig;
use live_recorder_lib::plugins::manager::PluginManager;
use live_recorder_lib::recorder::finalize::probe_media;
use live_recorder_lib::recorder::manager::RecorderManager;
use live_recorder_lib::recorder::models::SessionStatus;
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn m4s_source(ffmpeg: &Path, dir: &Path) {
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
            "-hls_segment_type",
            "fmp4",
            "-hls_fmp4_init_filename",
            "init.mp4",
            "-hls_segment_filename",
        ])
        .arg(dir.join("seg_%05d.m4s"))
        .arg(dir.join("live.m3u8"))
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "fmp4 fixture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn encrypt_token(plain: &str, keystream: &[u8]) -> String {
    let xor: Vec<u8> = plain
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ keystream[i % keystream.len()])
        .collect();
    let b64 = base64::engine::general_purpose::STANDARD.encode(xor);
    b64.trim_end_matches('=').chars().rev().collect()
}

fn build_mouflon_playlist(source_dir: &Path, port: u16, keystream: &[u8]) -> String {
    let src = fs::read_to_string(source_dir.join("live.m3u8")).unwrap();
    let mut out = String::new();
    out.push_str("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MOUFLON:PSCH:v2:pkeyTest\n#EXT-X-TARGETDURATION:3\n#EXT-X-MEDIA-SEQUENCE:0\n");
    let mut pending_duration: Option<String> = None;
    for raw in src.lines() {
        let line = raw.trim();
        if line.starts_with("#EXT-X-MAP:") {
            out.push_str(&format!(
                "#EXT-X-MAP:URI=\"http://127.0.0.1:{port}/mouflon/init.mp4\"\n"
            ));
        } else if line.starts_with("#EXTINF:") {
            pending_duration = Some(line.to_string());
        } else if line.ends_with(".m4s") {
            let stem = line.trim_end_matches(".m4s");
            let seq = stem.rsplit('_').next().unwrap_or("0");
            let encrypted = encrypt_token(&format!("plain{seq}"), keystream);
            if let Some(dur) = pending_duration.take() {
                out.push_str(&dur);
                out.push('\n');
            }
            out.push_str(&format!(
                "#EXT-X-MOUFLON:URI:http://127.0.0.1:{port}/mouflon/seg/{stem}_{encrypted}_1798338090.mp4\n"
            ));
            out.push_str(&format!("http://127.0.0.1:{port}/mouflon/media.mp4\n"));
        } else if line == "#EXT-X-ENDLIST" {
            out.push_str("#EXT-X-ENDLIST\n");
        }
    }
    out
}

struct MockServer {
    port: u16,
    playlist: Arc<Mutex<String>>,
}

impl MockServer {
    fn start(source_dir: PathBuf) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let playlist = Arc::new(Mutex::new(String::new()));
        let playlist_for_thread = playlist.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let mut buffer = [0u8; 8192];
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
                let (ok, content_type, body): (bool, &str, Vec<u8>) =
                    if path == "/mouflon/media.m3u8" {
                        (
                            true,
                            "application/vnd.apple.mpegurl",
                            playlist_for_thread.lock().unwrap().clone().into_bytes(),
                        )
                    } else if path == "/mouflon/init.mp4" {
                        (
                            true,
                            "video/mp4",
                            fs::read(source_dir.join("init.mp4")).unwrap_or_default(),
                        )
                    } else if let Some(name) = path.strip_prefix("/mouflon/seg/") {
                        let stem = name.split('_').take(2).collect::<Vec<_>>().join("_");
                        let file = source_dir.join(format!("{stem}.m4s"));
                        if file.is_file() {
                            (true, "video/mp4", fs::read(file).unwrap_or_default())
                        } else {
                            (false, "text/plain", b"missing".to_vec())
                        }
                    } else {
                        (false, "text/plain", b"not found".to_vec())
                    };
                let status = if ok { "200 OK" } else { "404 Not Found" };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        Self { port, playlist }
    }

    fn set_playlist(&self, playlist: String) {
        *self.playlist.lock().unwrap() = playlist;
    }

    fn stream_url(&self) -> String {
        format!("http://127.0.0.1:{}/mouflon/media.m3u8", self.port)
    }
}

fn write_test_plugin(dir: &Path, keystream_hex: Option<&str>) {
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(
        dir.join("live-recorder-plugin.json"),
        r#"{
            "schemaVersion": 1,
            "id": "dev.test.mouflon",
            "name": "Mouflon Test",
            "version": "1.0.0",
            "apiVersion": 1,
            "entry": "dist/index.js",
            "match": ["http://127.0.0.1/*"],
            "permissions": { "network": ["127.0.0.1"] }
        }"#,
    )
    .unwrap();
    let pair = match keystream_hex {
        Some(ks) => format!(r#"{{ psch: "v2", pkey: "pkeyTest", keystream: "{ks}" }}"#),
        None => r#"{ psch: "v2", pkey: "pkeyTest" }"#.to_string(),
    };
    fs::write(
        dir.join("dist/index.js"),
        format!(
            r#"export default {{
            resolve(ctx, input) {{
                return {{
                    title: "Mouflon Live",
                    author: "Test Runner",
                    live: true,
                    qualities: [{{
                        id: "source",
                        label: "Source",
                        url: input.url,
                        protocol: "hls",
                        segmentDecrypt: {{
                            scheme: "mouflon-v2",
                            pairs: [{pair}]
                        }}
                    }}],
                    defaultQualityId: "source"
                }};
            }}
        }};"#
        ),
    )
    .unwrap();
}

fn setup(
    ffmpeg: &Path,
    with_key: bool,
    source_dir: PathBuf,
    tmp: &tempfile::TempDir,
) -> (Arc<RecorderManager>, Arc<Library>) {
    let data_dir = tmp.path().join(if with_key {
        "appdata-key"
    } else {
        "appdata-nokey"
    });
    let output_dir = tmp.path().join(if with_key {
        "recordings-key"
    } else {
        "recordings-nokey"
    });
    let paths = AppPaths::new(data_dir, output_dir.clone());
    paths.ensure_dirs().unwrap();
    let settings = Settings {
        output_dir: output_dir.to_string_lossy().to_string(),
        filename_template: "mouflon-{title}".to_string(),
        auto_reconnect: false,
        segment_seconds: 2,
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));
    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    assert!(probe_version(ffmpeg).is_some());
    let library =
        Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).expect("library"));
    let media = MediaServer::start(library.clone()).expect("media server");
    let plugins = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).expect("plugin manager");
    let plugin_source = tmp.path().join("test-plugin");
    let keystream_hex = with_key.then(|| hex::encode(Sha256::digest(b"test-pdkey-123")));
    write_test_plugin(&plugin_source, keystream_hex.as_deref());
    let staged = plugins
        .inspect_local_folder(&plugin_source)
        .expect("stage plugin");
    plugins
        .activate_staged(&staged.staging_id, staged.network_permissions.clone())
        .expect("activate plugin");
    let _ = source_dir;
    let recorder = RecorderManager::new(
        paths,
        settings,
        plugins,
        ffmpeg_manager,
        library.clone(),
        media,
        NetworkConfig::direct(),
    );
    (recorder, library)
}

#[test]
fn records_and_finalizes_mouflon_playlist() {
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
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("fmp4-source");
    m4s_source(&ffmpeg, &source_dir);
    let server = MockServer::start(source_dir.clone());
    let keystream = Sha256::digest(b"test-pdkey-123").to_vec();
    server.set_playlist(build_mouflon_playlist(&source_dir, server.port, &keystream));
    let (recorder, library) = setup(&ffmpeg, true, source_dir, &tmp);

    let started = recorder
        .start_recording(&server.stream_url(), "dev.test.mouflon", Some("source"))
        .expect("start recording");
    let deadline = Instant::now() + Duration::from_secs(60);
    let final_view = loop {
        let view = recorder
            .sessions_snapshot()
            .into_iter()
            .find(|s| s.id == started.id)
            .unwrap();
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
    assert_eq!(recordings.len(), 1);
    let rec = &recordings[0];
    assert!(PathBuf::from(&rec.output_path).is_file());
    assert!(rec.duration_ms > 4000, "too short: {}", rec.duration_ms);
    if let Ok(ffprobe) = which::which(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    }) {
        let probe = probe_media(&ffprobe, Path::new(&rec.output_path)).expect("probe output");
        assert!(probe.has_video && probe.has_audio);
    }
}

#[test]
fn rejects_start_when_mouflon_key_is_missing() {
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
    let tmp = tempfile::tempdir().unwrap();
    let server = MockServer::start(tmp.path().to_path_buf());
    let (recorder, _library) = setup(&ffmpeg, false, tmp.path().to_path_buf(), &tmp);
    let err = recorder
        .start_recording(&server.stream_url(), "dev.test.mouflon", Some("source"))
        .unwrap_err();
    assert_eq!(err.code, "MOULFON_KEY_MISSING");
    assert!(recorder.sessions_snapshot().is_empty());
    assert!(recorder.list_recoveries().is_empty());
}
