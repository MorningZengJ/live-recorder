use parking_lot::Mutex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// Shared state for one live preview. The recorder appends run directories as ffmpeg creates
/// them; the media server reads them to synthesize a single event playlist.
pub struct PreviewState {
    pub job_id: String,
    pub token: String,
    pub work_dir: PathBuf,
    runs: Mutex<Vec<PathBuf>>,
    ended: AtomicBool,
    target_duration: AtomicU64,
}

impl PreviewState {
    pub fn new(job_id: &str, token: &str, work_dir: &Path) -> Self {
        Self {
            job_id: job_id.to_string(),
            token: token.to_string(),
            work_dir: work_dir.to_path_buf(),
            runs: Mutex::new(Vec::new()),
            ended: AtomicBool::new(false),
            target_duration: AtomicU64::new(6),
        }
    }

    pub fn add_run(&self, run_dir: PathBuf) {
        let mut runs = self.runs.lock();
        if !runs.iter().any(|r| r == &run_dir) {
            runs.push(run_dir);
        }
    }

    pub fn runs(&self) -> Vec<PathBuf> {
        self.runs.lock().clone()
    }

    pub fn set_ended(&self) {
        self.ended.store(true, Ordering::SeqCst);
    }

    pub fn is_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    pub fn target_duration(&self) -> u64 {
        self.target_duration.load(Ordering::SeqCst)
    }

    fn bump_target(&self, duration: f64) -> u64 {
        let needed = duration.ceil().max(1.0) as u64;
        let mut current = self.target_duration.load(Ordering::SeqCst);
        while needed > current {
            match self.target_duration.compare_exchange(
                current,
                needed,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return needed,
                Err(actual) => current = actual,
            }
        }
        current
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistSegment {
    pub run_index: usize,
    pub file_name: String,
    pub duration: f64,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSegment {
    pub name: String,
    pub duration: f64,
    pub discontinuity: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedRun {
    pub segments: Vec<ParsedSegment>,
}

/// Parse an ffmpeg HLS playlist, returning segment entries in order. Incomplete or unreadable
/// playlists yield an empty list (the next poll retries). `#EXT-X-DISCONTINUITY` is attached
/// to the segment that follows it.
pub fn parse_ffmpeg_playlist(path: &Path) -> ParsedRun {
    let Ok(text) = fs::read_to_string(path) else {
        return ParsedRun::default();
    };
    let mut segments = Vec::new();
    let mut pending_duration: Option<f64> = None;
    let mut pending_discontinuity = false;
    let mut expecting_uri = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let dur_str = rest.split(',').next().unwrap_or("").trim();
            pending_duration = dur_str.parse::<f64>().ok();
            expecting_uri = true;
        } else if line == "#EXT-X-DISCONTINUITY" {
            pending_discontinuity = true;
        } else if line.starts_with('#') {
            continue;
        } else if expecting_uri {
            let duration = pending_duration.take().unwrap_or(0.0);
            let discontinuity = std::mem::take(&mut pending_discontinuity);
            // Only plain segment file names from the run directory are accepted.
            let name = line.replace('\\', "/");
            let base = name.rsplit('/').next().unwrap_or("").to_string();
            if is_safe_segment_name(&base) {
                segments.push(ParsedSegment {
                    name: base,
                    duration,
                    discontinuity,
                });
            }
            expecting_uri = false;
        }
    }
    ParsedRun { segments }
}

pub fn is_safe_segment_name(name: &str) -> bool {
    if !name.starts_with("seg_")
        || !(name.ends_with(".ts")
            || name.ends_with(".m4s")
            || name.ends_with(".mp4")
            || name.ends_with(".m4a")
            || name.ends_with(".mka"))
    {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
        && !name.contains("..")
        && name.len() <= 80
}

/// Parse the `#EXTINF` durations of a live media playlist. Unlike `parse_ffmpeg_playlist` this
/// keeps one entry per `#EXTINF` even when the URI is an absolute URL (source playlists), so the
/// resulting indices line up with ffmpeg's playlist segment indices. Invalid durations become
/// 0.0 to preserve that alignment.
pub fn parse_live_playlist_durations(text: &str) -> Vec<f64> {
    let mut durations = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let duration = rest
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(0.0);
            durations.push(duration);
        }
    }
    durations
}

/// Choose the `-live_start_index` for a resumed capture run. Walks back from the live edge over
/// the playlist's `#EXTINF` durations until the accumulated time covers `elapsed` (the time since
/// the previous run last captured media), returning the index of the segment that was live at
/// that moment. The result is relative to the playlist end like ffmpeg's option: negative values
/// count back from the end, and a value whose magnitude exceeds the window clamps to index 0.
/// One extra segment of slack is kept because the playlist may advance between this snapshot and
/// ffmpeg loading it (overlapping a segment is preferred over skipping one).
/// Returns `None` when the playlist has no usable durations (callers keep ffmpeg's default -3).
pub fn resume_live_start_index(durations: &[f64], elapsed: Duration) -> Option<i32> {
    let n = durations.len();
    if n == 0 || !durations.iter().any(|d| *d > 0.0) {
        return None;
    }
    let target = elapsed.as_secs_f64();
    let mut accumulated = 0.0;
    let mut index = 0usize;
    for i in (0..n).rev() {
        accumulated += durations[i].max(0.0);
        index = i;
        if accumulated >= target {
            break;
        }
    }
    let guarded = index.saturating_sub(1);
    Some(guarded as i32 - n as i32)
}

/// List all currently complete segments across runs for a preview state.
pub fn collect_segments(state: &PreviewState) -> Vec<PlaylistSegment> {
    let runs = state.runs();
    let mut out = Vec::new();
    for (idx, run_dir) in runs.iter().enumerate() {
        let parsed = parse_ffmpeg_playlist(&run_dir.join("live.m3u8"));
        for seg in parsed.segments {
            let seg_path = run_dir.join(&seg.name);
            let complete = fs::metadata(&seg_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false);
            if !complete {
                continue;
            }
            out.push(PlaylistSegment {
                run_index: idx + 1,
                file_name: seg.name,
                duration: if seg.duration.is_finite() && seg.duration > 0.0 {
                    seg.duration
                } else {
                    0.0
                },
                discontinuity: seg.discontinuity,
            });
        }
    }
    out
}

/// Build the synthetic HLS media playlist served for the live preview.
pub fn build_preview_playlist(state: &PreviewState) -> String {
    let segments = collect_segments(state);
    let mut max_dur = state.target_duration() as f64;
    for s in &segments {
        if s.duration > max_dur {
            max_dur = s.duration;
            state.bump_target(s.duration);
        }
    }
    let target = state.bump_target(max_dur).max(1);
    let mut out = String::new();
    out.push_str("#EXTM3U\n");
    out.push_str("#EXT-X-VERSION:3\n");
    out.push_str(&format!("#EXT-X-TARGETDURATION:{target}\n"));
    out.push_str("#EXT-X-MEDIA-SEQUENCE:0\n");
    out.push_str("#EXT-X-PLAYLIST-TYPE:EVENT\n");
    out.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
    let mut last_run: Option<usize> = None;
    for s in &segments {
        let run_changed = last_run.is_some_and(|prev| prev != s.run_index);
        if run_changed || s.discontinuity {
            out.push_str("#EXT-X-DISCONTINUITY\n");
        }
        let dur = if s.duration > 0.0 { s.duration } else { 4.0 };
        out.push_str(&format!(
            "#EXTINF:{:.3},\nseg/{}/{}\n",
            dur, s.run_index, s.file_name
        ));
        last_run = Some(s.run_index);
    }
    if state.is_ended() {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    out
}

pub fn total_duration_ms(state: &PreviewState) -> i64 {
    let total: f64 = collect_segments(state).iter().map(|s| s.duration).sum();
    (total * 1000.0).round() as i64
}

pub fn segment_count(state: &PreviewState) -> usize {
    collect_segments(state).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_run(dir: &Path, segs: &[(&str, f64)]) {
        fs::create_dir_all(dir).unwrap();
        let mut playlist = String::from(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n",
        );
        for (name, dur) in segs {
            playlist.push_str(&format!("#EXTINF:{dur},\n{name}\n"));
            fs::write(dir.join(name), vec![0u8; 32]).unwrap();
        }
        fs::write(dir.join("live.m3u8"), playlist).unwrap();
    }

    #[test]
    fn parses_ffmpeg_playlist() {
        let tmp = tempfile::tempdir().unwrap();
        write_run(
            tmp.path(),
            &[("seg_000000.ts", 2.5), ("seg_000001.ts", 2.0)],
        );
        let parsed = parse_ffmpeg_playlist(&tmp.path().join("live.m3u8"));
        assert_eq!(parsed.segments.len(), 2);
        assert_eq!(parsed.segments[0].name, "seg_000000.ts");
        assert!((parsed.segments[0].duration - 2.5).abs() < 1e-6);
        assert!(!parsed.segments[0].discontinuity);
    }

    #[test]
    fn attaches_discontinuity_to_following_segment() {
        let tmp = tempfile::tempdir().unwrap();
        let run = tmp.path().join("runs/0001");
        write_run(&run, &[("seg_000000.ts", 2.0), ("seg_000001.ts", 2.0)]);
        fs::write(
            run.join("live.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:2.0,\nseg_000000.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:2.0,\nseg_000001.ts\n",
        )
        .unwrap();
        let parsed = parse_ffmpeg_playlist(&run.join("live.m3u8"));
        assert_eq!(parsed.segments.len(), 2);
        assert!(!parsed.segments[0].discontinuity);
        assert!(parsed.segments[1].discontinuity);

        let state = PreviewState::new("job", "tok", tmp.path());
        state.add_run(run);
        let playlist = build_preview_playlist(&state);
        assert_eq!(playlist.matches("#EXT-X-DISCONTINUITY\n").count(), 1);
        let disc_idx = playlist.find("#EXT-X-DISCONTINUITY\n").unwrap();
        let seg_idx = playlist.find("seg/1/seg_000001.ts\n").unwrap();
        assert!(disc_idx < seg_idx);
    }

    #[test]
    fn synthesizes_event_playlist_across_runs_with_discontinuity() {
        let tmp = tempfile::tempdir().unwrap();
        let run1 = tmp.path().join("runs/0001");
        let run2 = tmp.path().join("runs/0002");
        write_run(&run1, &[("seg_000000.ts", 4.0), ("seg_000001.ts", 4.0)]);
        write_run(&run2, &[("seg_000000.ts", 7.5)]);
        let state = PreviewState::new("job", "tok", tmp.path());
        state.add_run(run1);
        state.add_run(run2);
        let playlist = build_preview_playlist(&state);
        assert!(playlist.starts_with("#EXTM3U\n"));
        assert!(playlist.contains("#EXT-X-TARGETDURATION:8\n"));
        assert_eq!(playlist.matches("#EXT-X-DISCONTINUITY\n").count(), 1);
        assert!(playlist.contains("seg/1/seg_000000.ts\n"));
        assert!(playlist.contains("seg/2/seg_000000.ts\n"));
        assert!(playlist.contains("#EXTINF:7.500,\n"));
        assert!(!playlist.contains("#EXT-X-ENDLIST"));
        state.set_ended();
        let ended = build_preview_playlist(&state);
        assert!(ended.ends_with("#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn ignores_segments_that_are_not_yet_on_disk_and_unsafe_names() {
        let tmp = tempfile::tempdir().unwrap();
        let run = tmp.path().join("runs/0001");
        fs::create_dir_all(&run).unwrap();
        fs::write(join(&run, "seg_000000.ts"), b"x").unwrap();
        fs::write(
            run.join("live.m3u8"),
            "#EXTM3U\n#EXTINF:4,\nseg_000000.ts\n#EXTINF:4,\nseg_000001.ts\n#EXTINF:4,\n../evil.ts\n",
        )
        .unwrap();
        let state = PreviewState::new("job", "tok", tmp.path());
        state.add_run(run);
        let segs = collect_segments(&state);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].file_name, "seg_000000.ts");
    }

    fn join(dir: &Path, name: &str) -> PathBuf {
        dir.join(name)
    }

    #[test]
    fn parses_live_playlist_durations_from_absolute_uris() {
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:42\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nhttps://cdn.example.com/a.ts?x=1\n#EXTINF:3.5,\nhttps://cdn.example.com/b.ts\n#EXTINF:bad,\nhttps://cdn.example.com/c.ts\n";
        assert_eq!(parse_live_playlist_durations(text), vec![4.0, 3.5, 0.0]);
        assert!(parse_live_playlist_durations("#EXTM3U\n").is_empty());
    }

    #[test]
    fn resume_start_index_walks_back_from_live_edge() {
        let durations = vec![2.0, 2.0, 2.0, 2.0, 2.0, 2.0];
        // Immediately after progress: start two segments from the edge (one covering the last
        // progress, one slack segment in case the playlist advanced before ffmpeg loads it).
        assert_eq!(resume_live_start_index(&durations, Duration::ZERO), Some(-2));
        assert_eq!(
            resume_live_start_index(&durations, Duration::from_millis(1500)),
            Some(-2)
        );
        // 3s ago -> the segment covering that moment plus one slack segment.
        assert_eq!(
            resume_live_start_index(&durations, Duration::from_secs(3)),
            Some(-3)
        );
        // Window does not reach that far back: clamp to the oldest segment.
        assert_eq!(
            resume_live_start_index(&durations, Duration::from_secs(30)),
            Some(-6)
        );
        // No usable durations: caller keeps ffmpeg's default.
        assert_eq!(
            resume_live_start_index(&[0.0, 0.0], Duration::from_secs(1)),
            None
        );
        assert_eq!(resume_live_start_index(&[], Duration::from_secs(1)), None);
    }
}
