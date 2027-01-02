//! End-to-end finalize timestamp continuity tests using real ffmpeg/ffprobe.
//! Skipped automatically when ffmpeg/ffprobe are not available.

use live_recorder_lib::ffmpeg::manager::{hidden_command, probe_version, FfmpegTools};
use live_recorder_lib::net::{ffmpeg as net_ffmpeg, ProxyConfig};
use live_recorder_lib::plugins::models::StreamQuality;
use live_recorder_lib::recorder::ffmpeg::build_hls_command;
use live_recorder_lib::recorder::finalize::{finalize_session, FinalizeMeta};
use live_recorder_lib::recorder::models::RunRecord;
use live_recorder_lib::recorder::playlist::parse_ffmpeg_playlist;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::JoinHandle;

const FPS: f64 = 30.0;
const FRAME: f64 = 1.0 / FPS;

fn require_tools() -> Option<FfmpegTools> {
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
    Some(FfmpegTools {
        ffmpeg,
        ffprobe,
        version: "test".into(),
        source: "test".into(),
        managed_version: None,
    })
}

struct StaticHlsServer {
    port: u16,
    _handle: JoinHandle<()>,
}

impl StaticHlsServer {
    fn start(root: PathBuf) -> Self {
        Self::start_inner(root, None)
    }

    /// Serve `root`, but answer the first `failures` requests for `flaky_name` with HTTP 404.
    /// Uses HTTP/1.0 so ffmpeg does not pre-open the next segment on a persistent connection,
    /// which would otherwise retry the failing segment outside the demuxer's retry counter.
    fn start_flaky(root: PathBuf, flaky_name: &str, failures: usize) -> Self {
        Self::start_inner(root, Some((flaky_name.to_string(), failures)))
    }

    fn start_inner(root: PathBuf, flaky: Option<(String, usize)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let http_version = if flaky.is_some() { "HTTP/1.0" } else { "HTTP/1.1" };
            let mut failures_left = flaky;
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
                if let Some((name, left)) = failures_left.as_mut() {
                    if *left > 0 && path.trim_start_matches('/') == name {
                        *left -= 1;
                        let _ = write!(
                            stream,
                            "{http_version} 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                }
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
                        "{http_version} 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(&bytes);
                } else {
                    let _ = write!(
                        stream,
                        "{http_version} 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                }
            }
        });
        Self {
            port,
            _handle: handle,
        }
    }
}

/// Generate a 30fps H.264 (with B-frames) + AAC live-style HLS fixture with 2s segments.
fn generate_source_hls(ffmpeg: &Path, dir: &Path, seconds: u32) {
    fs::create_dir_all(dir).unwrap();
    let duration = seconds.to_string();
    let output = hidden_command(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            &duration,
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "60",
            "-keyint_min",
            "60",
            "-sc_threshold",
            "0",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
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
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("run ffmpeg");
    assert!(
        output.status.success(),
        "fixture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Record one run with the real capture command into `work/runs/{index:04}`.
fn record_run(tools: &FfmpegTools, work: &Path, index: u32, stream_url: &str) -> PathBuf {
    let run_dir = work.join("runs").join(format!("{index:04}"));
    fs::create_dir_all(&run_dir).unwrap();
    let quality = StreamQuality {
        id: "source".into(),
        label: "Source".into(),
        url: stream_url.to_string(),
        protocol: "hls".into(),
        headers: BTreeMap::new(),
        segment_decrypt: None,
        finite: false,
    };
    let plan = net_ffmpeg::plan(&ProxyConfig::Direct, &quality.url);
    let output = build_hls_command(tools, &quality, 4, &run_dir, &plan, None, None)
        .output()
        .expect("run capture ffmpeg");
    assert!(
        output.status.success(),
        "capture ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    run_dir
}

/// Remove one segment from a run, simulating a segment file that went missing.
fn drop_segment(run_dir: &Path, name: &str) {
    let playlist_path = run_dir.join("live.m3u8");
    let parsed = parse_ffmpeg_playlist(&playlist_path);
    let mut out = String::from("#EXTM3U\n");
    for seg in parsed.segments {
        if seg.name == name {
            continue;
        }
        out.push_str(&format!("#EXTINF:{:.3},\n{}\n", seg.duration, seg.name));
    }
    fs::write(&playlist_path, out).unwrap();
    fs::remove_file(run_dir.join(name)).unwrap();
}

fn run_record(index: u32) -> RunRecord {
    RunRecord {
        index,
        started_at: String::new(),
        ended_at: None,
        exit_code: None,
        reason: None,
    }
}

fn finalize(tools: &FfmpegTools, work: &Path, runs: &[RunRecord], out: &Path) -> PathBuf {
    let meta = FinalizeMeta {
        title: "Timestamp Test",
        author: Some("Tester"),
        source_url: "http://127.0.0.1/live.m3u8",
    };
    finalize_session(tools, work, runs, out, "timestamp-test", &meta, &mut |_| {})
        .expect("finalize succeeds")
        .output_path
}

#[derive(Debug, Clone, Copy)]
struct Packet {
    pts: f64,
    dts: f64,
}

fn probe_packets(ffprobe: &Path, file: &Path, stream: &str) -> Vec<Packet> {
    let output = hidden_command(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            stream,
            "-show_entries",
            "packet=pts_time,dts_time",
            "-of",
            "json",
        ])
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .expect("run ffprobe");
    assert!(
        output.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("ffprobe json output");
    let mut packets = Vec::new();
    for packet in parsed["packets"].as_array().cloned().unwrap_or_default() {
        let pts = packet["pts_time"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok());
        let dts = packet["dts_time"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok());
        if let (Some(pts), Some(dts)) = (pts, dts) {
            packets.push(Packet { pts, dts });
        }
    }
    packets
}

/// Assert that a finalized file has monotonic decode timestamps, no holes between frames and the
/// expected content duration. The concat-demuxer merge failed the gap check at segment boundaries
/// and inflated the duration; a merge that leaves source timestamp jumps fails the gap check too.
fn assert_continuous(ffprobe: &Path, file: &Path, label: &str, expected_content_secs: f64) {
    for (stream, step_limit, span_tolerance, tail_frame) in [
        ("v:0", FRAME * 1.25, 0.15, FRAME),
        ("a:0", 0.030, 0.20, 0.0),
    ] {
        let packets = probe_packets(ffprobe, file, stream);
        assert!(!packets.is_empty(), "{label}: no packets for {stream}");
        for pair in packets.windows(2) {
            assert!(
                pair[1].dts >= pair[0].dts - 1e-6,
                "{label}: {stream} DTS moved backwards: {} -> {}",
                pair[0].dts,
                pair[1].dts
            );
        }
        let mut pts: Vec<f64> = packets.iter().map(|packet| packet.pts).collect();
        pts.sort_by(|a, b| a.partial_cmp(b).expect("finite pts"));
        let max_step = pts
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .fold(0.0_f64, f64::max);
        assert!(
            max_step <= step_limit,
            "{label}: {stream} has a {max_step:.3}s timestamp gap (limit {step_limit:.3}s)"
        );
        let span = pts[pts.len() - 1] - pts[0] + tail_frame;
        assert!(
            (span - expected_content_secs).abs() <= span_tolerance,
            "{label}: {stream} spans {span:.3}s, expected ~{expected_content_secs:.3}s"
        );
    }
}

#[test]
fn finalize_joins_segments_and_runs_without_timestamp_gaps() {
    let Some(tools) = require_tools() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    generate_source_hls(&tools.ffmpeg, &source_dir, 12);
    let server = StaticHlsServer::start(source_dir);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let work = tmp.path().join("work");
    record_run(&tools, &work, 1, &stream_url);
    record_run(&tools, &work, 2, &stream_url);
    let runs = vec![run_record(1), run_record(2)];
    let output = finalize(&tools, &work, &runs, &tmp.path().join("out"));
    assert_continuous(&tools.ffprobe, &output, "two runs", 24.0);
}

#[test]
fn capture_retries_transient_segment_failure_without_losing_time() {
    let Some(tools) = require_tools() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    generate_source_hls(&tools.ffmpeg, &source_dir, 12);
    let server = StaticHlsServer::start_flaky(source_dir, "seg_000001.ts", 5);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let work = tmp.path().join("work");
    record_run(&tools, &work, 1, &stream_url);
    let runs = vec![run_record(1)];
    let output = finalize(&tools, &work, &runs, &tmp.path().join("out"));
    assert_continuous(&tools.ffprobe, &output, "flaky segment", 12.0);
}

#[test]
fn finalize_closes_gaps_left_by_missing_segments() {
    let Some(tools) = require_tools() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("source");
    generate_source_hls(&tools.ffmpeg, &source_dir, 12);
    let server = StaticHlsServer::start(source_dir);
    let stream_url = format!("http://127.0.0.1:{}/live.m3u8", server.port);
    let work = tmp.path().join("work");
    let run_dir = record_run(&tools, &work, 1, &stream_url);
    // Drop the middle 4s segment: the remaining TS packets still carry a 4s timestamp gap.
    drop_segment(&run_dir, "seg_000001.ts");
    let runs = vec![run_record(1)];
    let output = finalize(&tools, &work, &runs, &tmp.path().join("out"));
    assert_continuous(&tools.ffprobe, &output, "missing segment", 8.0);
}
