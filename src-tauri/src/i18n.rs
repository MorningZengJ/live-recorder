//! Process-wide UI language handling.
//!
//! The language preference is stored in `settings.json` (`system`, `en`, or
//! `zh-CN`). `system` resolves against the operating-system locale, with any
//! Chinese variant mapping to Simplified Chinese and everything else falling
//! back to English. All user-visible backend strings are translated through
//! `rust-i18n`, whose locale is process-global and therefore updated here.

pub const PREFERENCE_SYSTEM: &str = "system";
pub const LANGUAGE_EN: &str = "en";
pub const LANGUAGE_ZH_CN: &str = "zh-CN";

/// Normalize a stored/user-supplied preference value.
///
/// `system` (or an empty value) follows the OS locale. Explicit English and
/// Chinese tags are accepted, while any unknown value falls back to English —
/// the primary and fallback language — so an edited `settings.json` can never
/// leave the app without a usable locale.
pub fn normalize_preference(preference: &str) -> &'static str {
    let value = preference.trim().to_ascii_lowercase();
    if value.is_empty() || value == PREFERENCE_SYSTEM {
        PREFERENCE_SYSTEM
    } else if value == LANGUAGE_EN || value.starts_with("en-") {
        LANGUAGE_EN
    } else if value.starts_with("zh") {
        LANGUAGE_ZH_CN
    } else {
        LANGUAGE_EN
    }
}

/// Map an OS language tag to one of the bundled locales.
pub fn normalize_language_tag(tag: &str) -> &'static str {
    if tag.trim().to_ascii_lowercase().starts_with("zh") {
        LANGUAGE_ZH_CN
    } else {
        LANGUAGE_EN
    }
}

/// Resolve a preference to the concrete locale that will be used.
pub fn resolve(preference: &str) -> &'static str {
    match normalize_preference(preference) {
        LANGUAGE_EN => LANGUAGE_EN,
        LANGUAGE_ZH_CN => LANGUAGE_ZH_CN,
        _ => sys_locale::get_locale()
            .as_deref()
            .map(normalize_language_tag)
            .unwrap_or(LANGUAGE_EN),
    }
}

/// Apply a preference to the global `rust-i18n` locale and return the resolved tag.
pub fn apply(preference: &str) -> &'static str {
    let resolved = resolve(preference);
    rust_i18n::set_locale(resolved);
    resolved
}

/// Initialize the locale from the OS before the first window/tray is created.
pub fn init_system_locale() {
    let tag = sys_locale::get_locale().unwrap_or_default();
    rust_i18n::set_locale(normalize_language_tag(&tag));
}

/// The locale currently in effect (used by `get_bootstrap`).
pub fn current_locale() -> String {
    rust_i18n::locale().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_preferences() {
        assert_eq!(normalize_preference("system"), PREFERENCE_SYSTEM);
        assert_eq!(normalize_preference(""), PREFERENCE_SYSTEM);
        assert_eq!(normalize_preference("EN"), LANGUAGE_EN);
        assert_eq!(normalize_preference("en-US"), LANGUAGE_EN);
        assert_eq!(normalize_preference("zh"), LANGUAGE_ZH_CN);
        assert_eq!(normalize_preference("zh-cn"), LANGUAGE_ZH_CN);
        assert_eq!(normalize_preference("fr-FR"), LANGUAGE_EN);
    }

    #[test]
    fn normalizes_language_tags() {
        assert_eq!(normalize_language_tag("en-US"), LANGUAGE_EN);
        assert_eq!(normalize_language_tag("fr-FR"), LANGUAGE_EN);
        assert_eq!(normalize_language_tag("zh-CN"), LANGUAGE_ZH_CN);
        assert_eq!(normalize_language_tag("zh-Hans-CN"), LANGUAGE_ZH_CN);
        assert_eq!(normalize_language_tag("zh-TW"), LANGUAGE_ZH_CN);
        assert_eq!(normalize_language_tag(""), LANGUAGE_EN);
    }

    #[test]
    fn explicit_preferences_win_over_system_locale() {
        assert_eq!(resolve("en"), LANGUAGE_EN);
        assert_eq!(resolve("zh-CN"), LANGUAGE_ZH_CN);
    }

    #[test]
    fn translations_load_for_both_locales() {
        assert_eq!(t!("tray.show", locale = "en"), "Show main window");
        assert_eq!(t!("tray.show", locale = "zh-CN"), "显示主窗口");
        assert_eq!(
            t!("errors.not_found", locale = "zh-CN", what = "插件"),
            "未找到插件"
        );
        assert_eq!(
            t!("errors.not_found", locale = "en", what = "Plugin"),
            "Plugin not found"
        );
        assert_eq!(
            t!("store.refresh_throttled", locale = "zh-CN"),
            "插件商店刚刚刷新失败，请稍后重试"
        );
    }
}
