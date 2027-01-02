use crate::error::{AppError, AppResult};
use crate::library::Library;
use crate::recorder::playlist::{
    build_preview_playlist, collect_segments, is_safe_segment_name, PreviewState,
};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
struct MediaCtx {
    previews: Arc<RwLock<HashMap<String, Arc<PreviewState>>>>,
    hls_rewrites: Arc<RwLock<HashMap<String, Arc<RwLock<String>>>>>,
    library: Arc<Library>,
}

pub struct MediaServer {
    port: u16,
    previews: Arc<RwLock<HashMap<String, Arc<PreviewState>>>>,
    hls_rewrites: Arc<RwLock<HashMap<String, Arc<RwLock<String>>>>>,
    _library: Arc<Library>,
}

impl MediaServer {
    pub fn start(library: Arc<Library>) -> AppResult<Arc<Self>> {
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| {
            AppError::internal(t!("media.bind_failed", error = e.to_string()).to_string())
        })?;
        std_listener.set_nonblocking(true).map_err(|e| {
            AppError::internal(t!("media.configure_failed", error = e.to_string()).to_string())
        })?;
        let port = std_listener
            .local_addr()
            .map_err(|e| {
                AppError::internal(t!("media.port_failed", error = e.to_string()).to_string())
            })?
            .port();
        let previews = Arc::new(RwLock::new(HashMap::new()));
        let hls_rewrites = Arc::new(RwLock::new(HashMap::new()));
        let ctx = MediaCtx {
            previews: previews.clone(),
            hls_rewrites: hls_rewrites.clone(),
            library: library.clone(),
        };
        std::thread::Builder::new()
            .name("media-server".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(_) => return,
                };
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(std_listener) {
                        Ok(l) => l,
                        Err(_) => return,
                    };
                    let app = Router::new()
                        .route("/preview/{token}/{*path}", get(preview_handler))
                        .route("/hls/{token}/live.m3u8", get(hls_rewrite_handler))
                        .route("/media/{id}", get(media_handler))
                        .route("/thumb/{id}", get(thumb_handler))
                        .route("/follow-cover/{id}", get(follow_cover_handler))
                        .layer(CorsLayer::permissive())
                        .with_state(ctx);
                    let _ = axum::serve(listener, app).await;
                });
            })
            .map_err(|e| {
                AppError::internal(
                    t!("media.thread_spawn_failed", error = e.to_string()).to_string(),
                )
            })?;
        Ok(Arc::new(Self {
            port,
            previews,
            hls_rewrites,
            _library: library,
        }))
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn register_preview(&self, state: Arc<PreviewState>) -> String {
        let token = state.token.clone();
        let url = format!("{}/preview/{}/live.m3u8", self.base_url(), token);
        self.previews.write().insert(token, state);
        url
    }

    pub fn unregister_preview(&self, token: &str) {
        self.previews.write().remove(token);
    }

    pub fn preview_url_for(&self, state: &PreviewState) -> String {
        format!("{}/preview/{}/live.m3u8", self.base_url(), state.token)
    }

    pub fn media_url(&self, recording_id: &str) -> String {
        format!("{}/media/{}", self.base_url(), recording_id)
    }

    pub fn thumbnail_url(&self, recording_id: &str) -> String {
        format!("{}/thumb/{}", self.base_url(), recording_id)
    }

    pub fn follow_cover_url(&self, follow_id: &str) -> String {
        format!("{}/follow-cover/{}", self.base_url(), follow_id)
    }

    /// Register a locally rewritten HLS media playlist for one recording run and return the
    /// localhost URL ffmpeg should read. The playlist is held in memory and can be updated
    /// atomically as the upstream live playlist slides.
    pub fn register_hls_rewrite(&self, token: &str, playlist: &str) -> String {
        self.hls_rewrites.write().insert(
            token.to_string(),
            Arc::new(RwLock::new(playlist.to_string())),
        );
        format!("{}/hls/{}/live.m3u8", self.base_url(), token)
    }

    pub fn update_hls_rewrite(&self, token: &str, playlist: &str) -> bool {
        let state = self.hls_rewrites.read().get(token).cloned();
        match state {
            Some(state) => {
                *state.write() = playlist.to_string();
                true
            }
            None => false,
        }
    }

    pub fn unregister_hls_rewrite(&self, token: &str) {
        self.hls_rewrites.write().remove(token);
    }

    /// Current rewritten playlist text for a recording run, used to pick the resume start index.
    pub fn hls_rewrite_playlist(&self, token: &str) -> Option<String> {
        self.hls_rewrites
            .read()
            .get(token)
            .map(|state| state.read().clone())
    }
}

async fn hls_rewrite_handler(State(ctx): State<MediaCtx>, Path(token): Path<String>) -> Response {
    let state = ctx.hls_rewrites.read().get(&token).cloned();
    let Some(state) = state else {
        return (
            StatusCode::NOT_FOUND,
            t!("media.playlist_not_found").to_string(),
        )
            .into_response();
    };
    let playlist = state.read().clone();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate"),
        ],
        playlist,
    )
        .into_response()
}

async fn preview_handler(
    State(ctx): State<MediaCtx>,
    Path((token, path)): Path<(String, String)>,
) -> Response {
    let Some(state) = ctx.previews.read().get(&token).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            t!("media.preview_not_found").to_string(),
        )
            .into_response();
    };
    if path == "live.m3u8" || path == "index.m3u8" {
        // HLS.js retries 5xx responses while waiting for the first segment. Returning an empty
        // playlist here can make some players treat the event as ended before recording starts.
        if collect_segments(&state).is_empty() && !state.is_ended() {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                [
                    (header::RETRY_AFTER, "1"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                t!("media.waiting_first_segment").to_string(),
            )
                .into_response();
        }
        let playlist = build_preview_playlist(&state);
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
                (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate"),
            ],
            playlist,
        )
            .into_response();
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() == 3 && parts[0] == "seg" {
        let Ok(run_no) = parts[1].parse::<usize>() else {
            return (
                StatusCode::BAD_REQUEST,
                t!("media.bad_run_index").to_string(),
            )
                .into_response();
        };
        let file = parts[2];
        if !is_safe_segment_name(file) || run_no == 0 {
            return (StatusCode::BAD_REQUEST, t!("media.bad_segment").to_string()).into_response();
        }
        let runs = state.runs();
        let Some(run_dir) = runs.get(run_no - 1) else {
            return (StatusCode::NOT_FOUND, t!("media.run_not_found").to_string()).into_response();
        };
        let seg_path = run_dir.join(file);
        serve_file(&seg_path, &HeaderMap::new(), &Method::GET).await
    } else {
        (StatusCode::NOT_FOUND, t!("media.not_found").to_string()).into_response()
    }
}

async fn media_handler(
    State(ctx): State<MediaCtx>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let rec = match ctx.library.get(&id) {
        Ok(Some(r)) => r,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                t!("media.recording_not_found").to_string(),
            )
                .into_response()
        }
    };
    let path = PathBuf::from(&rec.output_path);
    if !path.is_file() {
        return (StatusCode::NOT_FOUND, t!("media.file_missing").to_string()).into_response();
    }
    serve_file(&path, &headers, &method).await
}

async fn thumb_handler(State(ctx): State<MediaCtx>, Path(id): Path<String>) -> Response {
    let rec = match ctx.library.get(&id) {
        Ok(Some(r)) => r,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                t!("media.recording_not_found").to_string(),
            )
                .into_response()
        }
    };
    let Some(thumb) = rec.thumbnail_path else {
        return (StatusCode::NOT_FOUND, t!("media.no_thumbnail").to_string()).into_response();
    };
    let path = PathBuf::from(thumb);
    if !path.is_file() {
        return (StatusCode::NOT_FOUND, t!("media.no_thumbnail").to_string()).into_response();
    }
    serve_file(&path, &HeaderMap::new(), &Method::GET).await
}

async fn follow_cover_handler(State(ctx): State<MediaCtx>, Path(id): Path<String>) -> Response {
    let follow = match ctx.library.follow_get(&id) {
        Ok(Some(f)) => f,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                t!("media.follow_not_found").to_string(),
            )
                .into_response()
        }
    };
    let Some(cover) = follow.cover_path else {
        return (StatusCode::NOT_FOUND, t!("media.no_cover").to_string()).into_response();
    };
    let path = PathBuf::from(cover);
    if !path.is_file() {
        return (
            StatusCode::NOT_FOUND,
            t!("media.cover_file_missing").to_string(),
        )
            .into_response();
    }
    serve_file(&path, &HeaderMap::new(), &Method::GET).await
}

fn content_type_for(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("m4a") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("mkv") => "video/x-matroska",
        Some("mka") => "audio/x-matroska",
        Some("webm") => "video/webm",
        Some("ts") => "video/mp2t",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("m3u8") => "application/vnd.apple.mpegurl",
        _ => "application/octet-stream",
    }
}

/// Parse a single-range `Range: bytes=...` header. Returns None when there is no Range header,
/// Some(Err(())) when the header is present but unsatisfiable/invalid.
fn parse_range(header_value: &str, total: u64) -> Option<Result<(u64, u64), ()>> {
    let value = header_value.trim();
    let spec = match value.strip_prefix("bytes=") {
        Some(s) => s.trim(),
        None => return Some(Err(())),
    };
    if spec.contains(',') || total == 0 {
        return Some(Err(()));
    }
    let (start_s, end_s) = match spec.split_once('-') {
        Some(pair) => pair,
        None => return Some(Err(())),
    };
    if start_s.is_empty() {
        // Suffix range: last N bytes.
        let n: u64 = end_s.parse().ok()?;
        if n == 0 {
            return Some(Err(()));
        }
        let start = total.saturating_sub(n);
        return Some(Ok((start, total - 1)));
    }
    let start: u64 = match start_s.parse() {
        Ok(v) => v,
        Err(_) => return Some(Err(())),
    };
    if start >= total {
        return Some(Err(()));
    }
    let end: u64 = if end_s.is_empty() {
        total - 1
    } else {
        match end_s.parse::<u64>() {
            Ok(v) => v.min(total - 1),
            Err(_) => return Some(Err(())),
        }
    };
    if end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

async fn serve_file(path: &FsPath, headers: &HeaderMap, method: &Method) -> Response {
    let meta = match tokio::fs::metadata(path).await {
        Ok(m) if m.is_file() => m,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                t!("media.file_not_found").to_string(),
            )
                .into_response()
        }
    };
    let total = meta.len();
    let content_type = content_type_for(path);
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let (status, start, end) = match range_header.as_deref().and_then(|h| parse_range(h, total)) {
        None => (StatusCode::OK, 0u64, total.saturating_sub(1)),
        Some(Ok((s, e))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Some(Err(())) => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .body(Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }
    };
    let length = if total == 0 { 0 } else { end - start + 1 };
    let mut file = match tokio::fs::File::open(path).await {
        Ok(f) => f,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                t!("media.file_not_found").to_string(),
            )
                .into_response()
        }
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            t!("media.seek_failed").to_string(),
        )
            .into_response();
    }
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(header::CACHE_CONTROL, "no-store");
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    let body = if method == Method::HEAD || length == 0 {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::new(file.take(length)))
    };
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        assert!(parse_range("bytes=0-99", 1000).unwrap().is_ok());
        assert_eq!(parse_range("bytes=0-99", 1000).unwrap().unwrap(), (0, 99));
        assert_eq!(
            parse_range("bytes=500-", 1000).unwrap().unwrap(),
            (500, 999)
        );
        assert_eq!(
            parse_range("bytes=-100", 1000).unwrap().unwrap(),
            (900, 999)
        );
        assert_eq!(
            parse_range("bytes=900-5000", 1000).unwrap().unwrap(),
            (900, 999)
        );
        assert!(parse_range("bytes=1000-", 1000).unwrap().is_err());
        assert!(parse_range("bytes=0-1,4-5", 1000).unwrap().is_err());
        assert!(parse_range("items=0-5", 1000).unwrap().is_err());
        assert!(parse_range("bytes=abc-def", 1000).unwrap().is_err());
        assert!(parse_range("bytes=0-", 0).unwrap().is_err());
    }
}
