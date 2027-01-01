//! Local JSON workspace storage.
//!
//! Layout:
//! ```text
//! <root>/
//!   collections/<uuid>.json
//!   environments/<uuid>.json
//!   history/<sent_at_ms>-<uuid>.json
//!   settings.json
//! ```
//!
//! Every write is validated first and committed through a same-directory
//! temporary file + atomic rename, so validation failures, name conflicts and
//! malformed existing files never clobber the previous workspace.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use uuid::Uuid;

use crate::cookies::CookieJar;
use crate::error::{ErrorKind, KitepostError, Result};
use crate::http::validate_proxy_config;
use crate::model::{
    deserialize_with_warnings, scan_collection_unknown_fields, scan_environment_unknown_fields,
    scan_history_unknown_fields, scan_settings_unknown_fields, Collection, Environment, Folder,
    HistoryEntry, Item, Request, Settings, UnknownFieldWarning,
};
use crate::redact::{redact_request_snapshot, Redactor};

const COLLECTIONS_DIR: &str = "collections";
const ENVIRONMENTS_DIR: &str = "environments";
const HISTORY_DIR: &str = "history";
const SETTINGS_FILE: &str = "settings.json";
const COOKIES_FILE: &str = "cookies.json";

/// In-memory view of a JSON workspace directory.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
    collections: Vec<Collection>,
    environments: Vec<Environment>,
    history: Vec<HistoryEntry>,
    settings: Settings,
    cookies: CookieJar,
    warnings: Vec<UnknownFieldWarning>,
}

impl Workspace {
    /// Open an existing workspace or initialise a new one.
    ///
    /// Existing files are fully parsed and validated before any directory or
    /// `settings.json` is created. If any file is corrupt, opening fails and
    /// leaves the workspace untouched.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        if root.exists() && !root.is_dir() {
            return Err(KitepostError::input(format!(
                "工作区路径不是目录: {}",
                root.display()
            )));
        }

        let mut warnings = Vec::new();
        let mut collections = Vec::new();
        let mut environments = Vec::new();
        let mut history = Vec::new();

        if let Some(files) = read_dir_sorted(&root.join(COLLECTIONS_DIR))? {
            for path in files {
                if !is_json_file(&path) {
                    continue;
                }
                let file_id = parse_uuid_file_stem(&path, "集合")?;
                let text = fs::read_to_string(&path)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let source = path.display().to_string();
                let raw_value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let (collection, file_warnings) =
                    deserialize_with_warnings::<Collection>(&text, source.clone())
                        .map_err(|err| attach_file_path(err, &path))?;
                append_new_warnings(&mut warnings, file_warnings);
                append_new_warnings(
                    &mut warnings,
                    scan_collection_unknown_fields(&raw_value, source),
                );
                validate_collection(&collection).map_err(|err| attach_file_path(err, &path))?;
                if collection.id != file_id {
                    return Err(KitepostError::corrupt_data(format!(
                        "集合文件标识与内容不一致: 文件名 {}, 内容 {}",
                        file_id, collection.id
                    ))
                    .with_path(path.display().to_string()));
                }
                collections.push(collection);
            }
        }

        if let Some(files) = read_dir_sorted(&root.join(ENVIRONMENTS_DIR))? {
            for path in files {
                if !is_json_file(&path) {
                    continue;
                }
                let file_id = parse_uuid_file_stem(&path, "环境")?;
                let text = fs::read_to_string(&path)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let source = path.display().to_string();
                let raw_value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let (environment, file_warnings) =
                    deserialize_with_warnings::<Environment>(&text, source.clone())
                        .map_err(|err| attach_file_path(err, &path))?;
                append_new_warnings(&mut warnings, file_warnings);
                append_new_warnings(
                    &mut warnings,
                    scan_environment_unknown_fields(&raw_value, source),
                );
                validate_environment(&environment).map_err(|err| attach_file_path(err, &path))?;
                if environment.id != file_id {
                    return Err(KitepostError::corrupt_data(format!(
                        "环境文件标识与内容不一致: 文件名 {}, 内容 {}",
                        file_id, environment.id
                    ))
                    .with_path(path.display().to_string()));
                }
                environments.push(environment);
            }
        }

        if let Some(files) = read_dir_sorted(&root.join(HISTORY_DIR))? {
            for path in files {
                if !is_json_file(&path) {
                    continue;
                }
                let (file_ms, file_id) = parse_history_file_stem(&path)?;
                let text = fs::read_to_string(&path)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let source = path.display().to_string();
                let raw_value: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                let (entry, file_warnings) =
                    deserialize_with_warnings::<HistoryEntry>(&text, source.clone())
                        .map_err(|err| attach_file_path(err, &path))?;
                append_new_warnings(&mut warnings, file_warnings);
                append_new_warnings(
                    &mut warnings,
                    scan_history_unknown_fields(&raw_value, source),
                );
                if entry.id != file_id || entry.sent_at_ms != file_ms {
                    return Err(KitepostError::corrupt_data(format!(
                        "历史文件标识与内容不一致: 文件名 {}-{}, 内容 {}-{}",
                        file_ms, file_id, entry.sent_at_ms, entry.id
                    ))
                    .with_path(path.display().to_string()));
                }
                history.push(entry);
            }
        }

        let settings_path = root.join(SETTINGS_FILE);
        let settings = if settings_path.exists() {
            if !settings_path.is_file() {
                return Err(KitepostError::corrupt_data("settings.json 不是文件")
                    .with_path(settings_path.display().to_string()));
            }
            let text = fs::read_to_string(&settings_path)
                .map_err(|err| attach_file_path(KitepostError::from(err), &settings_path))?;
            let source = settings_path.display().to_string();
            let raw_value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|err| attach_file_path(KitepostError::from(err), &settings_path))?;
            let (settings, file_warnings) =
                deserialize_with_warnings::<Settings>(&text, source.clone())
                    .map_err(|err| attach_file_path(err, &settings_path))?;
            append_new_warnings(&mut warnings, file_warnings);
            append_new_warnings(
                &mut warnings,
                scan_settings_unknown_fields(&raw_value, source),
            );
            validate_settings(&settings).map_err(|err| attach_file_path(err, &settings_path))?;
            settings
        } else {
            Settings::default()
        };

        let cookies_path = root.join(COOKIES_FILE);
        let cookies = if cookies_path.exists() {
            CookieJar::load_file(&cookies_path)?
        } else {
            CookieJar::new()
        };

        ensure_unique_names(&collections, &environments)?;

        // Everything parsed successfully; now it is safe to materialise a new
        // workspace or fill in missing defaults.
        fs::create_dir_all(root.join(COLLECTIONS_DIR))?;
        fs::create_dir_all(root.join(ENVIRONMENTS_DIR))?;
        fs::create_dir_all(root.join(HISTORY_DIR))?;
        if !settings_path.exists() {
            atomic_write_json(&settings_path, &settings)?;
        }

        history.sort_by_key(|entry| (entry.sent_at_ms, entry.id));

        Ok(Self {
            root,
            collections,
            environments,
            history,
            settings,
            cookies,
            warnings,
        })
    }

    /// Reload all data from disk, discarding unsaved in-memory changes.
    pub fn reload(&mut self) -> Result<()> {
        let fresh = Self::open(&self.root)?;
        *self = fresh;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Unknown-field warnings collected while opening the workspace.
    pub fn warnings(&self) -> &[UnknownFieldWarning] {
        &self.warnings
    }

    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    pub fn collection(&self, id: Uuid) -> Option<&Collection> {
        self.collections
            .iter()
            .find(|collection| collection.id == id)
    }

    pub fn collection_by_name(&self, name: &str) -> Option<&Collection> {
        self.collections
            .iter()
            .find(|collection| collection.name == name)
    }

    /// Resolve a collection by UUID string first, then by exact name.
    pub fn resolve_collection(&self, id_or_name: &str) -> Result<&Collection> {
        if let Ok(id) = Uuid::parse_str(id_or_name.trim()) {
            if let Some(collection) = self.collection(id) {
                return Ok(collection);
            }
        }
        self.collection_by_name(id_or_name)
            .ok_or_else(|| KitepostError::not_found(format!("集合不存在: {id_or_name}")))
    }

    pub fn environments(&self) -> &[Environment] {
        &self.environments
    }

    pub fn environment(&self, id: Uuid) -> Option<&Environment> {
        self.environments.iter().find(|env| env.id == id)
    }

    pub fn environment_by_name(&self, name: &str) -> Option<&Environment> {
        self.environments.iter().find(|env| env.name == name)
    }

    /// Resolve an environment by UUID string first, then by exact name.
    pub fn resolve_environment(&self, id_or_name: &str) -> Result<&Environment> {
        if let Ok(id) = Uuid::parse_str(id_or_name.trim()) {
            if let Some(environment) = self.environment(id) {
                return Ok(environment);
            }
        }
        self.environment_by_name(id_or_name)
            .ok_or_else(|| KitepostError::not_found(format!("环境不存在: {id_or_name}")))
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Validate and atomically persist `settings.json`.
    pub fn save_settings(&mut self, settings: Settings) -> Result<()> {
        validate_settings(&settings)?;
        atomic_write_json(&self.root.join(SETTINGS_FILE), &settings)?;
        self.settings = settings;
        Ok(())
    }

    /// Path to the optional persisted cookie file `<root>/cookies.json`.
    pub fn cookies_path(&self) -> PathBuf {
        self.root.join(COOKIES_FILE)
    }

    /// Current workspace Cookie Jar (in-memory session or loaded from
    /// `cookies.json` if present).
    pub fn cookies(&self) -> &CookieJar {
        &self.cookies
    }

    pub fn cookies_mut(&mut self) -> &mut CookieJar {
        &mut self.cookies
    }

    pub fn set_cookies(&mut self, cookies: CookieJar) {
        self.cookies = cookies;
    }

    /// Atomically persist the current Cookie Jar to `<root>/cookies.json`.
    pub fn save_cookies(&self) -> Result<()> {
        self.cookies.save_file(&self.cookies_path())
    }

    /// Persist `cookies.json` only when `settings.persist_cookies == Some(true)`.
    pub fn persist_cookies_if_enabled(&self) -> Result<()> {
        if self.settings.persist_cookies == Some(true) {
            self.save_cookies()?;
        }
        Ok(())
    }

    /// Remove `<root>/cookies.json` if it exists.
    pub fn remove_cookies_file(&self) -> Result<()> {
        remove_file_if_exists(&self.cookies_path())
    }

    /// Validate, check name conflicts, then atomically write a collection file.
    ///
    /// Saving an existing collection ID updates that file (including renames),
    /// but reusing another collection's name is rejected with `Conflict`.
    pub fn save_collection(&mut self, collection: Collection) -> Result<()> {
        validate_collection(&collection)?;
        if let Some(existing) = self
            .collections
            .iter()
            .find(|item| item.id != collection.id && item.name == collection.name)
        {
            return Err(KitepostError::conflict(format!(
                "同名集合已存在: {}（id: {}）",
                collection.name, existing.id
            )));
        }
        let path = self
            .root
            .join(COLLECTIONS_DIR)
            .join(format!("{}.json", collection.id));
        atomic_write_json(&path, &collection)?;

        if let Some(existing) = self
            .collections
            .iter_mut()
            .find(|item| item.id == collection.id)
        {
            *existing = collection;
        } else {
            self.collections.push(collection);
        }
        Ok(())
    }

    /// Validate, check name conflicts, then atomically write an environment.
    pub fn save_environment(&mut self, environment: Environment) -> Result<()> {
        validate_environment(&environment)?;
        if let Some(existing) = self
            .environments
            .iter()
            .find(|item| item.id != environment.id && item.name == environment.name)
        {
            return Err(KitepostError::conflict(format!(
                "同名环境已存在: {}（id: {}）",
                environment.name, existing.id
            )));
        }
        let path = self
            .root
            .join(ENVIRONMENTS_DIR)
            .join(format!("{}.json", environment.id));
        atomic_write_json(&path, &environment)?;

        if let Some(existing) = self
            .environments
            .iter_mut()
            .find(|item| item.id == environment.id)
        {
            *existing = environment;
        } else {
            self.environments.push(environment);
        }
        Ok(())
    }

    pub fn delete_collection(&mut self, id: Uuid) -> Result<()> {
        let index = self
            .collections
            .iter()
            .position(|collection| collection.id == id)
            .ok_or_else(|| KitepostError::not_found(format!("集合不存在: {id}")))?;
        let path = self.root.join(COLLECTIONS_DIR).join(format!("{id}.json"));
        remove_file_if_exists(&path)?;
        self.collections.remove(index);
        Ok(())
    }

    pub fn delete_environment(&mut self, id: Uuid) -> Result<()> {
        let index = self
            .environments
            .iter()
            .position(|environment| environment.id == id)
            .ok_or_else(|| KitepostError::not_found(format!("环境不存在: {id}")))?;
        let path = self.root.join(ENVIRONMENTS_DIR).join(format!("{id}.json"));
        remove_file_if_exists(&path)?;
        self.environments.remove(index);
        Ok(())
    }

    /// History entries sorted chronologically (oldest first) by send time.
    pub fn history(&self) -> &[HistoryEntry] {
        &self.history
    }

    pub fn history_newest_first(&self) -> Vec<&HistoryEntry> {
        self.history.iter().rev().collect()
    }

    /// Redactor pre-populated with every secret-flagged variable, proxy
    /// password and sensitive cookie currently in the workspace.
    pub fn redactor(&self) -> Redactor {
        let mut redactor = Redactor::new();
        for collection in &self.collections {
            redactor.register_collection(collection);
        }
        for environment in &self.environments {
            redactor.register_environment(environment);
        }
        redactor.register_settings(&self.settings);
        self.cookies.register_secrets(&mut redactor);
        redactor
    }

    /// Sanitize and persist a history entry as
    /// `history/<sent_at_ms>-<uuid>.json`.
    ///
    /// The stored entry never contains registered secret values, literal
    /// credentials or any response body. Returns the sanitized entry that was
    /// actually written.
    pub fn record_history(&mut self, entry: HistoryEntry) -> Result<HistoryEntry> {
        let redactor = self.redactor();
        self.record_history_with_redactor(entry, &redactor)
    }

    /// Like [`Workspace::record_history`], additionally registering sensitive
    /// values known only at runtime (for example CLI `--secret` injections)
    /// with the workspace's own secret variables.
    pub fn record_history_with_redactor(
        &mut self,
        mut entry: HistoryEntry,
        runtime_redactor: &Redactor,
    ) -> Result<HistoryEntry> {
        let mut redactor = self.redactor();
        redactor.merge(runtime_redactor);
        entry.request = redact_request_snapshot(&entry.request, &redactor);
        entry.request_path = redactor.redact(&entry.request_path);
        entry.request.name = redactor.redact(&entry.request.name);

        let path = self
            .root
            .join(HISTORY_DIR)
            .join(format!("{}-{}.json", entry.sent_at_ms, entry.id));
        atomic_write_json(&path, &entry)?;

        if let Some(existing) = self
            .history
            .iter_mut()
            .find(|item| item.id == entry.id && item.sent_at_ms == entry.sent_at_ms)
        {
            *existing = entry.clone();
        } else {
            self.history.push(entry.clone());
        }
        self.history.sort_by_key(|item| (item.sent_at_ms, item.id));
        Ok(entry)
    }

    /// Remove all files in `history/` only. Collections and environments are
    /// never touched. Returns the number of files removed.
    pub fn clear_history(&mut self) -> Result<usize> {
        let history_dir = self.root.join(HISTORY_DIR);
        let mut removed = 0usize;
        if history_dir.exists() {
            if !history_dir.is_dir() {
                return Err(KitepostError::corrupt_data("history 路径不是目录")
                    .with_path(history_dir.display().to_string()));
            }
            for entry in fs::read_dir(&history_dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_file() {
                    fs::remove_file(&path)
                        .map_err(|err| attach_file_path(KitepostError::from(err), &path))?;
                    removed += 1;
                }
            }
        }
        self.history.clear();
        Ok(removed)
    }
}

/// Write JSON through a same-directory temp file and atomic rename.
///
/// The temporary file is removed if writing or renaming fails.
pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let data = serde_json::to_vec_pretty(value)?;
    let temp_path = parent.join(format!(
        ".tmp-{}-{}.part",
        std::process::id(),
        Uuid::new_v4()
    ));

    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(&data)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Validate a collection before it can be written or imported.
pub fn validate_collection(collection: &Collection) -> Result<()> {
    if collection.name.trim().is_empty() {
        return Err(KitepostError::input("集合名称不能为空"));
    }
    validate_variable_keys(&collection.variables, "集合变量")?;
    let mut ids = HashSet::new();
    if !ids.insert(collection.id) {
        return Err(KitepostError::input("集合 ID 重复"));
    }
    validate_items(&collection.items, &mut ids)?;
    Ok(())
}

fn validate_items(items: &[Item], ids: &mut HashSet<Uuid>) -> Result<()> {
    for item in items {
        match item {
            Item::Folder(folder) => validate_folder(folder, ids)?,
            Item::Request(request) => validate_request_node(request, ids)?,
        }
    }
    Ok(())
}

fn validate_folder(folder: &Folder, ids: &mut HashSet<Uuid>) -> Result<()> {
    if folder.name.trim().is_empty() {
        return Err(KitepostError::input("文件夹名称不能为空"));
    }
    if !ids.insert(folder.id) {
        return Err(KitepostError::input(format!(
            "集合内存在重复节点 ID: {}",
            folder.id
        )));
    }
    validate_variable_keys(&folder.variables, "文件夹变量")?;
    validate_items(&folder.items, ids)
}

fn validate_request_node(request: &Request, ids: &mut HashSet<Uuid>) -> Result<()> {
    if request.name.trim().is_empty() {
        return Err(KitepostError::input("请求名称不能为空"));
    }
    if !ids.insert(request.id) {
        return Err(KitepostError::input(format!(
            "集合内存在重复节点 ID: {}",
            request.id
        )));
    }
    Ok(())
}

fn validate_variable_keys(variables: &[crate::model::Variable], label: &str) -> Result<()> {
    for (index, variable) in variables.iter().enumerate() {
        if variable.key.trim().is_empty() {
            return Err(KitepostError::input(format!(
                "{label}第 {} 项的变量名为空",
                index + 1
            )));
        }
    }
    Ok(())
}

/// Validate an environment before it can be written or imported.
pub fn validate_environment(environment: &Environment) -> Result<()> {
    if environment.name.trim().is_empty() {
        return Err(KitepostError::input("环境名称不能为空"));
    }
    validate_variable_keys(&environment.variables, "环境变量")?;
    Ok(())
}

fn validate_settings(settings: &Settings) -> Result<()> {
    if settings.default_timeout_ms == Some(0) {
        return Err(KitepostError::input("默认超时时间必须大于 0 毫秒"));
    }
    if let Some(proxy) = &settings.proxy {
        validate_proxy_config(proxy)?;
    }
    Ok(())
}

fn ensure_unique_names(collections: &[Collection], environments: &[Environment]) -> Result<()> {
    let mut collection_names = HashSet::new();
    for collection in collections {
        if !collection_names.insert(collection.name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "工作区中存在同名集合: {}",
                collection.name
            )));
        }
    }
    let mut environment_names = HashSet::new();
    for environment in environments {
        if !environment_names.insert(environment.name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "工作区中存在同名环境: {}",
                environment.name
            )));
        }
    }
    Ok(())
}

fn read_dir_sorted(dir: &Path) -> Result<Option<Vec<PathBuf>>> {
    if !dir.exists() {
        return Ok(None);
    }
    if !dir.is_dir() {
        return Err(
            KitepostError::corrupt_data(format!("工作区路径不是目录: {}", dir.display()))
                .with_path(dir.display().to_string()),
        );
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(Some(files))
}

fn is_json_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("json"))
        .unwrap_or(false)
}

fn parse_uuid_file_stem(path: &Path, label: &str) -> Result<Uuid> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            KitepostError::corrupt_data(format!("{label}文件名无效"))
                .with_path(path.display().to_string())
        })?;
    Uuid::parse_str(stem).map_err(|_| {
        KitepostError::corrupt_data(format!("{label}文件名不是有效 UUID: {stem}"))
            .with_path(path.display().to_string())
    })
}

fn parse_history_file_stem(path: &Path) -> Result<(u64, Uuid)> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| {
            KitepostError::corrupt_data("历史文件名无效").with_path(path.display().to_string())
        })?;
    let (ms_part, id_part) = stem.split_once('-').ok_or_else(|| {
        KitepostError::corrupt_data(format!("历史文件名应为 <sent_at_ms>-<uuid>.json: {stem}"))
            .with_path(path.display().to_string())
    })?;
    let ms = ms_part.parse::<u64>().map_err(|_| {
        KitepostError::corrupt_data(format!("历史文件名中的发送时间无效: {ms_part}"))
            .with_path(path.display().to_string())
    })?;
    let id = Uuid::parse_str(id_part).map_err(|_| {
        KitepostError::corrupt_data(format!("历史文件名中的 UUID 无效: {id_part}"))
            .with_path(path.display().to_string())
    })?;
    Ok((ms, id))
}

fn append_new_warnings(dest: &mut Vec<UnknownFieldWarning>, extra: Vec<UnknownFieldWarning>) {
    for warning in extra {
        if !dest
            .iter()
            .any(|existing| existing.source == warning.source && existing.path == warning.path)
        {
            dest.push(warning);
        }
    }
}

fn attach_file_path(mut error: KitepostError, path: &Path) -> KitepostError {
    if error.path.is_none() {
        error.path = Some(path.display().to_string());
    }
    error
}

fn remove_file_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(attach_file_path(KitepostError::from(err), path)),
    }
}

/// Return true when an error is a name conflict (helper for callers/tests).
pub fn is_conflict(error: &KitepostError) -> bool {
    error.kind == ErrorKind::Conflict
}
