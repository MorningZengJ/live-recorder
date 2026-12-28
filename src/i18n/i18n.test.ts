import { describe, expect, it } from "vitest";
import { normalizeLanguage, resolveLanguagePreference } from "./index";

describe("normalizeLanguage", () => {
  it("maps every Chinese variant to Simplified Chinese", () => {
    expect(normalizeLanguage("zh")).toBe("zh-CN");
    expect(normalizeLanguage("zh-CN")).toBe("zh-CN");
    expect(normalizeLanguage("zh-Hans-CN")).toBe("zh-CN");
    expect(normalizeLanguage("zh-TW")).toBe("zh-CN");
  });

  it("falls back to English for any other language", () => {
    expect(normalizeLanguage("en")).toBe("en");
    expect(normalizeLanguage("en-US")).toBe("en");
    expect(normalizeLanguage("fr-FR")).toBe("en");
    expect(normalizeLanguage("ja")).toBe("en");
    expect(normalizeLanguage(undefined)).toBe("en");
    expect(normalizeLanguage("")).toBe("en");
  });
});

describe("resolveLanguagePreference", () => {
  it("honors explicit preferences over the browser locale", () => {
    expect(resolveLanguagePreference("en", "zh-CN")).toBe("en");
    expect(resolveLanguagePreference("zh-CN", "en-US")).toBe("zh-CN");
  });

  it("follows the browser locale for system preference", () => {
    expect(resolveLanguagePreference("system", "zh-Hans")).toBe("zh-CN");
    expect(resolveLanguagePreference("system", "fr-FR")).toBe("en");
    expect(resolveLanguagePreference(null, "zh-CN")).toBe("zh-CN");
  });

  it("falls back to English for an unknown stored preference", () => {
    expect(resolveLanguagePreference("fr-FR", "zh-CN")).toBe("en");
  });
});
