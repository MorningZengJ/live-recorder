//! Proxy integration tests: real reqwest/ffmpeg traffic through a local fake HTTP proxy,
//! loopback bypass and the settings "test connection" probe.

use live_recorder_lib::config::{AppPaths, Settings};
use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegManager, FfmpegTools};
use live_recorder_lib::library::Library;
use live_recorder_lib::media::MediaServer;
use live_recorder_lib::net::ffmpeg as net_ffmpeg;
use live_recorder_lib::net::{
    CustomProxy, NetworkConfig, ProxyConfig, ProxyMode, ProxyProfile, ProxyScope,
};
use live_recorder_lib::plugins::manager::PluginManager;
use live_recorder_lib::plugins::models::StreamQuality;
use live_recorder_lib::recorder::ffmpeg::build_hls_command;
use live_recorder_lib::recorder::manager::RecorderManager;
use live_recorder_lib::recorder::models::SessionStatus;
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type ProxyHandler = dyn Fn(&str) -> Option<(String, Vec<u8>)> + Send + Sync;

struct FakeProxy {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeProxy {
    fn start(handler: impl Fn(&str) -> Option<(String, Vec<u8>)> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let handler: Arc<ProxyHandler> = Arc::new(handler);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let Some(target) = read_request_target(&mut stream) else {
                    continue;
                };
                recorded.lock().unwrap().push(target.clone());
                if target.starts_with("http://") || target.starts_with("https://") {
                    match handler(&target) {
                        Some((content_type, body)) => {
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(&body);
                        }
                        None => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                } else {
                    // CONNECT and other tunnels are recorded but not implemented.
                    let _ = stream.write_all(
                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        Self { port, requests }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&buffer);
    let line = head.lines().next()?;
    line.split_whitespace().nth(1).map(str::to_string)
}

struct LocalTarget {
    port: u16,
    hits: Arc<AtomicUsize>,
}

impl LocalTarget {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let _ = read_request_target(&mut stream);
                counted.fetch_add(1, Ordering::SeqCst);
                let body = b"target-ok";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        Self { port, hits }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

fn custom_config(proxy_url: &str) -> ProxyConfig {
    let profile = ProxyProfile {
        mode: ProxyMode::Custom,
        url: proxy_url.to_string(),
        ..ProxyProfile::default()
    };
    ProxyConfig::Custom(CustomProxy::from_profile(&profile, None).unwrap())
}

fn client_for(config: &ProxyConfig) -> reqwest::blocking::Client {
    config
        .apply_blocking(
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(10))
                .connect_timeout(Duration::from_secs(5)),
        )
        .unwrap()
        .build()
        .unwrap()
}

#[test]
fn custom_proxy_routes_reqwest_requests() {
    let proxy = FakeProxy::start(|target| {
        Some((
            "text/plain".to_string(),
            format!("proxied:{target}").into_bytes(),
        ))
    });
    let client = client_for(&custom_config(&proxy.url()));
    let response = client.get("http://upstream.test/hello").send().unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response.text().unwrap(),
        "proxied:http://upstream.test/hello"
    );
    assert_eq!(proxy.requests(), vec!["http://upstream.test/hello"]);
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn set(name: &'static str, value: &str) -> Self {
        let saved = std::env::var_os(name);
        std::env::set_var(name, value);
        Self {
            saved: vec![(name, saved)],
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

#[test]
fn direct_mode_bypasses_env_proxy() {
    let _lock = ENV_LOCK.lock().unwrap();
    let proxy = FakeProxy::start(|_| Some(("text/plain".to_string(), b"proxied".to_vec())));
    let target = LocalTarget::start();
    let _env = EnvGuard::set("HTTP_PROXY", &proxy.url());

    let client = client_for(&ProxyConfig::Direct);
    let response = client.get(&target.url()).send().unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.text().unwrap(), "target-ok");
    assert_eq!(target.hits(), 1);
    assert!(
        proxy.requests().is_empty(),
        "direct mode must not use the environment proxy: {:?}",
        proxy.requests()
    );
}

#[test]
fn custom_proxy_bypasses_loopback_but_proxies_remote_hosts() {
    let proxy = FakeProxy::start(|target| {
        Some(("text/plain".to_string(), format!("proxied:{target}").into_bytes()))
    });
    let target = LocalTarget::start();
    let client = client_for(&custom_config(&proxy.url()));

    let local = client.get(&target.url()).send().unwrap();
    assert_eq!(local.text().unwrap(), "target-ok");
    assert_eq!(target.hits(), 1);
    assert!(
        proxy.requests().is_empty(),
        "loopback must bypass the proxy: {:?}",
        proxy.requests()
    );

    let remote = client.get("http://upstream.test/other").send().unwrap();
    assert_eq!(remote.text().unwrap(), "proxied:http://upstream.test/other");
    assert_eq!(proxy.requests(), vec!["http://upstream.test/other"]);
}

#[test]
fn probe_reports_success_through_proxy_and_failure_for_dead_proxy() {
    let proxy = FakeProxy::start(|_| Some(("text/plain".to_string(), b"ok".to_vec())));
    let result = live_recorder_lib::net::probe::run(
        &custom_config(&proxy.url()),
        "http://upstream.test/zen",
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(result.ok);
    assert_eq!(result.status, Some(200));
    assert_eq!(result.target, "http://upstream.test/zen");
    assert!(result.message.is_none());
    assert_eq!(proxy.requests(), vec!["http://upstream.test/zen"]);

    // A proxy port that refuses connections reports a failure instead of erroring out.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let dead_port = listener.local_addr().unwrap().port();
    drop(listener);
    let dead = custom_config(&format!("http://127.0.0.1:{dead_port}"));
    let result = live_recorder_lib::net::probe::run(
        &dead,
        "http://upstream.test/zen",
        Duration::from_millis(800),
    )
    .unwrap();
    assert!(!result.ok);
    assert!(result.status.is_none());
    assert!(result.message.is_some());
}

#[test]
fn profile_validation_rejects_unsupported_proxy_schemes() {
    let secrets = live_recorder_lib::net::MemoryStore::default();
    let profile = ProxyProfile {
        mode: ProxyMode::Custom,
        url: "socks5://127.0.0.1:1080".into(),
        ..ProxyProfile::default()
    };
    let error = profile.resolve(ProxyScope::Default, &secrets).unwrap_err();
    assert_eq!(error.code, "INVALID_INPUT");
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

fn hls_proxy_handler(hls_dir: PathBuf) -> impl Fn(&str) -> Option<(String, Vec<u8>)> + Send + Sync {
    move |target| {
        let parsed = url::Url::parse(target).ok()?;
        if parsed.host_str() != Some("stream.test") {
            return None;
        }
        let relative = parsed.path().trim_start_matches('/');
        let file = hls_dir.join(relative);
        if !file.is_file() {
            return None;
        }
        let content_type = if relative.ends_with(".m3u8") {
            "application/vnd.apple.mpegurl"
        } else {
            "video/mp2t"
        };
        Some((content_type.to_string(), fs::read(&file).ok()?))
    }
}

fn write_test_plugin(dir: &Path) {
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(
        dir.join("live-recorder-plugin.json"),
        r#"{
            "schemaVersion": 1,
            "id": "dev.test.proxy",
            "name": "Proxy Test",
            "version": "1.0.0",
            "apiVersion": 1,
            "entry": "dist/index.js",
            "match": ["http://stream.test/*"],
            "permissions": { "network": ["stream.test"] }
        }"#,
    )
    .unwrap();
    fs::write(
        dir.join("dist/index.js"),
        r#"export default {
            resolve(ctx, input) {
                return {
                    title: "Proxy Live",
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
fn recording_through_custom_proxy() {
    let Some((ffmpeg, _ffprobe)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let hls_dir = tmp.path().join("source-hls");
    generate_hls(&ffmpeg, &hls_dir);
    let proxy = FakeProxy::start(hls_proxy_handler(hls_dir));

    let paths = AppPaths::new(tmp.path().join("appdata"), tmp.path().join("recordings"));
    paths.ensure_dirs().unwrap();
    let settings = Settings {
        output_dir: paths.default_output_dir.to_string_lossy().to_string(),
        filename_template: "proxy-{title}".to_string(),
        auto_reconnect: false,
        resume_wait_seconds: 0,
        max_concurrent: 1,
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));
    let ffmpeg_manager = Arc::new(FfmpegManager::new(paths.clone(), None, None));
    let library = Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).unwrap());
    let media = MediaServer::start(library.clone()).unwrap();
    let network = NetworkConfig::fixed(custom_config(&proxy.url()));
    let plugins = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).unwrap();
    let plugin_source = tmp.path().join("test-plugin");
    write_test_plugin(&plugin_source);
    let staged = plugins.inspect_local_folder(&plugin_source).unwrap();
    plugins
        .activate_staged(&staged.staging_id, staged.network_permissions.clone())
        .unwrap();

    let recorder = RecorderManager::new(
        paths.clone(),
        settings,
        plugins,
        ffmpeg_manager,
        library.clone(),
        media,
        network,
    );
    let started = recorder
        .start_recording("http://stream.test/live.m3u8", "dev.test.proxy", Some("source"))
        .unwrap();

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

    let requests = proxy.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("stream.test") && request.ends_with("/live.m3u8")),
        "playlist should be fetched through the proxy: {requests:?}"
    );
    assert!(
        requests.iter().any(|request| request.ends_with(".ts")),
        "segments should be fetched through the proxy: {requests:?}"
    );
    assert!(
        !requests.iter().any(|request| request.contains("127.0.0.1")),
        "local addresses must never be sent to the proxy: {requests:?}"
    );
    let recordings = library.list(None).unwrap();
    assert_eq!(recordings.len(), 1);
    assert_eq!(recordings[0].title, "Proxy Live");
}

/// Serve a playlist on loopback whose segment URLs point at the remote `stream.test`
/// host, mirroring the Mouflon rewrite input (local playlist, remote segments).
fn serve_local_playlist(hls_dir: &Path) -> (u16, Arc<AtomicUsize>) {
    let playlist = fs::read_to_string(hls_dir.join("live.m3u8")).unwrap();
    let mut body = String::new();
    for line in playlist.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            body.push_str(line);
        } else {
            body.push_str(&format!("http://stream.test/{}", line.trim()));
        }
        body.push('\n');
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut stream) = conn else { continue };
            let Some(target) = read_request_target(&mut stream) else {
                continue;
            };
            if !target.ends_with("/live.m3u8") {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body.as_bytes());
        }
    });
    (port, hits)
}

#[test]
fn local_playlist_bypasses_proxy_while_remote_segments_use_it() {
    let Some((ffmpeg, ffprobe)) = require_ffmpeg() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let hls_dir = tmp.path().join("source-hls");
    generate_hls(&ffmpeg, &hls_dir);
    let proxy = FakeProxy::start(hls_proxy_handler(hls_dir.clone()));
    let (local_port, playlist_hits) = serve_local_playlist(&hls_dir);
    let local_url = format!("http://127.0.0.1:{local_port}/live.m3u8");

    let run_dir = tmp.path().join("run");
    fs::create_dir_all(&run_dir).unwrap();
    let tools = FfmpegTools {
        ffmpeg: ffmpeg.clone(),
        ffprobe,
        version: "test".into(),
        source: "test".into(),
        managed_version: None,
    };
    let quality = StreamQuality {
        id: "source".into(),
        label: "Source".into(),
        url: "http://stream.test/live.m3u8".into(),
        protocol: "hls".into(),
        headers: BTreeMap::new(),
        segment_decrypt: None,
        finite: false,
    };
    let plan = net_ffmpeg::plan(&custom_config(&proxy.url()), &local_url);
    let mut cmd = build_hls_command(&tools, &quality, 2, &run_dir, &plan, Some(&local_url), None);
    let mut child = cmd.spawn().expect("spawn ffmpeg");
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("ffmpeg did not finish in time");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "ffmpeg failed: {status:?}");
    assert_eq!(playlist_hits.load(Ordering::SeqCst), 1);

    let requests = proxy.requests();
    assert!(
        requests.iter().any(|request| request.ends_with(".ts")),
        "remote segments should go through the proxy: {requests:?}"
    );
    assert!(
        !requests.iter().any(|request| request.contains("127.0.0.1")),
        "the local playlist must not be sent to the proxy: {requests:?}"
    );
    assert!(run_dir.join("live.m3u8").is_file());
}
