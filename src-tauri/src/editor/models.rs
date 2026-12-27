use crate::ffmpeg::probe::ProbeInfo;
use crate::library::Recording;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_volume() -> f64 {
    1.0
}

fn default_opacity() -> f64 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditClip {
    pub id: String,
    pub source_id: String,
    pub source_start_ms: i64,
    pub source_end_ms: i64,
    pub timeline_start_ms: i64,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
}

impl EditClip {
    pub fn duration_ms(&self) -> i64 {
        self.source_end_ms - self.source_start_ms
    }

    pub fn timeline_end_ms(&self) -> i64 {
        self.timeline_start_ms + self.duration_ms()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditTrack {
    pub id: String,
    pub kind: TrackKind,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default)]
    pub clips: Vec<EditClip>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditProject {
    #[serde(default)]
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    #[serde(default)]
    pub tracks: Vec<EditTrack>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputKind {
    Video,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    M4a,
    Mp3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveMode {
    New,
    Replace,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub project: EditProject,
    pub output_kind: OutputKind,
    #[serde(default)]
    pub audio_format: Option<AudioFormat>,
    pub save_mode: SaveMode,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrimMode {
    Precise,
    Fast,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrimRequest {
    pub source_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub output_kind: OutputKind,
    #[serde(default)]
    pub audio_format: Option<AudioFormat>,
    pub mode: TrimMode,
    pub save_mode: SaveMode,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub id: String,
    pub duration_ms: i64,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
}

impl MediaInfo {
    pub fn from_probe(id: &str, probe: &ProbeInfo) -> Self {
        Self {
            id: id.to_string(),
            duration_ms: probe.duration_ms,
            has_video: probe.has_video,
            has_audio: probe.has_audio,
            video_codec: probe.video_codec.clone(),
            audio_codec: probe.audio_codec.clone(),
            width: probe.width,
            height: probe.height,
            fps: probe.fps,
            sample_rate: probe.sample_rate,
            channels: probe.channels,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobStatus::Succeeded | JobStatus::Failed | JobStatus::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    Trim,
    Timeline,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditJobView {
    pub id: String,
    pub kind: JobKind,
    pub title: String,
    pub status: JobStatus,
    pub progress: f64,
    pub speed: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub recording_id: Option<String>,
    pub replaced: bool,
    pub used_fallback: bool,
    pub created_at: String,
    pub finished_at: Option<String>,
}

/// A source recording plus the media facts probed at export time.
#[derive(Clone, Debug)]
pub struct SourceMedia {
    pub path: PathBuf,
    pub probe: ProbeInfo,
    pub recording: Recording,
}

impl SourceMedia {
    pub fn duration_ms(&self) -> i64 {
        if self.probe.duration_ms > 0 {
            self.probe.duration_ms
        } else {
            self.recording.duration_ms
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlannedInput {
    pub path: PathBuf,
    pub start_ms: i64,
    pub duration_ms: i64,
}

/// Fully resolved ffmpeg invocation for one export job (excluding the output path and the
/// temporary filter script location, which the manager fills in).
#[derive(Clone, Debug)]
pub struct FfmpegPlan {
    pub inputs: Vec<PlannedInput>,
    pub filter_script: Option<String>,
    pub output_args: Vec<std::ffi::OsString>,
    pub expected_duration_ms: i64,
    pub has_video: bool,
    pub has_audio: bool,
    pub ext: String,
    /// True for re-encodes where output duration is expected to match the timeline; false for
    /// stream-copy trims whose cut snaps to keyframes.
    pub exact_duration: bool,
}
