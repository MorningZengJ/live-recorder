use crate::config::{ensure_output_dir, recording_output_dir, AppPaths, Settings};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{FfmpegManager, FfmpegTools};
use crate::library::{generate_thumbnail, Library, Recording};
use crate::media::MediaServer;
use crate::mouflon::parse_keystream_hex;
use crate::plugins::manager::PluginManager;
use crate::plugins::models::{LoadedPlugin, ResolvedStream, SegmentDecryptPair, StreamQuality};
use crate::recorder::ffmpeg::build_hls_command;
use crate::recorder::finalize::{finalize_session, FinalizeMeta};
use crate::recorder::hls_rewrite::MouflonInputWorker;
use crate::recorder::models::{
    RecoveryAction, RecoveryItem, RunRecord, SessionFile, SessionStatus, SessionView,
};
use crate::recorder::playlist::{segment_count, total_duration_ms, PreviewState};
use crate::recorder::process_guard::ProcessGuard;
use crate::util;
use parking_lot::{Mutex, RwLock};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type SimpleCallback = Arc<dyn Fn() + Send + Sync>;
pub type TickCallback = Arc<dyn Fn(SessionView) + Send + Sync>;
pub type FinishedCallback = Arc<dyn Fn(SessionView) + Send + Sync>;

const MAX_AUTO_RETRIES: u32 = 3;
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const WORK_DIR_NAME: &str = "work";

struct ProgressStats {
    position_ms: i64,
    speed: Option<String>,
    bitrate_kbps: Option<f64>,
    last_advance: Instant,
}

struct SessionControl {
    stop: AtomicBool,
    stdin: Mutex<Option<ChildStdin>>,
    stderr_tail: Mutex<VecDeque<String>>,
}

impl SessionControl {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            stdin: Mutex::new(None),
            stderr_tail: Mutex::new(VecDeque::with_capacity(48)),
        }
    }

    fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.send_quit();
    }

    fn send_quit(&self) {
        if let Some(stdin) = self.stdin.lock().as_mut() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
    }

    fn clear_stderr(&self) {
        self.stderr_tail.lock().clear();
    }

    fn stderr_text(&self) -> String {
        self.stderr_tail
            .lock()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn push_stderr(&self, line: String) {
        let mut tail = self.stderr_tail.lock();
        if tail.len() >= 48 {
            tail.pop_front();
        }
        tail.push_back(line);
    }
}

struct SessionShared {
    view: RwLock<SessionView>,
    control: SessionControl,
    work_dir: PathBuf,
    preview_state: Mutex<Option<Arc<PreviewState>>>,
    progress: Mutex<ProgressStats>,
}

pub struct RecorderManager {
    paths: AppPaths,
    settings: Arc<RwLock<Settings>>,
    plugins: Arc<PluginManager>,
    ffmpeg: Arc<FfmpegManager>,
    library: Arc<Library>,
    media: Arc<MediaServer>,
    sessions: RwLock<Vec<Arc<SessionShared>>>,
    on_change: RwLock<Option<SimpleCallback>>,
    on_tick: RwLock<Option<TickCallback>>,
    on_finished: RwLock<Option<FinishedCallback>>,
}

impl RecorderManager {
    pub fn new(
        paths: AppPaths,
        settings: Arc<RwLock<Settings>>,
        plugins: Arc<PluginManager>,
        ffmpeg: Arc<FfmpegManager>,
        library: Arc<Library>,
        media: Arc<MediaServer>,
    ) -> Arc<Self> {
        let _ = fs::create_dir_all(paths.data_dir.join(WORK_DIR_NAME));
        Arc::new(Self {
            paths,
            settings,
            plugins,
            ffmpeg,
            library,
            media,
            sessions: RwLock::new(Vec::new()),
            on_change: RwLock::new(None),
            on_tick: RwLock::new(None),
            on_finished: RwLock::new(None),
        })
    }

    pub fn set_callbacks(
        &self,
        on_change: SimpleCallback,
        on_tick: TickCallback,
        on_finished: FinishedCallback,
    ) {
        *self.on_change.write() = Some(on_change);
        *self.on_tick.write() = Some(on_tick);
        *self.on_finished.write() = Some(on_finished);
    }

    fn emit_change(&self) {
        if let Some(cb) = self.on_change.read().clone() {
            cb();
        }
    }

    fn emit_tick(&self, view: SessionView) {
        if let Some(cb) = self.on_tick.read().clone() {
            cb(view);
        }
    }

    fn emit_finished(&self, view: SessionView) {
        if let Some(cb) = self.on_finished.read().clone() {
            cb(view);
        }
    }

    pub fn work_root(&self) -> PathBuf {
        self.paths.data_dir.join(WORK_DIR_NAME)
    }

    fn work_dir(&self, id: &str) -> PathBuf {
        self.work_root().join(id)
    }

    pub fn sessions_snapshot(&self) -> Vec<SessionView> {
        let mut views: Vec<SessionView> = self
            .sessions
            .read()
            .iter()
            .map(|s| s.view.read().clone())
            .collect();
        views.sort_by_key(|v| std::cmp::Reverse(v.started_at_ms));
        views
    }

    fn find_session(&self, id: &str) -> Option<Arc<SessionShared>> {
        self.sessions
            .read()
            .iter()
            .find(|s| s.view.read().id == id)
            .cloned()
    }

    fn active_recording_count(&self) -> usize {
        self.sessions
            .read()
            .iter()
            .filter(|s| {
                s.view.read().status.is_recording()
                    || s.view.read().status == SessionStatus::Starting
            })
            .count()
    }

    pub fn active_count(&self) -> usize {
        self.sessions
            .read()
            .iter()
            .filter(|s| s.view.read().status.is_active())
            .count()
    }

    // ---------------------------------------------------------------------
    // Public commands
    // ---------------------------------------------------------------------

    pub fn start_recording(
        self: &Arc<Self>,
        url: &str,
        plugin_id: &str,
        quality_id: Option<&str>,
    ) -> AppResult<SessionView> {
        let url = url.trim();
        if url.is_empty() {
            return Err(AppError::invalid_input(
                t!("recorder.url_required").to_string(),
            ));
        }
        let tools = self.ffmpeg.tools()?;
        let settings = self.settings.read().clone();
        if self.active_recording_count() >= settings.max_concurrent {
            return Err(AppError::new(
                "CONCURRENCY_LIMIT",
                t!(
                    "recorder.concurrency_limit_with_max",
                    max = settings.max_concurrent.to_string()
                )
                .to_string(),
            ));
        }
        let plugin = self.plugins.get_loaded(plugin_id).ok_or_else(|| {
            AppError::new(
                "PLUGIN_NOT_FOUND",
                t!("recorder.plugin_not_found").to_string(),
            )
        })?;
        if !plugin.enabled {
            return Err(AppError::new(
                "PLUGIN_DISABLED",
                t!("recorder.plugin_disabled").to_string(),
            ));
        }
        let stream = self.plugins.resolve_with_plugin(&plugin, url)?;
        let quality = pick_quality(&stream, quality_id, false)?;
        if quality.segment_decrypt.is_some() {
            prepare_mouflon_pair(&quality)?;
        }
        // Snapshot the effective output directory at start so running/recovered
        // sessions keep writing to the location chosen when they began.
        let output_dir = recording_output_dir(
            &settings,
            &plugin.manifest.name,
            &plugin.manifest.id,
            stream.author.as_deref(),
        );
        let output_dir = ensure_output_dir(&output_dir.to_string_lossy())?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let work_dir = self.work_dir(&id);
        fs::create_dir_all(work_dir.join("runs"))?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let preview_state = Arc::new(PreviewState::new(&id, &token, &work_dir));
        let preview_token = preview_state.token.clone();
        let preview_url = self.media.register_preview(preview_state.clone());
        let started_at = util::now_iso();
        let started_at_ms = util::now_ms();
        let session = SessionFile {
            id: id.clone(),
            url: url.to_string(),
            title: stream.title.clone(),
            author: stream.author.clone(),
            plugin_id: plugin.manifest.id.clone(),
            plugin_name: plugin.manifest.name.clone(),
            plugin_version: plugin.manifest.version.clone(),
            quality_id: quality.id.clone(),
            quality_label: quality.label.clone(),
            started_at: started_at.clone(),
            started_at_ms,
            output_dir: output_dir.to_string_lossy().to_string(),
            filename_template: settings.filename_template.clone(),
            status: SessionStatus::Starting,
            error: None,
            error_details: None,
            recording_id: None,
            ended_at: None,
            runs: Vec::new(),
            segment_seconds: settings.segment_seconds,
            elapsed_ms: 0,
        };
        persist_session(&work_dir, &session)?;
        let view = SessionView {
            id: id.clone(),
            url: session.url.clone(),
            title: session.title.clone(),
            author: session.author.clone(),
            plugin_id: session.plugin_id.clone(),
            plugin_name: session.plugin_name.clone(),
            plugin_version: session.plugin_version.clone(),
            quality_id: session.quality_id.clone(),
            quality_label: session.quality_label.clone(),
            status: SessionStatus::Starting,
            started_at,
            started_at_ms,
            elapsed_ms: 0,
            size_bytes: 0,
            speed: None,
            bitrate_kbps: None,
            runs: 0,
            reconnect_attempt: 0,
            preview_url: Some(preview_url),
            output_path: None,
            recording_id: None,
            playback_url: None,
            error: None,
            error_details: None,
            ended_at: None,
        };
        let shared = Arc::new(SessionShared {
            view: RwLock::new(view.clone()),
            control: SessionControl::new(),
            work_dir: work_dir.clone(),
            preview_state: Mutex::new(Some(preview_state)),
            progress: Mutex::new(ProgressStats {
                position_ms: 0,
                speed: None,
                bitrate_kbps: None,
                last_advance: Instant::now(),
            }),
        });
        self.sessions.write().push(shared.clone());
        self.emit_change();
        let manager = self.clone();
        let plugin_for_thread = plugin.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(format!("record-{}", &id[..6.min(id.len())]))
            .spawn(move || {
                run_session(
                    manager,
                    shared,
                    plugin_for_thread,
                    tools,
                    session,
                    SessionStatus::Starting,
                    Some((stream, quality)),
                );
            })
        {
            self.sessions.write().retain(|s| s.view.read().id != id);
            self.media.unregister_preview(&preview_token);
            let _ = fs::remove_dir_all(&work_dir);
            self.emit_change();
            return Err(AppError::internal(
                t!("recorder.spawn_thread_failed", error = e.to_string()).to_string(),
            ));
        }
        Ok(view)
    }

    pub fn stop_recording(&self, id: &str) -> AppResult<()> {
        let Some(shared) = self.find_session(id) else {
            return Err(AppError::not_found(t!("nouns.recording_task")));
        };
        let status = shared.view.read().status.clone();
        if !status.is_active() {
            return Err(AppError::new(
                "NOT_RECORDING",
                t!("recorder.task_ended").to_string(),
            ));
        }
        if status == SessionStatus::Finalizing {
            return Ok(());
        }
        shared.control.request_stop();
        Ok(())
    }

    pub fn stop_all(&self) {
        for shared in self.sessions.read().iter() {
            let status = shared.view.read().status.clone();
            if status.is_active() && status != SessionStatus::Finalizing {
                shared.control.request_stop();
            }
        }
    }

    pub fn request_stop_all(&self) {
        self.stop_all();
    }

    pub fn wait_all_idle(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if self.active_count() == 0 {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Remove a finished session from the in-memory list. Recovery files stay on disk.
    pub fn dismiss_session(&self, id: &str) -> AppResult<()> {
        let mut sessions = self.sessions.write();
        let Some(pos) = sessions.iter().position(|s| s.view.read().id == id) else {
            return Err(AppError::not_found(t!("nouns.recording_task")));
        };
        if sessions[pos].view.read().status.is_active() {
            return Err(AppError::new(
                "TASK_ACTIVE",
                t!("recorder.task_active_cannot_dismiss").to_string(),
            ));
        }
        sessions.remove(pos);
        drop(sessions);
        self.emit_change();
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Recovery
    // ---------------------------------------------------------------------

    fn read_session_file(work_dir: &Path) -> Option<SessionFile> {
        let raw = fs::read_to_string(work_dir.join("session.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// List recordings left behind by an interrupted/crashed app, or interrupted at runtime.
    pub fn list_recoveries(&self) -> Vec<RecoveryItem> {
        let active_ids: std::collections::HashSet<String> = self
            .sessions
            .read()
            .iter()
            .filter(|s| s.view.read().status.is_active())
            .map(|s| s.view.read().id.clone())
            .collect();
        let mut items = Vec::new();
        let Ok(entries) = fs::read_dir(self.work_root()) else {
            return items;
        };
        for entry in entries.flatten() {
            let work_dir = entry.path();
            if !work_dir.is_dir() {
                continue;
            }
            let Some(session) = Self::read_session_file(&work_dir) else {
                continue;
            };
            if active_ids.contains(&session.id) || session.status == SessionStatus::Completed {
                continue;
            }
            let state = build_preview_state_for_session(&session.id, &work_dir, &session);
            let segs = segment_count(&state);
            if segs == 0 {
                // Nothing recoverable: don't leave empty session directories behind.
                let _ = fs::remove_dir_all(&work_dir);
                continue;
            }
            let crashed = !session.status.is_terminal();
            let error = if crashed {
                Some(t!("recorder.recovery_crash_error").to_string())
            } else {
                session
                    .error
                    .clone()
                    .or_else(|| Some(t!("recorder.recovery_interrupted_error").to_string()))
            };
            items.push(RecoveryItem {
                id: session.id.clone(),
                title: session.title.clone(),
                author: session.author.clone(),
                source_url: session.url.clone(),
                plugin_id: session.plugin_id.clone(),
                plugin_name: session.plugin_name.clone(),
                quality_label: session.quality_label.clone(),
                started_at: session.started_at.clone(),
                output_dir: session.output_dir.clone(),
                status: if crashed {
                    SessionStatus::Interrupted
                } else {
                    session.status.clone()
                },
                reason: session.runs.last().and_then(|r| r.reason.clone()),
                error,
                duration_ms: total_duration_ms(&state),
                size_bytes: util::dir_size(&work_dir.join("runs")),
                segment_count: segs,
                runs: session.runs.len() as u32,
                can_continue: true,
            });
        }
        items.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        items
    }

    pub fn recover(self: &Arc<Self>, id: &str, action: RecoveryAction) -> AppResult<()> {
        let work_dir = self.work_dir(id);
        let Some(session) = Self::read_session_file(&work_dir) else {
            return Err(AppError::new(
                "RECOVERY_NOT_FOUND",
                t!("recorder.recovery_not_found").to_string(),
            ));
        };
        if let Some(shared) = self.find_session(id) {
            if shared.view.read().status.is_active() {
                return Err(AppError::new(
                    "TASK_ACTIVE",
                    t!("recorder.task_active").to_string(),
                ));
            }
        }
        match action {
            RecoveryAction::Discard => {
                fs::remove_dir_all(&work_dir).map_err(|e| {
                    AppError::internal(
                        t!("recorder.delete_unfinished_failed", error = e.to_string()).to_string(),
                    )
                })?;
                self.emit_change();
                Ok(())
            }
            RecoveryAction::Finalize => {
                if self.active_recording_count() >= self.settings.read().max_concurrent {
                    return Err(AppError::new(
                        "CONCURRENCY_LIMIT",
                        t!("recorder.concurrency_limit").to_string(),
                    ));
                }
                let tools = self.ffmpeg.tools()?;
                let mut session = session;
                match commit_finalized(self, &mut session, &tools) {
                    Ok(recording) => {
                        let _ = fs::remove_dir_all(&work_dir);
                        let mut view = completed_view_from_session(
                            &session,
                            &recording,
                            &self.media,
                            util::now_iso(),
                        );
                        view.status = SessionStatus::Completed;
                        self.emit_change();
                        self.emit_finished(view);
                        Ok(())
                    }
                    Err(e) => {
                        // Keep the session + segments and surface the failure through the error.
                        session.status = SessionStatus::Interrupted;
                        session.error = Some(
                            t!("recorder.finalize_failed", error = e.message.clone()).to_string(),
                        );
                        session.error_details = e.details.clone();
                        let _ = persist_session(&work_dir, &session);
                        self.emit_change();
                        Err(e)
                    }
                }
            }
            RecoveryAction::Continue => self.recover_continue(session, work_dir),
        }
    }

    fn recover_continue(
        self: &Arc<Self>,
        mut session: SessionFile,
        work_dir: PathBuf,
    ) -> AppResult<()> {
        let tools = self.ffmpeg.tools()?;
        let settings = self.settings.read().clone();
        if self.active_recording_count() >= settings.max_concurrent {
            return Err(AppError::new(
                "CONCURRENCY_LIMIT",
                t!("recorder.concurrency_limit").to_string(),
            ));
        }
        let plugin = self.plugins.get_loaded(&session.plugin_id).ok_or_else(|| {
            AppError::new(
                "PLUGIN_NOT_FOUND",
                t!("recorder.continue_plugin_not_found").to_string(),
            )
        })?;
        if !plugin.enabled {
            return Err(AppError::new(
                "PLUGIN_DISABLED",
                t!("recorder.continue_plugin_disabled").to_string(),
            ));
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let preview_state = Arc::new(PreviewState::new(&session.id, &token, &work_dir));
        for run in &session.runs {
            preview_state.add_run(work_dir.join("runs").join(format!("{:04}", run.index)));
        }
        let preview_url = self.media.register_preview(preview_state.clone());
        let base_elapsed = session.elapsed_ms.max(total_duration_ms(&preview_state));
        session.elapsed_ms = base_elapsed;
        session.status = SessionStatus::Starting;
        session.error = None;
        session.error_details = None;
        session.ended_at = None;
        session.recording_id = None;
        persist_session(&work_dir, &session)?;
        let view = SessionView {
            id: session.id.clone(),
            url: session.url.clone(),
            title: session.title.clone(),
            author: session.author.clone(),
            plugin_id: session.plugin_id.clone(),
            plugin_name: session.plugin_name.clone(),
            plugin_version: session.plugin_version.clone(),
            quality_id: session.quality_id.clone(),
            quality_label: session.quality_label.clone(),
            status: SessionStatus::Starting,
            started_at: session.started_at.clone(),
            started_at_ms: session.started_at_ms,
            elapsed_ms: base_elapsed,
            size_bytes: util::dir_size(&work_dir.join("runs")),
            speed: None,
            bitrate_kbps: None,
            runs: session.runs.len() as u32,
            reconnect_attempt: 0,
            preview_url: Some(preview_url),
            output_path: None,
            recording_id: None,
            playback_url: None,
            error: None,
            error_details: None,
            ended_at: None,
        };
        let shared = Arc::new(SessionShared {
            view: RwLock::new(view.clone()),
            control: SessionControl::new(),
            work_dir: work_dir.clone(),
            preview_state: Mutex::new(Some(preview_state)),
            progress: Mutex::new(ProgressStats {
                position_ms: 0,
                speed: None,
                bitrate_kbps: None,
                last_advance: Instant::now(),
            }),
        });
        self.sessions.write().push(shared.clone());
        self.emit_change();
        let manager = self.clone();
        std::thread::Builder::new()
            .name(format!("record-{}", &session.id[..6.min(session.id.len())]))
            .spawn(move || {
                run_session(
                    manager,
                    shared,
                    plugin,
                    tools,
                    session,
                    SessionStatus::Starting,
                    None,
                );
            })
            .map_err(|e| {
                AppError::internal(
                    t!("recorder.resume_thread_failed", error = e.to_string()).to_string(),
                )
            })?;
        Ok(())
    }
}

fn build_preview_state_for_session(
    id: &str,
    work_dir: &Path,
    session: &SessionFile,
) -> Arc<PreviewState> {
    let state = Arc::new(PreviewState::new(id, "recovery", work_dir));
    let mut runs: Vec<&RunRecord> = session.runs.iter().collect();
    runs.sort_by_key(|r| r.index);
    for run in runs {
        state.add_run(work_dir.join("runs").join(format!("{:04}", run.index)));
    }
    state
}

fn pick_quality(
    stream: &ResolvedStream,
    requested_id: Option<&str>,
    fallback_to_default: bool,
) -> AppResult<StreamQuality> {
    if let Some(id) = requested_id {
        if let Some(q) = stream.qualities.iter().find(|q| q.id == id) {
            return Ok(q.clone());
        }
        if !fallback_to_default {
            return Err(AppError::new(
                "QUALITY_UNAVAILABLE",
                t!("recorder.quality_unavailable").to_string(),
            ));
        }
    }
    if let Some(def) = stream.default_quality_id.as_ref() {
        if let Some(q) = stream.qualities.iter().find(|q| &q.id == def) {
            return Ok(q.clone());
        }
    }
    stream
        .qualities
        .first()
        .cloned()
        .ok_or_else(|| AppError::new("PLUGIN_RESULT", t!("recorder.no_qualities").to_string()))
}

fn persist_session(work_dir: &Path, session: &SessionFile) -> AppResult<()> {
    util::write_json(&work_dir.join("session.json"), session)
}

fn sleep_interruptible(control: &SessionControl, duration: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < duration {
        if control.stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    !control.stop.load(Ordering::SeqCst)
}

fn backoff(attempt: u32) -> Duration {
    match attempt {
        1 => Duration::from_secs(2),
        2 => Duration::from_secs(5),
        _ => Duration::from_secs(8),
    }
}

fn parse_progress_reader(stdout: ChildStdout, shared: Arc<SessionShared>) {
    let reader = BufReader::new(stdout);
    let mut last_us: Option<i64> = None;
    for line in reader.lines().map_while(Result::ok) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "out_time_us" | "out_time_ms" => {
                if let Ok(v) = value.parse::<i64>() {
                    let ms = v / 1000;
                    let mut stats = shared.progress.lock();
                    if ms > stats.position_ms {
                        stats.position_ms = ms;
                        stats.last_advance = Instant::now();
                    }
                }
            }
            "speed" => {
                let cleaned = value.trim_end_matches('x').trim();
                if !cleaned.is_empty() && cleaned != "N/A" {
                    shared.progress.lock().speed = Some(format!("{cleaned}x"));
                }
            }
            "bitrate" => {
                let cleaned = value
                    .trim_end_matches("kbits/s")
                    .trim_end_matches("bits/s")
                    .trim();
                if let Ok(v) = cleaned.parse::<f64>() {
                    let kbps = if value.contains("kbits/s") {
                        v
                    } else {
                        v / 1000.0
                    };
                    if kbps.is_finite() && kbps >= 0.0 {
                        shared.progress.lock().bitrate_kbps = Some((kbps * 10.0).round() / 10.0);
                    }
                }
            }
            "total_size" => {
                if let Ok(v) = value.parse::<i64>() {
                    if v > 0 {
                        last_us = Some(v);
                    }
                }
            }
            "progress" => {
                // If ffmpeg reports progress but the stream position is still advancing slowly, keep
                // the watchdog alive only when the position actually moved (handled above).
                let _ = last_us;
            }
            _ => {}
        }
    }
}

fn parse_stderr_reader(stderr: ChildStderr, shared: Arc<SessionShared>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        shared.control.push_stderr(trimmed.to_string());
    }
}

/// Pick the first master-declared pair for which the plugin supplied a usable keystream.
fn prepare_mouflon_pair(quality: &StreamQuality) -> AppResult<Option<SegmentDecryptPair>> {
    let Some(spec) = quality.segment_decrypt.as_ref() else {
        return Ok(None);
    };
    if spec.scheme != "mouflon-v2" {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!(
                "mouflon.unsupported_decrypt_scheme",
                scheme = spec.scheme.clone()
            )
            .to_string(),
        ));
    }
    let usable = spec.pairs.iter().find(|pair| {
        pair.keystream
            .as_deref()
            .map(parse_keystream_hex)
            .map(|result| result.is_ok())
            .unwrap_or(false)
    });
    match usable {
        Some(pair) => Ok(Some(pair.clone())),
        None => Err(AppError::new(
            "MOULFON_KEY_MISSING",
            t!("recorder.mouflon_keystream_unavailable").to_string(),
        )),
    }
}

fn run_session(
    manager: Arc<RecorderManager>,
    shared: Arc<SessionShared>,
    plugin: Arc<LoadedPlugin>,
    tools: FfmpegTools,
    mut session: SessionFile,
    first_status: SessionStatus,
    initial: Option<(ResolvedStream, StreamQuality)>,
) {
    let work_dir = shared.work_dir.clone();
    let runs_root = work_dir.join("runs");
    let started_instant = Instant::now();
    let base_elapsed_ms = session.elapsed_ms;
    let auto_reconnect = manager.settings.read().auto_reconnect;
    let mut failures: u32 = 0;
    let mut first = initial;
    let _ = first_status;

    enum LoopEnd {
        Stopped,
        NaturalEnd,
    }

    let end: LoopEnd = 'outer: loop {
        if shared.control.stop.load(Ordering::SeqCst) {
            break LoopEnd::Stopped;
        }
        let ctx_elapsed = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
        let (stream, quality) = match first.take() {
            Some(pair) => pair,
            None => {
                // Resolve with fallback (used for reconnect and for resuming a recovered session).
                {
                    let mut view = shared.view.write();
                    view.status = SessionStatus::Reconnecting;
                    view.reconnect_attempt = failures;
                    view.elapsed_ms = ctx_elapsed;
                }
                session.status = SessionStatus::Reconnecting;
                let _ = persist_session(&work_dir, &session);
                manager.emit_change();
                match manager
                    .plugins
                    .resolve_with_plugin(&plugin, &session.url)
                    .and_then(|s| {
                        Ok((
                            s.clone(),
                            pick_quality(&s, Some(&session.quality_id), true)?,
                        ))
                    }) {
                    Ok((s, q)) => {
                        session.quality_id = q.id.clone();
                        session.quality_label = q.label.clone();
                        session.error = None;
                        session.error_details = None;
                        {
                            let mut view = shared.view.write();
                            view.quality_id = q.id.clone();
                            view.quality_label = q.label.clone();
                            view.error = None;
                            view.error_details = None;
                        }
                        (s, q)
                    }
                    Err(e) => {
                        if shared.control.stop.load(Ordering::SeqCst) {
                            break LoopEnd::Stopped;
                        }
                        failures += 1;
                        let message =
                            t!("recorder.resolve_failed", error = e.message.clone()).to_string();
                        let details = e.details.clone();
                        if !auto_reconnect || failures > MAX_AUTO_RETRIES {
                            mark_interrupted(
                                &manager,
                                &shared,
                                &mut session,
                                &tools,
                                &work_dir,
                                message,
                                details,
                                base_elapsed_ms + started_instant.elapsed().as_millis() as i64,
                            );
                            return;
                        }
                        {
                            let mut view = shared.view.write();
                            view.reconnect_attempt = failures;
                            view.error = Some(
                                t!(
                                    "recorder.reconnecting_resolve_failed",
                                    seconds = format!("{:.0}", backoff(failures).as_secs_f32()),
                                    attempt = failures.to_string(),
                                    max = MAX_AUTO_RETRIES.to_string()
                                )
                                .to_string(),
                            );
                            view.error_details = details.clone();
                        }
                        session.error = Some(message);
                        session.error_details = details;
                        let _ = persist_session(&work_dir, &session);
                        manager.emit_change();
                        if !sleep_interruptible(&shared.control, backoff(failures)) {
                            break LoopEnd::Stopped;
                        }
                        continue 'outer;
                    }
                }
            }
        };
        let _ = &stream; // metadata already stored on the session
        if shared.control.stop.load(Ordering::SeqCst) {
            break LoopEnd::Stopped;
        }

        // Start a new capture run.
        let run_index = session.runs.iter().map(|r| r.index).max().unwrap_or(0) + 1;
        let run_dir = runs_root.join(format!("{run_index:04}"));
        if let Err(e) = fs::create_dir_all(&run_dir) {
            mark_interrupted(
                &manager,
                &shared,
                &mut session,
                &tools,
                &work_dir,
                t!("recorder.create_run_dir_failed", error = e.to_string()).to_string(),
                None,
                base_elapsed_ms + started_instant.elapsed().as_millis() as i64,
            );
            return;
        }
        if let Some(ps) = shared.preview_state.lock().clone() {
            ps.add_run(run_dir.clone());
        }
        session.runs.push(RunRecord {
            index: run_index,
            started_at: util::now_iso(),
            ended_at: None,
            exit_code: None,
            reason: None,
        });
        session.status = SessionStatus::Recording;
        session.error = None;
        session.error_details = None;
        session.quality_id = quality.id.clone();
        session.quality_label = quality.label.clone();
        {
            let mut view = shared.view.write();
            view.status = SessionStatus::Recording;
            view.runs = run_index;
            view.reconnect_attempt = failures;
            view.quality_id = quality.id.clone();
            view.quality_label = quality.label.clone();
            view.error = None;
            view.error_details = None;
        }
        let _ = persist_session(&work_dir, &session);
        manager.emit_change();

        shared.control.clear_stderr();
        *shared.progress.lock() = ProgressStats {
            position_ms: 0,
            speed: None,
            bitrate_kbps: None,
            last_advance: Instant::now(),
        };

        // Mouflon-protected qualities are rewritten to a local playlist before ffmpeg reads it.
        let mut input_worker: Option<MouflonInputWorker> = None;
        let mut input_error: Option<AppError> = None;
        match prepare_mouflon_pair(&quality) {
            Ok(Some(pair)) => {
                match MouflonInputWorker::start(&quality, &pair, manager.media.clone()) {
                    Ok(worker) => input_worker = Some(worker),
                    Err(e) => input_error = Some(e),
                }
            }
            Ok(None) => {}
            Err(e) => input_error = Some(e),
        }
        if let Some(e) = input_error {
            let now = util::now_iso();
            if let Some(run) = session.runs.last_mut() {
                run.ended_at = Some(now);
                run.reason = Some("input_failed".into());
            }
            let message =
                t!("recorder.prepare_input_failed", error = e.message.clone()).to_string();
            failures += 1;
            let should_retry = auto_reconnect && failures <= MAX_AUTO_RETRIES;
            if !should_retry {
                mark_interrupted(
                    &manager,
                    &shared,
                    &mut session,
                    &tools,
                    &work_dir,
                    message,
                    e.details.clone(),
                    base_elapsed_ms + started_instant.elapsed().as_millis() as i64,
                );
                return;
            }
            {
                let mut view = shared.view.write();
                view.status = SessionStatus::Reconnecting;
                view.reconnect_attempt = failures;
                view.error = Some(
                    t!(
                        "recorder.reconnecting_input_failed",
                        seconds = format!("{:.0}", backoff(failures).as_secs_f32()),
                        attempt = failures.to_string(),
                        max = MAX_AUTO_RETRIES.to_string()
                    )
                    .to_string(),
                );
                view.error_details = Some(message.clone());
            }
            session.status = SessionStatus::Reconnecting;
            session.error = Some(message);
            session.error_details = e.details;
            let _ = persist_session(&work_dir, &session);
            manager.emit_change();
            if !sleep_interruptible(&shared.control, backoff(failures)) {
                break LoopEnd::Stopped;
            }
            continue 'outer;
        }

        let proxy = manager.settings.read().proxy.clone();
        let mut cmd = build_hls_command(
            &tools,
            &quality,
            session.segment_seconds,
            &run_dir,
            if proxy.is_empty() {
                None
            } else {
                Some(proxy.as_str())
            },
            input_worker.as_ref().map(|worker| worker.playlist_url()),
        );
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let message = t!("recorder.ffmpeg_spawn_failed", error = e.to_string()).to_string();
                failures += 1;
                let should_retry = auto_reconnect && failures <= MAX_AUTO_RETRIES;
                if !should_retry {
                    mark_interrupted(
                        &manager,
                        &shared,
                        &mut session,
                        &tools,
                        &work_dir,
                        message,
                        None,
                        base_elapsed_ms + started_instant.elapsed().as_millis() as i64,
                    );
                    return;
                }
                {
                    let mut view = shared.view.write();
                    view.status = SessionStatus::Reconnecting;
                    view.error = Some(
                        t!(
                            "recorder.reconnecting_ffmpeg_spawn_failed",
                            attempt = failures.to_string(),
                            max = MAX_AUTO_RETRIES.to_string()
                        )
                        .to_string(),
                    );
                    view.error_details = Some(message);
                }
                session.status = SessionStatus::Reconnecting;
                let _ = persist_session(&work_dir, &session);
                manager.emit_change();
                if !sleep_interruptible(&shared.control, backoff(failures)) {
                    break LoopEnd::Stopped;
                }
                continue 'outer;
            }
        };
        let _process_guard = ProcessGuard::attach(&child);
        *shared.control.stdin.lock() = child.stdin.take();
        let stdout_handle: Option<JoinHandle<()>> = child.stdout.take().map(|stdout| {
            let s = shared.clone();
            std::thread::spawn(move || parse_progress_reader(stdout, s))
        });
        let stderr_handle: Option<JoinHandle<()>> = child.stderr.take().map(|stderr| {
            let s = shared.clone();
            std::thread::spawn(move || parse_stderr_reader(stderr, s))
        });
        let run_started = Instant::now();
        let mut quit_sent_at: Option<Instant> = None;
        let mut kill_sent = false;
        let mut killed_by_watchdog = false;
        let mut last_tick = Instant::now();
        let mut last_persist = Instant::now();
        let status = loop {
            if shared.control.stop.load(Ordering::SeqCst) && quit_sent_at.is_none() {
                quit_sent_at = Some(Instant::now());
                shared.control.send_quit();
            }
            if let Some(sent) = quit_sent_at {
                if sent.elapsed() > Duration::from_secs(8) && !kill_sent {
                    kill_sent = true;
                    let _ = child.kill();
                }
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    break None;
                }
            }
            let stalled = shared.progress.lock().last_advance.elapsed() > STALL_TIMEOUT;
            if stalled {
                killed_by_watchdog = true;
                let _ = child.kill();
                let _ = child.wait();
                let watchdog_line = t!("recorder.watchdog_stalled_detail").to_string();
                shared
                    .control
                    .push_stderr(format!("[watchdog] {watchdog_line}"));
                break None;
            }
            if last_tick.elapsed() >= Duration::from_secs(1) {
                last_tick = Instant::now();
                refresh_progress_view(
                    &shared,
                    &work_dir,
                    &session,
                    base_elapsed_ms,
                    started_instant,
                    &shared.progress,
                );
                manager.emit_tick(shared.view.read().clone());
            }
            if last_persist.elapsed() >= Duration::from_secs(5) {
                last_persist = Instant::now();
                session.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
                let _ = persist_session(&work_dir, &session);
            }
            std::thread::sleep(Duration::from_millis(90));
        };
        *shared.control.stdin.lock() = None;
        if let Some(h) = stdout_handle {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }
        refresh_progress_view(
            &shared,
            &work_dir,
            &session,
            base_elapsed_ms,
            started_instant,
            &shared.progress,
        );
        let worker_error = input_worker.as_ref().and_then(|worker| worker.last_error());
        drop(input_worker);

        let now_iso = util::now_iso();
        let code = status.and_then(|s| s.code());
        let stop_requested = shared.control.stop.load(Ordering::SeqCst);
        let reason = if stop_requested {
            "stopped"
        } else if status.map(|s| s.success()).unwrap_or(false) {
            "ended"
        } else if killed_by_watchdog {
            "stalled"
        } else {
            "failed"
        };
        if let Some(run) = session.runs.last_mut() {
            run.ended_at = Some(now_iso);
            run.exit_code = code;
            run.reason = Some(reason.to_string());
        }
        session.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
        let _ = persist_session(&work_dir, &session);

        if stop_requested {
            break LoopEnd::Stopped;
        }
        if status.map(|s| s.success()).unwrap_or(false) {
            break LoopEnd::NaturalEnd;
        }
        // Failure: decide between reconnect and interruption.
        if run_started.elapsed() > Duration::from_secs(30) {
            failures = 0;
        }
        failures += 1;
        let mut tail = shared.control.stderr_text();
        if let Some(worker_error) = worker_error {
            if !tail.contains(&worker_error) {
                if !tail.is_empty() {
                    tail.push('\n');
                }
                tail.push_str("[hls-rewrite] ");
                tail.push_str(&worker_error);
            }
        }
        let message = summarize_ffmpeg_error(&tail, code, killed_by_watchdog);
        if !auto_reconnect || failures > MAX_AUTO_RETRIES {
            mark_interrupted(
                &manager,
                &shared,
                &mut session,
                &tools,
                &work_dir,
                message,
                if tail.trim().is_empty() {
                    None
                } else {
                    Some(tail)
                },
                base_elapsed_ms + started_instant.elapsed().as_millis() as i64,
            );
            return;
        }
        {
            let mut view = shared.view.write();
            view.status = SessionStatus::Reconnecting;
            view.reconnect_attempt = failures;
            view.error = Some(
                t!(
                    "recorder.reconnecting_connection_lost",
                    seconds = format!("{:.0}", backoff(failures).as_secs_f32()),
                    attempt = failures.to_string(),
                    max = MAX_AUTO_RETRIES.to_string()
                )
                .to_string(),
            );
            view.error_details = if tail.trim().is_empty() {
                None
            } else {
                Some(tail.clone())
            };
        }
        session.status = SessionStatus::Reconnecting;
        session.error = Some(message);
        session.error_details = if tail.trim().is_empty() {
            None
        } else {
            Some(tail)
        };
        let _ = persist_session(&work_dir, &session);
        manager.emit_change();
        if !sleep_interruptible(&shared.control, backoff(failures)) {
            break LoopEnd::Stopped;
        }
    };

    let elapsed = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
    finish_and_finalize(&manager, &shared, &mut session, &tools, &work_dir, elapsed);
    let _ = end;
}

fn refresh_progress_view(
    shared: &Arc<SessionShared>,
    work_dir: &Path,
    _session: &SessionFile,
    base_elapsed_ms: i64,
    started_instant: Instant,
    progress: &Mutex<ProgressStats>,
) {
    let elapsed = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
    let stats = progress.lock();
    let size = util::dir_size(&work_dir.join("runs"));
    let mut view = shared.view.write();
    view.elapsed_ms = elapsed;
    view.size_bytes = size;
    view.speed = stats.speed.clone();
    view.bitrate_kbps = stats.bitrate_kbps;
}

/// Turn streaming and finalize the session. Used when the user stops or the live stream ends cleanly.
fn finish_and_finalize(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    session: &mut SessionFile,
    tools: &FfmpegTools,
    work_dir: &Path,
    final_elapsed_ms: i64,
) {
    session.elapsed_ms = final_elapsed_ms;
    if let Some(ps) = shared.preview_state.lock().clone() {
        ps.set_ended();
    }
    {
        let mut view = shared.view.write();
        view.status = SessionStatus::Finalizing;
        view.elapsed_ms = final_elapsed_ms;
        view.speed = None;
        view.bitrate_kbps = None;
        view.error = None;
        view.error_details = None;
    }
    session.status = SessionStatus::Finalizing;
    session.error = None;
    session.error_details = None;
    let _ = persist_session(work_dir, session);
    manager.emit_change();

    match commit_finalized(manager, session, tools) {
        Ok(recording) => {
            let ended = session.ended_at.clone().unwrap_or_else(util::now_iso);
            let preview_token = shared
                .preview_state
                .lock()
                .as_ref()
                .map(|p| p.token.clone());
            {
                let mut view = shared.view.write();
                view.status = SessionStatus::Completed;
                view.recording_id = Some(recording.id.clone());
                view.output_path = Some(recording.output_path.clone());
                view.playback_url = Some(manager.media.media_url(&recording.id));
                view.preview_url = None;
                view.ended_at = Some(ended);
                view.elapsed_ms = final_elapsed_ms.max(recording.duration_ms);
                view.size_bytes = recording.size_bytes.max(0) as u64;
                view.error = None;
                view.error_details = None;
                view.speed = None;
                view.bitrate_kbps = None;
            }
            *shared.preview_state.lock() = None;
            if let Some(token) = preview_token {
                manager.media.unregister_preview(&token);
            }
            let _ = fs::remove_dir_all(work_dir);
            manager.emit_change();
            manager.emit_finished(shared.view.read().clone());
        }
        Err(e) => {
            let message = t!("recorder.finalize_failed", error = e.message.clone()).to_string();
            let details = e.details.clone();
            {
                let mut view = shared.view.write();
                view.status = SessionStatus::Interrupted;
                view.error = Some(message.clone());
                view.error_details = details.clone();
                view.ended_at = Some(util::now_iso());
                view.elapsed_ms = final_elapsed_ms;
                view.speed = None;
                view.bitrate_kbps = None;
                view.preview_url = None;
            }
            session.status = SessionStatus::Interrupted;
            session.error = Some(message.clone());
            session.error_details = details.clone();
            session.ended_at = Some(util::now_iso());
            let _ = persist_session(work_dir, session);
            let preview_token = shared
                .preview_state
                .lock()
                .as_ref()
                .map(|p| p.token.clone());
            if let Some(token) = preview_token {
                manager.media.unregister_preview(&token);
            }
            if let Some(ps) = shared.preview_state.lock().clone() {
                ps.set_ended();
            }
            // Segments stay on disk so the user can retry finalize or continue from recovery.
            if util::dir_size(&work_dir.join("runs")) == 0 {
                let _ = fs::remove_dir_all(work_dir);
            }
            manager.emit_change();
            manager.emit_finished(shared.view.read().clone());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn mark_interrupted(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    session: &mut SessionFile,
    tools: &FfmpegTools,
    work_dir: &Path,
    message: String,
    details: Option<String>,
    final_elapsed_ms: i64,
) {
    let _ = tools;
    session.status = SessionStatus::Interrupted;
    session.error = Some(message.clone());
    session.error_details = details.clone();
    session.ended_at = Some(util::now_iso());
    session.elapsed_ms = final_elapsed_ms;
    let _ = persist_session(work_dir, session);
    let preview_token = shared
        .preview_state
        .lock()
        .as_ref()
        .map(|p| p.token.clone());
    if let Some(ps) = shared.preview_state.lock().clone() {
        ps.set_ended();
    }
    {
        let mut view = shared.view.write();
        view.status = SessionStatus::Interrupted;
        view.error = Some(message);
        view.error_details = details;
        view.ended_at = Some(util::now_iso());
        view.elapsed_ms = final_elapsed_ms;
        view.size_bytes = util::dir_size(&work_dir.join("runs"));
        view.speed = None;
        view.bitrate_kbps = None;
        view.preview_url = None;
    }
    if let Some(token) = preview_token {
        manager.media.unregister_preview(&token);
    }
    if util::dir_size(&work_dir.join("runs")) == 0 {
        let _ = fs::remove_dir_all(work_dir);
    }
    manager.emit_change();
    manager.emit_finished(shared.view.read().clone());
}

fn summarize_ffmpeg_error(tail: &str, code: Option<i32>, killed_by_watchdog: bool) -> String {
    if killed_by_watchdog {
        return t!("recorder.stream_stalled").to_string();
    }
    // Pick the last non-banner line, which usually contains ffmpeg's actual error.
    let line: String = tail
        .lines()
        .rev()
        .map(|l| l.trim())
        .find(|l| {
            !l.is_empty()
                && !l.starts_with("[watchdog]")
                && !l.starts_with("frame=")
                && !l.starts_with("size=")
                && !l.starts_with("Press [q]")
        })
        .map(|l| l.to_string())
        .unwrap_or_else(|| t!("recorder.ffmpeg_exited_unexpectedly").to_string());
    let line: String = line.chars().take(220).collect();
    match code {
        Some(c) => t!(
            "recorder.stream_interrupted_with_code",
            code = c.to_string(),
            line = line
        )
        .to_string(),
        None => t!("recorder.stream_interrupted", line = line).to_string(),
    }
}

/// Finalize a session on disk, write the library record and thumbnail. Does not delete the work
/// directory; callers switch the UI to the final file first and then clean up.
fn commit_finalized(
    manager: &Arc<RecorderManager>,
    session: &mut SessionFile,
    tools: &FfmpegTools,
) -> AppResult<Recording> {
    let work_dir = manager.work_dir(&session.id);
    let output_dir = ensure_output_dir(&session.output_dir)?;
    let now = util::local_now();
    let stem = util::render_filename_template(
        &session.filename_template,
        &session.title,
        session.author.as_deref().unwrap_or(""),
        &session.quality_label,
        &session.plugin_name,
        now,
    );
    let meta = FinalizeMeta {
        title: &session.title,
        author: session.author.as_deref(),
        source_url: &session.url,
    };
    let result = finalize_session(tools, &work_dir, &session.runs, &output_dir, &stem, &meta)?;
    let ended_at = util::now_iso();
    let recording_id = uuid::Uuid::new_v4().simple().to_string();
    let thumb_path = manager
        .paths
        .thumbnails_dir
        .join(format!("{recording_id}.jpg"));
    generate_thumbnail(&tools.ffmpeg, &result.output_path, &thumb_path);
    let thumbnail_path = if thumb_path.is_file() {
        Some(thumb_path.to_string_lossy().to_string())
    } else {
        None
    };
    let recording = Recording {
        id: recording_id.clone(),
        title: session.title.clone(),
        author: session.author.clone(),
        source_url: session.url.clone(),
        plugin_id: session.plugin_id.clone(),
        plugin_name: session.plugin_name.clone(),
        plugin_version: session.plugin_version.clone(),
        quality_label: session.quality_label.clone(),
        output_path: result.output_path.to_string_lossy().to_string(),
        container: result.container.clone(),
        duration_ms: result.duration_ms,
        size_bytes: result.size_bytes as i64,
        started_at: session.started_at.clone(),
        ended_at: ended_at.clone(),
        status: "completed".into(),
        thumbnail_path,
        error: None,
        created_at: ended_at.clone(),
        thumbnail_url: None,
    };
    manager.library.insert(&recording)?;
    session.status = SessionStatus::Completed;
    session.recording_id = Some(recording_id);
    session.ended_at = Some(ended_at);
    session.error = None;
    session.error_details = None;
    Ok(recording)
}

fn completed_view_from_session(
    session: &SessionFile,
    recording: &Recording,
    media: &MediaServer,
    ended_at: String,
) -> SessionView {
    SessionView {
        id: session.id.clone(),
        url: session.url.clone(),
        title: session.title.clone(),
        author: session.author.clone(),
        plugin_id: session.plugin_id.clone(),
        plugin_name: session.plugin_name.clone(),
        plugin_version: session.plugin_version.clone(),
        quality_id: session.quality_id.clone(),
        quality_label: session.quality_label.clone(),
        status: SessionStatus::Completed,
        started_at: session.started_at.clone(),
        started_at_ms: session.started_at_ms,
        elapsed_ms: recording.duration_ms,
        size_bytes: recording.size_bytes.max(0) as u64,
        speed: None,
        bitrate_kbps: None,
        runs: session.runs.len() as u32,
        reconnect_attempt: 0,
        preview_url: None,
        output_path: Some(recording.output_path.clone()),
        recording_id: Some(recording.id.clone()),
        playback_url: Some(media.media_url(&recording.id)),
        error: None,
        error_details: None,
        ended_at: Some(ended_at),
    }
}
