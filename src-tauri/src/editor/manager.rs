use crate::config::{AppPaths, Settings};
use crate::editor::models::{
    AudioFormat, EditClip, EditJobView, EditProject, EditTrack, ExportRequest, FfmpegPlan, JobKind,
    JobStatus, OutputKind, SaveMode, SourceMedia, TrackKind, TrimMode, TrimRequest,
};
use crate::editor::plan;
use crate::editor::runner::{self, ProgressSample, RunStatus};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::manager::{FfmpegManager, FfmpegTools};
use crate::ffmpeg::probe::probe_media;
use crate::library::{generate_thumbnail, Library, Recording};
use crate::util;
use parking_lot::{Condvar, Mutex, RwLock};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_FINISHED_JOBS: usize = 20;

#[derive(Clone)]
enum JobRequest {
    Export(ExportRequest),
    Trim(TrimRequest),
}

struct QueuedJob {
    id: String,
    request: JobRequest,
}

struct JobRecord {
    view: EditJobView,
    cancel: Arc<AtomicBool>,
}

type JobCallback = Arc<dyn Fn(EditJobView) + Send + Sync>;
type LibraryCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Callbacks {
    on_job: Option<JobCallback>,
    on_library_changed: Option<LibraryCallback>,
}

pub struct EditorManager {
    paths: AppPaths,
    ffmpeg: Arc<FfmpegManager>,
    library: Arc<Library>,
    settings: Arc<RwLock<Settings>>,
    queue: Mutex<VecDeque<QueuedJob>>,
    queue_cv: Condvar,
    jobs: Mutex<Vec<JobRecord>>,
    callbacks: RwLock<Callbacks>,
}

#[derive(Default)]
struct JobOutcome {
    title: Option<String>,
    recording_id: Option<String>,
    replaced: bool,
    used_fallback: bool,
    message: Option<String>,
    error: Option<String>,
    cancelled: bool,
}

struct ExecOutcome {
    title: String,
    recording_id: String,
    replaced: bool,
    used_fallback: bool,
    message: Option<String>,
}

enum ExecError {
    Cancelled,
    App(AppError),
}

impl From<AppError> for ExecError {
    fn from(value: AppError) -> Self {
        ExecError::App(value)
    }
}

struct FinalizeSpec {
    title: String,
    primary: Recording,
    replace: Option<Recording>,
    output_kind: OutputKind,
    quality_height: u32,
}

/// Removes a temporary file on drop unless disarmed.
struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Removes a temporary directory (filter scripts) on drop.
struct TempDirGuard {
    path: PathBuf,
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn short_uuid() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

fn resolve_title(title: Option<&str>, fallback: &str, default: &str) -> String {
    let candidate = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let f = fallback.trim();
            if f.is_empty() {
                None
            } else {
                Some(f)
            }
        })
        .unwrap_or(default);
    candidate.chars().take(120).collect()
}

fn path_ext_lower(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn validate_replace_ext(output_kind: OutputKind, ext: &str) -> AppResult<()> {
    let ok = match output_kind {
        OutputKind::Video => matches!(ext, "mp4" | "mkv"),
        OutputKind::Audio => matches!(ext, "m4a" | "mp3" | "mka"),
    };
    if ok {
        Ok(())
    } else {
        Err(AppError::invalid_input(
            t!("editor.manager.replace_ext_unsupported").to_string(),
        ))
    }
}

fn validate_replace_audio_format(
    original_ext: &str,
    requested: Option<AudioFormat>,
) -> AppResult<()> {
    if original_ext == "mp3" {
        if matches!(requested, Some(AudioFormat::M4a)) {
            return Err(AppError::invalid_input(
                t!("editor.manager.replace_keep_mp3").to_string(),
            ));
        }
    } else if matches!(requested, Some(AudioFormat::Mp3)) {
        return Err(AppError::invalid_input(
            t!("editor.manager.replace_keep_m4a").to_string(),
        ));
    }
    Ok(())
}

fn even_dim(value: u32) -> u32 {
    (value.clamp(16, 7680)) & !1
}

fn fps_round(fps: Option<f64>) -> u32 {
    fps.filter(|f| f.is_finite() && *f > 0.0)
        .map(|f| f.round() as u32)
        .unwrap_or(30)
        .clamp(1, 120)
}

fn quality_label(output_kind: OutputKind, height: u32) -> String {
    match output_kind {
        OutputKind::Audio => t!("editor.manager.quality_audio").to_string(),
        OutputKind::Video => match height {
            h if h >= 2160 => "4K".to_string(),
            h if h >= 1440 => "1440P".to_string(),
            h if h >= 1080 => "1080P".to_string(),
            h if h >= 720 => "720P".to_string(),
            h if h >= 480 => "480P".to_string(),
            h => format!("{h}P"),
        },
    }
}

impl EditorManager {
    pub fn new(
        paths: AppPaths,
        ffmpeg: Arc<FfmpegManager>,
        library: Arc<Library>,
        settings: Arc<RwLock<Settings>>,
    ) -> Arc<Self> {
        let _ = fs::create_dir_all(&paths.editor_tmp_dir);
        if let Ok(entries) = fs::read_dir(&paths.editor_tmp_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        let manager = Arc::new(Self {
            paths,
            ffmpeg,
            library,
            settings,
            queue: Mutex::new(VecDeque::new()),
            queue_cv: Condvar::new(),
            jobs: Mutex::new(Vec::new()),
            callbacks: RwLock::new(Callbacks::default()),
        });
        let worker = manager.clone();
        let _ = thread::Builder::new()
            .name("editor-worker".into())
            .spawn(move || worker.worker_loop());
        manager
    }

    pub fn set_callbacks(&self, on_job: JobCallback, on_library_changed: LibraryCallback) {
        let mut callbacks = self.callbacks.write();
        callbacks.on_job = Some(on_job);
        callbacks.on_library_changed = Some(on_library_changed);
    }

    fn emit_job(&self, view: EditJobView) {
        let callback = self.callbacks.read().on_job.clone();
        if let Some(cb) = callback {
            cb(view);
        }
    }

    fn emit_library_changed(&self) {
        let callback = self.callbacks.read().on_library_changed.clone();
        if let Some(cb) = callback {
            cb();
        }
    }

    pub fn start_export(&self, request: ExportRequest) -> AppResult<EditJobView> {
        plan::validate_structure(&request.project)?;
        if request.project.tracks.iter().all(|t| t.clips.is_empty()) {
            return Err(AppError::invalid_input(
                t!("editor.manager.project_empty").to_string(),
            ));
        }
        let fallback_title = t!("editor.manager.untitled_edit").to_string();
        let title = resolve_title(
            request.title.as_deref(),
            &request.project.name,
            &fallback_title,
        );
        self.enqueue(JobKind::Timeline, title, JobRequest::Export(request))
    }

    pub fn start_trim(&self, request: TrimRequest) -> AppResult<EditJobView> {
        plan::validate_trim_structure(&request)?;
        let fallback_title = t!("editor.manager.default_trim_title").to_string();
        let title = resolve_title(request.title.as_deref(), "", &fallback_title);
        self.enqueue(JobKind::Trim, title, JobRequest::Trim(request))
    }

    fn enqueue(&self, kind: JobKind, title: String, request: JobRequest) -> AppResult<EditJobView> {
        let id = uuid::Uuid::new_v4().to_string();
        let view = EditJobView {
            id: id.clone(),
            kind,
            title,
            status: JobStatus::Queued,
            progress: 0.0,
            speed: None,
            message: Some(t!("editor.manager.status_queued").to_string()),
            error: None,
            recording_id: None,
            replaced: false,
            used_fallback: false,
            created_at: util::now_iso(),
            finished_at: None,
        };
        {
            let mut jobs = self.jobs.lock();
            jobs.push(JobRecord {
                view: view.clone(),
                cancel: Arc::new(AtomicBool::new(false)),
            });
        }
        {
            let mut queue = self.queue.lock();
            queue.push_back(QueuedJob { id, request });
        }
        self.queue_cv.notify_one();
        self.emit_job(view.clone());
        Ok(view)
    }

    pub fn cancel_job(&self, id: &str) -> AppResult<()> {
        let mut emit = None;
        {
            let mut jobs = self.jobs.lock();
            let Some(rec) = jobs.iter_mut().find(|j| j.view.id == id) else {
                return Err(AppError::not_found(t!("nouns.export_job")));
            };
            if rec.view.status.is_terminal() {
                return Ok(());
            }
            rec.cancel.store(true, Ordering::SeqCst);
            if rec.view.status == JobStatus::Queued {
                rec.view.status = JobStatus::Cancelled;
                rec.view.message = Some(t!("editor.manager.status_cancelled").to_string());
                rec.view.finished_at = Some(util::now_iso());
                emit = Some(rec.view.clone());
            }
        }
        if let Some(view) = emit {
            self.emit_job(view);
        }
        Ok(())
    }

    pub fn cancel_all(&self) {
        let mut emit = Vec::new();
        {
            let mut queue = self.queue.lock();
            queue.clear();
        }
        {
            let mut jobs = self.jobs.lock();
            for rec in jobs.iter_mut() {
                if rec.view.status.is_terminal() {
                    continue;
                }
                rec.cancel.store(true, Ordering::SeqCst);
                if rec.view.status == JobStatus::Queued {
                    rec.view.status = JobStatus::Cancelled;
                    rec.view.message =
                        Some(t!("editor.manager.status_cancelled_on_exit").to_string());
                    rec.view.finished_at = Some(util::now_iso());
                    emit.push(rec.view.clone());
                }
            }
        }
        for view in emit {
            self.emit_job(view);
        }
    }

    /// Wait until all jobs reach a terminal state, or the timeout elapses.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            let active = {
                let jobs = self.jobs.lock();
                jobs.iter().any(|j| !j.view.status.is_terminal())
            };
            if !active {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(60));
        }
    }

    pub fn list_jobs(&self) -> Vec<EditJobView> {
        let jobs = self.jobs.lock();
        jobs.iter().rev().map(|j| j.view.clone()).collect()
    }

    fn update_job<F: FnOnce(&mut EditJobView)>(&self, id: &str, f: F) -> Option<EditJobView> {
        let view = {
            let mut jobs = self.jobs.lock();
            let rec = jobs.iter_mut().find(|j| j.view.id == id)?;
            f(&mut rec.view);
            rec.view.clone()
        };
        self.emit_job(view.clone());
        Some(view)
    }

    fn update_progress(&self, id: &str, sample: ProgressSample) {
        let _ = self.update_job(id, |v| {
            v.progress = sample.progress.clamp(0.0, 1.0);
            if let Some(speed) = sample.speed {
                v.speed = Some(speed);
            }
        });
    }

    fn prune_jobs(&self) {
        let mut jobs = self.jobs.lock();
        let finished = jobs.iter().filter(|j| j.view.status.is_terminal()).count();
        if finished <= MAX_FINISHED_JOBS {
            return;
        }
        let mut to_remove = finished - MAX_FINISHED_JOBS;
        let mut i = 0;
        while i < jobs.len() && to_remove > 0 {
            if jobs[i].view.status.is_terminal() {
                jobs.remove(i);
                to_remove -= 1;
            } else {
                i += 1;
            }
        }
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let queued = {
                let mut queue = self.queue.lock();
                while queue.is_empty() {
                    self.queue_cv.wait(&mut queue);
                }
                queue.pop_front()
            };
            let Some(queued) = queued else { continue };
            let cancel = {
                let jobs = self.jobs.lock();
                let Some(rec) = jobs.iter().find(|j| j.view.id == queued.id) else {
                    continue;
                };
                if rec.view.status != JobStatus::Queued {
                    continue;
                }
                rec.cancel.clone()
            };
            if cancel.load(Ordering::SeqCst) {
                continue;
            }

            let _ = self.update_job(&queued.id, |v| {
                v.status = JobStatus::Running;
                v.progress = 0.0;
                v.message = Some(t!("editor.manager.status_preparing").to_string());
                v.error = None;
            });

            let mut last_emit = Instant::now() - Duration::from_secs(2);
            let mut progress_cb = |sample: ProgressSample| {
                if sample.progress >= 1.0 || last_emit.elapsed() >= Duration::from_millis(450) {
                    last_emit = Instant::now();
                    self.update_progress(&queued.id, sample);
                }
            };

            let outcome = self.execute_job(&queued.id, &queued.request, &cancel, &mut progress_cb);
            let status = if outcome.cancelled {
                JobStatus::Cancelled
            } else if outcome.error.is_some() {
                JobStatus::Failed
            } else {
                JobStatus::Succeeded
            };
            let _ = self.update_job(&queued.id, |v| {
                if let Some(title) = outcome.title.clone() {
                    v.title = title;
                }
                v.status = status;
                if status == JobStatus::Succeeded {
                    v.progress = 1.0;
                }
                v.recording_id = outcome.recording_id.clone();
                v.replaced = outcome.replaced;
                v.used_fallback = outcome.used_fallback;
                if outcome.cancelled {
                    v.message = Some(t!("editor.manager.status_cancelled").to_string());
                } else if let Some(message) = outcome.message.clone() {
                    v.message = Some(message);
                }
                if let Some(error) = outcome.error.clone() {
                    v.error = Some(error);
                }
                v.finished_at = Some(util::now_iso());
            });
            if status == JobStatus::Succeeded {
                self.emit_library_changed();
            }
            self.prune_jobs();
        }
    }

    fn execute_job(
        &self,
        job_id: &str,
        request: &JobRequest,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> JobOutcome {
        let tools = match self.ffmpeg.tools() {
            Ok(t) => t,
            Err(e) => {
                return JobOutcome {
                    error: Some(e.message),
                    ..Default::default()
                }
            }
        };
        let result = match request {
            JobRequest::Export(req) => {
                self.execute_export_inner(&tools, job_id, req, cancel, progress)
            }
            JobRequest::Trim(req) => self.execute_trim_inner(&tools, job_id, req, cancel, progress),
        };
        match result {
            Ok(o) => JobOutcome {
                title: Some(o.title),
                recording_id: Some(o.recording_id),
                replaced: o.replaced,
                used_fallback: o.used_fallback,
                message: o.message,
                error: None,
                cancelled: false,
            },
            Err(ExecError::Cancelled) => JobOutcome {
                cancelled: true,
                ..Default::default()
            },
            Err(ExecError::App(e)) => JobOutcome {
                error: Some(match e.details {
                    Some(details) if !details.trim().is_empty() => t!(
                        "editor.manager.error_with_details",
                        message = e.message,
                        details = details
                    )
                    .to_string(),
                    _ => e.message,
                }),
                ..Default::default()
            },
        }
    }

    fn load_source(&self, tools: &FfmpegTools, id: &str) -> AppResult<SourceMedia> {
        let recording = self.library.get(id)?.ok_or_else(|| {
            AppError::new("SOURCE_MISSING", t!("commands.source_missing").to_string())
        })?;
        let path = PathBuf::from(&recording.output_path);
        if !path.is_file() {
            return Err(AppError::new(
                "SOURCE_MISSING",
                t!(
                    "commands.source_file_missing",
                    title = recording.title.clone()
                )
                .to_string(),
            ));
        }
        let probe = probe_media(&tools.ffprobe, &path).map_err(|e| {
            AppError::new(
                "SOURCE_UNREADABLE",
                t!(
                    "commands.source_unreadable",
                    title = recording.title.clone(),
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        Ok(SourceMedia {
            path,
            probe,
            recording,
        })
    }

    fn load_sources(
        &self,
        tools: &FfmpegTools,
        project: &EditProject,
    ) -> AppResult<HashMap<String, SourceMedia>> {
        let mut ids: Vec<String> = Vec::new();
        for track in &project.tracks {
            for clip in &track.clips {
                if !ids.iter().any(|id| id == &clip.source_id) {
                    ids.push(clip.source_id.clone());
                }
            }
        }
        let mut map = HashMap::new();
        for id in ids {
            let source = self.load_source(tools, &id)?;
            map.insert(id, source);
        }
        Ok(map)
    }

    fn execute_export_inner(
        &self,
        tools: &FfmpegTools,
        job_id: &str,
        req: &ExportRequest,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> Result<ExecOutcome, ExecError> {
        let sources = self.load_sources(tools, &req.project)?;
        let normalized = plan::normalize_project(&req.project, &sources)?;
        let primary = plan::primary_clip_source(&normalized, &sources)
            .ok_or_else(|| AppError::invalid_input(t!("editor.manager.project_empty").to_string()))?
            .clone();
        let fallback_title = t!("editor.manager.untitled_edit").to_string();
        let title = resolve_title(req.title.as_deref(), &normalized.name, &fallback_title);

        let mut replace_target: Option<Recording> = None;
        let container_ext: String = if req.save_mode == SaveMode::Replace {
            if !plan::replace_eligible(&normalized, req.output_kind, &sources) {
                return Err(ExecError::App(AppError::invalid_input(
                    t!("editor.manager.replace_not_eligible").to_string(),
                )));
            }
            let original = primary.recording.clone();
            let ext = path_ext_lower(&original.output_path);
            validate_replace_ext(req.output_kind, &ext)?;
            if req.output_kind == OutputKind::Audio {
                validate_replace_audio_format(&ext, req.audio_format)?;
            }
            replace_target = Some(original);
            ext
        } else {
            plan::output_ext_for_new(req.output_kind, req.audio_format).to_string()
        };

        let ffmpeg_plan = plan::build_export_plan_normalized(
            &normalized,
            &sources,
            req.output_kind,
            &container_ext,
        )?;
        let spec = FinalizeSpec {
            title,
            primary: primary.recording.clone(),
            replace: replace_target,
            output_kind: req.output_kind,
            quality_height: normalized.height,
        };
        let mut outcome =
            self.run_and_finalize(tools, job_id, &ffmpeg_plan, &spec, cancel, progress)?;
        if outcome.replaced && outcome.message.is_none() {
            outcome.message = Some(t!("editor.manager.replaced_original").to_string());
        }
        Ok(outcome)
    }

    fn execute_trim_inner(
        &self,
        tools: &FfmpegTools,
        job_id: &str,
        req: &TrimRequest,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> Result<ExecOutcome, ExecError> {
        let source = self.load_source(tools, &req.source_id)?;
        let actual = source.duration_ms();
        if actual <= 0 {
            return Err(ExecError::App(AppError::new(
                "SOURCE_UNREADABLE",
                t!("editor.manager.source_duration_unreadable").to_string(),
            )));
        }
        if req.start_ms < 0 || req.end_ms <= req.start_ms {
            return Err(ExecError::App(AppError::invalid_input(
                t!("editor.manager.trim_range_invalid").to_string(),
            )));
        }
        if req.start_ms >= actual {
            return Err(ExecError::App(AppError::invalid_input(
                t!("editor.manager.trim_start_exceeds").to_string(),
            )));
        }
        let end_ms = if req.end_ms > actual {
            if req.end_ms - actual <= plan::MAX_SOURCE_OVERRUN_MS {
                actual
            } else {
                return Err(ExecError::App(AppError::invalid_input(
                    t!("editor.manager.trim_end_exceeds").to_string(),
                )));
            }
        } else {
            req.end_ms
        };
        let duration = end_ms - req.start_ms;
        if duration < plan::MIN_CLIP_MS {
            return Err(ExecError::App(AppError::invalid_input(
                t!("editor.manager.trim_too_short").to_string(),
            )));
        }
        match req.output_kind {
            OutputKind::Video => {
                if !source.probe.has_video {
                    return Err(ExecError::App(AppError::invalid_input(
                        t!("editor.manager.audio_only_cannot_export_video").to_string(),
                    )));
                }
            }
            OutputKind::Audio => {
                if !source.probe.has_audio {
                    return Err(ExecError::App(AppError::invalid_input(
                        t!("editor.manager.no_audio_cannot_export_audio").to_string(),
                    )));
                }
            }
        }

        let default_suffix = match req.output_kind {
            OutputKind::Video => t!("editor.manager.trim_suffix_video"),
            OutputKind::Audio => t!("editor.manager.trim_suffix_audio"),
        };
        let default_title = format!("{} {}", source.recording.title.trim(), default_suffix);
        let fallback_title = t!("editor.manager.default_trim_title").to_string();
        let title = resolve_title(req.title.as_deref(), &default_title, &fallback_title);

        let mut replace_target: Option<Recording> = None;
        if req.save_mode == SaveMode::Replace {
            let eligible = match req.output_kind {
                OutputKind::Video => source.probe.has_video,
                OutputKind::Audio => source.probe.has_audio && !source.probe.has_video,
            };
            if !eligible {
                return Err(ExecError::App(AppError::invalid_input(
                    t!("editor.manager.trim_replace_unsupported").to_string(),
                )));
            }
            let ext = path_ext_lower(&source.recording.output_path);
            validate_replace_ext(req.output_kind, &ext)?;
            if req.output_kind == OutputKind::Audio {
                validate_replace_audio_format(&ext, req.audio_format)?;
            }
            replace_target = Some(source.recording.clone());
        }

        let track_kind = if source.probe.has_video {
            TrackKind::Video
        } else {
            TrackKind::Audio
        };
        let project = EditProject {
            name: title.clone(),
            width: even_dim(source.probe.width.unwrap_or(1280)),
            height: even_dim(source.probe.height.unwrap_or(720)),
            fps: fps_round(source.probe.fps),
            tracks: vec![EditTrack {
                id: "track-1".to_string(),
                kind: track_kind,
                muted: false,
                volume: 1.0,
                clips: vec![EditClip {
                    id: "clip-1".to_string(),
                    source_id: req.source_id.clone(),
                    source_start_ms: req.start_ms,
                    source_end_ms: end_ms,
                    timeline_start_ms: 0,
                    volume: 1.0,
                    muted: false,
                    opacity: 1.0,
                }],
            }],
        };
        let mut sources = HashMap::new();
        sources.insert(req.source_id.clone(), source.clone());

        let mut used_fallback = false;
        let mut fallback_note: Option<String> = None;

        if req.mode == TrimMode::Fast && req.output_kind == OutputKind::Video {
            let fast_ext = if let Some(original) = &replace_target {
                path_ext_lower(&original.output_path)
            } else {
                let ext = path_ext_lower(&source.recording.output_path);
                if matches!(ext.as_str(), "mp4" | "mkv") {
                    ext
                } else {
                    "mp4".to_string()
                }
            };
            let fast_plan = plan::build_fast_trim_plan(&source, req.start_ms, end_ms, &fast_ext)?;
            let spec = FinalizeSpec {
                title: title.clone(),
                primary: source.recording.clone(),
                replace: replace_target.clone(),
                output_kind: OutputKind::Video,
                quality_height: project.height,
            };
            match self.run_and_finalize(tools, job_id, &fast_plan, &spec, cancel, progress) {
                Ok(mut outcome) => {
                    if outcome.replaced && outcome.message.is_none() {
                        outcome.message = Some(t!("editor.manager.replaced_original").to_string());
                    }
                    return Ok(outcome);
                }
                Err(ExecError::Cancelled) => return Err(ExecError::Cancelled),
                Err(ExecError::App(err)) => {
                    used_fallback = true;
                    fallback_note = Some(
                        t!("editor.manager.fast_trim_fallback", error = err.message).to_string(),
                    );
                }
            }
        }

        let container_ext: String = if let Some(original) = &replace_target {
            path_ext_lower(&original.output_path)
        } else {
            plan::output_ext_for_new(req.output_kind, req.audio_format).to_string()
        };
        let precise_plan = plan::build_export_plan_normalized(
            &project,
            &sources,
            req.output_kind,
            &container_ext,
        )?;
        let spec = FinalizeSpec {
            title,
            primary: source.recording.clone(),
            replace: replace_target,
            output_kind: req.output_kind,
            quality_height: project.height,
        };
        let mut outcome =
            self.run_and_finalize(tools, job_id, &precise_plan, &spec, cancel, progress)?;
        outcome.used_fallback = used_fallback;
        outcome.message = fallback_note.or(outcome.message);
        if outcome.replaced && outcome.message.is_none() {
            outcome.message = Some(t!("editor.manager.replaced_original").to_string());
        }
        Ok(outcome)
    }

    fn run_and_finalize(
        &self,
        tools: &FfmpegTools,
        job_id: &str,
        ffmpeg_plan: &FfmpegPlan,
        spec: &FinalizeSpec,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(ProgressSample),
    ) -> Result<ExecOutcome, ExecError> {
        let fallback_dir = {
            let settings = self.settings.read();
            if !settings.output_dir.trim().is_empty() {
                PathBuf::from(settings.output_dir.trim())
            } else {
                self.paths.default_output_dir.clone()
            }
        };
        let dir = if let Some(original) = &spec.replace {
            Path::new(&original.output_path)
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| fallback_dir.clone())
        } else {
            Path::new(&spec.primary.output_path)
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| fallback_dir.clone())
        };
        fs::create_dir_all(&dir).map_err(|e| {
            ExecError::App(AppError::internal(
                t!(
                    "editor.manager.create_output_dir_failed",
                    error = e.to_string()
                )
                .to_string(),
            ))
        })?;

        let tmp_out = dir.join(format!(".lredit-{}.tmp.{}", short_uuid(), ffmpeg_plan.ext));
        let mut tmp_guard = TempFileGuard::new(tmp_out.clone());

        let filter_dir = self.paths.editor_tmp_dir.join(job_id);
        let _filter_guard = if ffmpeg_plan.filter_script.is_some() {
            fs::create_dir_all(&filter_dir).map_err(|e| {
                ExecError::App(AppError::internal(
                    t!(
                        "editor.manager.create_temp_dir_failed",
                        error = e.to_string()
                    )
                    .to_string(),
                ))
            })?;
            Some(TempDirGuard {
                path: filter_dir.clone(),
            })
        } else {
            None
        };
        let filter_path = if let Some(script) = &ffmpeg_plan.filter_script {
            let path = filter_dir.join("filter.txt");
            fs::write(&path, script).map_err(|e| {
                ExecError::App(AppError::internal(
                    t!(
                        "editor.manager.write_filter_script_failed",
                        error = e.to_string()
                    )
                    .to_string(),
                ))
            })?;
            Some(path)
        } else {
            None
        };

        let run_result = runner::run_plan(
            tools,
            ffmpeg_plan,
            filter_path.as_deref(),
            &tmp_out,
            cancel,
            progress,
        )
        .map_err(ExecError::App)?;

        match run_result.status {
            RunStatus::Cancelled => return Err(ExecError::Cancelled),
            RunStatus::Failed => {
                let tail = runner::stderr_tail(&run_result.stderr);
                return Err(ExecError::App(AppError::new(
                    "EXPORT_FAILED",
                    if tail.is_empty() {
                        t!("editor.manager.ffmpeg_export_failed").to_string()
                    } else {
                        t!("editor.manager.ffmpeg_export_failed_detail", error = tail).to_string()
                    },
                )));
            }
            RunStatus::Success => {}
        }

        let probe = probe_media(&tools.ffprobe, &tmp_out).map_err(|e| {
            ExecError::App(AppError::new(
                "EXPORT_INVALID",
                t!(
                    "editor.manager.export_ffprobe_failed",
                    error = e.to_string()
                )
                .to_string(),
            ))
        })?;
        let size = fs::metadata(&tmp_out).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            return Err(ExecError::App(AppError::new(
                "EXPORT_INVALID",
                t!("editor.manager.export_empty_file").to_string(),
            )));
        }
        if ffmpeg_plan.has_video && !probe.has_video {
            return Err(ExecError::App(AppError::new(
                "EXPORT_INVALID",
                t!("editor.manager.export_missing_video_stream").to_string(),
            )));
        }
        if ffmpeg_plan.has_audio && !probe.has_audio {
            return Err(ExecError::App(AppError::new(
                "EXPORT_INVALID",
                t!("editor.manager.export_missing_audio_stream").to_string(),
            )));
        }
        if !ffmpeg_plan.has_video && !probe.has_audio {
            return Err(ExecError::App(AppError::new(
                "EXPORT_INVALID",
                t!("editor.manager.export_missing_audio_stream").to_string(),
            )));
        }
        if ffmpeg_plan.exact_duration {
            let expected = ffmpeg_plan.expected_duration_ms;
            let tolerance = 1500i64.max(expected * 2 / 100);
            if (probe.duration_ms - expected).abs() > tolerance {
                return Err(ExecError::App(AppError::new(
                    "EXPORT_INVALID",
                    t!(
                        "editor.manager.export_duration_mismatch",
                        expected = format!("{:.1}", expected as f64 / 1000.0),
                        actual = format!("{:.1}", probe.duration_ms as f64 / 1000.0)
                    )
                    .to_string(),
                )));
            }
        }

        if let Some(original) = &spec.replace {
            let original_path = PathBuf::from(&original.output_path);
            let backup = dir.join(format!(
                ".lredit-backup-{}.{}",
                short_uuid(),
                ffmpeg_plan.ext
            ));
            let mut moved = false;
            let mut last_err = None;
            for attempt in 0..3 {
                match fs::rename(&original_path, &backup) {
                    Ok(()) => {
                        moved = true;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        if attempt < 2 {
                            thread::sleep(Duration::from_millis(160));
                        }
                    }
                }
            }
            if !moved {
                return Err(ExecError::App(AppError::new(
                    "FILE_IN_USE",
                    t!(
                        "editor.manager.replace_file_failed",
                        error = last_err
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| t!("editor.manager.file_in_use").to_string())
                    )
                    .to_string(),
                )));
            }
            if let Err(e) = fs::rename(&tmp_out, &original_path) {
                let _ = fs::rename(&backup, &original_path);
                return Err(ExecError::App(AppError::new(
                    "REPLACE_FAILED",
                    t!(
                        "editor.manager.write_original_failed",
                        error = e.to_string()
                    )
                    .to_string(),
                )));
            }
            tmp_guard.disarm();

            let new_thumb_path = if ffmpeg_plan.has_video {
                let thumb_path = self.library.thumbnails_dir.join(format!(
                    "{}-{}.jpg",
                    original.id,
                    short_uuid()
                ));
                generate_thumbnail(&tools.ffmpeg, &original_path, &thumb_path);
                if thumb_path.is_file() {
                    Some(thumb_path.to_string_lossy().to_string())
                } else {
                    original.thumbnail_path.clone()
                }
            } else {
                None
            };
            if let Err(err) = self.library.update_media(
                &original.id,
                probe.duration_ms,
                size as i64,
                &ffmpeg_plan.ext,
                new_thumb_path.as_deref(),
            ) {
                let _ = fs::remove_file(&original_path);
                let _ = fs::rename(&backup, &original_path);
                if let Some(path) = &new_thumb_path {
                    if original.thumbnail_path.as_deref() != Some(path.as_str()) {
                        let _ = fs::remove_file(path);
                    }
                }
                return Err(ExecError::App(err));
            }
            let _ = fs::remove_file(&backup);
            if let Some(old_thumb) = &original.thumbnail_path {
                if new_thumb_path.as_deref() != Some(old_thumb.as_str()) {
                    let _ = fs::remove_file(old_thumb);
                }
            }
            return Ok(ExecOutcome {
                title: spec.title.clone(),
                recording_id: original.id.clone(),
                replaced: true,
                used_fallback: false,
                message: Some(t!("editor.manager.replaced_original").to_string()),
            });
        }

        // Save as a new library item.
        let stem = util::sanitize_filename(&spec.title, "clip");
        let final_path = util::unique_output_path(&dir, &stem, &ffmpeg_plan.ext);
        fs::rename(&tmp_out, &final_path).map_err(|e| {
            ExecError::App(AppError::internal(
                t!("editor.manager.write_output_failed", error = e.to_string()).to_string(),
            ))
        })?;
        tmp_guard.disarm();

        let id = uuid::Uuid::new_v4().to_string();
        let thumb_path = if ffmpeg_plan.has_video {
            let path = self
                .library
                .thumbnails_dir
                .join(format!("{id}-{}.jpg", short_uuid()));
            generate_thumbnail(&tools.ffmpeg, &final_path, &path);
            if path.is_file() {
                Some(path.to_string_lossy().to_string())
            } else {
                None
            }
        } else {
            None
        };
        let now = util::now_iso();
        let rec = Recording {
            id: id.clone(),
            title: spec.title.clone(),
            author: spec.primary.author.clone(),
            source_url: spec.primary.source_url.clone(),
            plugin_id: spec.primary.plugin_id.clone(),
            plugin_name: spec.primary.plugin_name.clone(),
            plugin_version: spec.primary.plugin_version.clone(),
            quality_label: quality_label(spec.output_kind, spec.quality_height),
            output_path: final_path.to_string_lossy().to_string(),
            container: ffmpeg_plan.ext.clone(),
            duration_ms: probe.duration_ms,
            size_bytes: size as i64,
            started_at: now.clone(),
            ended_at: now.clone(),
            status: "completed".into(),
            thumbnail_path: thumb_path.clone(),
            error: None,
            created_at: now,
            skipped_segments: 0,
            thumbnail_url: None,
        };
        if let Err(err) = self.library.insert(&rec) {
            let _ = fs::remove_file(&final_path);
            if let Some(thumb) = thumb_path {
                let _ = fs::remove_file(thumb);
            }
            return Err(ExecError::App(err));
        }
        Ok(ExecOutcome {
            title: spec.title.clone(),
            recording_id: id,
            replaced: false,
            used_fallback: false,
            message: None,
        })
    }
}
