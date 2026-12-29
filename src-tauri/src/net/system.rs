use std::net::IpAddr;

/// Result of resolving the operating system / environment proxy for a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemResolution {
    /// Proxy URL (may include credentials) suitable for ffmpeg `-http_proxy`.
    pub proxy_url: String,
    /// Bypass rules (comma-joined into `no_proxy` for the ffmpeg child process).
    pub no_proxy: Vec<String>,
}

/// Resolve the effective system proxy for an input URL (used by ffmpeg in System mode).
pub fn resolve_for_url(input_url: &str) -> Option<SystemResolution> {
    let parsed = url::Url::parse(input_url).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let lookup = |name: &str| std::env::var(name).ok();
    resolve_with(scheme, &host, &lookup)
}

/// Pure resolution logic with injectable environment lookup, mirroring reqwest's
/// system proxy precedence (environment first, Windows registry as fallback).
pub fn resolve_with(
    scheme: &str,
    host: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<SystemResolution> {
    let env_no_proxy = lookup_no_proxy(lookup);
    let env_proxy = env_proxy(scheme, lookup);
    let (proxy_raw, mut no_proxy, bypass_local) = match env_proxy {
        Some(proxy) => (proxy, env_no_proxy, false),
        None => {
            let system = read_system_proxy(scheme)?;
            let no_proxy = if env_no_proxy.is_empty() {
                system.no_proxy
            } else {
                env_no_proxy
            };
            (system.proxy, no_proxy, system.bypass_local)
        }
    };
    let proxy_url = normalize_proxy_url(&proxy_raw)?;
    if bypass_local && !host.contains('.') && !host.contains(':') {
        if !no_proxy.iter().any(|rule| rule.eq_ignore_ascii_case(host)) {
            no_proxy.push(host.to_string());
        }
    }
    Some(SystemResolution {
        proxy_url,
        no_proxy,
    })
}

fn lookup_value(lookup: &dyn Fn(&str) -> Option<String>, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        lookup(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn env_proxy(scheme: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let scheme_names: &[&str] = if scheme.eq_ignore_ascii_case("https") {
        &["HTTPS_PROXY", "https_proxy"]
    } else {
        &["HTTP_PROXY", "http_proxy"]
    };
    lookup_value(lookup, scheme_names).or_else(|| lookup_value(lookup, &["ALL_PROXY", "all_proxy"]))
}

fn lookup_no_proxy(lookup: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    lookup_value(lookup, &["NO_PROXY", "no_proxy"])
        .map(|raw| parse_no_proxy_rules(&raw))
        .unwrap_or_default()
}

fn parse_no_proxy_rules(raw: &str) -> Vec<String> {
    let mut rules = Vec::new();
    for item in raw.split(',') {
        let rule = normalize_rule(item);
        if !rule.is_empty() && !rules.iter().any(|existing| existing == &rule) {
            rules.push(rule);
        }
    }
    rules
}

fn normalize_rule(raw: &str) -> String {
    let rule = raw.trim();
    if rule.is_empty() {
        return String::new();
    }
    if rule == "*" {
        return "*".to_string();
    }
    let rule = rule.strip_prefix("*.").unwrap_or(rule);
    let rule = rule.strip_prefix('.').unwrap_or(rule);
    rule.to_ascii_lowercase()
}

/// Parse the Windows `ProxyServer` registry value for a URL scheme. Supports both
/// a bare `host:port` and the per-scheme `http=host:port;https=host:port` form.
pub fn parse_proxy_server(raw: &str, scheme: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(trimmed.to_string());
    }
    let mut http = None;
    let mut https = None;
    for part in trimmed.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "http" => http = Some(value.to_string()),
            "https" => https = Some(value.to_string()),
            _ => {}
        }
    }
    if scheme.eq_ignore_ascii_case("https") {
        https.or(http)
    } else {
        http.or(https)
    }
}

/// Parse the Windows `ProxyOverride` value: semicolon-separated rules; `<local>`
/// bypasses dotless hostnames.
pub fn parse_proxy_override(raw: &str) -> (Vec<String>, bool) {
    let mut rules = Vec::new();
    let mut bypass_local = false;
    for item in raw.split(';') {
        let entry = item.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.eq_ignore_ascii_case("<local>") {
            bypass_local = true;
            continue;
        }
        let rule = normalize_rule(entry);
        if !rule.is_empty() && !rules.iter().any(|existing| existing == &rule) {
            rules.push(rule);
        }
    }
    (rules, bypass_local)
}

/// Normalize an environment/registry proxy value into an HTTP(S) proxy URL.
/// Unsupported schemes (including SOCKS) resolve to `None` (no proxy).
fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(parsed.as_str().trim_end_matches('/').to_string())
}

/// Check whether a host matches one bypass rule (hostname, domain suffix, IP,
/// CIDR or `*`). Mirrors the common subset shared by reqwest and ffmpeg.
pub fn host_matches_rule(host: &str, rule: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let rule = rule.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || rule.is_empty() {
        return false;
    }
    if rule == "*" {
        return true;
    }
    if let Some((network, prefix)) = rule.split_once('/') {
        let (Ok(network), Ok(prefix)) = (network.parse::<IpAddr>(), prefix.parse::<u8>()) else {
            return false;
        };
        let Ok(address) = host.parse::<IpAddr>() else {
            return false;
        };
        return ip_in_cidr(address, network, prefix);
    }
    let rule = rule.strip_prefix("*.").unwrap_or(&rule);
    let rule = rule.strip_prefix('.').unwrap_or(rule);
    if rule.is_empty() {
        return false;
    }
    host == rule || host.ends_with(&format!(".{rule}"))
}

fn ip_in_cidr(address: IpAddr, network: IpAddr, prefix: u8) -> bool {
    match (address, network) {
        (IpAddr::V4(address), IpAddr::V4(network)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (u32::from(address) & mask) == (u32::from(network) & mask)
        }
        (IpAddr::V6(address), IpAddr::V6(network)) => {
            if prefix > 128 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (u128::from(address) & mask) == (u128::from(network) & mask)
        }
        _ => false,
    }
}

struct SystemProxyRaw {
    proxy: String,
    no_proxy: Vec<String>,
    bypass_local: bool,
}

fn read_system_proxy(scheme: &str) -> Option<SystemProxyRaw> {
    #[cfg(windows)]
    {
        let raw = windows::read()?;
        let proxy = parse_proxy_server(&raw.proxy, scheme)?;
        Some(SystemProxyRaw {
            proxy,
            no_proxy: raw.no_proxy,
            bypass_local: raw.bypass_local,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = scheme;
        None
    }
}

#[cfg(windows)]
mod windows {
    use super::{parse_proxy_override, SystemProxyRaw};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_SZ, REG_VALUE_TYPE,
    };

    const INTERNET_SETTINGS: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_settings() -> Option<HKEY> {
        let subkey = wide(INTERNET_SETTINGS);
        let mut key: HKEY = std::ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) };
        if status == 0 {
            Some(key)
        } else {
            None
        }
    }

    fn query_string(key: HKEY, name: &str) -> Option<String> {
        let name_wide = wide(name);
        let mut kind: REG_VALUE_TYPE = 0;
        let mut size: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != 0 || size == 0 || kind != REG_SZ {
            return None;
        }
        let mut buffer = vec![0u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buffer.as_mut_ptr(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let units: Vec<u16> = buffer
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        let len = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..len]))
    }

    fn query_dword(key: HKEY, name: &str) -> Option<u32> {
        let name_wide = wide(name);
        let mut kind: REG_VALUE_TYPE = 0;
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                &mut data as *mut u32 as *mut u8,
                &mut size,
            )
        };
        if status != 0 || kind != REG_DWORD {
            return None;
        }
        Some(data)
    }

    pub fn read() -> Option<SystemProxyRaw> {
        let key = open_settings()?;
        let result = (|| {
            if query_dword(key, "ProxyEnable").unwrap_or(0) == 0 {
                return None;
            }
            let proxy_server = query_string(key, "ProxyServer")?;
            let override_raw = query_string(key, "ProxyOverride").unwrap_or_default();
            let (no_proxy, bypass_local) = parse_proxy_override(&override_raw);
            Some(SystemProxyRaw {
                proxy: proxy_server,
                no_proxy,
                bypass_local,
            })
        })();
        unsafe { RegCloseKey(key) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    #[test]
    fn env_proxy_prefers_scheme_specific_then_all_proxy() {
        let lookup = env(&[
            ("HTTP_PROXY", "http://http-proxy:8080"),
            ("HTTPS_PROXY", "http://https-proxy:8443"),
            ("ALL_PROXY", "http://all-proxy:1080"),
        ]);
        assert_eq!(
            env_proxy("http", &lookup).as_deref(),
            Some("http://http-proxy:8080")
        );
        assert_eq!(
            env_proxy("https", &lookup).as_deref(),
            Some("http://https-proxy:8443")
        );

        let lookup = env(&[("all_proxy", "http://all-proxy:1080")]);
        assert_eq!(
            env_proxy("https", &lookup).as_deref(),
            Some("http://all-proxy:1080")
        );
        assert_eq!(env_proxy("http", &lookup).as_deref(), Some("http://all-proxy:1080"));
    }

    #[test]
    fn resolve_with_uses_env_proxy_and_no_proxy() {
        let lookup = env(&[
            ("HTTPS_PROXY", "http://127.0.0.1:7897"),
            ("NO_PROXY", "example.com, 10.0.0.0/8, *.internal.test"),
        ]);
        let resolved = resolve_with("https", "cdn.example.com", &lookup).unwrap();
        assert_eq!(resolved.proxy_url, "http://127.0.0.1:7897");
        assert_eq!(
            resolved.no_proxy,
            vec![
                "example.com".to_string(),
                "10.0.0.0/8".to_string(),
                "internal.test".to_string()
            ]
        );

        // Unsupported proxy schemes are ignored instead of failing.
        let lookup = env(&[("HTTPS_PROXY", "socks5://127.0.0.1:1080")]);
        assert!(resolve_with("https", "example.com", &lookup).is_none());
    }

    #[test]
    fn proxy_server_parsing_handles_bare_and_per_scheme_values() {
        assert_eq!(
            parse_proxy_server("127.0.0.1:7897", "http").as_deref(),
            Some("127.0.0.1:7897")
        );
        let per_scheme = "http=127.0.0.1:7897;https=127.0.0.1:7898;socks=127.0.0.1:7899";
        assert_eq!(
            parse_proxy_server(per_scheme, "http").as_deref(),
            Some("127.0.0.1:7897")
        );
        assert_eq!(
            parse_proxy_server(per_scheme, "https").as_deref(),
            Some("127.0.0.1:7898")
        );
        assert_eq!(
            parse_proxy_server("socks=127.0.0.1:7899", "https"),
            None
        );
        assert_eq!(
            parse_proxy_server("http=127.0.0.1:7897", "https").as_deref(),
            Some("127.0.0.1:7897")
        );
    }

    #[test]
    fn proxy_override_parsing_handles_local_and_wildcards() {
        let (rules, bypass_local) =
            parse_proxy_override("<local>;*.example.com; 192.168.1.0/24 ;example.com");
        assert!(bypass_local);
        assert_eq!(
            rules,
            vec![
                "example.com".to_string(),
                "192.168.1.0/24".to_string()
            ]
        );
    }

    #[test]
    fn host_matching_supports_domains_ips_and_cidr() {
        assert!(host_matches_rule("example.com", "example.com"));
        assert!(host_matches_rule("cdn.example.com", ".example.com"));
        assert!(host_matches_rule("cdn.example.com", "*.example.com"));
        assert!(host_matches_rule("127.0.0.1", "127.0.0.1"));
        assert!(host_matches_rule("10.1.2.3", "10.0.0.0/8"));
        assert!(host_matches_rule("anything.test", "*"));
        assert!(!host_matches_rule("notexample.com", "example.com"));
        assert!(!host_matches_rule("10.1.2.3", "192.168.0.0/16"));
    }
}
