use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Starting,
    Recording,
    Reconnecting,
    Waiting,
    Finalizing,
    Completed,
    Interrupted,
    Failed,
}

impl SessionStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            SessionStatus::Starting
                | SessionStatus::Recording
                | SessionStatus::Reconnecting
                | SessionStatus::Waiting
                | SessionStatus::Finalizing
        )
    }
    /// True while the session actually holds a capture slot (an ffmpeg process is being
    /// started or is running). Waiting/reconnecting sessions release the slot so other
    /// recordings can use it while they wait for the stream to resume.
    pub fn is_recording(&self) -> bool {
        matches!(self, SessionStatus::Recording)
    }
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            SessionStatus::Completed | SessionStatus::Interrupted | SessionStatus::Failed
        )
    }
}

/// Why a recording session entered finalization.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    User,
    Shutdown,
    Natural,
    Timeout,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub index: u32,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Persisted session state written to <work_dir>/session.json before each state transition.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile {
    pub id: String,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_version: String,
    pub quality_id: String,
    pub quality_label: String,
    pub started_at: String,
    pub started_at_ms: i64,
    pub output_dir: String,
    #[serde(default = "default_template")]
    pub filename_template: String,
    pub status: SessionStatus,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_details: Option<String>,
    #[serde(default)]
    pub recording_id: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub runs: Vec<RunRecord>,
    #[serde(default = "default_segment_seconds")]
    pub segment_seconds: u32,
    #[serde(default)]
    pub elapsed_ms: i64,
    /// Follow item that started this session, when it originated from the watchlist.
    #[serde(default)]
    pub follow_id: Option<String>,
    /// True when the session was started by the automatic record-on-live scheduler.
    #[serde(default)]
    pub auto_started: bool,
    #[serde(default)]
    pub stop_reason: Option<StopReason>,
}

fn default_template() -> String {
    "{date}-{time}-{title}".to_string()
}
fn default_segment_seconds() -> u32 {
    4
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: String,
    pub url: String,
    pub title: String,
    pub author: Option<String>,
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_version: String,
    pub quality_id: String,
    pub quality_label: String,
    pub status: SessionStatus,
    pub started_at: String,
    pub started_at_ms: i64,
    pub elapsed_ms: i64,
    pub size_bytes: u64,
    pub speed: Option<String>,
    pub bitrate_kbps: Option<f64>,
    pub runs: u32,
    pub reconnect_attempt: u32,
    pub preview_url: Option<String>,
    pub output_path: Option<String>,
    pub recording_id: Option<String>,
    pub playback_url: Option<String>,
    pub error: Option<String>,
    pub error_details: Option<String>,
    pub ended_at: Option<String>,
    pub follow_id: Option<String>,
    pub auto_started: bool,
    pub stop_reason: Option<StopReason>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryItem {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub source_url: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub quality_label: String,
    pub started_at: String,
    pub output_dir: String,
    pub status: SessionStatus,
    pub reason: Option<String>,
    pub error: Option<String>,
    pub duration_ms: i64,
    pub size_bytes: u64,
    pub segment_count: usize,
    pub runs: u32,
    pub can_continue: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    Continue,
    Finalize,
    Discard,
}
