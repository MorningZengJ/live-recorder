// GitHub release asset naming helpers.
//
// GitHub normalizes spaces in release asset file names to periods when assets
// are uploaded. Keep this behavior in one place so the release script can rename
// local artifacts before upload and generate `latest.json` URLs that match the
// asset names GitHub actually stores (a mismatch makes the in-app updater fail
// with a 404 on download).

/**
 * Return the GitHub release asset name for a local artifact path.
 * GitHub replaces whitespace runs with periods, e.g.
 * `Live Recorder_0.3.0_x64-setup.exe` -> `Live.Recorder_0.3.0_x64-setup.exe`.
 */
export function githubAssetName(name) {
  return String(name).replace(/\s+/g, ".");
}

/** Build the download URL for a release asset, matching the name GitHub stores. */
export function buildUpdaterDownloadUrl(repo, tag, assetName) {
  return `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(githubAssetName(assetName))}`;
}
