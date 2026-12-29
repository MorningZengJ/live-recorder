use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{hidden_command, FfmpegTools};
use crate::ffmpeg::progress::ProgressParser;
pub use crate::ffmpeg::progress::ProgressSample;
use crate::recorder::process_guard::ProcessGuard;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Success,
    Cancelled,
    Failed,
}

#[derive(Debug)]
pub struct RunResult {
    pub status: RunStatus,
    pub stderr: String,
}

/// Build and run ffmpeg for one export plan. The caller writes `filter_path` beforehand when
/// the plan contains a filter graph.
pub fn run_plan(
    tools: &FfmpegTools,
    plan: &crate::editor::models::FfmpegPlan,
    filter_path: Option<&Path>,
    output_path: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(ProgressSample),
) -> AppResult<RunResult> {
    let mut cmd = hidden_command(&tools.ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-progress",
        "pipe:1",
        "-y",
    ]);
    for input in &plan.inputs {
        cmd.arg("-ss")
            .arg(crate::editor::plan::fmt_secs(input.start_ms))
            .arg("-t")
            .arg(crate::editor::plan::fmt_secs(input.duration_ms))
            .arg("-i")
            .arg(&input.path);
    }
    if let Some(path) = filter_path {
        cmd.arg("-filter_complex_script").arg(path);
    }
    cmd.args(&plan.output_args);
    cmd.arg(output_path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        AppError::internal(t!("editor.runner.spawn_failed", error = e.to_string()).to_string())
    })?;
    let _guard = ProcessGuard::attach(&child);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::internal(t!("editor.runner.stdout_unavailable").to_string()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AppError::internal(t!("editor.runner.stderr_unavailable").to_string()))?;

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

    let mut parser = ProgressParser::new(plan.expected_duration_ms);
    let drain = |rx: &mpsc::Receiver<String>,
                 parser: &mut ProgressParser,
                 on_progress: &mut dyn FnMut(ProgressSample)| {
        while let Ok(line) = rx.try_recv() {
            if let Some(sample) = parser.feed(&line) {
                on_progress(sample);
            }
        }
    };

    loop {
        drain(&rx, &mut parser, on_progress);
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let stderr_text = stderr_handle.join().unwrap_or_default();
            return Ok(RunResult {
                status: RunStatus::Cancelled,
                stderr: stderr_text,
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = stdout_handle.join();
                drain(&rx, &mut parser, on_progress);
                let stderr_text = stderr_handle.join().unwrap_or_default();
                return Ok(RunResult {
                    status: if status.success() {
                        RunStatus::Success
                    } else {
                        RunStatus::Failed
                    },
                    stderr: stderr_text,
                });
            }
            Ok(None) => thread::sleep(Duration::from_millis(80)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(AppError::internal(
                    t!("editor.runner.wait_failed", error = e.to_string()).to_string(),
                ));
            }
        }
    }
}

/// Last few non-empty lines of stderr, joined for user-facing error messages.
pub fn stderr_tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    lines[lines.len().saturating_sub(4)..].join(" | ")
}
