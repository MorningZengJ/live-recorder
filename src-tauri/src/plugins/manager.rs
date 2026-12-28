use crate::config::AppPaths;
use crate::error::{AppError, AppResult};
use crate::plugins::installer;
use crate::plugins::manifest::{
    normalize_host_pattern, validate_manifest_file, validate_stream_url, PluginManifest,
};
use crate::plugins::models::{
    LoadedPlugin, LoadedPluginView, PluginIssue, PluginRegistration, PluginRegistryFile,
    PluginReloadResult, PluginSnapshot, PluginSource, ResolvedStream, StagedPluginInfo,
    StreamQuality,
};
use crate::plugins::runtime::{self, PluginRuntimeError};
use crate::util;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::{Mutex, RwLock};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Weak};
use std::time::Duration;

type ChangeCallback = Arc<dyn Fn() + Send + Sync>;

pub struct ResolveOutcome {
    pub plugin: Arc<LoadedPlugin>,
    pub stream: ResolvedStream,
}

/// Metadata returned even when the channel is not currently recordable (not live / private show).
#[derive(Clone, Debug)]
pub struct ResolvedProfile {
    pub plugin_id: String,
    pub plugin_name: String,
    pub approved_network: Vec<String>,
    pub title: String,
    pub author: Option<String>,
    pub avatar_url: Option<String>,
    pub is_live: bool,
    pub message: Option<String>,
}

enum LoadFailure {
    Pending(Vec<String>),
    Error(AppError),
}

struct LoadedParts {
    manifest: PluginManifest,
    source_code: String,
    icon_data_url: Option<String>,
    content_hash: String,
    requested_network: Vec<String>,
}

pub struct PluginManager {
    paths: AppPaths,
    snapshot: RwLock<Arc<PluginSnapshot>>,
    registry: Mutex<PluginRegistryFile>,
    generation: AtomicU64,
    watcher: Mutex<Option<RecommendedWatcher>>,
    on_change: RwLock<Option<ChangeCallback>>,
}

impl PluginManager {
    pub fn new(paths: AppPaths, enable_watcher: bool) -> AppResult<Arc<Self>> {
        fs::create_dir_all(&paths.plugins_dir)?;
        fs::create_dir_all(&paths.staging_dir)?;
        installer::cleanup_stale_staging(&paths.staging_dir);
        let mut registry: PluginRegistryFile =
            util::read_json(&paths.plugins_registry_path).unwrap_or_default();
        registry.plugins.sort_by_key(|p| p.order);
        let manager = Arc::new(Self {
            paths,
            snapshot: RwLock::new(Arc::new(PluginSnapshot {
                plugins: Vec::new(),
                issues: HashMap::new(),
            })),
            registry: Mutex::new(registry),
            generation: AtomicU64::new(1),
            watcher: Mutex::new(None),
            on_change: RwLock::new(None),
        });
        manager.reload_all_from_disk();
        // Fill in missing order values for registrations added by hand.
        manager.normalize_orders_in_registry();
        if enable_watcher {
            let _ = manager.start_watcher();
        }
        Ok(manager)
    }

    pub fn set_on_change(&self, callback: ChangeCallback) {
        *self.on_change.write() = Some(callback);
    }

    fn emit_changed(&self) {
        if let Some(cb) = self.on_change.read().clone() {
            cb();
        }
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn normalize_orders_in_registry(&self) {
        let mut reg = self.registry.lock();
        let mut changed = false;
        let count = reg.plugins.len();
        let mut next = reg
            .plugins
            .iter()
            .map(|p| p.order)
            .max()
            .map(|m| m + 1)
            .unwrap_or(0);
        for p in reg.plugins.iter_mut() {
            if p.order == 0 && count > 1 {
                p.order = next;
                next += 1;
                changed = true;
            }
        }
        drop(reg);
        if changed {
            let _ = self.save_registry();
        }
    }

    fn save_registry(&self) -> AppResult<()> {
        let reg = self.registry.lock().clone();
        util::write_json(&self.paths.plugins_registry_path, &reg)
    }

    fn registration(&self, id: &str) -> Option<PluginRegistration> {
        self.registry
            .lock()
            .plugins
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    // ---------------------------------------------------------------------
    // Watcher / hot reload
    // ---------------------------------------------------------------------

    pub fn start_watcher(self: &Arc<Self>) -> AppResult<()> {
        let (tx, rx) = mpsc::channel::<()>();
        let mut watcher =
            notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
                if let Ok(event) = res {
                    if matches!(
                        event.kind,
                        EventKind::Modify(_)
                            | EventKind::Create(_)
                            | EventKind::Remove(_)
                            | EventKind::Any
                    ) {
                        let _ = tx.send(());
                    }
                }
            })
            .map_err(|e| AppError::internal(format!("无法创建插件目录监听器: {e}")))?;
        watcher
            .watch(&self.paths.plugins_dir, RecursiveMode::Recursive)
            .map_err(|e| AppError::internal(format!("无法监听插件目录: {e}")))?;
        let linked_paths: Vec<String> = self
            .registry
            .lock()
            .plugins
            .iter()
            .filter_map(|p| p.linked_path.clone())
            .collect();
        for path in linked_paths {
            let _ = watcher.watch(Path::new(&path), RecursiveMode::Recursive);
        }
        *self.watcher.lock() = Some(watcher);
        let weak: Weak<PluginManager> = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("plugin-watcher".into())
            .spawn(move || loop {
                if rx.recv().is_err() {
                    break;
                }
                // Debounce bursts of filesystem events.
                while rx.recv_timeout(Duration::from_millis(350)).is_ok() {}
                if let Some(manager) = weak.upgrade() {
                    let changed = manager.reload_all_from_disk();
                    if changed {
                        manager.emit_changed();
                    }
                } else {
                    break;
                }
            })
            .ok();
        Ok(())
    }

    /// Drop the old watcher (closing its channel) and watch current paths again.
    pub fn restart_watcher(self: &Arc<Self>) {
        *self.watcher.lock() = None;
        let _ = self.start_watcher();
    }

    /// Reload every registered plugin from disk. Used on startup and by the watcher.
    /// Returns true when any snapshot changed (loaded version, enabled state, issue).
    pub fn reload_all_from_disk(&self) -> bool {
        let regs = {
            let mut reg = self.registry.lock();
            reg.plugins.sort_by_key(|p| p.order);
            reg.plugins.clone()
        };
        let mut any_changed = false;
        let mut version_updates: Vec<(String, String)> = Vec::new();
        for reg in regs {
            let approved = reg.approved_network.clone();
            let ((outcome, _changed), new_version) = self.reload_inner(&reg, approved);
            any_changed |= outcome.changed;
            if let Some(v) = new_version {
                version_updates.push((reg.id.clone(), v));
            }
        }
        if !version_updates.is_empty() {
            {
                let mut reg = self.registry.lock();
                for (id, version) in &version_updates {
                    if let Some(r) = reg.plugins.iter_mut().find(|p| &p.id == id) {
                        r.installed_version = version.clone();
                    }
                }
            }
            let _ = self.save_registry();
        }
        any_changed
    }

    /// Manual reload command. `approved_network` lets the user approve newly requested domains;
    /// the passed list is merged with the domains that were already approved.
    pub fn reload_plugin(
        &self,
        id: &str,
        approved_network: Option<Vec<String>>,
    ) -> AppResult<PluginReloadResult> {
        let Some(mut reg) = self.registration(id) else {
            return Err(AppError::not_found("插件"));
        };
        if let Some(approved) = approved_network {
            let mut merged = reg.approved_network.clone();
            merged.extend(approved);
            reg.approved_network = normalize_permission_list(&merged);
            {
                let mut store = self.registry.lock();
                if let Some(r) = store.plugins.iter_mut().find(|p| p.id == id) {
                    r.approved_network = reg.approved_network.clone();
                }
            }
            self.save_registry()?;
        }
        let approved = reg.approved_network.clone();
        let ((outcome, _changed), new_version) = self.reload_inner(&reg, approved);
        if let Some(version) = new_version {
            let mut store = self.registry.lock();
            if let Some(r) = store.plugins.iter_mut().find(|p| p.id == id) {
                r.installed_version = version;
            }
            drop(store);
            let _ = self.save_registry();
        }
        if outcome.changed {
            self.emit_changed();
        }
        Ok(outcome)
    }

    fn package_dir_for(&self, reg: &PluginRegistration) -> Result<PathBuf, AppError> {
        if let Some(linked) = &reg.linked_path {
            let path = PathBuf::from(linked);
            if !path.is_dir() {
                return Err(AppError::new(
                    "PLUGIN_MISSING",
                    format!("链接的插件目录不存在: {}", path.display()),
                ));
            }
            return Ok(path);
        }
        if let Some(install_dir) = &reg.install_dir {
            let path = self.paths.plugins_dir.join(&reg.id).join(install_dir);
            if !path.is_dir() {
                return Err(AppError::new(
                    "PLUGIN_MISSING",
                    format!("插件文件缺失（{}），请重新安装", path.display()),
                ));
            }
            return Ok(path);
        }
        Err(AppError::new("PLUGIN_MISSING", "插件没有可用的安装目录"))
    }

    fn read_parts_from(&self, root: &Path) -> Result<LoadedParts, LoadFailure> {
        let manifest = validate_manifest_file(root).map_err(LoadFailure::Error)?;
        let requested_network = manifest.normalized_permissions();
        let entry_path = util::safe_join(root, &manifest.entry).ok_or_else(|| {
            LoadFailure::Error(AppError::new("PLUGIN_MANIFEST", "插件入口路径无效"))
        })?;
        let source_code = fs::read_to_string(&entry_path).map_err(|e| {
            LoadFailure::Error(AppError::new(
                "PLUGIN_LOAD",
                format!("无法读取插件入口: {e}"),
            ))
        })?;
        let icon_data_url = manifest
            .icon
            .as_ref()
            .and_then(|rel| util::safe_join(root, rel))
            .and_then(|p| crate::plugins::manifest::icon_to_data_url(&p));
        let mut hasher = Sha256::new();
        hasher.update(serde_json::to_vec(&manifest).unwrap_or_default());
        hasher.update(source_code.as_bytes());
        if let Some(icon) = &icon_data_url {
            hasher.update(icon.as_bytes());
        }
        let content_hash = hex::encode(hasher.finalize());
        Ok(LoadedParts {
            manifest,
            source_code,
            icon_data_url,
            content_hash,
            requested_network,
        })
    }

    fn make_candidate(
        parts: LoadedParts,
        base_dir: PathBuf,
        approved_network: Vec<String>,
        generation: u64,
        enabled: bool,
        order: u32,
        source: PluginSource,
    ) -> LoadedPlugin {
        LoadedPlugin {
            manifest: parts.manifest,
            approved_network,
            source_code: parts.source_code,
            base_dir,
            icon_data_url: parts.icon_data_url,
            generation,
            content_hash: parts.content_hash,
            enabled,
            order,
            source,
        }
    }

    /// Core reload: read from disk, enforce permissions, smoke-load, then atomically swap.
    /// Returns the result and, when the manifest version changed, the new version string.
    fn reload_inner(
        &self,
        reg: &PluginRegistration,
        approved: Vec<String>,
    ) -> ((PluginReloadResult, bool), Option<String>) {
        let id = reg.id.clone();
        let current = self.snapshot.read();
        let existing = current
            .plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .cloned();
        let previous_issue = current.issues.get(&id).cloned();
        drop(current);
        let approved_norm = normalize_permission_list(&approved);

        let fail = |failure: LoadFailure,
                    existing: Option<Arc<LoadedPlugin>>,
                    previous_issue: Option<PluginIssue>|
         -> (PluginReloadResult, bool, Option<String>) {
            let issue = match failure {
                LoadFailure::Pending(pending) => PluginIssue {
                    kind: "pending_permissions".into(),
                    message: format!(
                        "插件请求新的网络权限，确认后才会生效：{}",
                        pending.join("、")
                    ),
                    details: None,
                    pending_network: pending,
                    at: util::now_iso(),
                },
                LoadFailure::Error(err) => PluginIssue {
                    kind: "error".into(),
                    message: err.message.clone(),
                    details: err.details.clone(),
                    pending_network: Vec::new(),
                    at: util::now_iso(),
                },
            };
            let changed = match &previous_issue {
                Some(prev) => !issue_equivalent(prev, &issue),
                None => true,
            };
            let mut snap = self.snapshot.read().as_ref().clone();
            // Keep a previously loaded generation in place; only record the issue.
            snap.issues.insert(id.clone(), issue.clone());
            *self.snapshot.write() = Arc::new(snap);
            (
                PluginReloadResult {
                    id: id.clone(),
                    reloaded: false,
                    generation: existing.as_ref().map(|p| p.generation),
                    version: existing.as_ref().map(|p| p.manifest.version.clone()),
                    changed,
                    issue: Some(issue),
                },
                changed,
                None,
            )
        };

        let base_dir = match self.package_dir_for(reg) {
            Ok(d) => d,
            Err(err) => {
                let (res, changed, v) = fail(LoadFailure::Error(err), existing, previous_issue);
                return ((res, changed), v);
            }
        };
        let parts = match self.read_parts_from(&base_dir) {
            Ok(p) => p,
            Err(f) => {
                let (res, changed, v) = fail(f, existing, previous_issue);
                return ((res, changed), v);
            }
        };
        let missing: Vec<String> = parts
            .requested_network
            .iter()
            .filter(|p| !approved_norm.contains(*p))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let (res, changed, v) = fail(LoadFailure::Pending(missing), existing, previous_issue);
            return ((res, changed), v);
        }
        // Don't carry permissions removed by the new version into the loaded runtime; the
        // approved registry list may be broader than what this version actually requests.
        let effective_approved: Vec<String> = parts
            .requested_network
            .iter()
            .filter(|p| approved_norm.contains(*p))
            .cloned()
            .collect();
        let source = if reg.linked_path.is_some() {
            PluginSource::linked(&base_dir.to_string_lossy())
        } else {
            reg.source.clone()
        };
        let candidate = Self::make_candidate(
            parts,
            base_dir.clone(),
            effective_approved,
            self.generation.load(Ordering::SeqCst),
            reg.enabled,
            reg.order,
            source,
        );
        if let Err(e) = runtime::smoke_load(&candidate) {
            let (res, changed, v) = fail(
                LoadFailure::Error(runtime_to_app_error(e)),
                existing,
                previous_issue,
            );
            return ((res, changed), v);
        }
        let new_version = candidate.manifest.version.clone();
        let version_changed = existing
            .as_ref()
            .map(|p| p.manifest.version != candidate.manifest.version)
            .unwrap_or(true);
        let changed = match &existing {
            None => true,
            Some(old) => {
                old.content_hash != candidate.content_hash
                    || old.approved_network != candidate.approved_network
                    || old.enabled != candidate.enabled
                    || old.order != candidate.order
                    || previous_issue.is_some()
            }
        };
        if !changed {
            let old = existing.expect("changed is false only when an existing plugin is loaded");
            let res = PluginReloadResult {
                id,
                reloaded: false,
                generation: Some(old.generation),
                version: Some(old.manifest.version.clone()),
                changed: false,
                issue: None,
            };
            return ((res, false), None);
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let mut loaded = candidate;
        loaded.generation = generation;
        let mut snap = self.snapshot.read().as_ref().clone();
        snap.plugins.retain(|p| p.manifest.id != id);
        snap.plugins.push(Arc::new(loaded.clone()));
        snap.plugins.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.manifest.id.cmp(&b.manifest.id))
        });
        snap.issues.remove(&id);
        *self.snapshot.write() = Arc::new(snap);
        let result = PluginReloadResult {
            id,
            reloaded: true,
            generation: Some(generation),
            version: Some(loaded.manifest.version.clone()),
            changed: true,
            issue: None,
        };
        (
            (result, true),
            if version_changed {
                Some(new_version)
            } else {
                None
            },
        )
    }

    // ---------------------------------------------------------------------
    // Views
    // ---------------------------------------------------------------------

    pub fn list_views(&self) -> Vec<LoadedPluginView> {
        let snap = self.snapshot.read().clone();
        let mut regs = self.registry.lock().plugins.clone();
        regs.sort_by_key(|p| p.order);
        let mut views = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for reg in &regs {
            seen.insert(reg.id.clone());
            if let Some(p) = snap.plugins.iter().find(|p| p.manifest.id == reg.id) {
                views.push(Self::view_of(p, snap.issues.get(&reg.id).cloned()));
            } else {
                let issue = snap.issues.get(&reg.id).cloned();
                let source = reg.source.clone();
                views.push(LoadedPluginView {
                    id: reg.id.clone(),
                    name: reg.id.clone(),
                    version: if reg.installed_version.is_empty() {
                        "—".into()
                    } else {
                        reg.installed_version.clone()
                    },
                    api_version: 1,
                    description: None,
                    author: None,
                    homepage: None,
                    icon_data_url: None,
                    match_patterns: Vec::new(),
                    network_permissions: reg.approved_network.clone(),
                    approved_network: reg.approved_network.clone(),
                    enabled: reg.enabled,
                    order: reg.order,
                    source,
                    generation: 0,
                    loaded: false,
                    issue: Some(issue.unwrap_or_else(|| PluginIssue {
                        kind: "error".into(),
                        message: "插件未能加载".into(),
                        details: None,
                        pending_network: Vec::new(),
                        at: util::now_iso(),
                    })),
                });
            }
        }
        // Safety net for any plugin present in the snapshot but not in the registry.
        for p in &snap.plugins {
            if !seen.contains(&p.manifest.id) {
                views.push(Self::view_of(p, snap.issues.get(&p.manifest.id).cloned()));
            }
        }
        views
    }

    fn view_of(p: &LoadedPlugin, issue: Option<PluginIssue>) -> LoadedPluginView {
        LoadedPluginView {
            id: p.manifest.id.clone(),
            name: p.manifest.name.clone(),
            version: p.manifest.version.clone(),
            api_version: p.manifest.api_version,
            description: p.manifest.description.clone(),
            author: p.manifest.author.clone(),
            homepage: p.manifest.homepage.clone(),
            icon_data_url: p.icon_data_url.clone(),
            match_patterns: p.manifest.match_patterns.clone(),
            network_permissions: p.manifest.normalized_permissions(),
            approved_network: p.approved_network.clone(),
            enabled: p.enabled,
            order: p.order,
            source: p.source.clone(),
            generation: p.generation,
            loaded: true,
            issue,
        }
    }

    pub fn is_plugin_active_for_session(&self, id: &str) -> bool {
        self.snapshot
            .read()
            .plugins
            .iter()
            .any(|p| p.manifest.id == id)
    }

    // ---------------------------------------------------------------------
    // Staging / installing
    // ---------------------------------------------------------------------

    fn decorate_staged(&self, mut info: StagedPluginInfo) -> StagedPluginInfo {
        let reg = self.registration(&info.manifest.id);
        let existing_version = reg
            .as_ref()
            .map(|r| r.installed_version.clone())
            .filter(|v| !v.is_empty());
        let existing_approved = reg
            .as_ref()
            .map(|r| r.approved_network.clone())
            .unwrap_or_default();
        let new_permissions: Vec<String> = info
            .network_permissions
            .iter()
            .filter(|p| !existing_approved.contains(*p))
            .cloned()
            .collect();
        info.replaces_version = existing_version;
        info.needs_approval = !new_permissions.is_empty();
        info.new_permissions = new_permissions;
        info
    }

    fn smoke_check_package(&self, root: &Path) -> AppResult<()> {
        let parts = self.read_parts_from(root).map_err(|f| match f {
            LoadFailure::Error(e) => e,
            LoadFailure::Pending(_) => AppError::internal("unexpected pending failure"),
        })?;
        let candidate = Self::make_candidate(
            parts,
            root.to_path_buf(),
            Vec::new(),
            0,
            true,
            0,
            PluginSource::default(),
        );
        runtime::smoke_load(&candidate).map_err(runtime_to_app_error)
    }

    fn validate_and_decorate_staged(
        &self,
        info: StagedPluginInfo,
        root: &Path,
    ) -> AppResult<StagedPluginInfo> {
        if let Err(err) = self.smoke_check_package(root) {
            if !installer::is_link_token(&info.staging_id) {
                installer::discard_staged(&self.paths.staging_dir, &info.staging_id);
            }
            return Err(err);
        }
        Ok(self.decorate_staged(info))
    }

    pub fn inspect_local_zip(&self, zip_path: &Path) -> AppResult<StagedPluginInfo> {
        let source = PluginSource::local(&zip_path.to_string_lossy());
        let info = installer::stage_zip(zip_path, &self.paths.staging_dir, source, None, &[])?;
        let tok = info.staging_id.clone();
        let (root, _) = installer::staged_package(&self.paths.staging_dir, &tok)?;
        self.validate_and_decorate_staged(info, &root)
    }

    pub fn inspect_local_folder(&self, folder: &Path) -> AppResult<StagedPluginInfo> {
        let source = PluginSource::local(&folder.to_string_lossy());
        let info = installer::stage_folder(folder, &self.paths.staging_dir, source, None, &[])?;
        let tok = info.staging_id.clone();
        let (root, _) = installer::staged_package(&self.paths.staging_dir, &tok)?;
        self.validate_and_decorate_staged(info, &root)
    }

    pub fn inspect_linked_folder(&self, folder: &Path) -> AppResult<StagedPluginInfo> {
        let info = installer::inspect_linked_folder(folder, None, &[])?;
        let root = installer::linked_path_from_token(&info.staging_id)
            .ok_or_else(|| AppError::internal("无效的链接目录"))?;
        self.validate_and_decorate_staged(info, &root)
    }

    pub fn inspect_store_bytes(
        &self,
        bytes: &[u8],
        repo: &str,
        tag: &str,
    ) -> AppResult<StagedPluginInfo> {
        let source = PluginSource::store(repo, tag);
        let info = installer::stage_zip_bytes(bytes, &self.paths.staging_dir, source, None, &[])?;
        let tok = info.staging_id.clone();
        let (root, _) = installer::staged_package(&self.paths.staging_dir, &tok)?;
        self.validate_and_decorate_staged(info, &root)
    }

    pub fn discard_staged(&self, token: &str) {
        if installer::is_link_token(token) {
            return;
        }
        installer::discard_staged(&self.paths.staging_dir, token);
    }

    /// Activate a staged package (copy into the managed plugins dir) or a linked dev folder.
    /// `approved_network` must include every requested network permission.
    pub fn activate_staged(
        self: &Arc<Self>,
        staging_id: &str,
        approved_network: Vec<String>,
    ) -> AppResult<PluginReloadResult> {
        let approved_norm = normalize_permission_list(&approved_network);
        let linked = installer::is_link_token(staging_id);
        let source: PluginSource;
        let package_root: PathBuf;
        let mut staged_token: Option<String> = None;
        if linked {
            let path = installer::linked_path_from_token(staging_id)
                .ok_or_else(|| AppError::invalid_input("无效的插件目录"))?;
            let canonical = fs::canonicalize(&path)
                .map_err(|e| AppError::invalid_input(format!("无法读取插件目录: {e}")))?;
            package_root = canonical.clone();
            source = PluginSource::linked(&canonical.to_string_lossy());
        } else {
            let (root, src) = installer::staged_package(&self.paths.staging_dir, staging_id)?;
            package_root = root;
            source = src;
            staged_token = Some(staging_id.to_string());
        }
        let manifest = validate_manifest_file(&package_root)?;
        let requested = manifest.normalized_permissions();
        let missing: Vec<String> = requested
            .iter()
            .filter(|p| !approved_norm.contains(*p))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(AppError::new(
                "PLUGIN_PERMISSION_REQUIRED",
                format!("需要先确认插件请求的网络权限：{}", missing.join("、")),
            ));
        }
        // Keep only permissions this version actually requests, so removed permissions do not linger.
        let effective_approved: Vec<String> = requested
            .iter()
            .filter(|p| approved_norm.contains(*p))
            .cloned()
            .collect();
        // Compile + smoke-test before touching the managed install directory.
        self.smoke_check_package(&package_root)?;

        let id = manifest.id.clone();
        let existing = self.registration(&id);
        let now = util::now_iso();
        let order = match &existing {
            Some(reg) => reg.order,
            None => self
                .registry
                .lock()
                .plugins
                .iter()
                .map(|p| p.order)
                .max()
                .map(|m| m + 1)
                .unwrap_or(0),
        };
        let enabled = existing.as_ref().map(|r| r.enabled).unwrap_or(true);

        let mut install_dir: Option<String> = None;
        let mut linked_path: Option<String> = None;
        if linked {
            linked_path = Some(package_root.to_string_lossy().to_string());
        } else {
            let dir_name = format!(
                "{}-{}",
                manifest.version.replace('.', "_"),
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            );
            let plugin_dir = self.paths.plugins_dir.join(&id);
            fs::create_dir_all(&plugin_dir)?;
            let dest = plugin_dir.join(&dir_name);
            copy_tree(&package_root, &dest)?;
            install_dir = Some(dir_name);
        }

        let registration = PluginRegistration {
            id: id.clone(),
            enabled,
            approved_network: effective_approved.clone(),
            order,
            source: source.clone(),
            install_dir: install_dir.clone(),
            linked_path: linked_path.clone(),
            installed_version: manifest.version.clone(),
            installed_at: now,
        };
        {
            let mut reg = self.registry.lock();
            reg.plugins.retain(|p| p.id != id);
            reg.plugins.push(registration);
            reg.plugins.sort_by_key(|p| p.order);
        }
        self.save_registry()?;

        // Clean up older managed copies once the new registration is saved.
        if let Some(current_dir) = &install_dir {
            if let Ok(entries) = fs::read_dir(self.paths.plugins_dir.join(&id)) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if &name != current_dir {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
        if let Some(token) = staged_token {
            installer::discard_staged(&self.paths.staging_dir, &token);
        }

        // Build the candidate directly from the now-installed directory.
        let dir_for_load = if let Some(linked) = &linked_path {
            PathBuf::from(linked)
        } else {
            self.paths
                .plugins_dir
                .join(&id)
                .join(install_dir.as_deref().unwrap_or(""))
        };
        let parts = self.read_parts_from(&dir_for_load).map_err(|f| match f {
            LoadFailure::Error(e) => e,
            LoadFailure::Pending(_) => AppError::internal("unexpected pending failure"),
        })?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let loaded = Arc::new(Self::make_candidate(
            parts,
            dir_for_load,
            effective_approved,
            generation,
            enabled,
            order,
            source,
        ));
        {
            let mut snap = self.snapshot.read().as_ref().clone();
            snap.plugins.retain(|p| p.manifest.id != id);
            snap.plugins.push(loaded);
            snap.plugins.sort_by(|a, b| {
                a.order
                    .cmp(&b.order)
                    .then_with(|| a.manifest.id.cmp(&b.manifest.id))
            });
            snap.issues.remove(&id);
            *self.snapshot.write() = Arc::new(snap);
        }
        // Refresh the watcher with any new linked paths.
        self.restart_watcher();
        self.emit_changed();
        Ok(PluginReloadResult {
            id,
            reloaded: true,
            generation: Some(generation),
            version: Some(manifest.version),
            changed: true,
            issue: None,
        })
    }

    // ---------------------------------------------------------------------
    // Registry mutations
    // ---------------------------------------------------------------------

    pub fn set_enabled(&self, id: &str, enabled: bool) -> AppResult<()> {
        {
            let mut reg = self.registry.lock();
            let r = reg
                .plugins
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| AppError::not_found("插件"))?;
            r.enabled = enabled;
        }
        self.save_registry()?;
        let mut snap = self.snapshot.read().as_ref().clone();
        snap.plugins = snap
            .plugins
            .iter()
            .map(|p| {
                if p.manifest.id == id {
                    let mut cloned = (**p).clone();
                    cloned.enabled = enabled;
                    Arc::new(cloned)
                } else {
                    p.clone()
                }
            })
            .collect();
        *self.snapshot.write() = Arc::new(snap);
        self.emit_changed();
        Ok(())
    }

    pub fn remove_plugin(&self, id: &str) -> AppResult<()> {
        let reg = {
            let mut store = self.registry.lock();
            let Some(pos) = store.plugins.iter().position(|p| p.id == id) else {
                return Err(AppError::not_found("插件"));
            };
            store.plugins.remove(pos)
        };
        self.save_registry()?;
        let mut snap = self.snapshot.read().as_ref().clone();
        // In-flight resolves and active recording sessions keep their Arc<LoadedPlugin>;
        // removing from the snapshot only stops new resolutions.
        snap.plugins.retain(|p| p.manifest.id != id);
        snap.issues.remove(id);
        *self.snapshot.write() = Arc::new(snap);
        if reg.linked_path.is_none() {
            let dir = self.paths.plugins_dir.join(id);
            let _ = fs::remove_dir_all(&dir);
        }
        self.emit_changed();
        Ok(())
    }

    pub fn reorder_plugins(&self, ordered_ids: &[String]) -> AppResult<()> {
        {
            let mut store = self.registry.lock();
            for (idx, id) in ordered_ids.iter().enumerate() {
                if let Some(r) = store.plugins.iter_mut().find(|p| &p.id == id) {
                    r.order = idx as u32;
                }
            }
            // Any registrations not present in the list keep a stable order after the listed ones.
            let mut next = ordered_ids.len() as u32;
            for r in store.plugins.iter_mut() {
                if !ordered_ids.contains(&r.id) {
                    r.order = next;
                    next += 1;
                }
            }
            store.plugins.sort_by_key(|p| p.order);
        }
        self.save_registry()?;
        let order_map: HashMap<String, u32> = self
            .registry
            .lock()
            .plugins
            .iter()
            .map(|p| (p.id.clone(), p.order))
            .collect();
        let mut snap = self.snapshot.read().as_ref().clone();
        snap.plugins = snap
            .plugins
            .iter()
            .map(|p| {
                let mut cloned = (**p).clone();
                if let Some(order) = order_map.get(&p.manifest.id) {
                    cloned.order = *order;
                }
                Arc::new(cloned)
            })
            .collect();
        snap.plugins.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.manifest.id.cmp(&b.manifest.id))
        });
        *self.snapshot.write() = Arc::new(snap);
        self.emit_changed();
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Resolution
    // ---------------------------------------------------------------------

    pub fn resolve(&self, raw_url: &str) -> AppResult<ResolveOutcome> {
        let url = raw_url.trim();
        let parsed = url::Url::parse(url).map_err(|_| {
            AppError::invalid_input("请输入合法的网址（以 http:// 或 https:// 开头）")
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::invalid_input("只支持 http/https 网址"));
        }
        let snap = self.snapshot.read().clone();
        let candidates: Vec<Arc<LoadedPlugin>> = snap
            .plugins
            .iter()
            .filter(|p| p.enabled && p.manifest.url_matches(url))
            .cloned()
            .collect();
        if candidates.is_empty() {
            let disabled_match = snap
                .plugins
                .iter()
                .any(|p| !p.enabled && p.manifest.url_matches(url));
            return Err(if disabled_match {
                AppError::new(
                    "PLUGIN_DISABLED",
                    "匹配该网址的插件尚未启用，请先在 设置 → 插件 中启用",
                )
            } else {
                AppError::new(
                    "NO_PLUGIN",
                    "没有已安装并启用的插件能解析这个网址。请到“插件”页从商店安装或加载本地插件。",
                )
            });
        }
        let mut errors: Vec<(String, PluginRuntimeError)> = Vec::new();
        for plugin in candidates {
            let plugin_name = plugin.manifest.name.clone();
            match runtime::run_match(&plugin, url) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) => {
                    errors.push((plugin_name, e));
                    continue;
                }
            }
            let outcome = runtime::run_resolve(&plugin, url).and_then(|out| {
                parse_stream_result(&plugin, url, &out.value, out.logs).map_err(|err| {
                    PluginRuntimeError {
                        code: err.code,
                        message: err.message,
                        details: err.details,
                    }
                })
            });
            match outcome {
                Ok(stream) => {
                    return Ok(ResolveOutcome { plugin, stream });
                }
                Err(e) => errors.push((plugin_name, e)),
            }
        }
        if errors.is_empty() {
            return Err(AppError::new(
                "UNSUPPORTED",
                "插件已匹配该网址，但拒绝解析（可能不是直播页面）",
            ));
        }
        // Prefer the first error that is not a generic UNSUPPORTED rejection.
        let (name, err) = errors
            .iter()
            .find(|(_, e)| e.code != "UNSUPPORTED")
            .cloned()
            .unwrap_or_else(|| errors[0].clone());
        let message = format!("{name}：{}", err.message);
        Err(AppError::new(err.code, message).with_details(err.details.unwrap_or_default()))
    }

    /// Resolve with a pinned plugin snapshot. Used for recording start and reconnect refreshes.
    /// Resolve channel metadata for the watchlist. Unlike `resolve`, this accepts a
    /// `live: false` result (with optional `message`, `title`, `author`, `avatarUrl`) so
    /// offline/private channels can still provide their cover and display metadata.
    pub fn resolve_profile(&self, raw_url: &str) -> AppResult<ResolvedProfile> {
        let url = raw_url.trim();
        let parsed = url::Url::parse(url).map_err(|_| {
            AppError::invalid_input("请输入合法的网址（以 http:// 或 https:// 开头）")
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::invalid_input("只支持 http/https 网址"));
        }
        let snap = self.snapshot.read().clone();
        let candidates: Vec<Arc<LoadedPlugin>> = snap
            .plugins
            .iter()
            .filter(|p| p.enabled && p.manifest.url_matches(url))
            .cloned()
            .collect();
        if candidates.is_empty() {
            let disabled_match = snap
                .plugins
                .iter()
                .any(|p| !p.enabled && p.manifest.url_matches(url));
            return Err(if disabled_match {
                AppError::new(
                    "PLUGIN_DISABLED",
                    "匹配该网址的插件尚未启用，请先在 设置 → 插件 中启用",
                )
            } else {
                AppError::new(
                    "NO_PLUGIN",
                    "没有已安装并启用的插件能解析这个网址。请到“插件”页从商店安装或加载本地插件。",
                )
            });
        }
        let mut errors: Vec<(String, PluginRuntimeError)> = Vec::new();
        for plugin in candidates {
            let plugin_name = plugin.manifest.name.clone();
            match runtime::run_match(&plugin, url) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) => {
                    errors.push((plugin_name, e));
                    continue;
                }
            }
            match runtime::run_resolve(&plugin, url) {
                Ok(out) => {
                    let is_live = out
                        .value
                        .get("live")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    if is_live {
                        match parse_stream_result(&plugin, url, &out.value, out.logs) {
                            Ok(stream) => {
                                return Ok(ResolvedProfile {
                                    plugin_id: stream.plugin_id,
                                    plugin_name: stream.plugin_name,
                                    approved_network: plugin.approved_network.clone(),
                                    title: stream.title,
                                    author: stream.author,
                                    avatar_url: stream.avatar_url,
                                    is_live: true,
                                    message: None,
                                });
                            }
                            Err(err) => {
                                errors.push((
                                    plugin_name,
                                    PluginRuntimeError {
                                        code: err.code,
                                        message: err.message,
                                        details: err.details,
                                    },
                                ));
                                continue;
                            }
                        }
                    }
                    let Some(obj) = out.value.as_object() else {
                        errors.push((
                            plugin_name,
                            PluginRuntimeError {
                                code: "PLUGIN_RESULT".into(),
                                message: "插件 resolve 必须返回一个对象".into(),
                                details: None,
                            },
                        ));
                        continue;
                    };
                    let title =
                        clean_text(obj.get("title").and_then(|v| v.as_str()).unwrap_or(""), 160);
                    let author = obj
                        .get("author")
                        .and_then(|v| v.as_str())
                        .map(|s| clean_text(s, 80))
                        .filter(|s| !s.is_empty());
                    let avatar_url = obj
                        .get("avatarUrl")
                        .or_else(|| obj.get("avatar_url"))
                        .and_then(|v| v.as_str())
                        .and_then(|s| url::Url::parse(s).ok())
                        .filter(|u| matches!(u.scheme(), "http" | "https"))
                        .map(|u| u.to_string());
                    let message = obj
                        .get("message")
                        .and_then(|v| v.as_str())
                        .map(|s| clean_text(s, 160))
                        .filter(|s| !s.is_empty());
                    return Ok(ResolvedProfile {
                        plugin_id: plugin.manifest.id.clone(),
                        plugin_name: plugin.manifest.name.clone(),
                        approved_network: plugin.approved_network.clone(),
                        title,
                        author,
                        avatar_url,
                        is_live: false,
                        message,
                    });
                }
                Err(e) => errors.push((plugin_name, e)),
            }
        }
        if errors.is_empty() {
            return Err(AppError::new(
                "UNSUPPORTED",
                "插件已匹配该网址，但拒绝解析（可能不是直播页面）",
            ));
        }
        let (name, err) = errors
            .iter()
            .find(|(_, e)| e.code != "UNSUPPORTED")
            .cloned()
            .unwrap_or_else(|| errors[0].clone());
        let message = format!("{name}：{}", err.message);
        Err(AppError::new(err.code, message).with_details(err.details.unwrap_or_default()))
    }

    pub fn resolve_with_plugin(
        &self,
        plugin: &LoadedPlugin,
        raw_url: &str,
    ) -> AppResult<ResolvedStream> {
        let url = raw_url.trim();
        let out = runtime::run_resolve(plugin, url).map_err(|e| {
            AppError::new(e.code, format!("{}：{}", plugin.manifest.name, e.message))
                .with_details(e.details.unwrap_or_default())
        })?;
        parse_stream_result(plugin, url, &out.value, out.logs)
    }

    pub fn get_loaded(&self, id: &str) -> Option<Arc<LoadedPlugin>> {
        self.snapshot
            .read()
            .plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .cloned()
    }
}

fn issue_equivalent(a: &PluginIssue, b: &PluginIssue) -> bool {
    a.kind == b.kind
        && a.message == b.message
        && a.details == b.details
        && a.pending_network == b.pending_network
}

fn normalize_permission_list(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = list
        .iter()
        .map(|p| normalize_host_pattern(p))
        .filter(|p| !p.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn runtime_to_app_error(e: PluginRuntimeError) -> AppError {
    AppError::new(e.code, e.message).with_details(e.details.unwrap_or_default())
}

fn clean_text(s: &str, max_chars: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

fn parse_stream_result(
    plugin: &LoadedPlugin,
    source_url: &str,
    value: &JsonValue,
    logs: Vec<String>,
) -> AppResult<ResolvedStream> {
    let obj = value
        .as_object()
        .ok_or_else(|| AppError::new("PLUGIN_RESULT", "插件 resolve 必须返回一个对象"))?;
    let is_live = obj.get("live").and_then(|v| v.as_bool()).unwrap_or(true);
    if !is_live {
        let message = obj
            .get("message")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 160))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "当前未在直播".to_string());
        return Err(AppError::new("NOT_LIVE", message));
    }
    let title = clean_text(
        obj.get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("未命名直播"),
        160,
    );
    let title = if title.is_empty() {
        "未命名直播".to_string()
    } else {
        title
    };
    let author = obj
        .get("author")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let avatar_url = obj
        .get("avatarUrl")
        .or_else(|| obj.get("avatar_url"))
        .and_then(|v| v.as_str())
        .and_then(|s| url::Url::parse(s).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.to_string());
    let qualities_json = obj
        .get("qualities")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            AppError::new(
                "PLUGIN_RESULT",
                "插件没有返回任何可用画质（qualities 为空）",
            )
        })?;
    let mut qualities: Vec<StreamQuality> = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for (idx, q) in qualities_json.iter().enumerate() {
        let qo = q
            .as_object()
            .ok_or_else(|| AppError::new("PLUGIN_RESULT", "qualities 中的每一项必须是对象"))?;
        let raw_url = qo
            .get("url")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::new("PLUGIN_RESULT", "画质项缺少 url"))?;
        validate_stream_url(raw_url, &plugin.approved_network)?;
        let protocol = match qo
            .get("protocol")
            .and_then(|v| v.as_str())
            .unwrap_or("auto")
        {
            "hls" => "hls",
            "flv" => "flv",
            "auto" => "auto",
            other => {
                return Err(AppError::new(
                    "PLUGIN_RESULT",
                    format!("不支持的流协议提示 `{other}`（只允许 hls / flv / auto）"),
                ))
            }
        }
        .to_string();
        let mut id = qo
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 32))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("q{}", idx + 1));
        if !seen_ids.insert(id.clone()) {
            id = format!("{id}-{}", idx + 1);
            seen_ids.insert(id.clone());
        }
        let label = qo
            .get("label")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 40))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        if let Some(hobj) = qo.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in hobj {
                let canonical = match k.to_ascii_lowercase().as_str() {
                    "user-agent" => "User-Agent",
                    "referer" | "referrer" => "Referer",
                    "origin" => "Origin",
                    _ => {
                        return Err(AppError::new(
                            "PLUGIN_RESULT",
                            format!(
                                "不允许的流请求头 `{k}`（仅允许 User-Agent / Referer / Origin）"
                            ),
                        ))
                    }
                };
                let val = v.as_str().unwrap_or("").trim();
                if val.len() > 1024 || val.contains('\r') || val.contains('\n') {
                    return Err(AppError::new("PLUGIN_RESULT", "流请求头格式无效"));
                }
                if !val.is_empty() {
                    headers.insert(canonical.to_string(), val.to_string());
                }
            }
        }
        let segment_decrypt = match qo
            .get("segmentDecrypt")
            .or_else(|| qo.get("segment_decrypt"))
        {
            None | Some(JsonValue::Null) => None,
            Some(value) => {
                let dec = value
                    .as_object()
                    .ok_or_else(|| AppError::new("PLUGIN_RESULT", "segmentDecrypt 必须是对象"))?;
                let scheme = dec
                    .get("scheme")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                if scheme != "mouflon-v2" {
                    return Err(AppError::new(
                        "PLUGIN_RESULT",
                        format!(
                            "不支持的 segmentDecrypt.scheme `{}`（只允许 mouflon-v2）",
                            clean_text(scheme, 40)
                        ),
                    ));
                }
                if protocol == "flv" {
                    return Err(AppError::new(
                        "PLUGIN_RESULT",
                        "segmentDecrypt 只支持 HLS 画质",
                    ));
                }
                let pairs_json = dec
                    .get("pairs")
                    .and_then(|v| v.as_array())
                    .filter(|a| !a.is_empty() && a.len() <= 64)
                    .ok_or_else(|| {
                        AppError::new("PLUGIN_RESULT", "segmentDecrypt.pairs 必须是 1–64 项的数组")
                    })?;
                let mut pairs = Vec::with_capacity(pairs_json.len());
                for pair in pairs_json {
                    let po = pair.as_object().ok_or_else(|| {
                        AppError::new("PLUGIN_RESULT", "segmentDecrypt.pairs 中的每一项必须是对象")
                    })?;
                    let psch = po
                        .get("psch")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    let pkey = po
                        .get("pkey")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    let valid_token = |value: &str| {
                        !value.is_empty()
                            && value.len() <= 128
                            && value
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                    };
                    if !valid_token(psch) || !valid_token(pkey) {
                        return Err(AppError::new(
                            "PLUGIN_RESULT",
                            "segmentDecrypt.pairs 的 psch / pkey 格式无效",
                        ));
                    }
                    let keystream = match po.get("keystream").and_then(|v| v.as_str()) {
                        Some(raw) if !raw.trim().is_empty() => {
                            crate::mouflon::parse_keystream_hex(raw).map_err(|e| {
                                AppError::new(
                                    "PLUGIN_RESULT",
                                    format!("segmentDecrypt.pairs 的 keystream 无效：{e}"),
                                )
                            })?;
                            Some(raw.trim().to_string())
                        }
                        _ => None,
                    };
                    pairs.push(crate::plugins::models::SegmentDecryptPair {
                        psch: psch.to_string(),
                        pkey: pkey.to_string(),
                        keystream,
                    });
                }
                Some(crate::plugins::models::SegmentDecryptSpec {
                    scheme: scheme.to_string(),
                    pairs,
                })
            }
        };
        qualities.push(StreamQuality {
            id,
            label,
            url: raw_url.to_string(),
            protocol,
            headers,
            segment_decrypt,
        });
    }
    let default_quality_id = obj
        .get("defaultQualityId")
        .or_else(|| obj.get("defaultQuality"))
        .and_then(|v| v.as_str())
        .filter(|id| qualities.iter().any(|q| q.id == *id))
        .map(|s| s.to_string())
        .or_else(|| qualities.first().map(|q| q.id.clone()));
    Ok(ResolvedStream {
        plugin_id: plugin.manifest.id.clone(),
        plugin_name: plugin.manifest.name.clone(),
        plugin_version: plugin.manifest.version.clone(),
        title,
        author,
        avatar_url,
        is_live,
        qualities,
        default_quality_id,
        source_url: source_url.to_string(),
        resolved_at: util::now_iso(),
        logs,
    })
}

fn copy_tree(src: &Path, dst: &Path) -> AppResult<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from)?;
        if meta.file_type().is_symlink() {
            return Err(AppError::new("PLUGIN_INSTALL", "插件目录不得包含符号链接"));
        }
        if meta.is_dir() {
            copy_tree(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}
