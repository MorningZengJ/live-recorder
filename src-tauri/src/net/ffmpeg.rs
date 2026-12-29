use crate::net::system::{self, SystemResolution};
use crate::net::{ProxyConfig, LOOPBACK_NO_PROXY};

const INHERITED_PROXY_ENV: [&str; 8] = [
    "http_proxy",
    "HTTP_PROXY",
    "https_proxy",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
];

/// Self-contained proxy configuration for one ffmpeg child process. ffmpeg reads
/// proxy-related environment variables on its own, so inherited values are always
/// removed and only explicitly computed ones are set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegProxyPlan {
    /// Value for `-http_proxy` (already includes percent-encoded credentials).
    pub http_proxy: Option<String>,
    /// Whether `httpproxy` must be added to `-protocol_whitelist`.
    pub allow_httpproxy: bool,
    /// Environment variables to set on the child process.
    pub env_set: Vec<(String, String)>,
    /// Environment variables inherited from the parent that must be removed.
    pub env_remove: Vec<String>,
}

impl FfmpegProxyPlan {
    pub fn no_proxy(&self) -> Option<&str> {
        self.env_set
            .iter()
            .find(|(name, _)| name == "no_proxy")
            .map(|(_, value)| value.as_str())
    }
}

/// Build the ffmpeg proxy plan for the effective config and input URL.
pub fn plan(config: &ProxyConfig, input_url: &str) -> FfmpegProxyPlan {
    plan_with(config, input_url, &system::resolve_for_url)
}

pub fn plan_with(
    config: &ProxyConfig,
    input_url: &str,
    resolve_system: &dyn Fn(&str) -> Option<SystemResolution>,
) -> FfmpegProxyPlan {
    let mut plan = FfmpegProxyPlan {
        env_remove: INHERITED_PROXY_ENV
            .iter()
            .map(|name| name.to_string())
            .collect(),
        ..FfmpegProxyPlan::default()
    };
    match config {
        ProxyConfig::Direct => {}
        ProxyConfig::Custom(custom) => {
            let url = custom.url_with_credentials();
            let value = url.as_str().trim_end_matches('/').to_string();
            apply_proxy(&mut plan, &value, &custom.no_proxy);
        }
        ProxyConfig::System => {
            if let Some(resolved) = resolve_system(input_url) {
                apply_proxy(&mut plan, &resolved.proxy_url, &resolved.no_proxy);
            }
        }
    }
    plan
}

fn apply_proxy(plan: &mut FfmpegProxyPlan, proxy_url: &str, no_proxy: &[String]) {
    plan.http_proxy = Some(proxy_url.to_string());
    plan.allow_httpproxy = true;
    let value = no_proxy_string(no_proxy);
    plan.env_set.push(("no_proxy".to_string(), value.clone()));
    plan.env_set.push(("NO_PROXY".to_string(), value));
}

/// Loopback hosts are always bypassed (the media server and rewritten playlists
/// live on 127.0.0.1), followed by the configured bypass entries.
pub fn no_proxy_string(entries: &[String]) -> String {
    let mut out: Vec<String> = LOOPBACK_NO_PROXY
        .iter()
        .map(|entry| entry.to_string())
        .collect();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty()
            || out
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{CustomProxy, ProxyProfile, ProxyMode};

    fn custom(profile: ProxyProfile, password: Option<&str>) -> ProxyConfig {
        ProxyConfig::Custom(CustomProxy::from_profile(&profile, password.map(str::to_string)).unwrap())
    }

    fn custom_profile(url: &str) -> ProxyProfile {
        ProxyProfile {
            mode: ProxyMode::Custom,
            url: url.to_string(),
            ..ProxyProfile::default()
        }
    }

    #[test]
    fn direct_plan_removes_inherited_proxy_env() {
        let plan = plan(&ProxyConfig::Direct, "https://cdn.example.com/live.m3u8");
        assert!(plan.http_proxy.is_none());
        assert!(!plan.allow_httpproxy);
        assert!(plan.env_set.is_empty());
        for name in [
            "http_proxy",
            "HTTP_PROXY",
            "https_proxy",
            "HTTPS_PROXY",
            "all_proxy",
            "ALL_PROXY",
            "no_proxy",
            "NO_PROXY",
        ] {
            assert!(plan.env_remove.iter().any(|entry| entry == name), "{name}");
        }
    }

    #[test]
    fn custom_plan_embeds_credentials_and_bypasses_loopback() {
        let profile = ProxyProfile {
            username: "user".into(),
            no_proxy: "example.com".into(),
            ..custom_profile("http://127.0.0.1:7897")
        };
        let plan = plan(
            &custom(profile, Some("p@ss word")),
            "https://cdn.example.com/live.m3u8",
        );
        let http_proxy = plan.http_proxy.clone().expect("http_proxy");
        assert!(http_proxy.starts_with("http://user:"));
        assert!(http_proxy.ends_with("@127.0.0.1:7897"));
        assert!(http_proxy.contains("p%40ss%20word"));
        assert!(plan.allow_httpproxy);
        assert_eq!(
            plan.no_proxy(),
            Some("localhost,127.0.0.1,::1,example.com")
        );
        assert!(plan.env_remove.iter().any(|name| name == "http_proxy"));
    }

    #[test]
    fn system_plan_uses_resolved_proxy_or_falls_back_to_direct() {
        let resolved = |_: &str| {
            Some(SystemResolution {
                proxy_url: "http://system-proxy:8080".into(),
                no_proxy: vec!["internal.test".into()],
            })
        };
        let plan = plan_with(
            &ProxyConfig::System,
            "https://cdn.example.com/live.m3u8",
            &resolved,
        );
        assert_eq!(plan.http_proxy.as_deref(), Some("http://system-proxy:8080"));
        assert!(plan.allow_httpproxy);
        assert_eq!(
            plan.no_proxy(),
            Some("localhost,127.0.0.1,::1,internal.test")
        );

        let plan = plan_with(&ProxyConfig::System, "https://cdn.example.com/live.m3u8", &|_| None);
        assert!(plan.http_proxy.is_none());
        assert!(!plan.allow_httpproxy);
        assert!(plan.env_set.is_empty());
        assert!(plan.env_remove.iter().any(|name| name == "HTTP_PROXY"));
    }
}
