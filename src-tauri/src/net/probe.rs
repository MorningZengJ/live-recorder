use crate::error::{AppError, AppResult};
use crate::net::ProxyConfig;
use serde::Serialize;
use std::time::{Duration, Instant};

/// Endpoint used by the settings "test connection" action. It is the same GitHub API
/// host used by the plugin store and ffmpeg downloads, so a successful probe means
/// those flows can reach the network through the proxy.
pub const DEFAULT_PROBE_TARGET: &str = "https://api.github.com/zen";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status: Option<u16>,
    pub target: String,
    pub message: Option<String>,
}

pub fn default_target() -> String {
    std::env::var("LIVE_RECORDER_PROXY_TEST_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PROBE_TARGET.to_string())
}

/// Resolve the probe target: a user-entered http(s) address wins, otherwise the default
/// probe target is used. Invalid entries are rejected so the UI can show the error.
pub fn resolve_target(raw: Option<&str>) -> AppResult<String> {
    let raw = raw.map(str::trim).filter(|value| !value.is_empty());
    let Some(raw) = raw else {
        return Ok(default_target());
    };
    let parsed = url::Url::parse(raw)
        .map_err(|_| AppError::invalid_input(t!("proxy_test.target_invalid").to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::invalid_input(
            t!("proxy_test.target_invalid").to_string(),
        ));
    }
    Ok(parsed.as_str().to_string())
}

/// Send one HTTP request through the given proxy configuration and report the
/// outcome. Configuration errors are returned as `Err`; network failures are
/// reported as `ok = false` so the UI can show them inline.
pub fn run(config: &ProxyConfig, target: &str, timeout: Duration) -> AppResult<ProxyTestResult> {
    let connect_timeout = Duration::from_secs(5).min(timeout);
    let builder = reqwest::blocking::Client::builder()
        .user_agent(format!(
            "live-recorder/{} (+proxy-test)",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(connect_timeout)
        .timeout(timeout);
    let client = config.apply_blocking(builder)?.build().map_err(|error| {
        AppError::new(
            "PROXY_TEST_FAILED",
            t!("proxy_test.client_failed", error = error.to_string()).to_string(),
        )
    })?;

    let started = Instant::now();
    match client.get(target).send() {
        Ok(response) => {
            let latency_ms = started.elapsed().as_millis() as u64;
            let status = response.status();
            let ok = status.is_success();
            let message = if ok {
                None
            } else {
                Some(
                    t!(
                        "proxy_test.http_status",
                        status = status.as_u16().to_string()
                    )
                    .to_string(),
                )
            };
            Ok(ProxyTestResult {
                ok,
                latency_ms,
                status: Some(status.as_u16()),
                target: target.to_string(),
                message,
            })
        }
        Err(error) => Ok(ProxyTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            status: None,
            target: target.to_string(),
            message: Some(
                t!("proxy_test.request_failed", error = error.to_string()).to_string(),
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve_once(status: &'static str, body: &'static str) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{address}/")
    }

    #[test]
    fn probe_reports_success_with_latency_and_status() {
        let target = serve_once("200 OK", "ok");
        let result = run(&ProxyConfig::Direct, &target, Duration::from_secs(5)).unwrap();
        assert!(result.ok);
        assert_eq!(result.status, Some(200));
        assert_eq!(result.target, target);
        assert!(result.message.is_none());
    }

    #[test]
    fn probe_reports_http_error_status() {
        let target = serve_once("500 Internal Server Error", "nope");
        let result = run(&ProxyConfig::Direct, &target, Duration::from_secs(5)).unwrap();
        assert!(!result.ok);
        assert_eq!(result.status, Some(500));
        assert!(result.message.is_some());
    }

    #[test]
    fn probe_reports_connection_failure() {
        // Bind and drop a listener to obtain a port that refuses connections.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let result = run(
            &ProxyConfig::Direct,
            &format!("http://127.0.0.1:{port}/"),
            Duration::from_millis(500),
        )
        .unwrap();
        assert!(!result.ok);
        assert!(result.status.is_none());
        assert!(result.message.is_some());
    }

    #[test]
    fn resolve_target_falls_back_and_validates() {
        assert!(resolve_target(None).unwrap().ends_with("/zen"));
        assert!(resolve_target(Some("  ")).unwrap().ends_with("/zen"));
        let custom = resolve_target(Some("http://stream.test/live.m3u8")).unwrap();
        assert_eq!(custom, "http://stream.test/live.m3u8");
        for bad in ["stream.test/live", "ftp://stream.test/x", "http://"] {
            let error = resolve_target(Some(bad)).unwrap_err();
            assert_eq!(error.code, "INVALID_INPUT");
        }
    }
}
