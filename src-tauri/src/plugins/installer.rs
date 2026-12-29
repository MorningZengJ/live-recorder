use crate::error::{AppError, AppResult};
use crate::plugins::manifest::{
    icon_to_data_url, validate_manifest_file, PluginManifest, MANIFEST_FILE, MAX_PACKAGE_BYTES,
    MAX_PACKAGE_FILES,
};
use crate::plugins::models::{PluginSource, StagedPluginInfo};
use crate::util;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const LINK_PREFIX: &str = "link:";
const SKIP_DIRS: &[&str] = &["node_modules", ".git", "target", ".svn", ".hg"];
const MAX_DEPTH: usize = 12;

/// Progress reported while staging (extracting / copying) a plugin package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageProgress {
    Extracting {
        done: usize,
        total: usize,
    },
    Copying {
        bytes_done: u64,
        bytes_total: u64,
        files_done: usize,
        files_total: usize,
    },
    Validating,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedMeta {
    /// Directory relative to the staging token directory containing the package root.
    package_root: String,
    source: PluginSource,
}

fn compute_diff(
    requested: &[String],
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> (Option<String>, Vec<String>, bool) {
    let new_permissions: Vec<String> = requested
        .iter()
        .filter(|p| !existing_approved.contains(p))
        .cloned()
        .collect();
    let needs_approval = !new_permissions.is_empty();
    (
        existing_version.map(|s| s.to_string()),
        new_permissions,
        needs_approval,
    )
}

fn build_info(
    staging_id: String,
    manifest: PluginManifest,
    root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> StagedPluginInfo {
    let network_permissions = manifest.normalized_permissions();
    let icon_data_url = manifest
        .icon
        .as_ref()
        .and_then(|rel| util::safe_join(root, rel))
        .and_then(|p| icon_to_data_url(&p));
    let (replaces_version, new_permissions, needs_approval) =
        compute_diff(&network_permissions, existing_version, existing_approved);
    StagedPluginInfo {
        staging_id,
        manifest,
        network_permissions,
        icon_data_url,
        source,
        replaces_version,
        new_permissions,
        needs_approval,
    }
}

fn find_package_root(extracted: &Path) -> AppResult<PathBuf> {
    if extracted.join(MANIFEST_FILE).is_file() {
        return Ok(extracted.to_path_buf());
    }
    let mut dirs = Vec::new();
    for entry in fs::read_dir(extracted)?.flatten() {
        if entry.path().is_dir() {
            dirs.push(entry.path());
        }
    }
    if dirs.len() == 1 && dirs[0].join(MANIFEST_FILE).is_file() {
        return Ok(dirs[0].clone());
    }
    Err(AppError::new(
        "PLUGIN_MANIFEST",
        t!(
            "plugins.installer.zip_missing_manifest",
            file = MANIFEST_FILE
        )
        .to_string(),
    ))
}

fn write_staged_meta(
    staging_dir: &Path,
    package_root: &Path,
    source: PluginSource,
) -> AppResult<()> {
    let rel = package_root
        .strip_prefix(staging_dir)
        .map_err(|_| AppError::internal(t!("plugins.installer.invalid_staging_path").to_string()))?
        .to_string_lossy()
        .replace('\\', "/");
    let meta = StagedMeta {
        package_root: rel,
        source,
    };
    util::write_json(&staging_dir.join("meta.json"), &meta)
}

fn new_staging_dir(staging_root: &Path) -> AppResult<(String, PathBuf)> {
    fs::create_dir_all(staging_root)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = staging_root.join(&id);
    fs::create_dir_all(dir.join("package"))?;
    Ok((id, dir))
}

fn safe_zip_entry_path(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in normalized.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." {
            return None;
        }
        out.push(comp);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Extract an untrusted zip into `dest` with size, file-count, traversal and symlink protections.
fn extract_zip_safely(
    zip_path: &Path,
    dest: &Path,
    on_progress: &mut dyn FnMut(StageProgress),
) -> AppResult<()> {
    let file = File::open(zip_path).map_err(|e| {
        AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.open_zip_failed", error = e).to_string(),
        )
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.invalid_zip", error = e).to_string(),
        )
    })?;
    if archive.len() > MAX_PACKAGE_FILES * 2 {
        return Err(AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.zip_too_many_entries").to_string(),
        ));
    }
    fs::create_dir_all(dest)?;
    let total_entries = archive.len();
    let mut throttle = util::EmitThrottle::new(std::time::Duration::from_millis(120));
    let mut total_written: u64 = 0;
    for i in 0..total_entries {
        let mut entry = archive.by_index(i).map_err(|e| {
            AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.read_zip_entry_failed", error = e).to_string(),
            )
        })?;
        let raw_name = entry.name().to_string();
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(AppError::new(
                    "PLUGIN_INSTALL",
                    t!("plugins.installer.zip_symlink").to_string(),
                ));
            }
        }
        let Some(rel) = safe_zip_entry_path(&raw_name) else {
            return Err(AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.zip_unsafe_path", path = raw_name).to_string(),
            ));
        };
        let out_path = dest.join(rel);
        if entry.is_dir() || raw_name.ends_with('/') {
            fs::create_dir_all(&out_path)?;
            if throttle.ready(i + 1 == total_entries) {
                on_progress(StageProgress::Extracting {
                    done: i + 1,
                    total: total_entries,
                });
            }
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let declared = entry.size();
        if total_written.saturating_add(declared) > MAX_PACKAGE_BYTES {
            return Err(AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.zip_extracted_too_large").to_string(),
            ));
        }
        let mut out = File::create(&out_path)?;
        let mut limited = (&mut entry).take(MAX_PACKAGE_BYTES - total_written + 1);
        let written = std::io::copy(&mut limited, &mut out).map_err(|e| {
            AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.extract_failed", error = e).to_string(),
            )
        })?;
        total_written += written;
        if total_written > MAX_PACKAGE_BYTES {
            return Err(AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.zip_extracted_too_large").to_string(),
            ));
        }
        out.flush().ok();
        if throttle.ready(i + 1 == total_entries) {
            on_progress(StageProgress::Extracting {
                done: i + 1,
                total: total_entries,
            });
        }
    }
    Ok(())
}

struct CopyTracker<'a> {
    files_done: usize,
    files_total: usize,
    bytes_done: u64,
    bytes_total: u64,
    throttle: util::EmitThrottle,
    on_progress: &'a mut dyn FnMut(StageProgress),
}

impl CopyTracker<'_> {
    fn new(on_progress: &mut dyn FnMut(StageProgress)) -> CopyTracker<'_> {
        CopyTracker {
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            throttle: util::EmitThrottle::new(std::time::Duration::from_millis(120)),
            on_progress,
        }
    }

    fn report(&mut self, force: bool) {
        if self.throttle.ready(force) {
            (self.on_progress)(StageProgress::Copying {
                bytes_done: self.bytes_done,
                bytes_total: self.bytes_total,
                files_done: self.files_done,
                files_total: self.files_total,
            });
        }
    }
}

/// Best-effort pre-scan of a folder that `copy_dir_safely` will copy, so copy progress can be
/// reported as a fraction. Mirrors the skip rules of `copy_dir_safely`.
fn measure_dir(src: &Path, depth: usize, files: &mut usize, bytes: &mut u64) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            measure_dir(&path, depth + 1, files, bytes);
        } else if meta.is_file() {
            *files += 1;
            *bytes = bytes.saturating_add(meta.len());
        }
    }
}

fn copy_dir_safely(
    src: &Path,
    dest: &Path,
    depth: usize,
    counter: &mut usize,
    total: &mut u64,
    tracker: &mut CopyTracker,
) -> AppResult<()> {
    if depth > MAX_DEPTH {
        return Err(AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.dir_too_deep").to_string(),
        ));
    }
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(AppError::new(
                "PLUGIN_INSTALL",
                t!("plugins.installer.dir_symlink", name = name).to_string(),
            ));
        }
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            copy_dir_safely(&path, &dest.join(&name), depth + 1, counter, total, tracker)?;
        } else if meta.is_file() {
            *counter += 1;
            if *counter > MAX_PACKAGE_FILES {
                return Err(AppError::new(
                    "PLUGIN_INSTALL",
                    t!("plugins.installer.dir_too_many_files").to_string(),
                ));
            }
            let len = meta.len();
            *total = total.saturating_add(len);
            if *total > MAX_PACKAGE_BYTES {
                return Err(AppError::new(
                    "PLUGIN_INSTALL",
                    t!("plugins.installer.dir_too_large").to_string(),
                ));
            }
            fs::copy(&path, dest.join(&name))?;
            tracker.files_done += 1;
            tracker.bytes_done = tracker.bytes_done.saturating_add(len);
            tracker.report(false);
        }
    }
    Ok(())
}

/// Validate an extracted package directory and stage it for later activation.
pub fn stage_extracted_dir(
    staging_root: &Path,
    extracted: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> AppResult<StagedPluginInfo> {
    let package_root = find_package_root(extracted)?;
    let manifest = validate_manifest_file(&package_root)?;
    let (id, dir) = new_staging_dir(staging_root)?;
    // Move/copy the package root under the token directory so every staged path is self-contained.
    let staged_package = dir.join("package");
    if package_root != staged_package && fs::rename(&package_root, &staged_package).is_err() {
        let mut counter = 0;
        let mut total = 0;
        let mut noop = |_: StageProgress| {};
        let mut tracker = CopyTracker::new(&mut noop);
        copy_dir_safely(
            &package_root,
            &staged_package,
            0,
            &mut counter,
            &mut total,
            &mut tracker,
        )?;
    }
    write_staged_meta(&dir, &staged_package, source.clone())?;
    let root = read_staged_package_root(staging_root, &id)?;
    Ok(build_info(
        id,
        manifest,
        &root,
        source,
        existing_version,
        existing_approved,
    ))
}

pub fn stage_zip(
    zip_path: &Path,
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> AppResult<StagedPluginInfo> {
    stage_zip_with_progress(
        zip_path,
        staging_root,
        source,
        existing_version,
        existing_approved,
        &mut |_| {},
    )
}

pub fn stage_zip_with_progress(
    zip_path: &Path,
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
    on_progress: &mut dyn FnMut(StageProgress),
) -> AppResult<StagedPluginInfo> {
    if !zip_path.is_file() {
        return Err(AppError::invalid_input(
            t!("plugins.installer.zip_not_found").to_string(),
        ));
    }
    let meta = fs::metadata(zip_path)?;
    if meta.len() > MAX_PACKAGE_BYTES * 2 {
        return Err(AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.zip_too_large").to_string(),
        ));
    }
    let (id, dir) = new_staging_dir(staging_root)?;
    let package = dir.join("package");
    if let Err(err) = extract_zip_safely(zip_path, &package, on_progress) {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    let package_root = match find_package_root(&package) {
        Ok(r) => r,
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(err);
        }
    };
    on_progress(StageProgress::Validating);
    let manifest = match validate_manifest_file(&package_root) {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(err);
        }
    };
    write_staged_meta(&dir, &package_root, source.clone())?;
    Ok(build_info(
        id,
        manifest,
        &package_root,
        source,
        existing_version,
        existing_approved,
    ))
}

/// Stage a zip that was downloaded into memory by the store installer.
pub fn stage_zip_bytes(
    bytes: &[u8],
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> AppResult<StagedPluginInfo> {
    stage_zip_bytes_with_progress(
        bytes,
        staging_root,
        source,
        existing_version,
        existing_approved,
        &mut |_| {},
    )
}

pub fn stage_zip_bytes_with_progress(
    bytes: &[u8],
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
    on_progress: &mut dyn FnMut(StageProgress),
) -> AppResult<StagedPluginInfo> {
    if bytes.len() as u64 > MAX_PACKAGE_BYTES * 2 {
        return Err(AppError::new(
            "PLUGIN_INSTALL",
            t!("plugins.installer.zip_too_large").to_string(),
        ));
    }
    fs::create_dir_all(staging_root)?;
    let tmp = staging_root.join(format!("download-{}.zip", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes)?;
    let result = stage_zip_with_progress(
        &tmp,
        staging_root,
        source,
        existing_version,
        existing_approved,
        on_progress,
    );
    let _ = fs::remove_file(&tmp);
    result
}

/// Copy a local folder into staging (skipping heavy dev folders).
pub fn stage_folder(
    folder: &Path,
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> AppResult<StagedPluginInfo> {
    stage_folder_with_progress(
        folder,
        staging_root,
        source,
        existing_version,
        existing_approved,
        &mut |_| {},
    )
}

pub fn stage_folder_with_progress(
    folder: &Path,
    staging_root: &Path,
    source: PluginSource,
    existing_version: Option<&str>,
    existing_approved: &[String],
    on_progress: &mut dyn FnMut(StageProgress),
) -> AppResult<StagedPluginInfo> {
    if !folder.is_dir() {
        return Err(AppError::invalid_input(
            t!("plugins.installer.folder_not_found").to_string(),
        ));
    }
    let (id, dir) = new_staging_dir(staging_root)?;
    let package = dir.join("package");
    let mut files_total = 0usize;
    let mut bytes_total = 0u64;
    measure_dir(folder, 0, &mut files_total, &mut bytes_total);
    let mut counter = 0;
    let mut total = 0;
    let copy_result = {
        let mut tracker = CopyTracker::new(&mut *on_progress);
        tracker.files_total = files_total;
        tracker.bytes_total = bytes_total;
        let result = copy_dir_safely(folder, &package, 0, &mut counter, &mut total, &mut tracker);
        if result.is_ok() {
            tracker.report(true);
        }
        result
    };
    if let Err(err) = copy_result {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    let package_root = match find_package_root(&package) {
        Ok(r) => r,
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(err);
        }
    };
    on_progress(StageProgress::Validating);
    let manifest = match validate_manifest_file(&package_root) {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&dir);
            return Err(err);
        }
    };
    write_staged_meta(&dir, &package_root, source.clone())?;
    Ok(build_info(
        id,
        manifest,
        &package_root,
        source,
        existing_version,
        existing_approved,
    ))
}

/// Inspect a developer folder without copying. The staging id carries the canonical path.
pub fn inspect_linked_folder(
    folder: &Path,
    existing_version: Option<&str>,
    existing_approved: &[String],
) -> AppResult<StagedPluginInfo> {
    if !folder.is_dir() {
        return Err(AppError::invalid_input(
            t!("plugins.installer.folder_not_found").to_string(),
        ));
    }
    let canonical = fs::canonicalize(folder).map_err(|e| {
        AppError::invalid_input(t!("plugins.installer.read_folder_failed", error = e).to_string())
    })?;
    let manifest = validate_manifest_file(&canonical)?;
    let source = PluginSource::linked(&canonical.to_string_lossy());
    Ok(build_info(
        format!("{LINK_PREFIX}{}", canonical.to_string_lossy()),
        manifest,
        &canonical,
        source,
        existing_version,
        existing_approved,
    ))
}

pub fn is_link_token(token: &str) -> bool {
    token.starts_with(LINK_PREFIX)
}

pub fn linked_path_from_token(token: &str) -> Option<PathBuf> {
    token.strip_prefix(LINK_PREFIX).map(PathBuf::from)
}

fn read_staged_meta(staging_root: &Path, id: &str) -> AppResult<(PathBuf, StagedMeta)> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::invalid_input(
            t!("plugins.installer.invalid_staging_id").to_string(),
        ));
    }
    let dir = staging_root.join(id);
    let meta: StagedMeta = util::read_json(&dir.join("meta.json")).ok_or_else(|| {
        AppError::new(
            "STAGING_EXPIRED",
            t!("plugins.installer.staging_expired").to_string(),
        )
    })?;
    let root = util::safe_join(&dir, &meta.package_root).ok_or_else(|| {
        AppError::internal(t!("plugins.installer.invalid_staging_dir").to_string())
    })?;
    if !root.is_dir() {
        return Err(AppError::new(
            "STAGING_EXPIRED",
            t!("plugins.installer.staging_dir_cleaned").to_string(),
        ));
    }
    Ok((root, meta))
}

fn read_staged_package_root(staging_root: &Path, id: &str) -> AppResult<PathBuf> {
    read_staged_meta(staging_root, id).map(|(root, _)| root)
}

/// Read the package root and original source of a staged token.
pub fn staged_package(staging_root: &Path, id: &str) -> AppResult<(PathBuf, PluginSource)> {
    let (root, meta) = read_staged_meta(staging_root, id)?;
    Ok((root, meta.source))
}

pub fn discard_staged(staging_root: &Path, id: &str) {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        let _ = fs::remove_dir_all(staging_root.join(id));
    }
}

/// Clean stale staging dirs older than one day (best-effort).
pub fn cleanup_stale_staging(staging_root: &Path) {
    let Ok(entries) = fs::read_dir(staging_root) else {
        return;
    };
    let day = std::time::Duration::from_secs(24 * 3600);
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified.elapsed().unwrap_or_default() > day {
                    let _ = if path.is_dir() {
                        fs::remove_dir_all(&path)
                    } else {
                        fs::remove_file(&path)
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn manifest_bytes(id: &str) -> Vec<u8> {
        format!(
            r#"{{"schemaVersion":1,"id":"{id}","name":"Test","version":"1.0.0","apiVersion":1,"entry":"dist/index.js","match":["https://example.com/*"],"permissions":{{"network":["api.example.com"]}}}}"#
        )
        .into_bytes()
    }

    #[test]
    fn stages_flat_and_nested_zips() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = tmp.path().join("staging");
        let zip_path = tmp.path().join("flat.zip");
        write_zip(
            &zip_path,
            &[
                (MANIFEST_FILE, &manifest_bytes("com.example.flat")),
                ("dist/index.js", b"export default {};"),
            ],
        );
        let info = stage_zip(
            &zip_path,
            &staging,
            PluginSource::local("flat.zip"),
            None,
            &[],
        )
        .unwrap();
        assert_eq!(info.manifest.id, "com.example.flat");
        assert!(info.needs_approval);
        assert_eq!(info.new_permissions, vec!["api.example.com".to_string()]);
        assert!(staged_package(&staging, &info.staging_id)
            .unwrap()
            .0
            .join("dist/index.js")
            .is_file());

        let nested = tmp.path().join("nested.zip");
        write_zip(
            &nested,
            &[
                (
                    "my-plugin/live-recorder-plugin.json",
                    &manifest_bytes("com.example.nested"),
                ),
                ("my-plugin/dist/index.js", b"export default {};"),
            ],
        );
        let info2 = stage_zip(
            &nested,
            &staging,
            PluginSource::local("nested.zip"),
            Some("0.9.0"),
            &[],
        )
        .unwrap();
        assert_eq!(info2.manifest.id, "com.example.nested");
        assert_eq!(info2.replaces_version.as_deref(), Some("0.9.0"));
    }

    #[test]
    fn rejects_zip_traversal_and_missing_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let staging = tmp.path().join("staging");
        let bad = tmp.path().join("bad.zip");
        write_zip(
            &bad,
            &[
                ("../evil.txt", b"x"),
                (MANIFEST_FILE, &manifest_bytes("com.example.bad")),
            ],
        );
        let err = stage_zip(&bad, &staging, PluginSource::local("bad.zip"), None, &[]).unwrap_err();
        assert_eq!(err.code, "PLUGIN_INSTALL");
        assert!(
            fs::read_dir(&staging).unwrap().next().is_none(),
            "failed staging must be cleaned"
        );
    }

    #[test]
    fn permission_diff_only_reports_new_domains() {
        let (_, new_perms, needed) = compute_diff(
            &["api.example.com".into(), "*.cdn.example.com".into()],
            Some("1.0.0"),
            &["api.example.com".into()],
        );
        assert_eq!(new_perms, vec!["*.cdn.example.com".to_string()]);
        assert!(needed);
    }

    #[test]
    fn folder_staging_skips_node_modules() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("dist")).unwrap();
        fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
        fs::write(
            src.join(MANIFEST_FILE),
            manifest_bytes("com.example.folder"),
        )
        .unwrap();
        fs::write(src.join("dist/index.js"), b"export default {};").unwrap();
        fs::write(src.join("node_modules/pkg/index.js"), b"junk").unwrap();
        let info = stage_folder(
            &src,
            &tmp.path().join("staging"),
            PluginSource::local("src"),
            None,
            &[],
        )
        .unwrap();
        let (root, _) = staged_package(&tmp.path().join("staging"), &info.staging_id).unwrap();
        assert!(!root.join("node_modules").exists());
        assert!(root.join("dist/index.js").exists());
    }

    #[test]
    fn folder_staging_reports_copy_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("dist")).unwrap();
        fs::write(src.join(MANIFEST_FILE), manifest_bytes("com.example.progress")).unwrap();
        fs::write(src.join("dist/index.js"), b"export default {};").unwrap();
        let mut events = Vec::new();
        stage_folder_with_progress(
            &src,
            &tmp.path().join("staging"),
            PluginSource::local("src"),
            None,
            &[],
            &mut |progress| events.push(progress),
        )
        .unwrap();
        assert!(
            events.iter().any(|event| matches!(
                event,
                StageProgress::Copying {
                    files_done,
                    files_total,
                    bytes_done,
                    bytes_total,
                } if *files_done == *files_total && *files_total == 2 && bytes_done == bytes_total && *bytes_total > 0
            )),
            "expected a completed copy progress sample, got {events:?}"
        );
        assert_eq!(events.last(), Some(&StageProgress::Validating));
    }

    #[test]
    fn zip_staging_reports_extracting_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let zip_path = tmp.path().join("plugin.zip");
        write_zip(
            &zip_path,
            &[
                (MANIFEST_FILE, &manifest_bytes("com.example.zipprogress")),
                ("dist/index.js", b"export default {};"),
            ],
        );
        let mut events = Vec::new();
        stage_zip_with_progress(
            &zip_path,
            &tmp.path().join("staging"),
            PluginSource::local("plugin.zip"),
            None,
            &[],
            &mut |progress| events.push(progress),
        )
        .unwrap();
        assert!(
            events.iter().any(|event| matches!(
                event,
                StageProgress::Extracting { done, total } if done == total && *total == 2
            )),
            "expected extracting progress to reach the entry count, got {events:?}"
        );
        assert_eq!(events.last(), Some(&StageProgress::Validating));
    }
}
