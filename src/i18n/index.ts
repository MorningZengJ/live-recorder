import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { defaultNS, resources, type AppResources } from "./resources";

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: typeof defaultNS;
    resources: AppResources;
    returnNull: false;
  }
}

export const SUPPORTED_LANGUAGES = ["en", "zh-CN"] as const;

export type SupportedLanguage = (typeof SUPPORTED_LANGUAGES)[number];
export type LanguagePreference = "system" | SupportedLanguage;

/**
 * Map any OS/browser language tag to one of the bundled locales.
 *
 * The app currently ships Simplified Chinese only, so every Chinese variant is
 * treated as `zh-CN`. Everything else falls back to English, the primary and
 * fallback language.
 */
export function normalizeLanguage(tag?: string | null): SupportedLanguage {
  if (!tag) return "en";
  return tag.trim().toLowerCase().startsWith("zh") ? "zh-CN" : "en";
}

/** Resolve a stored preference (`system` | `en` | `zh-CN`) to a bundled locale. */
export function resolveLanguagePreference(
  preference?: string | null,
  browserLocale?: string | null,
): SupportedLanguage {
  if (preference === "en" || preference === "zh-CN") return preference;
  if (!preference || preference === "system") {
    return normalizeLanguage(browserLocale ?? (typeof navigator !== "undefined" ? navigator.language : "en"));
  }
  // Unknown stored values fall back to English, the primary language.
  return "en";
}

function applyDocumentLanguage(language: string) {
  if (typeof document !== "undefined") {
    document.documentElement.lang = language;
  }
}

const initialLanguage = normalizeLanguage(
  typeof navigator !== "undefined" ? navigator.language : "en",
);

void i18n.use(initReactI18next).init({
  resources,
  lng: initialLanguage,
  fallbackLng: "en",
  supportedLngs: [...SUPPORTED_LANGUAGES],
  load: "currentOnly",
  defaultNS,
  interpolation: {
    // React already escapes rendered strings.
    escapeValue: false,
  },
  react: {
    useSuspense: false,
  },
});

applyDocumentLanguage(initialLanguage);
i18n.on("languageChanged", applyDocumentLanguage);

export default i18n;
