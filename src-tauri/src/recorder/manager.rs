use crate::config::{ensure_output_dir, recording_output_dir, AppPaths, Settings};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{FfmpegManager, FfmpegTools};
use crate::ffmpeg::probe::{probe_media, probe_remote_media};
use crate::library::{generate_thumbnail, Library, Recording};
use crate::media::MediaServer;
use crate::mouflon::parse_keystream_hex;
use crate::net::{ffmpeg as net_ffmpeg, NetworkConfig, ProxyConfig, ProxyScope};
use crate::plugins::manager::PluginManager;
use crate::plugins::models::{LoadedPlugin, ResolvedStream, SegmentDecryptPair, StreamQuality};
use crate::recorder::ffmpeg::{
    build_download_command, build_hls_command, is_hls_input, DirectCaptureKind,
};
use crate::recorder::finalize::{finalize_session, FinalizeMeta};
use crate::recorder::hls_rewrite::{self, MouflonInputWorker};
use crate::recorder::models::{
    FinalizePhase, FinalizeProgress, RecoveryAction, RecoveryItem, RunRecord, SessionFile,
    SessionStatus, SessionView, StopReason,
};
use crate::recorder::playlist::{
    parse_ffmpeg_playlist, parse_live_playlist_durations, resume_live_start_index, segment_count,
    total_duration_ms, PreviewState,
};
use crate::recorder::process_guard::ProcessGuard;
use crate::util;
use parking_lot::{Mutex, RwLock};
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type SimpleCallback = Arc<dyn Fn() + Send + Sync>;
pub type TickCallback = Arc<dyn Fn(SessionView) + Send + Sync>;
pub type FinishedCallback = Arc<dyn Fn(SessionView) + Send + Sync>;

const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long ffmpeg gets to flush its in-progress HLS segment after a quit request before the
/// process is killed.
const GRACEFUL_QUIT_TIMEOUT: Duration = Duration::from_secs(8);
const WORK_DIR_NAME: &str = "work";
const MAX_WAIT_BACKOFF: Duration = Duration::from_secs(30);

struct ProgressStats {
    position_ms: i64,
    speed: Option<String>,
    bitrate_kbps: Option<f64>,
    last_advance: Instant,
}

struct SessionControl {
    stop: AtomicBool,
    stop_reason: Mutex<Option<StopReason>>,
    stdin: Mutex<Option<ChildStdin>>,
    stderr_tail: Mutex<VecDeque<String>>,
}

impl SessionControl {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            stop_reason: Mutex::new(None),
            stdin: Mutex::new(None),
            stderr_tail: Mutex::new(VecDeque::with_capacity(48)),
        }
    }

    fn request_stop(&self, reason: StopReason) {
        {
            let mut slot = self.stop_reason.lock();
            if slot.is_none() {
                *slot = Some(reason);
            }
        }
        self.stop.store(true, Ordering::SeqCst);
        self.send_quit();
    }

    fn requested_reason(&self) -> Option<StopReason> {
        self.stop_reason.lock().clone()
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
    /// Source HLS segments ffmpeg reported as skipped across all runs of this session.
    skipped_segments: AtomicU32,
}

pub struct RecorderManager {
    paths: AppPaths,
    settings: Arc<RwLock<Settings>>,
    plugins: Arc<PluginManager>,
    ffmpeg: Arc<FfmpegManager>,
    library: Arc<Library>,
    media: Arc<MediaServer>,
    network: NetworkConfig,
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
        network: NetworkConfig,
    ) -> Arc<Self> {
        let _ = fs::create_dir_all(paths.data_dir.join(WORK_DIR_NAME));
        Arc::new(Self {
            paths,
            settings,
            plugins,
            ffmpeg,
            library,
            media,
            network,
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

    /// Sessions currently holding a capture slot. Waiting/reconnecting sessions have released
    /// their slot and must re-acquire one before starting another capture run.
    fn active_recording_count(&self) -> usize {
        self.sessions
            .read()
            .iter()
            .filter(|s| {
                matches!(
                    s.view.read().status,
                    SessionStatus::Starting | SessionStatus::Recording
                )
            })
            .count()
    }

    /// Atomically reserve a capture slot for a session that is resuming from a wait state.
    /// The caller must follow up with a `Recording` transition or release the slot on failure.
    fn try_acquire_slot(&self, shared: &Arc<SessionShared>) -> bool {
        let sessions = self.sessions.write();
        let max = self.settings.read().max_concurrent;
        let occupied = sessions
            .iter()
            .filter(|s| {
                matches!(
                    s.view.read().status,
                    SessionStatus::Starting | SessionStatus::Recording
                )
            })
            .count();
        if occupied >= max {
            return false;
        }
        shared.view.write().status = SessionStatus::Starting;
        true
    }

    fn active_session_view_for_follow(&self, follow_id: &str, url: &str) -> Option<SessionView> {
        self.sessions.read().iter().find_map(|s| {
            let view = s.view.read();
            (view.status.is_active()
                && (view.follow_id.as_deref() == Some(follow_id) || view.url == url))
                .then(|| view.clone())
        })
    }

    pub fn has_active_session_for_follow(&self, follow_id: &str, url: &str) -> bool {
        self.active_session_view_for_follow(follow_id, url)
            .is_some()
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
        self.start_recording_with_origin(url, plugin_id, quality_id, None, false)
    }

    pub fn start_follow_recording(
        self: &Arc<Self>,
        follow_id: &str,
        url: &str,
        plugin_id: Option<&str>,
        auto_started: bool,
    ) -> AppResult<SessionView> {
        if let Some(existing) = self.active_session_view_for_follow(follow_id, url) {
            return Ok(existing);
        }
        let plugin_id = match plugin_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => id.to_string(),
            None => self.plugins.resolve(url)?.plugin.manifest.id.clone(),
        };
        self.start_recording_with_origin(url, &plugin_id, None, Some(follow_id), auto_started)
    }

    pub fn start_recording_with_origin(
        self: &Arc<Self>,
        url: &str,
        plugin_id: &str,
        quality_id: Option<&str>,
        follow_id: Option<&str>,
        auto_started: bool,
    ) -> AppResult<SessionView> {
        let url = url.trim();
        if url.is_empty() {
            return Err(AppError::invalid_input(
                t!("recorder.url_required").to_string(),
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
        // Avoid starting a duplicate session for the same source URL and quality. Different
        // qualities of one page (e.g. live vs. a replay slot) are distinct sessions.
        if let Some(existing) = self.sessions.read().iter().find_map(|s| {
            let view = s.view.read();
            (view.status.is_active() && view.url == url && view.quality_id == quality.id)
                .then(|| view.clone())
        }) {
            return Ok(existing);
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
        // Finite streams are downloaded to one file and cannot be previewed as a live HLS
        // playlist, so they have no preview endpoint.
        let preview_state = if quality.finite {
            None
        } else {
            Some(Arc::new(PreviewState::new(&id, &token, &work_dir)))
        };
        let preview_token = preview_state.as_ref().map(|state| state.token.clone());
        let preview_url = preview_state
            .as_ref()
            .map(|state| self.media.register_preview(state.clone()));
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
            follow_id: follow_id.map(str::to_string),
            auto_started,
            stop_reason: None,
            quality_finite: quality.finite,
            skipped_segments: 0,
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
            preview_url,
            output_path: None,
            recording_id: None,
            playback_url: None,
            error: None,
            error_details: None,
            ended_at: None,
            follow_id: session.follow_id.clone(),
            auto_started,
            stop_reason: None,
            skipped_segments: 0,
            finalize_progress: None,
        };
        let shared = Arc::new(SessionShared {
            view: RwLock::new(view.clone()),
            control: SessionControl::new(),
            work_dir: work_dir.clone(),
            preview_state: Mutex::new(preview_state),
            progress: Mutex::new(ProgressStats {
                position_ms: 0,
                speed: None,
                bitrate_kbps: None,
                last_advance: Instant::now(),
            }),
            skipped_segments: AtomicU32::new(0),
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
            if let Some(token) = preview_token {
                self.media.unregister_preview(&token);
            }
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
        shared.control.request_stop(StopReason::User);
        self.mark_stopping(&shared, StopReason::User);
        Ok(())
    }

    /// Reflect a requested stop on the session view right away so the UI shows "stopping"
    /// while ffmpeg flushes its last segments (which can take several seconds).
    fn mark_stopping(&self, shared: &Arc<SessionShared>, reason: StopReason) {
        let view = {
            let mut view = shared.view.write();
            if view.stop_reason.is_none() {
                view.stop_reason = Some(reason);
            }
            view.finalize_progress = Some(FinalizeProgress::new(FinalizePhase::Stopping, 0.0));
            view.speed = None;
            view.bitrate_kbps = None;
            view.clone()
        };
        self.emit_tick(view);
    }

    fn stop_all_with_reason(&self, reason: StopReason) {
        for shared in self.sessions.read().iter() {
            let status = shared.view.read().status.clone();
            if status.is_active() && status != SessionStatus::Finalizing {
                shared.control.request_stop(reason.clone());
                self.mark_stopping(shared, reason.clone());
            }
        }
    }

    pub fn stop_all(&self) {
        self.stop_all_with_reason(StopReason::User);
    }

    pub fn request_stop_all(&self) {
        self.stop_all();
    }

    pub fn stop_all_for_shutdown(&self) {
        self.stop_all_with_reason(StopReason::Shutdown);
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
                let (shared, previous) = self.register_finalizing_session(&session);
                self.emit_change();
                let manager = self.clone();
                let session_for_thread = session.clone();
                let shared_for_thread = shared.clone();
                let spawned = std::thread::Builder::new()
                    .name(format!("finalize-{}", &id[..6.min(id.len())]))
                    .spawn(move || {
                        finalize_recovered_session(
                            &manager,
                            &shared_for_thread,
                            session_for_thread,
                            &tools,
                        );
                    });
                if let Err(e) = spawned {
                    self.rollback_finalizing(&shared, previous);
                    return Err(AppError::internal(
                        t!("recorder.resume_thread_failed", error = e.to_string()).to_string(),
                    ));
                }
                Ok(())
            }
            RecoveryAction::Continue => self.recover_continue(session, work_dir),
        }
    }

    /// Register a recovery/orphan session as an in-memory finalizing session so the regular
    /// session card shows its progress. Returns the shared entry plus the previous view when an
    /// older terminal entry with the same id was replaced.
    fn register_finalizing_session(
        &self,
        session: &SessionFile,
    ) -> (Arc<SessionShared>, Option<SessionView>) {
        let work_dir = self.work_dir(&session.id);
        let view = finalizing_view_from_session(session, &work_dir);
        let shared = Arc::new(SessionShared {
            view: RwLock::new(view),
            control: SessionControl::new(),
            work_dir,
            preview_state: Mutex::new(None),
            progress: Mutex::new(ProgressStats {
                position_ms: 0,
                speed: None,
                bitrate_kbps: None,
                last_advance: Instant::now(),
            }),
            skipped_segments: AtomicU32::new(session.skipped_segments),
        });
        let mut sessions = self.sessions.write();
        let previous = if let Some(pos) = sessions
            .iter()
            .position(|s| s.view.read().id == session.id)
        {
            let prev = sessions[pos].view.read().clone();
            sessions[pos] = shared.clone();
            Some(prev)
        } else {
            sessions.push(shared.clone());
            None
        };
        (shared, previous)
    }

    fn rollback_finalizing(&self, shared: &Arc<SessionShared>, previous: Option<SessionView>) {
        match previous {
            Some(view) => *shared.view.write() = view,
            None => self
                .sessions
                .write()
                .retain(|s| !Arc::ptr_eq(s, shared)),
        }
        self.emit_change();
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
        if session.quality_finite {
            // A finite stream cannot be resumed mid-file: restart the download from scratch so
            // the final file never contains duplicated audio.
            let runs_dir = work_dir.join("runs");
            let _ = fs::remove_dir_all(&runs_dir);
            fs::create_dir_all(&runs_dir)?;
            session.runs.clear();
            session.elapsed_ms = 0;
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let preview_state = if session.quality_finite {
            None
        } else {
            let state = Arc::new(PreviewState::new(&session.id, &token, &work_dir));
            for run in &session.runs {
                state.add_run(work_dir.join("runs").join(format!("{:04}", run.index)));
            }
            Some(state)
        };
        let preview_url = preview_state
            .as_ref()
            .map(|state| self.media.register_preview(state.clone()));
        let base_elapsed = match preview_state.as_ref() {
            Some(state) => session.elapsed_ms.max(total_duration_ms(state)),
            None => session.elapsed_ms,
        };
        session.elapsed_ms = base_elapsed;
        session.status = SessionStatus::Starting;
        session.error = None;
        session.error_details = None;
        session.ended_at = None;
        session.recording_id = None;
        session.stop_reason = None;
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
            preview_url,
            output_path: None,
            recording_id: None,
            playback_url: None,
            error: None,
            error_details: None,
            ended_at: None,
            follow_id: session.follow_id.clone(),
            auto_started: session.auto_started,
            stop_reason: None,
            skipped_segments: session.skipped_segments,
            finalize_progress: None,
        };
        let shared = Arc::new(SessionShared {
            view: RwLock::new(view.clone()),
            control: SessionControl::new(),
            work_dir: work_dir.clone(),
            preview_state: Mutex::new(preview_state),
            progress: Mutex::new(ProgressStats {
                position_ms: 0,
                speed: None,
                bitrate_kbps: None,
                last_advance: Instant::now(),
            }),
            skipped_segments: AtomicU32::new(session.skipped_segments),
        });
        {
            let mut sessions = self.sessions.write();
            if let Some(pos) = sessions
                .iter()
                .position(|s| s.view.read().id == session.id)
            {
                sessions[pos] = shared.clone();
            } else {
                sessions.push(shared.clone());
            }
        }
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

    /// Finalize recordings left behind by a crash or abnormal exit, in the background.
    /// Sessions are hidden from the recovery list while being processed; failures stay
    /// recoverable through the existing recovery actions.
    pub fn start_orphan_recovery(self: &Arc<Self>) {
        let tools = match self.ffmpeg.tools() {
            Ok(tools) => tools,
            Err(e) => {
                tracing::warn!(
                    error = %e.message,
                    "skipping automatic finalization of leftover recordings: ffmpeg unavailable"
                );
                return;
            }
        };
        let active_ids: HashSet<String> = self
            .sessions
            .read()
            .iter()
            .filter(|s| s.view.read().status.is_active())
            .map(|s| s.view.read().id.clone())
            .collect();
        let mut candidates: Vec<SessionFile> = Vec::new();
        let Ok(entries) = fs::read_dir(self.work_root()) else {
            return;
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
            let preview = build_preview_state_for_session(&session.id, &work_dir, &session);
            if segment_count(&preview) == 0 {
                let _ = fs::remove_dir_all(&work_dir);
                continue;
            }
            candidates.push(session);
        }
        if candidates.is_empty() {
            return;
        }
        // Register every candidate as a finalizing session up front so the UI (bootstrap
        // snapshot + progress ticks) shows the automatic finalization from the start.
        let mut registered: Vec<(SessionFile, Arc<SessionShared>)> = Vec::with_capacity(candidates.len());
        let mut rollback: Vec<(Arc<SessionShared>, Option<SessionView>)> =
            Vec::with_capacity(candidates.len());
        for session in candidates {
            let (shared, previous) = self.register_finalizing_session(&session);
            rollback.push((shared.clone(), previous));
            registered.push((session, shared));
        }
        self.emit_change();
        let manager = self.clone();
        let spawned = std::thread::Builder::new()
            .name("recover-orphans".into())
            .spawn(move || {
                for (session, shared) in registered {
                    finalize_recovered_session(&manager, &shared, session, &tools);
                }
            });
        if spawned.is_err() {
            for (shared, previous) in rollback {
                match previous {
                    Some(view) => *shared.view.write() = view,
                    None => {
                        self.sessions.write().retain(|s| !Arc::ptr_eq(s, &shared));
                    }
                }
            }
            self.emit_change();
        }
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

/// Write the VOD playlist for a direct-download run: one capture file entry so the finalize,
/// preview and recovery pipelines handle it like a one-segment run.
fn write_direct_playlist(
    run_dir: &Path,
    file_name: &str,
    duration_secs: f64,
) -> std::io::Result<()> {
    let duration = if duration_secs.is_finite() && duration_secs > 0.0 {
        duration_secs
    } else {
        4.0
    };
    let target = duration.ceil().max(1.0) as u64;
    let playlist = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{duration:.3},\n{file_name}\n#EXT-X-ENDLIST\n"
    );
    fs::write(run_dir.join("live.m3u8"), playlist)
}

/// After a direct-download run exits, rewrite the run playlist with the captured file's probed
/// duration. Returns false (and removes the placeholders) when nothing was downloaded.
fn refresh_direct_playlist(tools: &FfmpegTools, run_dir: &Path, file_name: &str) -> bool {
    let capture_path = run_dir.join(file_name);
    let size = fs::metadata(&capture_path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = fs::remove_file(run_dir.join("live.m3u8"));
        let _ = fs::remove_file(&capture_path);
        return false;
    }
    let duration_secs = probe_media(&tools.ffprobe, &capture_path)
        .ok()
        .map(|info| info.duration_ms as f64 / 1000.0)
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .unwrap_or(4.0);
    write_direct_playlist(run_dir, file_name, duration_secs).is_ok()
}

/// Decide how a finite quality is captured: audio-only media is saved straight into an audio
/// container (no video/TS wrapper); video, unprobeable media or Mouflon-rewritten playlists
/// keep the single-file MPEG-TS path.
fn choose_direct_capture_kind(
    tools: &FfmpegTools,
    quality: &StreamQuality,
    proxy: &crate::net::FfmpegProxyPlan,
    input_override: Option<&str>,
    input_url: &str,
) -> DirectCaptureKind {
    if input_override.is_some() {
        return DirectCaptureKind::VideoTs;
    }
    match probe_remote_media(&tools.ffprobe, input_url, &quality.headers, proxy) {
        Some(info) if info.has_audio && !info.has_video => match info.audio_codec.as_deref() {
            // Codecs the MP4/M4A muxer can hold without re-encoding.
            Some("aac") | Some("mp3") | Some("alac") | Some("ac3") | Some("eac3") => {
                DirectCaptureKind::AudioM4a
            }
            // Anything else goes into a permissive Matroska audio container.
            _ => DirectCaptureKind::AudioMka,
        },
        _ => DirectCaptureKind::VideoTs,
    }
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

fn wait_backoff(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::from_secs(2),
        2 => Duration::from_secs(5),
        3 => Duration::from_secs(10),
        4 => Duration::from_secs(20),
        _ => MAX_WAIT_BACKOFF,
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
        let skipped = skipped_segments_in_line(trimmed);
        if skipped > 0 {
            let total = shared.skipped_segments.fetch_add(skipped, Ordering::SeqCst) + skipped;
            shared.view.write().skipped_segments = total;
        }
        shared.control.push_stderr(trimmed.to_string());
    }
}

/// Number of source HLS segments ffmpeg reported as skipped on one stderr line. Covers the HLS
/// demuxer's "Segment N of playlist M failed too many times, skipping" and "skipping N segments
/// ahead, expired from playlists" warnings.
fn skipped_segments_in_line(line: &str) -> u32 {
    if line.contains("failed too many times, skipping") {
        return 1;
    }
    if let Some(pos) = line.find("skipping ") {
        let rest = &line[pos + "skipping ".len()..];
        if rest.contains("segments ahead, expired from playlists") {
            if let Some(count) = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u32>().ok())
            {
                return count;
            }
        }
    }
    0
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

enum WaitOutcome {
    Resume(ResolvedStream, StreamQuality),
    Finalize(StopReason),
}

/// Wait for a finished/interrupted stream to resume, appending another run to the same
/// session when it does. Gives up at the configured deadline and lets the caller finalize.
#[allow(clippy::too_many_arguments)]
fn wait_for_resume(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    session: &mut SessionFile,
    plugin: &Arc<LoadedPlugin>,
    work_dir: &Path,
    base_elapsed_ms: i64,
    started_instant: Instant,
    after_natural_end: bool,
    initial_error: Option<(String, Option<String>)>,
    failures: &mut u32,
    deadline: &mut Option<Instant>,
) -> WaitOutcome {
    let settings = manager.settings.read().clone();
    if !settings.auto_reconnect || settings.resume_wait_seconds == 0 {
        return WaitOutcome::Finalize(if after_natural_end {
            StopReason::Natural
        } else {
            StopReason::Timeout
        });
    }
    let deadline_at = *deadline.get_or_insert_with(|| {
        Instant::now() + Duration::from_secs(u64::from(settings.resume_wait_seconds))
    });
    let wait_status = if after_natural_end {
        SessionStatus::Waiting
    } else {
        SessionStatus::Reconnecting
    };
    let (mut last_message, mut last_details) = initial_error.unwrap_or_else(|| {
        if after_natural_end {
            (t!("recorder.waiting_resume").to_string(), None)
        } else {
            (t!("recorder.reconnecting").to_string(), None)
        }
    });
    {
        let mut view = shared.view.write();
        view.status = wait_status.clone();
        view.reconnect_attempt = *failures;
        view.error = Some(last_message.clone());
        view.error_details = last_details.clone();
        view.speed = None;
        view.bitrate_kbps = None;
        view.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
    }
    session.status = wait_status.clone();
    session.error = Some(last_message.clone());
    session.error_details = last_details.clone();
    session.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
    let _ = persist_session(work_dir, session);
    manager.emit_change();

    loop {
        if shared.control.stop.load(Ordering::SeqCst) {
            return WaitOutcome::Finalize(
                shared
                    .control
                    .requested_reason()
                    .unwrap_or(StopReason::User),
            );
        }
        if Instant::now() >= deadline_at {
            return WaitOutcome::Finalize(StopReason::Timeout);
        }
        let outcome = manager
            .plugins
            .resolve_with_plugin(plugin, &session.url)
            .and_then(|s| {
                // A finite-quality session (e.g. a replay) must resume into the very same
                // finite quality; falling back to the default live quality would download a
                // different stream.
                let q = pick_quality(&s, Some(&session.quality_id), !session.quality_finite)?;
                if session.quality_finite && !q.finite {
                    return Err(AppError::new(
                        "QUALITY_UNAVAILABLE",
                        t!("recorder.quality_unavailable").to_string(),
                    ));
                }
                Ok((s, q))
            });
        match outcome {
            Ok((stream, quality)) => {
                if manager.try_acquire_slot(shared) {
                    session.quality_id = quality.id.clone();
                    session.quality_label = quality.label.clone();
                    session.quality_finite = quality.finite;
                    session.error = None;
                    session.error_details = None;
                    *failures = 0;
                    {
                        let mut view = shared.view.write();
                        view.quality_id = quality.id.clone();
                        view.quality_label = quality.label.clone();
                        view.error = None;
                        view.error_details = None;
                        view.reconnect_attempt = 0;
                    }
                    return WaitOutcome::Resume(stream, quality);
                }
                last_message = t!("recorder.waiting_slot_unavailable").to_string();
                last_details = None;
            }
            Err(e) => {
                *failures += 1;
                last_message = if after_natural_end {
                    t!("recorder.waiting_resolve_failed", error = e.message.clone()).to_string()
                } else {
                    t!(
                        "recorder.reconnecting_resolve_failed",
                        error = e.message.clone()
                    )
                    .to_string()
                };
                last_details = e.details.clone();
            }
        }
        let remaining = deadline_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return WaitOutcome::Finalize(StopReason::Timeout);
        }
        let delay = wait_backoff(*failures).min(remaining);
        {
            let mut view = shared.view.write();
            view.status = wait_status.clone();
            view.reconnect_attempt = *failures;
            view.error = Some(last_message.clone());
            view.error_details = last_details.clone();
            view.speed = None;
            view.bitrate_kbps = None;
            view.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
        }
        session.status = wait_status.clone();
        session.error = Some(last_message.clone());
        session.error_details = last_details.clone();
        session.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
        let _ = persist_session(work_dir, session);
        manager.emit_change();
        if !sleep_interruptible(&shared.control, delay) {
            return WaitOutcome::Finalize(
                shared
                    .control
                    .requested_reason()
                    .unwrap_or(StopReason::User),
            );
        }
    }
}

/// Pick the `-live_start_index` for a resumed live run: start at the source segment that was
/// live when the previous run last captured media, so a reconnect overlaps slightly instead of
/// skipping past the live window. Returns None (ffmpeg's default of 3 segments from the end)
/// when the playlist cannot be read.
fn resume_start_index_for_run(
    quality: &StreamQuality,
    input_worker: Option<&MouflonInputWorker>,
    proxy_config: &ProxyConfig,
    previous_last_advance: Option<Instant>,
) -> Option<i32> {
    let elapsed = previous_last_advance?.elapsed();
    let text = match input_worker {
        Some(worker) => worker.current_playlist()?,
        None => {
            let client = hls_rewrite::build_client(proxy_config).ok()?;
            hls_rewrite::fetch_playlist_text(&client, &quality.url, &quality.headers)?
        }
    };
    let durations = parse_live_playlist_durations(&text);
    resume_live_start_index(&durations, elapsed)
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
    let mut failures: u32 = 0;
    let mut first = initial;
    let mut after_natural_end = false;
    let mut pending_error: Option<(String, Option<String>)> = None;
    let mut wait_deadline: Option<Instant> = None;
    let _ = first_status;

    let final_reason: StopReason = 'outer: loop {
        if shared.control.stop.load(Ordering::SeqCst) {
            break shared
                .control
                .requested_reason()
                .unwrap_or(StopReason::User);
        }
        let (stream, quality) = match first.take() {
            Some(pair) => pair,
            None => match wait_for_resume(
                &manager,
                &shared,
                &mut session,
                &plugin,
                &work_dir,
                base_elapsed_ms,
                started_instant,
                after_natural_end,
                pending_error.take(),
                &mut failures,
                &mut wait_deadline,
            ) {
                WaitOutcome::Resume(stream, quality) => (stream, quality),
                WaitOutcome::Finalize(reason) => break reason,
            },
        };
        let _ = &stream; // metadata already stored on the session
        if shared.control.stop.load(Ordering::SeqCst) {
            break shared
                .control
                .requested_reason()
                .unwrap_or(StopReason::User);
        }

        // Start a new capture run.
        let has_previous_run = !session.runs.is_empty();
        // Last time the previous run's output timestamp advanced; used to pick the segment a
        // resumed run should start from. Read before progress is reset for this run.
        let previous_last_advance =
            has_previous_run.then(|| shared.progress.lock().last_advance);
        let run_index = session.runs.iter().map(|r| r.index).max().unwrap_or(0) + 1;
        let run_dir = runs_root.join(format!("{run_index:04}"));
        if let Err(e) = fs::create_dir_all(&run_dir) {
            failures += 1;
            after_natural_end = false;
            pending_error = Some((
                t!("recorder.create_run_dir_failed", error = e.to_string()).to_string(),
                None,
            ));
            release_slot_to_reconnecting(
                &manager,
                &shared,
                &mut session,
                &work_dir,
                &mut failures,
                pending_error.clone(),
            );
            continue 'outer;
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
        session.quality_finite = quality.finite;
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

        // Snapshot the effective recording proxy once per run so the Mouflon worker
        // and ffmpeg always agree on the same configuration.
        let proxy_config = manager.network.for_scope(ProxyScope::Recording);

        // Mouflon-protected qualities are rewritten to a local playlist before ffmpeg reads it.
        let mut input_worker: Option<MouflonInputWorker> = None;
        let mut input_error: Option<AppError> = None;
        match prepare_mouflon_pair(&quality) {
            Ok(Some(pair)) => {
                match MouflonInputWorker::start(
                    &quality,
                    &pair,
                    manager.media.clone(),
                    &proxy_config,
                ) {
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
            failures += 1;
            after_natural_end = false;
            pending_error = Some((
                t!("recorder.prepare_input_failed", error = e.message.clone()).to_string(),
                e.details.clone(),
            ));
            release_slot_to_reconnecting(
                &manager,
                &shared,
                &mut session,
                &work_dir,
                &mut failures,
                pending_error.clone(),
            );
            continue 'outer;
        }

        let input_override = input_worker.as_ref().map(|worker| worker.playlist_url());
        let input_url = input_override.unwrap_or(&quality.url);
        let proxy_plan = net_ffmpeg::plan(&proxy_config, input_url);
        // A finite stream is downloaded into one file; audio-only media goes straight into an
        // audio container. Pre-create its single-entry playlist so a crash mid-download stays
        // recoverable, and rewrite it with the real duration once ffmpeg exits.
        let direct_kind = if quality.finite {
            Some(choose_direct_capture_kind(
                &tools,
                &quality,
                &proxy_plan,
                input_override,
                input_url,
            ))
        } else {
            None
        };
        if let Some(kind) = direct_kind {
            let _ = write_direct_playlist(&run_dir, kind.file_name(), 4.0);
        }
        let live_start_index = if direct_kind.is_none()
            && has_previous_run
            && is_hls_input(&quality, input_url)
        {
            resume_start_index_for_run(
                &quality,
                input_worker.as_ref(),
                &proxy_config,
                previous_last_advance,
            )
        } else {
            None
        };
        let mut cmd = match direct_kind {
            Some(kind) => build_download_command(
                &tools,
                &quality,
                &run_dir,
                &proxy_plan,
                input_override,
                kind,
            ),
            None => build_hls_command(
                &tools,
                &quality,
                session.segment_seconds,
                &run_dir,
                &proxy_plan,
                input_override,
                live_start_index,
            ),
        };
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let now = util::now_iso();
                if let Some(run) = session.runs.last_mut() {
                    run.ended_at = Some(now);
                    run.reason = Some("spawn_failed".into());
                }
                failures += 1;
                after_natural_end = false;
                pending_error = Some((
                    t!("recorder.ffmpeg_spawn_failed", error = e.to_string()).to_string(),
                    None,
                ));
                release_slot_to_reconnecting(
                    &manager,
                    &shared,
                    &mut session,
                    &work_dir,
                    &mut failures,
                    pending_error.clone(),
                );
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
            if quit_sent_at.is_none()
                && shared.progress.lock().last_advance.elapsed() > STALL_TIMEOUT
            {
                // Ask ffmpeg to quit instead of killing it: its HLS muxer then flushes the
                // in-progress segment to disk and adds it to the playlist. "q" is handled by
                // ffmpeg's interrupt callback, so it also breaks a blocked input read.
                killed_by_watchdog = true;
                quit_sent_at = Some(Instant::now());
                shared.control.send_quit();
                let watchdog_line = t!("recorder.watchdog_stalled_detail").to_string();
                shared
                    .control
                    .push_stderr(format!("[watchdog] {watchdog_line}"));
            }
            if let Some(sent) = quit_sent_at {
                if sent.elapsed() > GRACEFUL_QUIT_TIMEOUT && !kill_sent {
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
                session.skipped_segments = shared.skipped_segments.load(Ordering::SeqCst);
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
        // A graceful "q" after a watchdog stall may exit 0, but the stream still stalled: keep
        // reconnecting instead of treating it as a natural end.
        let run_succeeded =
            !killed_by_watchdog && status.map(|s| s.success()).unwrap_or(false);
        let reason = if stop_requested {
            "stopped"
        } else if killed_by_watchdog {
            "stalled"
        } else if run_succeeded {
            "ended"
        } else {
            "failed"
        };
        if let Some(run) = session.runs.last_mut() {
            run.ended_at = Some(now_iso);
            run.exit_code = code;
            run.reason = Some(reason.to_string());
        }
        session.elapsed_ms = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
        session.skipped_segments = shared.skipped_segments.load(Ordering::SeqCst);
        let _ = persist_session(&work_dir, &session);

        // Only a run that actually captured media earns a fresh resume-wait window.
        // Repeated immediate failures keep counting against the original deadline.
        let captured_segments = match direct_kind {
            Some(kind) => refresh_direct_playlist(&tools, &run_dir, kind.file_name()),
            None => parse_ffmpeg_playlist(&run_dir.join("live.m3u8"))
                .segments
                .iter()
                .any(|seg| run_dir.join(&seg.name).is_file()),
        };
        if captured_segments {
            wait_deadline = None;
        }
        if stop_requested {
            break shared
                .control
                .requested_reason()
                .unwrap_or(StopReason::User);
        }
        if run_succeeded {
            if quality.finite {
                // A finite stream (e.g. a replay) is complete once ffmpeg reaches EOF; there is
                // nothing to wait for, so finalize right away instead of waiting for a resume.
                break StopReason::Natural;
            }
            failures = 0;
            after_natural_end = true;
            pending_error = Some((t!("recorder.waiting_resume").to_string(), None));
            continue 'outer;
        }
        if quality.finite && captured_segments {
            // Re-running a finite stream from the beginning would duplicate audio already
            // captured, so keep the partial capture and finalize it.
            break StopReason::Natural;
        }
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
        after_natural_end = false;
        pending_error = Some((
            message,
            if tail.trim().is_empty() {
                None
            } else {
                Some(tail)
            },
        ));
    };

    let elapsed = base_elapsed_ms + started_instant.elapsed().as_millis() as i64;
    finish_and_finalize(
        &manager,
        &shared,
        &mut session,
        &tools,
        &work_dir,
        elapsed,
        final_reason,
    );
}

/// Release the capture slot after a failed attempt and expose the reconnect state while
/// the outer loop re-enters `wait_for_resume`.
fn release_slot_to_reconnecting(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    session: &mut SessionFile,
    work_dir: &Path,
    failures: &mut u32,
    pending_error: Option<(String, Option<String>)>,
) {
    let (message, details) =
        pending_error.unwrap_or_else(|| (t!("recorder.reconnecting").to_string(), None));
    {
        let mut view = shared.view.write();
        view.status = SessionStatus::Reconnecting;
        view.reconnect_attempt = *failures;
        view.error = Some(message.clone());
        view.error_details = details.clone();
        view.speed = None;
        view.bitrate_kbps = None;
    }
    session.status = SessionStatus::Reconnecting;
    session.error = Some(message);
    session.error_details = details;
    let _ = persist_session(work_dir, session);
    manager.emit_change();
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

/// Stop streaming and finalize the session, combining all captured runs into one file.
fn finish_and_finalize(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    session: &mut SessionFile,
    tools: &FfmpegTools,
    work_dir: &Path,
    final_elapsed_ms: i64,
    reason: StopReason,
) {
    session.elapsed_ms = final_elapsed_ms;
    session.stop_reason = Some(reason.clone());
    session.skipped_segments = shared.skipped_segments.load(Ordering::SeqCst);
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
        view.stop_reason = Some(reason);
        view.finalize_progress = Some(FinalizeProgress::new(FinalizePhase::Preparing, 0.0));
    }
    session.status = SessionStatus::Finalizing;
    session.error = None;
    session.error_details = None;
    let _ = persist_session(work_dir, session);
    manager.emit_change();
    manager.emit_tick(shared.view.read().clone());

    let mut sink = FinalizeProgressSink::new(manager, shared);
    let mut on_progress = |progress| sink.report(progress);
    match commit_finalized(manager, session, tools, &mut on_progress) {
        Ok(recording) => {
            let ended = session.ended_at.clone().unwrap_or_else(util::now_iso);
            // Persist the Completed status before publishing the terminal view state so
            // `list_recoveries` never sees a finished session whose on-disk status is still
            // Finalizing while the work directory is being removed.
            let _ = persist_session(work_dir, session);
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
                view.finalize_progress = None;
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
                view.finalize_progress = None;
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

/// Forwards finalize progress updates to the session view and emits throttled ticks.
struct FinalizeProgressSink<'a> {
    manager: &'a Arc<RecorderManager>,
    shared: &'a Arc<SessionShared>,
    throttle: util::EmitThrottle,
    last_phase: Option<FinalizePhase>,
    last_attempt: u32,
}

impl<'a> FinalizeProgressSink<'a> {
    fn new(manager: &'a Arc<RecorderManager>, shared: &'a Arc<SessionShared>) -> Self {
        Self {
            manager,
            shared,
            throttle: util::EmitThrottle::new(Duration::from_millis(250)),
            last_phase: None,
            last_attempt: 0,
        }
    }

    fn report(&mut self, progress: FinalizeProgress) {
        let phase_changed = self.last_phase.as_ref() != Some(&progress.phase);
        let attempt_changed = self.last_attempt != progress.attempt;
        self.last_phase = Some(progress.phase.clone());
        self.last_attempt = progress.attempt;
        let terminal = progress.progress >= 1.0;
        {
            let mut view = self.shared.view.write();
            view.finalize_progress = Some(progress);
        }
        if self
            .throttle
            .ready(phase_changed || attempt_changed || terminal)
        {
            self.manager.emit_tick(self.shared.view.read().clone());
        }
    }
}

/// Finalize a session registered in `sessions` (manual recovery or startup orphan recovery):
/// update the view to Completed/Interrupted, emit the matching events and clean up.
fn finalize_recovered_session(
    manager: &Arc<RecorderManager>,
    shared: &Arc<SessionShared>,
    mut session: SessionFile,
    tools: &FfmpegTools,
) {
    let work_dir = shared.work_dir.clone();
    let final_elapsed_ms = shared.view.read().elapsed_ms;
    let mut sink = FinalizeProgressSink::new(manager, shared);
    let mut on_progress = |progress| sink.report(progress);
    match commit_finalized(manager, &mut session, tools, &mut on_progress) {
        Ok(recording) => {
            // Clean up before flipping the view to Completed so observers (UI, tests) never see
            // a completed session whose work directory still exists.
            let _ = fs::remove_dir_all(&work_dir);
            let ended = session.ended_at.clone().unwrap_or_else(util::now_iso);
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
                view.finalize_progress = None;
            }
            manager.emit_change();
            manager.emit_finished(shared.view.read().clone());
        }
        Err(e) => {
            let message = t!("recorder.finalize_failed", error = e.message.clone()).to_string();
            let details = e.details.clone();
            let ended = util::now_iso();
            {
                let mut view = shared.view.write();
                view.status = SessionStatus::Interrupted;
                view.error = Some(message.clone());
                view.error_details = details.clone();
                view.ended_at = Some(ended.clone());
                view.speed = None;
                view.bitrate_kbps = None;
                view.preview_url = None;
                view.finalize_progress = None;
            }
            session.status = SessionStatus::Interrupted;
            session.error = Some(message.clone());
            session.error_details = details.clone();
            session.ended_at = Some(ended);
            let _ = persist_session(&work_dir, &session);
            if util::dir_size(&work_dir.join("runs")) == 0 {
                let _ = fs::remove_dir_all(&work_dir);
            }
            tracing::warn!(
                recording_id = %session.id,
                error = %e.message,
                "finalization of leftover recording failed"
            );
            manager.emit_change();
            manager.emit_finished(shared.view.read().clone());
        }
    }
}

fn finalizing_view_from_session(session: &SessionFile, work_dir: &Path) -> SessionView {
    let preview = build_preview_state_for_session(&session.id, work_dir, session);
    let elapsed = session.elapsed_ms.max(total_duration_ms(&preview));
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
        status: SessionStatus::Finalizing,
        started_at: session.started_at.clone(),
        started_at_ms: session.started_at_ms,
        elapsed_ms: elapsed,
        size_bytes: util::dir_size(&work_dir.join("runs")),
        speed: None,
        bitrate_kbps: None,
        runs: session.runs.len() as u32,
        reconnect_attempt: 0,
        preview_url: None,
        output_path: None,
        recording_id: None,
        playback_url: None,
        error: None,
        error_details: None,
        ended_at: None,
        follow_id: session.follow_id.clone(),
        auto_started: session.auto_started,
        stop_reason: session.stop_reason.clone(),
        skipped_segments: session.skipped_segments,
        finalize_progress: Some(FinalizeProgress::new(FinalizePhase::Preparing, 0.0)),
    }
}

/// Finalize a session on disk, write the library record and thumbnail. Does not delete the work
/// directory; callers switch the UI to the final file first and then clean up.
fn commit_finalized(
    manager: &Arc<RecorderManager>,
    session: &mut SessionFile,
    tools: &FfmpegTools,
    progress: &mut dyn FnMut(FinalizeProgress),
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
    let result = finalize_session(
        tools,
        &work_dir,
        &session.runs,
        &output_dir,
        &stem,
        &meta,
        progress,
    )?;
    progress(FinalizeProgress::new(FinalizePhase::Thumbnail, 0.96));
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
        skipped_segments: i64::from(session.skipped_segments),
    };
    progress(FinalizeProgress::new(FinalizePhase::Saving, 0.99));
    manager.library.insert(&recording)?;
    session.status = SessionStatus::Completed;
    session.recording_id = Some(recording_id);
    session.ended_at = Some(ended_at);
    session.error = None;
    session.error_details = None;
    Ok(recording)
}

#[cfg(test)]
mod tests {
    use super::skipped_segments_in_line;

    #[test]
    fn counts_skipped_source_segments_from_ffmpeg_warnings() {
        assert_eq!(
            skipped_segments_in_line(
                "[hls @ 0000] Segment 12 of playlist 0 failed too many times, skipping"
            ),
            1
        );
        assert_eq!(
            skipped_segments_in_line(
                "[hls @ 0000] skipping 3 segments ahead, expired from playlists"
            ),
            3
        );
        assert_eq!(skipped_segments_in_line("Failed to reload playlist 0"), 0);
        assert_eq!(skipped_segments_in_line("frame= 10 fps=0.0"), 0);
    }
}
