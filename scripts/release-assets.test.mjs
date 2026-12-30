import { describe, expect, it } from "vitest";
import { buildUpdaterDownloadUrl, githubAssetName } from "./release-assets.mjs";

describe("githubAssetName", () => {
  it("replaces whitespace runs with periods like GitHub release assets", () => {
    expect(githubAssetName("Live Recorder_0.3.0_x64-setup.exe")).toBe(
      "Live.Recorder_0.3.0_x64-setup.exe",
    );
  });

  it("leaves names without whitespace unchanged", () => {
    expect(githubAssetName("Live.Recorder_0.3.0_x64-setup.exe")).toBe(
      "Live.Recorder_0.3.0_x64-setup.exe",
    );
  });
});

describe("buildUpdaterDownloadUrl", () => {
  it("encodes the normalized asset name instead of the local filename", () => {
    const url = buildUpdaterDownloadUrl(
      "MorningZengJ/live-recorder",
      "v0.3.0",
      "Live Recorder_0.3.0_x64-setup.exe",
    );
    expect(url).toBe(
      "https://github.com/MorningZengJ/live-recorder/releases/download/v0.3.0/Live.Recorder_0.3.0_x64-setup.exe",
    );
    expect(url).not.toContain("%20");
  });
});
