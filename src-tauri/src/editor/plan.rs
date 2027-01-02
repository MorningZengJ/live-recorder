use crate::editor::models::{
    AudioFormat, EditClip, EditProject, EditTrack, FfmpegPlan, OutputKind, PlannedInput,
    SourceMedia, TrackKind, TrimMode, TrimRequest,
};
use crate::error::{AppError, AppResult};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;

pub const MIN_CLIP_MS: i64 = 100;
pub const MAX_VIDEO_TRACKS: usize = 8;
pub const MAX_AUDIO_TRACKS: usize = 8;
pub const MAX_CLIPS: usize = 64;
pub const MAX_PROJECT_DURATION_MS: i64 = 24 * 60 * 60 * 1000;
pub const MAX_SOURCE_OVERRUN_MS: i64 = 1000;
const MIN_DIMENSION: u32 = 16;
const MAX_DIMENSION: u32 = 7680;
const MAX_FPS: u32 = 120;

#[derive(Clone, Debug)]
pub struct VideoLayer {
    pub input_idx: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub opacity: f64,
}

#[derive(Clone, Debug)]
pub struct AudioLayer {
    pub input_idx: usize,
    pub start_ms: i64,
    pub gain: f64,
}

pub fn fmt_secs(ms: i64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

pub fn clip_duration_ms(clip: &EditClip) -> i64 {
    clip.source_end_ms - clip.source_start_ms
}

pub fn project_duration_ms(project: &EditProject) -> i64 {
    project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .map(|c| c.timeline_start_ms + clip_duration_ms(c))
        .max()
        .unwrap_or(0)
}

/// Cheap structural validation that does not need source probing. Used at enqueue time so
/// malformed requests fail immediately.
pub fn validate_structure(project: &EditProject) -> AppResult<()> {
    if project.width < MIN_DIMENSION
        || project.width > MAX_DIMENSION
        || project.height < MIN_DIMENSION
        || project.height > MAX_DIMENSION
        || project.width % 2 != 0
        || project.height % 2 != 0
    {
        return Err(AppError::invalid_input(
            t!("editor.plan.canvas_invalid").to_string(),
        ));
    }
    if project.fps == 0 || project.fps > MAX_FPS {
        return Err(AppError::invalid_input(
            t!("editor.plan.fps_invalid").to_string(),
        ));
    }

    let mut video_tracks = 0usize;
    let mut audio_tracks = 0usize;
    let mut clip_count = 0usize;
    let mut track_ids = HashSet::new();
    let mut clip_ids = HashSet::new();

    for (ti, track) in project.tracks.iter().enumerate() {
        if track.id.trim().is_empty() {
            return Err(AppError::invalid_input(
                t!("editor.plan.track_missing_id", index = ti + 1).to_string(),
            ));
        }
        if !track_ids.insert(track.id.as_str()) {
            return Err(AppError::invalid_input(
                t!("editor.plan.track_id_duplicate").to_string(),
            ));
        }
        match track.kind {
            TrackKind::Video => video_tracks += 1,
            TrackKind::Audio => audio_tracks += 1,
        }
        if !track.volume.is_finite() || !(0.0..=2.0).contains(&track.volume) {
            return Err(AppError::invalid_input(
                t!(
                    "editor.plan.track_volume_invalid",
                    track = track.id.as_str()
                )
                .to_string(),
            ));
        }
        clip_count += track.clips.len();
        for clip in &track.clips {
            if clip.id.trim().is_empty() {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_missing_id").to_string(),
                ));
            }
            if !clip_ids.insert(clip.id.as_str()) {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_id_duplicate").to_string(),
                ));
            }
            if clip.source_id.trim().is_empty() {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_missing_source").to_string(),
                ));
            }
            if clip.timeline_start_ms < 0 {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_timeline_negative").to_string(),
                ));
            }
            if clip.source_start_ms < 0 || clip.source_end_ms <= clip.source_start_ms {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_source_range_invalid").to_string(),
                ));
            }
            if clip_duration_ms(clip) < MIN_CLIP_MS {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_too_short").to_string(),
                ));
            }
            if !clip.volume.is_finite() || !(0.0..=2.0).contains(&clip.volume) {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_volume_invalid").to_string(),
                ));
            }
            if !clip.opacity.is_finite() || !(0.0..=1.0).contains(&clip.opacity) {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_opacity_invalid").to_string(),
                ));
            }
        }

        let mut sorted: Vec<&EditClip> = track.clips.iter().collect();
        sorted.sort_by_key(|c| c.timeline_start_ms);
        for pair in sorted.windows(2) {
            let prev_end = pair[0].timeline_start_ms + clip_duration_ms(pair[0]);
            if pair[1].timeline_start_ms < prev_end {
                return Err(AppError::invalid_input(
                    t!("editor.plan.clip_overlap", track = ti + 1).to_string(),
                ));
            }
        }
    }

    if video_tracks > MAX_VIDEO_TRACKS || audio_tracks > MAX_AUDIO_TRACKS {
        return Err(AppError::invalid_input(
            t!(
                "editor.plan.too_many_tracks",
                max_video = MAX_VIDEO_TRACKS,
                max_audio = MAX_AUDIO_TRACKS
            )
            .to_string(),
        ));
    }
    if clip_count > MAX_CLIPS {
        return Err(AppError::invalid_input(
            t!("editor.plan.too_many_clips", max = MAX_CLIPS).to_string(),
        ));
    }
    if project_duration_ms(project) > MAX_PROJECT_DURATION_MS {
        return Err(AppError::invalid_input(
            t!("editor.plan.project_too_long").to_string(),
        ));
    }
    Ok(())
}

/// Validate the project against probed source media and return a normalized copy with clips
/// sorted by timeline start and source ranges clamped within a 1s probe tolerance.
pub fn normalize_project(
    project: &EditProject,
    sources: &HashMap<String, SourceMedia>,
) -> AppResult<EditProject> {
    validate_structure(project)?;
    let mut out = project.clone();
    for track in &mut out.tracks {
        track.clips.sort_by_key(|c| c.timeline_start_ms);
        for clip in &mut track.clips {
            let source = sources.get(&clip.source_id).ok_or_else(|| {
                AppError::new(
                    "SOURCE_MISSING",
                    t!(
                        "editor.plan.clip_source_missing",
                        source = clip.source_id.as_str()
                    )
                    .to_string(),
                )
            })?;
            let actual = source.duration_ms();
            if actual <= 0 {
                return Err(AppError::new(
                    "SOURCE_UNREADABLE",
                    t!(
                        "editor.plan.source_duration_unreadable",
                        title = source.recording.title.as_str()
                    )
                    .to_string(),
                ));
            }
            if clip.source_start_ms >= actual {
                return Err(AppError::invalid_input(
                    t!(
                        "editor.plan.clip_source_start_exceeds",
                        title = source.recording.title.as_str()
                    )
                    .to_string(),
                ));
            }
            if clip.source_end_ms > actual {
                if clip.source_end_ms - actual <= MAX_SOURCE_OVERRUN_MS {
                    clip.source_end_ms = actual;
                } else {
                    return Err(AppError::invalid_input(
                        t!(
                            "editor.plan.clip_source_end_exceeds",
                            title = source.recording.title.as_str()
                        )
                        .to_string(),
                    ));
                }
            }
            if clip_duration_ms(clip) < MIN_CLIP_MS {
                return Err(AppError::invalid_input(
                    t!(
                        "editor.plan.clip_available_too_short",
                        title = source.recording.title.as_str()
                    )
                    .to_string(),
                ));
            }
            match track.kind {
                TrackKind::Video => {
                    if !source.probe.has_video {
                        return Err(AppError::invalid_input(
                            t!(
                                "editor.plan.audio_only_on_video_track",
                                title = source.recording.title.as_str()
                            )
                            .to_string(),
                        ));
                    }
                }
                TrackKind::Audio => {
                    if !source.probe.has_audio {
                        return Err(AppError::invalid_input(
                            t!(
                                "editor.plan.no_audio_on_audio_track",
                                title = source.recording.title.as_str()
                            )
                            .to_string(),
                        ));
                    }
                }
            }
        }
    }
    if project_duration_ms(&out) > MAX_PROJECT_DURATION_MS {
        return Err(AppError::invalid_input(
            t!("editor.plan.project_too_long").to_string(),
        ));
    }
    Ok(out)
}

/// Whether the project is eligible to replace its single source recording in place.
/// Only a single clip starting at 0 on a matching track kind qualifies.
pub fn replace_eligible(
    project: &EditProject,
    output_kind: OutputKind,
    sources: &HashMap<String, SourceMedia>,
) -> bool {
    let mut found: Option<(&EditTrack, &EditClip)> = None;
    for track in &project.tracks {
        for clip in &track.clips {
            if found.is_some() {
                return false;
            }
            found = Some((track, clip));
        }
    }
    let Some((track, clip)) = found else {
        return false;
    };
    if clip.timeline_start_ms != 0 {
        return false;
    }
    let Some(source) = sources.get(&clip.source_id) else {
        return false;
    };
    match output_kind {
        OutputKind::Video => track.kind == TrackKind::Video && source.probe.has_video,
        OutputKind::Audio => {
            track.kind == TrackKind::Audio && source.probe.has_audio && !source.probe.has_video
        }
    }
}

/// Pick the source that supplies metadata for a newly exported library item.
pub fn primary_clip_source<'a>(
    project: &EditProject,
    sources: &'a HashMap<String, SourceMedia>,
) -> Option<&'a SourceMedia> {
    let mut tracks: Vec<&EditTrack> = project.tracks.iter().collect();
    tracks.sort_by_key(|t| match t.kind {
        TrackKind::Video => 0,
        TrackKind::Audio => 1,
    });
    for track in tracks {
        if let Some(clip) = track.clips.iter().min_by_key(|c| c.timeline_start_ms) {
            if let Some(source) = sources.get(&clip.source_id) {
                return Some(source);
            }
        }
    }
    None
}

fn validate_output_ext(output_kind: OutputKind, ext: &str) -> AppResult<()> {
    let ok = match output_kind {
        OutputKind::Video => matches!(ext, "mp4" | "mkv"),
        OutputKind::Audio => matches!(ext, "m4a" | "mp3" | "mka"),
    };
    if ok {
        Ok(())
    } else {
        Err(AppError::invalid_input(
            t!("editor.plan.unsupported_container", ext = ext).to_string(),
        ))
    }
}

pub fn output_ext_for_new(
    output_kind: OutputKind,
    audio_format: Option<AudioFormat>,
) -> &'static str {
    match output_kind {
        OutputKind::Video => "mp4",
        OutputKind::Audio => match audio_format.unwrap_or(AudioFormat::M4a) {
            AudioFormat::M4a => "m4a",
            AudioFormat::Mp3 => "mp3",
        },
    }
}

/// Validate and build an ffmpeg plan for the given project. `container_ext` is the output
/// extension and decides the audio codec for audio-only exports (mp3 vs AAC).
pub fn build_export_plan(
    project: &EditProject,
    sources: &HashMap<String, SourceMedia>,
    output_kind: OutputKind,
    container_ext: &str,
) -> AppResult<FfmpegPlan> {
    let normalized = normalize_project(project, sources)?;
    build_export_plan_normalized(&normalized, sources, output_kind, container_ext)
}

pub fn build_export_plan_normalized(
    project: &EditProject,
    sources: &HashMap<String, SourceMedia>,
    output_kind: OutputKind,
    container_ext: &str,
) -> AppResult<FfmpegPlan> {
    validate_output_ext(output_kind, container_ext)?;
    let total = project_duration_ms(project);
    if total <= 0 {
        return Err(AppError::invalid_input(
            t!("editor.plan.project_empty_export").to_string(),
        ));
    }
    let total_s = fmt_secs(total);

    let mut inputs: Vec<PlannedInput> = Vec::new();
    let mut video_layers: Vec<VideoLayer> = Vec::new();
    let mut audio_layers: Vec<AudioLayer> = Vec::new();

    let push_audio = |_inputs: &mut Vec<PlannedInput>,
                      audio_layers: &mut Vec<AudioLayer>,
                      input_idx: usize,
                      start_ms: i64,
                      gain: f64| {
        if gain > 0.0001 {
            audio_layers.push(AudioLayer {
                input_idx,
                start_ms,
                gain,
            });
        }
    };

    match output_kind {
        OutputKind::Video => {
            for track in project.tracks.iter().filter(|t| t.kind == TrackKind::Video) {
                for clip in &track.clips {
                    let Some(source) = sources.get(&clip.source_id) else {
                        return Err(AppError::new(
                            "SOURCE_MISSING",
                            t!("editor.plan.clip_source_missing_short").to_string(),
                        ));
                    };
                    let idx = inputs.len();
                    inputs.push(PlannedInput {
                        path: source.path.clone(),
                        start_ms: clip.source_start_ms,
                        duration_ms: clip_duration_ms(clip),
                    });
                    video_layers.push(VideoLayer {
                        input_idx: idx,
                        start_ms: clip.timeline_start_ms,
                        end_ms: clip.timeline_start_ms + clip_duration_ms(clip),
                        opacity: clip.opacity.clamp(0.0, 1.0),
                    });
                    if !track.muted && !clip.muted && source.probe.has_audio {
                        let gain = clip.volume * track.volume;
                        push_audio(
                            &mut inputs,
                            &mut audio_layers,
                            idx,
                            clip.timeline_start_ms,
                            gain,
                        );
                    }
                }
            }
            for track in project.tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
                if track.muted {
                    continue;
                }
                for clip in &track.clips {
                    let Some(source) = sources.get(&clip.source_id) else {
                        return Err(AppError::new(
                            "SOURCE_MISSING",
                            t!("editor.plan.clip_source_missing_short").to_string(),
                        ));
                    };
                    let gain = clip.volume * track.volume;
                    if clip.muted || gain <= 0.0001 || !source.probe.has_audio {
                        continue;
                    }
                    let idx = inputs.len();
                    inputs.push(PlannedInput {
                        path: source.path.clone(),
                        start_ms: clip.source_start_ms,
                        duration_ms: clip_duration_ms(clip),
                    });
                    audio_layers.push(AudioLayer {
                        input_idx: idx,
                        start_ms: clip.timeline_start_ms,
                        gain,
                    });
                }
            }
            if video_layers.is_empty() {
                return Err(AppError::invalid_input(
                    t!("editor.plan.no_video_clips").to_string(),
                ));
            }
        }
        OutputKind::Audio => {
            let mut tracks: Vec<&EditTrack> = project.tracks.iter().collect();
            tracks.sort_by_key(|t| match t.kind {
                TrackKind::Video => 0,
                TrackKind::Audio => 1,
            });
            for track in tracks {
                if track.muted {
                    continue;
                }
                for clip in &track.clips {
                    let Some(source) = sources.get(&clip.source_id) else {
                        return Err(AppError::new(
                            "SOURCE_MISSING",
                            t!("editor.plan.clip_source_missing_short").to_string(),
                        ));
                    };
                    if clip.muted || !source.probe.has_audio {
                        continue;
                    }
                    let gain = clip.volume * track.volume;
                    if gain <= 0.0001 {
                        continue;
                    }
                    let idx = inputs.len();
                    inputs.push(PlannedInput {
                        path: source.path.clone(),
                        start_ms: clip.source_start_ms,
                        duration_ms: clip_duration_ms(clip),
                    });
                    audio_layers.push(AudioLayer {
                        input_idx: idx,
                        start_ms: clip.timeline_start_ms,
                        gain,
                    });
                }
            }
            if audio_layers.is_empty() {
                return Err(AppError::invalid_input(
                    t!("editor.plan.no_audio_clips").to_string(),
                ));
            }
        }
    }

    let mut filters: Vec<String> = Vec::new();
    let has_video = output_kind == OutputKind::Video;

    if has_video {
        filters.push(format!(
            "color=c=black:s={}x{}:r={}:d={}[base0]",
            project.width, project.height, project.fps, total_s
        ));
        for (k, layer) in video_layers.iter().enumerate() {
            let start_s = fmt_secs(layer.start_ms);
            let end_s = fmt_secs(layer.end_ms);
            let mut chain = format!(
                "[{}:v]setpts=PTS-STARTPTS,scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={}",
                layer.input_idx, project.width, project.height, project.width, project.height, project.fps
            );
            if layer.opacity < 0.999 {
                chain.push_str(&format!(
                    ",format=rgba,colorchannelmixer=aa={:.3}",
                    layer.opacity
                ));
            }
            chain.push_str(&format!(",setpts=PTS+{start_s}/TB[v{k}]"));
            filters.push(chain);
            filters.push(format!(
                "[base{k}][v{k}]overlay=eof_action=pass:enable='gte(t,{start_s})*lt(t,{end_s})'[base{}]",
                k + 1
            ));
        }
        filters.push(format!("[base{}]format=yuv420p[vout]", video_layers.len()));
    }

    let has_audio = !audio_layers.is_empty();
    if has_audio {
        for (k, layer) in audio_layers.iter().enumerate() {
            let mut chain = format!(
                "[{}:a]asetpts=PTS-STARTPTS,aresample=async=1:first_pts=0,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume={:.3}",
                layer.input_idx, layer.gain
            );
            if layer.start_ms > 0 {
                chain.push_str(&format!(",adelay={}:all=1", layer.start_ms));
            }
            chain.push_str(&format!("[a{k}]"));
            filters.push(chain);
        }
        if audio_layers.len() == 1 {
            filters.push(format!(
                "[a0]apad=whole_dur={total_s},atrim=0:{total_s}[aout]"
            ));
        } else {
            let labels: String = (0..audio_layers.len()).map(|k| format!("[a{k}]")).collect();
            filters.push(format!(
                "{labels}amix=inputs={}:duration=longest:normalize=0:dropout_transition=0,apad=whole_dur={total_s},atrim=0:{total_s}[aout]",
                audio_layers.len()
            ));
        }
    }

    let mut output_args: Vec<OsString> = Vec::new();
    let mut push = |s: &str| output_args.push(OsString::from(s));

    if has_video {
        push("-map");
        push("[vout]");
        if has_audio {
            push("-map");
            push("[aout]");
            push("-c:v");
            push("libx264");
            push("-preset");
            push("veryfast");
            push("-crf");
            push("20");
            push("-pix_fmt");
            push("yuv420p");
            push("-c:a");
            push("aac");
            push("-b:a");
            push("192k");
            push("-ar");
            push("48000");
            push("-ac");
            push("2");
        } else {
            push("-an");
            push("-c:v");
            push("libx264");
            push("-preset");
            push("veryfast");
            push("-crf");
            push("20");
            push("-pix_fmt");
            push("yuv420p");
        }
        push("-t");
        push(&total_s);
        if container_ext == "mp4" {
            push("-movflags");
            push("+faststart");
        }
    } else {
        push("-vn");
        push("-map");
        push("[aout]");
        if container_ext == "mp3" {
            push("-c:a");
            push("libmp3lame");
            push("-q:a");
            push("2");
        } else {
            push("-c:a");
            push("aac");
            push("-b:a");
            push("192k");
            push("-ar");
            push("48000");
            push("-ac");
            push("2");
        }
        push("-t");
        push(&total_s);
        if container_ext == "m4a" {
            push("-movflags");
            push("+faststart");
        }
    }

    Ok(FfmpegPlan {
        inputs,
        filter_script: Some(filters.join(";\n") + "\n"),
        output_args,
        expected_duration_ms: total,
        has_video,
        has_audio,
        ext: container_ext.to_string(),
        exact_duration: true,
    })
}

/// Fast stream-copy trim for a single video source. The actual cut snaps to the nearest
/// keyframes; callers should validate the result and fall back to precise encoding if needed.
pub fn build_fast_trim_plan(
    source: &SourceMedia,
    start_ms: i64,
    end_ms: i64,
    out_ext: &str,
) -> AppResult<FfmpegPlan> {
    if !source.probe.has_video {
        return Err(AppError::invalid_input(
            t!("editor.plan.fast_trim_audio_only").to_string(),
        ));
    }
    if !matches!(out_ext, "mp4" | "mkv") {
        return Err(AppError::invalid_input(
            t!("editor.plan.fast_trim_unsupported_container").to_string(),
        ));
    }
    if start_ms < 0 || end_ms <= start_ms {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_range_invalid").to_string(),
        ));
    }
    let actual = source.duration_ms();
    if actual <= 0 {
        return Err(AppError::new(
            "SOURCE_UNREADABLE",
            t!("editor.plan.source_duration_unreadable_short").to_string(),
        ));
    }
    if start_ms >= actual {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_start_exceeds").to_string(),
        ));
    }
    let end_ms = if end_ms > actual {
        if end_ms - actual <= MAX_SOURCE_OVERRUN_MS {
            actual
        } else {
            return Err(AppError::invalid_input(
                t!("editor.plan.trim_end_exceeds").to_string(),
            ));
        }
    } else {
        end_ms
    };
    let duration = end_ms - start_ms;
    if duration < MIN_CLIP_MS {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_too_short").to_string(),
        ));
    }
    let dur_s = fmt_secs(duration);
    let mut output_args: Vec<OsString> = Vec::new();
    let mut push = |s: &str| output_args.push(OsString::from(s));
    push("-map");
    push("0:v:0?");
    push("-map");
    push("0:a:0?");
    push("-c");
    push("copy");
    push("-avoid_negative_ts");
    push("make_zero");
    push("-sn");
    push("-dn");
    push("-t");
    push(&dur_s);
    if out_ext == "mp4" {
        push("-movflags");
        push("+faststart");
    }
    Ok(FfmpegPlan {
        inputs: vec![PlannedInput {
            path: source.path.clone(),
            start_ms,
            duration_ms: duration,
        }],
        filter_script: None,
        output_args,
        expected_duration_ms: duration,
        has_video: true,
        has_audio: source.probe.has_audio,
        ext: out_ext.to_string(),
        exact_duration: false,
    })
}

pub fn validate_trim_structure(req: &TrimRequest) -> AppResult<()> {
    if req.source_id.trim().is_empty() {
        return Err(AppError::invalid_input(
            t!("editor.plan.missing_source").to_string(),
        ));
    }
    if req.start_ms < 0 || req.end_ms <= req.start_ms {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_range_invalid").to_string(),
        ));
    }
    if req.end_ms - req.start_ms < MIN_CLIP_MS {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_too_short").to_string(),
        ));
    }
    if req.end_ms - req.start_ms > MAX_PROJECT_DURATION_MS {
        return Err(AppError::invalid_input(
            t!("editor.plan.trim_too_long").to_string(),
        ));
    }
    if req.mode == TrimMode::Fast && req.output_kind == OutputKind::Audio {
        return Err(AppError::invalid_input(
            t!("editor.plan.fast_trim_video_only").to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::probe::ProbeInfo;
    use crate::library::Recording;
    use std::path::PathBuf;

    fn source(
        id: &str,
        has_video: bool,
        has_audio: bool,
        duration_ms: i64,
        width: u32,
        height: u32,
    ) -> SourceMedia {
        let recording = Recording {
            id: id.to_string(),
            title: format!("素材 {id}"),
            author: Some("主播".into()),
            source_url: "https://example.invalid/live".into(),
            plugin_id: "demo".into(),
            plugin_name: "Demo".into(),
            plugin_version: "1.0.0".into(),
            quality_label: "1080P".into(),
            output_path: format!("C:/tmp/{id}.mp4"),
            container: "mp4".into(),
            duration_ms,
            size_bytes: 1000,
            started_at: "2026-01-01T00:00:00.000Z".into(),
            ended_at: "2026-01-01T00:00:01.000Z".into(),
            status: "completed".into(),
            thumbnail_path: None,
            error: None,
            created_at: "2026-01-01T00:00:01.000Z".into(),
            skipped_segments: 0,
            thumbnail_url: None,
        };
        SourceMedia {
            path: PathBuf::from(&recording.output_path),
            probe: ProbeInfo {
                duration_ms,
                has_video,
                has_audio,
                video_codec: has_video.then(|| "h264".into()),
                audio_codec: has_audio.then(|| "aac".into()),
                width: has_video.then_some(width),
                height: has_video.then_some(height),
                fps: has_video.then_some(30.0),
                sample_rate: has_audio.then_some(48000),
                channels: has_audio.then_some(2),
                streams: 2,
            },
            recording,
        }
    }

    fn clip(
        id: &str,
        source_id: &str,
        source_start: i64,
        source_end: i64,
        timeline_start: i64,
    ) -> EditClip {
        EditClip {
            id: id.into(),
            source_id: source_id.into(),
            source_start_ms: source_start,
            source_end_ms: source_end,
            timeline_start_ms: timeline_start,
            volume: 1.0,
            muted: false,
            opacity: 1.0,
        }
    }

    fn track(id: &str, kind: TrackKind, clips: Vec<EditClip>) -> EditTrack {
        EditTrack {
            id: id.into(),
            kind,
            muted: false,
            volume: 1.0,
            clips,
        }
    }

    fn project(tracks: Vec<EditTrack>) -> EditProject {
        EditProject {
            name: "测试项目".into(),
            width: 1280,
            height: 720,
            fps: 30,
            tracks,
        }
    }

    fn sources() -> HashMap<String, SourceMedia> {
        let mut map = HashMap::new();
        for s in [
            source("a", true, true, 10_000, 1920, 1080),
            source("b", true, true, 10_000, 1280, 720),
            source("c", false, true, 5_000, 0, 0),
            source("silent", true, false, 5_000, 1280, 720),
        ] {
            map.insert(s.recording.id.clone(), s);
        }
        map
    }

    #[test]
    fn video_plan_overlays_tracks_and_mixes_audio() {
        let mut v1 = track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "a", 0, 4000, 0), clip("c2", "b", 0, 3000, 4000)],
        );
        v1.volume = 1.0;
        let mut overlay = clip("c3", "a", 1000, 2000, 1000);
        overlay.opacity = 0.5;
        let v2 = track("v2", TrackKind::Video, vec![overlay]);
        let mut audio_clip = clip("c4", "c", 0, 2000, 500);
        audio_clip.volume = 0.5;
        let mut a1 = track("a1", TrackKind::Audio, vec![audio_clip]);
        a1.volume = 0.8;
        let p = project(vec![v1, v2, a1]);
        let map = sources();
        let plan = build_export_plan(&p, &map, OutputKind::Video, "mp4").unwrap();

        assert_eq!(plan.expected_duration_ms, 7000);
        assert_eq!(plan.inputs.len(), 4);
        assert!(plan.has_video && plan.has_audio);
        let script = plan.filter_script.as_ref().unwrap();
        assert!(script.contains("color=c=black:s=1280x720:r=30:d=7.000[base0]"));
        assert!(script.contains("[0:v]setpts=PTS-STARTPTS"));
        assert!(script.contains(
            "[base0][v0]overlay=eof_action=pass:enable='gte(t,0.000)*lt(t,4.000)'[base1]"
        ));
        assert!(script.contains(
            "[base1][v1]overlay=eof_action=pass:enable='gte(t,4.000)*lt(t,7.000)'[base2]"
        ));
        assert!(script.contains("colorchannelmixer=aa=0.500"));
        assert!(script.contains(
            "[base2][v2]overlay=eof_action=pass:enable='gte(t,1.000)*lt(t,2.000)'[base3]"
        ));
        assert!(script.contains("[base3]format=yuv420p[vout]"));
        assert!(script.contains("[3:a]"));
        assert!(script.contains("volume=0.400"));
        assert!(script.contains("adelay=500:all=1"));
        assert!(script.contains("amix=inputs=4:duration=longest:normalize=0"));
        let args: Vec<String> = plan
            .output_args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.windows(2).any(|w| w == ["-map", "[vout]"]));
        assert!(args.windows(2).any(|w| w == ["-map", "[aout]"]));
        assert!(args.windows(2).any(|w| w == ["-t", "7.000"]));
        assert!(args.contains(&"+faststart".to_string()));
    }

    #[test]
    fn muted_audio_produces_silent_video() {
        let mut c = clip("c1", "a", 0, 3000, 0);
        c.muted = true;
        let p = project(vec![track("v1", TrackKind::Video, vec![c])]);
        let plan = build_export_plan(&p, &sources(), OutputKind::Video, "mp4").unwrap();
        assert!(plan.has_video);
        assert!(!plan.has_audio);
        let script = plan.filter_script.as_ref().unwrap();
        assert!(!script.contains("[aout]"));
        let args: Vec<String> = plan
            .output_args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"-an".to_string()));
        assert!(!args.contains(&"-c:a".to_string()));
    }

    #[test]
    fn audio_only_export_supports_mp3_and_aac() {
        let p = project(vec![
            track("v1", TrackKind::Video, vec![clip("c1", "a", 0, 2000, 0)]),
            track("a1", TrackKind::Audio, vec![clip("c2", "c", 0, 2000, 1000)]),
        ]);
        let map = sources();
        let mp3 = build_export_plan(&p, &map, OutputKind::Audio, "mp3").unwrap();
        assert!(!mp3.has_video && mp3.has_audio);
        let script = mp3.filter_script.as_ref().unwrap();
        assert!(!script.contains("[vout]"));
        assert!(script.contains("[aout]"));
        assert_eq!(mp3.inputs.len(), 2);
        let args: Vec<String> = mp3
            .output_args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"-vn".to_string()));
        assert!(args.contains(&"libmp3lame".to_string()));
        assert!(!args.contains(&"+faststart".to_string()));

        let m4a = build_export_plan(&p, &map, OutputKind::Audio, "m4a").unwrap();
        let args: Vec<String> = m4a
            .output_args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"aac".to_string()));
        assert!(args.contains(&"+faststart".to_string()));
    }

    #[test]
    fn all_muted_audio_fails_audio_export() {
        let mut t = track("a1", TrackKind::Audio, vec![clip("c1", "c", 0, 2000, 0)]);
        t.muted = true;
        let p = project(vec![t]);
        let err = build_export_plan(&p, &sources(), OutputKind::Audio, "m4a").unwrap_err();
        assert!(err.message.contains("no exportable audio"));
    }

    #[test]
    fn validation_rejects_overlap_out_of_range_and_wrong_kind() {
        let map = sources();
        let overlap = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "a", 0, 4000, 0), clip("c2", "a", 0, 2000, 3000)],
        )]);
        assert!(normalize_project(&overlap, &map)
            .unwrap_err()
            .message
            .contains("overlap"));

        let out_of_range = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "a", 0, 12_000, 0)],
        )]);
        assert!(normalize_project(&out_of_range, &map)
            .unwrap_err()
            .message
            .contains("exceeds the media duration"));

        // Within 1s tolerance the end is clamped to the probed duration.
        let near = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "a", 0, 10_500, 0)],
        )]);
        let normalized = normalize_project(&near, &map).unwrap();
        assert_eq!(normalized.tracks[0].clips[0].source_end_ms, 10_000);

        let audio_on_video = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "c", 0, 2000, 0)],
        )]);
        assert!(normalize_project(&audio_on_video, &map)
            .unwrap_err()
            .message
            .contains("Audio-only"));

        let no_audio_on_audio = project(vec![track(
            "a1",
            TrackKind::Audio,
            vec![clip("c1", "silent", 0, 2000, 0)],
        )]);
        assert!(normalize_project(&no_audio_on_audio, &map)
            .unwrap_err()
            .message
            .contains("has no audio"));

        let empty = project(vec![]);
        assert!(build_export_plan(&empty, &map, OutputKind::Video, "mp4").is_err());
    }

    #[test]
    fn replace_eligibility_requires_single_clip_at_zero_and_matching_kind() {
        let map = sources();
        let single = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "a", 1000, 5000, 0)],
        )]);
        assert!(replace_eligible(&single, OutputKind::Video, &map));
        assert!(!replace_eligible(&single, OutputKind::Audio, &map));

        let mut shifted = single.clone();
        shifted.tracks[0].clips[0].timeline_start_ms = 500;
        assert!(!replace_eligible(&shifted, OutputKind::Video, &map));

        let two = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![
                clip("c1", "a", 0, 2000, 0),
                clip("c2", "a", 2000, 4000, 2000),
            ],
        )]);
        assert!(!replace_eligible(&two, OutputKind::Video, &map));

        let audio_only = project(vec![track(
            "a1",
            TrackKind::Audio,
            vec![clip("c1", "c", 0, 2000, 0)],
        )]);
        assert!(replace_eligible(&audio_only, OutputKind::Audio, &map));
        assert!(!replace_eligible(&audio_only, OutputKind::Video, &map));
    }

    #[test]
    fn fast_trim_plan_uses_stream_copy() {
        let src = source("a", true, true, 10_000, 1920, 1080);
        let plan = build_fast_trim_plan(&src, 2000, 5000, "mp4").unwrap();
        assert_eq!(plan.inputs.len(), 1);
        assert_eq!(plan.inputs[0].start_ms, 2000);
        assert_eq!(plan.inputs[0].duration_ms, 3000);
        assert!(plan.filter_script.is_none());
        assert!(plan.has_video && plan.has_audio);
        assert!(!plan.exact_duration);
        let args: Vec<String> = plan
            .output_args
            .iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(args.contains(&"+faststart".to_string()));

        let audio_only = source("c", false, true, 10_000, 0, 0);
        assert!(build_fast_trim_plan(&audio_only, 0, 1000, "mp4").is_err());
    }

    #[test]
    fn video_clip_without_audio_is_skipped_in_audio_mix() {
        let p = project(vec![track(
            "v1",
            TrackKind::Video,
            vec![clip("c1", "silent", 0, 2000, 0)],
        )]);
        let plan = build_export_plan(&p, &sources(), OutputKind::Video, "mp4").unwrap();
        assert!(plan.has_video);
        assert!(!plan.has_audio);
    }
}
