// Copyright (C) 2026 ankvei
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.
use crate::lang::{t, tf};
use crate::launcher::PackLaunchSettings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use zip::ZipArchive;

mod catalog;
mod install;
pub(crate) use install::validate_pack_name;
use install::*;
mod export;
mod import;
mod modrinth;
mod modrinth_api;
pub use export::{export_modpack_with_progress, ExportFormat};
pub use import::{
    curseforge_proxy_configured, inspect_import, install_import, ImportFormat,
    ImportInstallOptions, ImportPreview,
};
pub use modrinth_api::{
    check_modrinth_mod_updates, clean_markdown_text, copy_modrinth_datapack_to_world,
    fetch_modrinth_icon, get_modrinth_project, get_modrinth_version, get_modrinth_versions,
    get_modrinth_versions_for_type, install_modrinth_content, install_modrinth_mod,
    install_modrinth_source, list_modrinth_datapacks, list_profile_worlds, load_modrinth_tags,
    modrinth_version_install_source, modrinth_version_label, modrinth_version_supported,
    sanitize_modrinth_pack_name, search_modpacks, search_mods, search_projects,
    ModrinthContentKind, ModrinthInstallOptions, ModrinthInstallSource, ModrinthManagedMod,
    ModrinthProject, ModrinthProjectType, ModrinthSearchHit, ModrinthSearchOptions,
    ModrinthSearchPage, ModrinthSort, ModrinthTags, ModrinthVersion, MODRINTH_SUPPORTED_LOADERS,
};
mod repair;
#[cfg(test)]
use catalog::parse_optifine_versions;
use catalog::{fetch_optifine_html, normalize_optifine_game_version};
pub use catalog::{
    inspect_latest_profile, load_catalog, load_loader_versions, load_optifine_versions,
};
use repair::*;
pub use repair::{execute_profile_repair, inspect_profile_repair, missing_profile_native_files};

pub fn execute_profile_repair_cancellable<F>(
    plan: ProfileRepairPlan,
    cancellation: InstallCancellation,
    progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    with_install_cancellation(cancellation, || execute_profile_repair(plan, progress))
}

const MPS_API: &str = "https://mps.tlauncher.org/api/";
const MOJANG_MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const TLAUNCHER_VERSION: &str = "2.9361";
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_NATIVE_EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
const DISK_SPACE_SAFETY_MARGIN: u64 = 128 * 1024 * 1024;
pub const OPTIFINE_INSTALLER_LOADER_ID: u64 = u64::MAX - 1;

static DOWNLOAD_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CURRENT_INSTALL_CANCELLATION: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug, Default)]
pub struct InstallCancellation(Arc<AtomicBool>);

impl InstallCancellation {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn enter_scope(&self) -> InstallCancellationScope {
        let previous =
            CURRENT_INSTALL_CANCELLATION.with(|current| current.replace(Some(Arc::clone(&self.0))));
        InstallCancellationScope(previous)
    }
}

struct InstallCancellationScope(Option<Arc<AtomicBool>>);

impl Drop for InstallCancellationScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        CURRENT_INSTALL_CANCELLATION.with(|current| {
            current.replace(previous);
        });
    }
}

fn current_install_cancellation() -> Option<InstallCancellation> {
    CURRENT_INSTALL_CANCELLATION.with(|current| {
        current
            .borrow()
            .as_ref()
            .map(|token| InstallCancellation(Arc::clone(token)))
    })
}

fn check_install_cancelled() -> Result<(), String> {
    if CURRENT_INSTALL_CANCELLATION.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|token| token.load(Ordering::Acquire))
    }) {
        Err(t("install.error.cancelled").to_owned())
    } else {
        Ok(())
    }
}

fn with_install_cancellation<T>(
    cancellation: InstallCancellation,
    action: impl FnOnce() -> T,
) -> T {
    let _scope = cancellation.enter_scope();
    action()
}

pub(in crate::versions) fn copy_with_install_cancellation(
    mut input: impl Read,
    mut output: impl Write,
) -> Result<u64, String> {
    let mut buffer = [0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        check_install_cancelled()?;
        let count = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            check_install_cancelled()?;
            return Ok(copied);
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| error.to_string())?;
        copied = copied
            .checked_add(count as u64)
            .ok_or("Copied byte count overflow")?;
    }
}

#[derive(Clone, Debug)]
pub struct Catalog {
    pub loader_types: Vec<LoaderType>,
    pub game_versions: HashMap<u64, Vec<GameVersion>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoaderType {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameVersion {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoaderVersion {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub maturity: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CreateSpec {
    pub name: String,
    pub loader_type: LoaderType,
    pub game_version: GameVersion,
    pub loader_version: LoaderVersion,
    pub use_launcher_memory: bool,
    pub memory_mb: u32,
    pub tl_skin_cape: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ModpackVersionInfo {
    pub game_version: String,
    pub loader: String,
    pub loader_version: String,
}

#[derive(Clone, Debug)]
pub struct InstallProgress {
    pub stage: String,
    pub completed: usize,
    pub total: usize,
    pub detail: String,
    pub fraction: f32,
}

#[derive(Debug, Deserialize)]
struct TlauncherVersionValue {
    value: String,
}

#[derive(Debug, Deserialize)]
struct MojangManifest {
    versions: Vec<MojangVersionRef>,
}

#[derive(Debug, Deserialize)]
struct MojangVersionRef {
    id: String,
    url: String,
    sha1: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadInfo {
    sha1: Option<String>,
    size: Option<u64>,
    url: String,
    path: Option<String>,
}

type NativeDownloadItem = (DownloadInfo, bool, Option<Vec<String>>);
type LibraryDownloadItems = (Vec<NativeDownloadItem>, Option<Vec<String>>);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetIndexInfo {
    id: String,
    url: String,
    sha1: Option<String>,
    size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct AssetIndex {
    objects: HashMap<String, AssetObject>,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: Option<u64>,
}

#[derive(Clone, Debug)]
struct DownloadJob {
    url: String,
    destination: PathBuf,
    sha1: Option<String>,
    size: Option<u64>,
    detail: String,
    native_excludes: Option<Vec<String>>,
}

struct SkinCapePreflight {
    metadata: Value,
    jobs: Vec<DownloadJob>,
}

#[derive(Clone, Copy)]
struct DownloadProgress<'a> {
    stage: &'a str,
    index: usize,
    total: usize,
}

#[derive(Clone, Debug)]
struct NativeExtraction {
    archive: PathBuf,
    excludes: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct ProfileRepairPlan {
    version_id: String,
    missing_files: usize,
    download_bytes: u64,
    unknown_size_files: usize,
    required_space_bytes: u64,
    files: Vec<DownloadJob>,
    native_extractions: Vec<NativeExtraction>,
    natives_dir: PathBuf,
    runtime_java: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DiskSpaceEstimate {
    known_download_bytes: u64,
    unknown_size_files: usize,
    required_space_bytes: u64,
}

impl ProfileRepairPlan {
    pub fn version_id(&self) -> &str {
        &self.version_id
    }

    pub fn missing_files(&self) -> usize {
        self.missing_files
    }

    pub fn download_bytes(&self) -> u64 {
        self.download_bytes
    }

    pub fn unknown_size_files(&self) -> usize {
        self.unknown_size_files
    }

    pub fn required_space_bytes(&self) -> u64 {
        self.required_space_bytes
    }
}

#[derive(Debug, Deserialize)]
struct RuntimeConfiguration {
    #[serde(rename = "windows-x64")]
    windows_x64: HashMap<String, Vec<RuntimeConfigurationEntry>>,
}

#[derive(Debug, Deserialize)]
struct RuntimeConfigurationEntry {
    manifest: RuntimeManifestReference,
}

#[derive(Debug, Deserialize)]
struct RuntimeManifestReference {
    sha1: String,
    size: u64,
    url: String,
}

#[derive(Debug, Deserialize)]
struct RuntimeManifest {
    files: HashMap<String, RuntimeManifestFile>,
}

#[derive(Debug, Deserialize)]
struct RuntimeManifestFile {
    #[serde(rename = "type")]
    kind: String,
    downloads: Option<RuntimeManifestDownloads>,
}

#[derive(Debug, Deserialize)]
struct RuntimeManifestDownloads {
    raw: Option<DownloadInfo>,
}

enum DownloadMessage {
    Progress(InstallProgress),
    Finished(Result<(), String>),
    WorkerStopped,
}

fn fetch_vanilla_metadata(game_version: &GameVersion, pack_name: &str) -> Result<Value, String> {
    let manifest: MojangManifest = get_json(MOJANG_MANIFEST)?;
    let official = manifest
        .versions
        .iter()
        .find(|version| version.id == game_version.name)
        .ok_or_else(|| tf!("meta.error.minecraft_missing", game = game_version.name))?;
    let expected_hash = official
        .sha1
        .as_deref()
        .ok_or_else(|| t("meta.error.manifest_no_sha1").to_owned())?;
    let mut no_progress = |_| {};
    let bytes = get_bytes(
        &require_https_url(&official.url)?,
        None,
        None,
        t("meta.stage.official_metadata"),
        &mut no_progress,
    )?;
    verify_sha1(&bytes, expected_hash, t("meta.label.official_metadata"))?;
    let mut metadata: Value = serde_json::from_slice(&bytes)
        .map_err(|error| tf!("meta.error.invalid_json", error = error))?;
    normalize_metadata_arguments(&mut metadata);
    metadata["id"] = Value::String(pack_name.to_owned());
    metadata["type"] = Value::String("modified".to_owned());
    metadata["jar"] = Value::String(game_version.name.clone());
    Ok(metadata)
}

fn parse_tlauncher_metadata(metadata: &str) -> Result<Value, String> {
    let bytes = metadata.as_bytes();
    let mut normalized = String::with_capacity(metadata.len());
    let mut copied_until = 0;
    let mut cursor = 0;

    while cursor < bytes.len() {
        if bytes[cursor] != b'"' {
            cursor += 1;
            continue;
        }
        let key_start = cursor;
        cursor += 1;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'\\' => cursor = (cursor + 2).min(bytes.len()),
                b'"' => {
                    cursor += 1;
                    break;
                }
                _ => cursor += 1,
            }
        }
        if &metadata[key_start..cursor] != "\"inheritsFrom\"" {
            continue;
        }

        let mut value_start = cursor;
        while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
            value_start += 1;
        }
        if bytes.get(value_start) != Some(&b':') {
            continue;
        }
        value_start += 1;
        while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
            value_start += 1;
        }
        if !bytes.get(value_start).is_some_and(u8::is_ascii_digit) {
            continue;
        }

        let mut value_end = value_start;
        while value_end < bytes.len()
            && (bytes[value_end].is_ascii_digit() || bytes[value_end] == b'.')
        {
            value_end += 1;
        }
        let version = &metadata[value_start..value_end];
        let dot_count = version.bytes().filter(|byte| *byte == b'.').count();
        let valid_boundary = bytes
            .get(value_end)
            .is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b',' | b'}' | b']'));
        if dot_count >= 2 && valid_boundary && !version.ends_with('.') {
            normalized.push_str(&metadata[copied_until..value_start]);
            normalized.push('"');
            normalized.push_str(version);
            normalized.push('"');
            copied_until = value_end;
            cursor = value_end;
        }
    }
    normalized.push_str(&metadata[copied_until..]);
    serde_json::from_str(&normalized)
        .map_err(|error| tf!("meta.error.loader_invalid_json", error = error))
}

fn fetch_combined_metadata(
    loader_type: &LoaderType,
    game_version: &GameVersion,
    loader_version: &LoaderVersion,
    pack_name: &str,
) -> Result<Value, String> {
    if loader_type.id == 0 {
        return fetch_vanilla_metadata(game_version, pack_name);
    }
    let remote: TlauncherVersionValue = get_json(&format!(
        "{MPS_API}minecraftversiontypes/{}/baseversion/{}",
        loader_type.id, loader_version.id
    ))?;
    let mut combined = parse_tlauncher_metadata(&remote.value)?;
    let manifest: MojangManifest = get_json(MOJANG_MANIFEST)?;
    let official = manifest
        .versions
        .iter()
        .find(|version| version.id == game_version.name)
        .ok_or_else(|| tf!("meta.error.minecraft_missing", game = game_version.name))?;
    let expected_hash = official
        .sha1
        .as_deref()
        .ok_or_else(|| t("meta.error.manifest_no_sha1").to_owned())?;
    let url = require_https_url(&official.url)?;
    let mut no_progress = |_| {};
    let metadata_bytes = get_bytes(
        &url,
        None,
        None,
        t("meta.stage.official_metadata"),
        &mut no_progress,
    )?;
    verify_sha1(
        &metadata_bytes,
        expected_hash,
        t("meta.label.official_metadata"),
    )?;
    let base_metadata: Value = serde_json::from_slice(&metadata_bytes)
        .map_err(|error| tf!("meta.error.invalid_json", error = error))?;
    merge_version_metadata(&mut combined, base_metadata, pack_name, &game_version.name)?;
    Ok(combined)
}

#[allow(dead_code)]
pub fn create_modpack<F>(minecraft_dir: &Path, spec: &CreateSpec, progress: F) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    create_modpack_cancellable(minecraft_dir, spec, InstallCancellation::new(), progress)
}

pub fn create_modpack_cancellable<F>(
    minecraft_dir: &Path,
    spec: &CreateSpec,
    cancellation: InstallCancellation,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let _cancellation_scope = cancellation.enter_scope();
    validate_pack_name(&spec.name)?;
    if spec.memory_mb < 512 {
        return Err(t("install.error.memory_too_low").to_owned());
    }
    let versions_dir = minecraft_dir.join("versions");
    let final_dir = versions_dir.join(&spec.name);
    if final_dir.exists() {
        return Err(tf!("install.error.version_exists", name = spec.name));
    }
    fs::create_dir_all(&versions_dir)
        .map_err(|error| tf!("install.error.open_versions_folder", error = error))?;
    let stage_dir = versions_dir.join(format!(".{}.installing-{}", spec.name, unique_suffix()));
    fs::create_dir(&stage_dir)
        .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;

    let result = create_modpack_inner(minecraft_dir, &stage_dir, spec, &mut progress);
    let result = match result {
        Ok(()) => {
            if let Err(error) = check_install_cancelled() {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(error);
            }
            if let Err(error) = fs::rename(&stage_dir, &final_dir) {
                let _ = fs::remove_dir_all(&stage_dir);
                return Err(tf!("install.error.finalize_pack_folder", error = error));
            }
            progress(InstallProgress {
                stage: t("progress.stage.complete").to_owned(),
                completed: 1,
                total: 1,
                detail: tf!("progress.detail.installed", name = spec.name),
                fraction: 1.0,
            });
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&stage_dir);
            Err(error)
        }
    };
    result
}

#[allow(dead_code)]
pub fn create_optifine_installation<F>(
    minecraft_dir: &Path,
    spec: &CreateSpec,
    optifine_file: &str,
    progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    create_optifine_installation_cancellable(
        minecraft_dir,
        spec,
        optifine_file,
        InstallCancellation::new(),
        progress,
    )
}

pub fn create_optifine_installation_cancellable<F>(
    minecraft_dir: &Path,
    spec: &CreateSpec,
    optifine_file: &str,
    cancellation: InstallCancellation,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let _cancellation_scope = cancellation.enter_scope();
    validate_pack_name(&spec.name)?;
    validate_pack_name(&spec.game_version.name)?;
    if spec.memory_mb < 512 {
        return Err(t("install.error.memory_too_low").to_owned());
    }
    if spec.loader_type.id != 0 {
        return Err(t("create.optifine_requires_vanilla").to_owned());
    }
    validate_optifine_file_name(optifine_file)?;
    if !optifine_file_matches_game_version(optifine_file, &spec.game_version.name) {
        return Err(tf!(
            "create.optifine_version_mismatch",
            file = optifine_file,
            game = spec.game_version.name
        ));
    }

    let versions_dir = minecraft_dir.join("versions");
    let final_dir = versions_dir.join(&spec.name);
    if final_dir.exists() {
        return Err(tf!("install.error.version_exists", name = spec.name));
    }
    fs::create_dir_all(&versions_dir)
        .map_err(|error| tf!("install.error.open_versions_folder", error = error))?;
    let stage_dir = versions_dir.join(format!(".{}.installing-{}", spec.name, unique_suffix()));
    fs::create_dir(&stage_dir)
        .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;

    let result = (|| {
        let mut vanilla_spec = spec.clone();
        vanilla_spec.tl_skin_cape = false;
        let runtime_metadata = fetch_combined_metadata(
            &vanilla_spec.loader_type,
            &vanilla_spec.game_version,
            &vanilla_spec.loader_version,
            &vanilla_spec.name,
        )?;
        let java_component = runtime_metadata
            .get("javaVersion")
            .and_then(|java| java.get("component"))
            .and_then(Value::as_str)
            .unwrap_or("java-runtime-epsilon");
        let mut runtime_plan = ProfileRepairPlan {
            version_id: spec.name.clone(),
            missing_files: 0,
            download_bytes: 0,
            unknown_size_files: 0,
            required_space_bytes: 0,
            files: Vec::new(),
            native_extractions: Vec::new(),
            natives_dir: stage_dir.join("natives"),
            runtime_java: None,
        };
        plan_repair_runtime(minecraft_dir, java_component, &mut runtime_plan)?;
        let runtime_estimate = estimate_download_space(&mut runtime_plan.files, 0)?;
        runtime_plan.download_bytes = runtime_estimate.known_download_bytes;
        runtime_plan.unknown_size_files = runtime_estimate.unknown_size_files;
        runtime_plan.required_space_bytes = runtime_estimate.required_space_bytes;

        let installer_urls = optifine_installer_urls(optifine_file)?;
        let installer_candidates = installer_urls
            .iter()
            .map(|url| (url.clone(), probe_download_size(url)))
            .collect::<Vec<_>>();
        let installer_estimate = if installer_candidates.iter().all(|(_, size)| size.is_some()) {
            let largest = installer_candidates
                .iter()
                .filter_map(|(_, size)| *size)
                .max()
                .unwrap_or_default();
            DiskSpaceEstimate {
                known_download_bytes: largest,
                unknown_size_files: 0,
                required_space_bytes: calculate_required_space(largest, 0, 0)?,
            }
        } else {
            DiskSpaceEstimate {
                known_download_bytes: 0,
                unknown_size_files: 1,
                required_space_bytes: calculate_required_space(0, 1, 0)?,
            }
        };
        let client_copy_size = runtime_metadata
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .and_then(|client| client.get("size"))
            .and_then(Value::as_u64);
        let client_copy_estimate = if let Some(size) = client_copy_size {
            if size > MAX_DOWNLOAD_BYTES {
                return Err(tf!(
                    "download.error.too_large",
                    url = "Minecraft client JAR"
                ));
            }
            DiskSpaceEstimate {
                known_download_bytes: size,
                unknown_size_files: 0,
                required_space_bytes: calculate_required_space(size, 0, 0)?,
            }
        } else {
            DiskSpaceEstimate {
                known_download_bytes: 0,
                unknown_size_files: 1,
                required_space_bytes: calculate_required_space(0, 1, 0)?,
            }
        };
        let reserved_estimate = DiskSpaceEstimate {
            known_download_bytes: runtime_estimate
                .known_download_bytes
                .checked_add(installer_estimate.known_download_bytes)
                .and_then(|bytes| bytes.checked_add(client_copy_estimate.known_download_bytes))
                .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
            unknown_size_files: runtime_estimate
                .unknown_size_files
                .checked_add(installer_estimate.unknown_size_files)
                .and_then(|count| count.checked_add(client_copy_estimate.unknown_size_files))
                .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
            required_space_bytes: runtime_estimate
                .required_space_bytes
                .checked_add(installer_estimate.required_space_bytes)
                .and_then(|bytes| bytes.checked_add(client_copy_estimate.required_space_bytes))
                .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
        };
        create_modpack_inner_with_reserve(
            minecraft_dir,
            &stage_dir,
            &vanilla_spec,
            &mut progress,
            reserved_estimate,
        )?;
        let staged_metadata_path = stage_dir.join(format!("{}.json", spec.name));
        let vanilla_metadata: Value = read_json_file(&staged_metadata_path)?;
        execute_profile_repair(runtime_plan, &mut progress)?;
        let java_path = minecraft_dir
            .join("runtime")
            .join(java_component)
            .join("windows")
            .join(java_component)
            .join("bin/java.exe");

        let installer_root = minecraft_dir
            .join(".prplauncher")
            .join(format!("optifine-install-{}", unique_suffix()));
        let installer_jar = installer_root.join(optifine_file);
        fs::create_dir_all(&installer_root)
            .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;
        let install_result = (|| {
            let installer_download_url = download_optifine_installer(
                optifine_file,
                &installer_jar,
                &installer_candidates,
                &mut progress,
            )?;
            let generated_metadata =
                if minecraft_version_uses_optifine_installer(&spec.game_version.name) {
                    let home = installer_root.join("home");
                    let sandbox_minecraft = home.join(".minecraft");
                    let inherited_dir = sandbox_minecraft
                        .join("versions")
                        .join(&spec.game_version.name);
                    fs::create_dir_all(&inherited_dir)
                        .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;
                    let mut inherited_metadata = vanilla_metadata.clone();
                    inherited_metadata["id"] = Value::String(spec.game_version.name.clone());
                    inherited_metadata["type"] = Value::String("release".to_owned());
                    write_json_atomically(
                        &inherited_dir.join(format!("{}.json", spec.game_version.name)),
                        &inherited_metadata,
                    )?;
                    fs::copy(
                        stage_dir.join(format!("{}.jar", spec.name)),
                        inherited_dir.join(format!("{}.jar", spec.game_version.name)),
                    )
                    .map_err(|error| {
                        tf!(
                            "file.error.write",
                            path = inherited_dir.display(),
                            error = error
                        )
                    })?;
                    write_json_atomically(
                        &sandbox_minecraft.join("launcher_profiles.json"),
                        &json!({"profiles": {}, "settings": {}, "version": 3}),
                    )?;

                    let major = vanilla_metadata
                        .get("javaVersion")
                        .and_then(|java| java.get("majorVersion"))
                        .and_then(Value::as_u64)
                        .unwrap_or(8);
                    notify(
                        &mut progress,
                        t("progress.stage.optifine_install"),
                        0,
                        1,
                        t("progress.detail.running_optifine_installer"),
                    );
                    let installer_log = installer_root.join("optifine-installer.log");
                    let log_stdout = File::create(&installer_log).map_err(|error| {
                        tf!(
                            "file.error.write",
                            path = installer_log.display(),
                            error = error
                        )
                    })?;
                    let log_stderr = log_stdout.try_clone().map_err(|error| {
                        tf!(
                            "file.error.write",
                            path = installer_log.display(),
                            error = error
                        )
                    })?;
                    let mut command = Command::new(&java_path);
                    if major >= 9 {
                        command.arg("--add-exports");
                        command.arg(
                            "cpw.mods.bootstraplauncher/cpw.mods.bootstraplauncher=ALL-UNNAMED",
                        );
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        const CREATE_NO_WINDOW: u32 = 0x08000000;
                        command.creation_flags(CREATE_NO_WINDOW);
                    }
                    let child = command
                        .arg(format!("-Duser.home={}", home.display()))
                        .arg("-cp")
                        .arg(&installer_jar)
                        .arg("optifine.Installer")
                        .current_dir(&home)
                        .env("APPDATA", &home)
                        .stdout(Stdio::from(log_stdout))
                        .stderr(Stdio::from(log_stderr))
                        .spawn()
                        .map_err(|error| tf!("create.optifine_installer_failed", error = error))?;
                    let (status, timed_out) = wait_for_optifine_installer(child)?;
                    if timed_out {
                        let details = installer_log_tail(&installer_log);
                        return Err(tf!(
                            "create.optifine_installer_failed",
                            error =
                                format!("{}\n{}", t("create.optifine_installer_timeout"), details)
                        ));
                    }
                    if !status.success() {
                        return Err(tf!(
                            "create.optifine_installer_failed",
                            error = format!(
                                "exit status {}\n{}",
                                status.code().unwrap_or(-1),
                                installer_log_tail(&installer_log)
                            )
                        ));
                    }
                    let generated = find_generated_optifine_metadata(&sandbox_minecraft)?;
                    copy_directory_contents(
                        &sandbox_minecraft.join("libraries"),
                        &minecraft_dir.join("libraries"),
                    )?;
                    generated
                } else {
                    let legacy = legacy_optifine_metadata(
                        optifine_file,
                        &installer_jar,
                        &installer_download_url,
                    )?;
                    materialize_legacy_optifine_library(minecraft_dir, &legacy, &installer_jar)?;
                    legacy
                };
            let mut metadata = generated_metadata;
            merge_version_metadata(
                &mut metadata,
                vanilla_metadata,
                &spec.name,
                &spec.game_version.name,
            )?;
            complete_optifine_library_metadata(
                &mut metadata,
                &minecraft_dir.join("libraries"),
                &installer_jar,
                &installer_download_url,
            )?;
            metadata["id"] = Value::String(spec.name.clone());
            if let Some(object) = metadata.as_object_mut() {
                object.remove("inheritsFrom");
                object.remove("jar");
                object.remove("minecraftArguments");
            }
            let libraries = metadata
                .get("libraries")
                .and_then(Value::as_array)
                .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
            if !libraries.iter().any(|library| {
                library
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.starts_with("optifine:OptiFine:"))
            }) {
                return Err(t("create.optifine_installer_no_library").to_owned());
            }
            finalize_optifine_metadata(&mut metadata);
            write_json_atomically(&staged_metadata_path, &metadata)?;

            let staged_additional_path = stage_dir.join("TLauncherAdditional.json");
            if !staged_additional_path.is_file() {
                return Err(t("install.error.final_validation").to_owned());
            }
            if spec.tl_skin_cape {
                set_tl_skin_cape_in_pack_dir(&stage_dir, true, false)?;
            }
            let jar_path = stage_dir.join(format!("{}.jar", spec.name));
            if !jar_path.is_file()
                || !staged_metadata_path.is_file()
                || !stage_dir.join("natives").is_dir()
            {
                return Err(t("install.error.final_validation").to_owned());
            }
            check_install_cancelled()?;
            fs::rename(&stage_dir, &final_dir)
                .map_err(|error| tf!("install.error.finalize_pack_folder", error = error))?;
            progress(InstallProgress {
                stage: t("progress.stage.complete").to_owned(),
                completed: 1,
                total: 1,
                detail: tf!("progress.detail.installed", name = spec.name),
                fraction: 1.0,
            });
            Ok(())
        })();
        let _ = fs::remove_dir_all(&installer_root);
        install_result
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    result
}

fn minecraft_version_uses_optifine_installer(version: &str) -> bool {
    if version.contains('w') {
        return true;
    }
    let mut components = version.split('.');
    let Some(major) = components.next().and_then(|part| {
        part.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u32>()
            .ok()
    }) else {
        return true;
    };
    let minor = components
        .next()
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u32>()
        .unwrap_or_default();
    major > 1 || (major == 1 && minor >= 14)
}

fn installer_log_tail(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(64 * 1024);
    String::from_utf8_lossy(&bytes[start..])
        .lines()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_for_optifine_installer(
    mut child: std::process::Child,
) -> Result<(std::process::ExitStatus, bool), String> {
    let started = Instant::now();
    loop {
        if let Err(error) = check_install_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok((status, false)),
            Ok(None) if started.elapsed() < Duration::from_secs(20 * 60) => {
                thread::sleep(Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let status = child
                    .wait()
                    .map_err(|error| tf!("create.optifine_installer_failed", error = error))?;
                return Ok((status, true));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tf!("create.optifine_installer_failed", error = error));
            }
        }
    }
}

fn materialize_legacy_optifine_library(
    minecraft_dir: &Path,
    metadata: &Value,
    installer_jar: &Path,
) -> Result<(), String> {
    let library = metadata
        .get("libraries")
        .and_then(Value::as_array)
        .and_then(|libraries| {
            libraries.iter().find(|library| {
                library
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.starts_with("optifine:OptiFine:"))
            })
        })
        .ok_or_else(|| t("create.optifine_installer_no_library").to_owned())?;
    let download = parse_download_info(
        library
            .get("downloads")
            .and_then(|downloads| downloads.get("artifact"))
            .cloned(),
    )
    .ok_or_else(|| t("create.optifine_installer_no_library").to_owned())?;
    let destination = minecraft_dir
        .join("libraries")
        .join(library_relative_path(library, &download)?);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| tf!("download.error.create_folder", error = error))?;
    }
    fs::copy(installer_jar, &destination).map_err(|error| {
        tf!(
            "file.error.write",
            path = destination.display(),
            error = error
        )
    })?;
    Ok(())
}

fn complete_optifine_library_metadata(
    metadata: &mut Value,
    libraries_dir: &Path,
    installer_jar: &Path,
    installer_download_url: &str,
) -> Result<(), String> {
    let installer_hash = hash_file(installer_jar)?;
    let libraries = metadata
        .get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
    for library in libraries {
        let Some(name) = library.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !name.starts_with("optifine:") {
            continue;
        }
        let Some(name) = library
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let download = parse_download_info(
            library
                .get("downloads")
                .and_then(|downloads| downloads.get("artifact"))
                .cloned(),
        )
        .or_else(|| parse_download_info(library.get("artifact").cloned()))
        .or_else(|| fallback_library_download(library, None).ok())
        .ok_or_else(|| tf!("library.error.no_artifact_download", name = name))?;
        let relative = library_relative_path(library, &download)?;
        let artifact_path = libraries_dir.join(&relative);
        let artifact_metadata = fs::symlink_metadata(&artifact_path).map_err(|error| {
            tf!(
                "file.error.read",
                path = artifact_path.display(),
                error = error
            )
        })?;
        if artifact_metadata.file_type().is_symlink() || !artifact_metadata.is_file() {
            return Err(tf!(
                "file.error.read",
                path = artifact_path.display(),
                error = "not a regular file"
            ));
        }
        let sha1 = hash_file(&artifact_path)?;
        let size = artifact_metadata.len();
        let relative_url_path = relative.to_string_lossy().replace('\\', "/");
        let url = if name.starts_with("optifine:OptiFine:") && sha1 == installer_hash {
            installer_download_url.to_owned()
        } else {
            format!("https://cdn-res.tlauncher.org/libraries/{relative_url_path}")
        };
        if !url.starts_with("https://") {
            return Err(tf!("file.error.https_only", url = url));
        }
        if !library.get("downloads").is_some_and(Value::is_object) {
            library["downloads"] = json!({});
        }
        library["downloads"]["artifact"] = json!({
            "path": relative_url_path,
            "url": url,
            "sha1": sha1,
            "size": size
        });
    }
    Ok(())
}

fn legacy_optifine_metadata(
    file_name: &str,
    installer_jar: &Path,
    download_url: &str,
) -> Result<Value, String> {
    validate_optifine_file_name(file_name)?;
    let version = file_name
        .strip_prefix("preview_")
        .unwrap_or(file_name)
        .strip_prefix("OptiFine_")
        .and_then(|name| name.strip_suffix(".jar"))
        .ok_or_else(|| t("create.optifine_invalid_file").to_owned())?;
    let path = format!("optifine/OptiFine/{version}/OptiFine-{version}.jar");
    let size = fs::metadata(installer_jar)
        .map_err(|error| {
            tf!(
                "file.error.read",
                path = installer_jar.display(),
                error = error
            )
        })?
        .len();
    let sha1 = hash_file(installer_jar)?;
    Ok(json!({
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": [
            {
                "name": format!("optifine:OptiFine:{version}"),
                "downloads": {
                    "artifact": {
                        "path": path,
                        "url": download_url,
                        "sha1": sha1,
                        "size": size
                    }
                }
            },
            {"name": "net.minecraft:launchwrapper:1.12"}
        ],
        "arguments": {
            "game": ["--tweakClass", "optifine.OptiFineTweaker"],
            "jvm": []
        }
    }))
}

fn optifine_file_matches_game_version(file_name: &str, game_version: &str) -> bool {
    file_name
        .strip_prefix("preview_")
        .unwrap_or(file_name)
        .strip_prefix("OptiFine_")
        .and_then(|name| name.strip_suffix(".jar"))
        .and_then(|name| name.split_once("_HD_U").map(|(game, _)| game))
        .is_some_and(|game| normalize_optifine_game_version(game) == game_version)
}

fn validate_optifine_file_name(file_name: &str) -> Result<(), String> {
    if !(file_name.starts_with("OptiFine_") || file_name.starts_with("preview_OptiFine_"))
        || !file_name.ends_with(".jar")
        || !file_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err(t("create.optifine_invalid_file").to_owned());
    }
    Ok(())
}

fn optifine_installer_urls(file_name: &str) -> Result<Vec<String>, String> {
    validate_optifine_file_name(file_name)?;
    let page_url = format!("https://optifine.net/adloadx?f={file_name}");
    let page = fetch_optifine_html(&page_url)?.replace("&amp;", "&");
    let direct = page.find("downloadx?f=").map(|index| {
        let rest = &page[index..];
        let end = rest
            .find(|character: char| {
                character == '\"'
                    || character == '\''
                    || character == '<'
                    || character.is_whitespace()
            })
            .unwrap_or(rest.len());
        rest[..end].to_owned()
    });
    let mut urls = Vec::new();
    if let Some(direct) = direct {
        urls.push(format!(
            "https://optifine.net/{}",
            direct.trim_start_matches('/')
        ));
    }
    urls.push(format!("https://optifine.net/downloadx?f={file_name}"));
    urls.dedup();
    Ok(urls)
}

fn download_optifine_installer<F>(
    file_name: &str,
    destination: &Path,
    urls: &[(String, Option<u64>)],
    progress: &mut F,
) -> Result<String, String>
where
    F: FnMut(InstallProgress),
{
    notify(
        progress,
        t("progress.stage.optifine_installer"),
        0,
        1,
        file_name,
    );

    let mut errors = Vec::new();
    for (url, expected_size) in urls {
        let _ = fs::remove_file(destination);
        match download_to_file(
            url,
            destination,
            None,
            *expected_size,
            DownloadProgress {
                stage: t("progress.stage.optifine_installer"),
                index: 0,
                total: 1,
            },
            progress,
        ) {
            Ok(()) => match File::open(destination) {
                Ok(file) => match ZipArchive::new(file) {
                    Ok(mut archive) => {
                        if archive.by_name("optifine/Installer.class").is_ok() {
                            return Ok(url.clone());
                        }
                        errors.push(t("create.optifine_invalid_installer").to_owned());
                    }
                    Err(_) => errors.push(t("create.optifine_invalid_installer").to_owned()),
                },
                Err(error) => errors.push(tf!(
                    "file.error.read",
                    path = destination.display(),
                    error = error
                )),
            },
            Err(error) => errors.push(error),
        }
    }
    let _ = fs::remove_file(destination);
    Err(tf!(
        "create.optifine_download_failed",
        error = errors.join("\n")
    ))
}

fn find_generated_optifine_metadata(minecraft_dir: &Path) -> Result<Value, String> {
    let versions_dir = minecraft_dir.join("versions");
    let entries = fs::read_dir(&versions_dir).map_err(|error| {
        tf!(
            "file.error.read",
            path = versions_dir.display(),
            error = error
        )
    })?;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let path = entry.path().join(format!("{id}.json"));
        let Ok(metadata) = read_json_file::<Value>(&path) else {
            continue;
        };
        let has_optifine = metadata
            .get("libraries")
            .and_then(Value::as_array)
            .is_some_and(|libraries| {
                libraries.iter().any(|library| {
                    library
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.starts_with("optifine:OptiFine:"))
                })
            });
        if has_optifine {
            return Ok(metadata);
        }
    }
    Err(t("create.optifine_installer_no_profile").to_owned())
}

fn copy_directory_contents(source: &Path, destination: &Path) -> Result<(), String> {
    if !source.exists() {
        return Ok(());
    }
    let source_metadata = fs::symlink_metadata(source)
        .map_err(|error| tf!("file.error.read", path = source.display(), error = error))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(tf!(
            "file.error.read",
            path = source.display(),
            error = "not a regular folder"
        ));
    }
    fs::create_dir_all(destination)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    for entry in fs::read_dir(source)
        .map_err(|error| tf!("file.error.read", path = source.display(), error = error))?
    {
        let entry = entry
            .map_err(|error| tf!("file.error.read", path = source.display(), error = error))?;
        let source_path = entry.path();
        let target_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path).map_err(|error| {
            tf!(
                "file.error.read",
                path = source_path.display(),
                error = error
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(tf!(
                "file.error.read",
                path = source_path.display(),
                error = "symbolic links are not allowed"
            ));
        } else if metadata.is_dir() {
            copy_directory_contents(&source_path, &target_path)?;
        } else if metadata.is_file() {
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| tf!("download.error.create_folder", error = error))?;
            }
            fs::copy(&source_path, &target_path).map_err(|error| {
                tf!(
                    "file.error.write",
                    path = target_path.display(),
                    error = error
                )
            })?;
        }
    }
    Ok(())
}

fn finalize_optifine_metadata(metadata: &mut Value) {
    metadata["mainClass"] = Value::String("net.minecraft.launchwrapper.Launch".to_owned());
    normalize_metadata_arguments(metadata);
    ensure_optifine_tweaker_first(metadata);
}

fn ensure_optifine_tweaker_first(metadata: &mut Value) {
    let Some(game) = metadata
        .get_mut("arguments")
        .and_then(|arguments| arguments.get_mut("game"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut tokens = Vec::new();
    let mut needs_fallback = false;
    for argument in game.iter() {
        if let Some(value) = argument.as_str() {
            tokens.push(value.to_owned());
        } else if let Some(values) = argument.get("values").and_then(Value::as_array) {
            if argument.get("rules").is_some() || !values.iter().all(Value::is_string) {
                needs_fallback = true;
                break;
            }
            tokens.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
        } else {
            needs_fallback = true;
            break;
        }
    }
    if needs_fallback {
        game.insert(
            0,
            json!({"values": ["--tweakClass", "optifine.OptiFineTweaker"]}),
        );
        return;
    }
    let mut tweaks = Vec::new();
    let mut other = Vec::new();
    let mut insertion = None;
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index] == "--tweakClass" {
            insertion.get_or_insert(other.len());
            if let Some(class_name) = tokens.get(index + 1) {
                if class_name != "net.minecraft.launchwrapper.VanillaTweaker" {
                    tweaks.push(class_name.clone());
                }
                index += 2;
                continue;
            }
        }
        other.push(tokens[index].clone());
        index += 1;
    }
    tweaks.retain(|class_name| class_name != "optifine.OptiFineTweaker");
    tweaks.insert(0, "optifine.OptiFineTweaker".to_owned());
    let mut seen = HashSet::new();
    tweaks.retain(|class_name| seen.insert(class_name.clone()));
    let position = insertion.unwrap_or(0).min(other.len());
    let mut ordered = Vec::with_capacity(other.len() + tweaks.len() * 2);
    ordered.extend(other.drain(..position));
    for class_name in tweaks {
        ordered.push("--tweakClass".to_owned());
        ordered.push(class_name);
    }
    ordered.extend(other);
    *game = ordered.into_iter().map(Value::String).collect();
}

fn merge_optifine_profile_libraries(base: &[Value], profile: &[Value]) -> Vec<Value> {
    let mut libraries = base.to_vec();
    for source in profile {
        let Some(name) = source.get("name").and_then(Value::as_str) else {
            continue;
        };
        let mut source = source.clone();
        if let Some(artifact) = source.get("artifact").cloned() {
            if !source.get("downloads").is_some_and(Value::is_object) {
                source["downloads"] = json!({});
            }
            if source["downloads"].get("artifact").is_none() {
                source["downloads"]["artifact"] = artifact;
            }
        }
        if let Some(existing) = libraries
            .iter_mut()
            .find(|library| library.get("name").and_then(Value::as_str) == Some(name))
        {
            if let (Some(existing), Some(source)) = (existing.as_object_mut(), source.as_object()) {
                for (key, value) in source {
                    existing.insert(key.clone(), value.clone());
                }
            }
        } else {
            libraries.push(source);
        }
    }
    deduplicate_libraries(&mut libraries);
    libraries
}

const TL_SKIN_CAPE_MOD_ID: u64 = 10_000_020;
const TL_SKIN_CAPE_MOD_UUID: &str = "cd3ef9ea-62dd-11e6-b39e-002590a1379b";
const TLAUNCHER_LIBRARIES_INDEX: &str =
    "https://repo.tlauncher.org/update/downloads/libraries/org/tlauncher/authlib/libraries-1.7.json";
const VANILLA_SKIN_MARKER: &str = "prplauncherVanillaSkinCape";

fn find_vanilla_skin_descriptor(game_version: &str) -> Result<Option<Value>, String> {
    let catalog: Value = get_json(TLAUNCHER_LIBRARIES_INDEX)?;
    Ok(catalog
        .get("libraries")
        .and_then(Value::as_array)
        .and_then(|libraries| {
            libraries.iter().find(|library| {
                library
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.starts_with("org.tlauncher:tl_skin_cape_"))
                    && library
                        .get("supports")
                        .and_then(Value::as_array)
                        .is_some_and(|versions| {
                            versions
                                .iter()
                                .any(|version| version.as_str() == Some(game_version))
                        })
                    && library
                        .get("accountTypes")
                        .and_then(Value::as_array)
                        .is_some_and(|types| {
                            types.iter().any(|kind| kind.as_str() == Some("TLAUNCHER"))
                        })
            })
        })
        .cloned())
}

fn vanilla_skin_library_entries(descriptor: &Value) -> Result<Vec<Value>, String> {
    let mut entries = Vec::new();
    let mut add_entry = |source: &Value| -> Result<(), String> {
        let name = source
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let artifact = source
            .get("artifact")
            .cloned()
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        entries.push(json!({
            "name": name,
            "downloads": {"artifact": artifact}
        }));
        Ok(())
    };
    add_entry(descriptor)?;
    if let Some(requires) = descriptor.get("requires").and_then(Value::as_array) {
        for required in requires {
            add_entry(required)?;
        }
    }
    let mut names = HashSet::new();
    entries.retain(|entry| {
        entry
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| names.insert(name.to_owned()))
    });
    Ok(entries)
}

fn maven_library_key(value: &Value) -> Option<(String, String)> {
    let name = value.get("name")?.as_str()?;
    let mut parts = name.split(':');
    Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
}

fn vanilla_skin_library_entries_for_profile(
    descriptor: &Value,
    profile_libraries: &[Value],
) -> Result<Vec<Value>, String> {
    let mut entries = vanilla_skin_library_entries(descriptor)?;
    let descriptor_key = maven_library_key(&entries[0]);
    entries.retain(|entry| {
        let key = maven_library_key(entry);
        if key == descriptor_key {
            return true;
        }
        !profile_libraries
            .iter()
            .filter_map(maven_library_key)
            .any(|existing| Some(existing) == key)
    });
    Ok(entries)
}

fn is_allowed_vanilla_skin_library_url(url: &str) -> bool {
    url.starts_with("https://cdn-res.tlauncher.org/libraries/")
        || url.starts_with("https://libraries.minecraft.net/")
}

fn vanilla_skin_library_job(minecraft_dir: &Path, library: &Value) -> Result<DownloadJob, String> {
    let download: DownloadInfo = serde_json::from_value(
        library
            .get("downloads")
            .and_then(|downloads| downloads.get("artifact"))
            .cloned()
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?,
    )
    .map_err(|error| tf!("install.error.skin_mod_invalid_metadata", error = error))?;
    let sha1 = download
        .sha1
        .as_deref()
        .filter(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?
        .to_owned();
    let size = download
        .size
        .filter(|size| *size > 0 && *size <= MAX_DOWNLOAD_BYTES)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let url = require_https_url(&download.url)?;
    if !is_allowed_vanilla_skin_library_url(&url) {
        return Err(tf!("install.error.skin_mod_library_host", url = url));
    }
    let destination = minecraft_dir
        .join("libraries")
        .join(library_relative_path(library, &download)?);
    Ok(DownloadJob {
        url,
        destination,
        sha1: Some(sha1),
        size: Some(size),
        detail: t("progress.stage.skin_mod").to_owned(),
        native_excludes: None,
    })
}

fn plan_skin_cape_downloads(
    minecraft_dir: &Path,
    version_dir: &Path,
    spec: &CreateSpec,
    profile_libraries: &[Value],
) -> Result<Option<SkinCapePreflight>, String> {
    if spec.loader_type.id == 0 {
        let Some(metadata) = find_vanilla_skin_descriptor(&spec.game_version.name)? else {
            return Ok(None);
        };
        let entries = vanilla_skin_library_entries_for_profile(&metadata, profile_libraries)?;
        let jobs = entries
            .iter()
            .map(|library| vanilla_skin_library_job(minecraft_dir, library))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Some(SkinCapePreflight { metadata, jobs }));
    }

    let url = format!(
        "{MPS_API}client/gameentities/{TL_SKIN_CAPE_MOD_ID}/installing?gameversion={}&minecraftVersionType={}&type=MOD",
        spec.game_version.id, spec.loader_type.id
    );
    let Some(entity) = get_json_optional_404::<Value>(&url)? else {
        return Ok(None);
    };
    if entity.get("id").and_then(Value::as_u64) != Some(TL_SKIN_CAPE_MOD_ID) {
        return Err(t("install.error.skin_mod_invalid_metadata").to_owned());
    }
    let Some(mod_version) = entity.get("version") else {
        return Ok(None);
    };
    let compatible_game = mod_version
        .get("gameVersionsDTO")
        .and_then(Value::as_array)
        .is_some_and(|versions| {
            versions.iter().any(|version| {
                version.get("id").and_then(Value::as_u64) == Some(spec.game_version.id)
            })
        });
    let compatible_loader = mod_version
        .get("minecraftVersionTypes")
        .and_then(Value::as_array)
        .is_some_and(|loaders| {
            loaders
                .iter()
                .any(|loader| loader.get("id").and_then(Value::as_u64) == Some(spec.loader_type.id))
        });
    if !compatible_game || !compatible_loader {
        return Ok(None);
    }
    let metadata = mod_version
        .get("metadata")
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let relative_mod_path = metadata
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let mod_path = safe_tl_skin_mod_path(relative_mod_path)?;
    let sha1 = metadata
        .get("sha1")
        .and_then(Value::as_str)
        .filter(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let size = metadata
        .get("size")
        .and_then(Value::as_u64)
        .filter(|size| *size > 0 && *size <= MAX_DOWNLOAD_BYTES)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let relative_url = metadata
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("/mods/"))
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    safe_tl_skin_mod_path(relative_url.trim_start_matches('/'))?;
    let url = format!("https://tlmods.org/files{relative_url}");
    Ok(Some(SkinCapePreflight {
        metadata: entity.clone(),
        jobs: vec![DownloadJob {
            url,
            destination: version_dir.join(mod_path),
            sha1: Some(sha1.to_owned()),
            size: Some(size),
            detail: t("progress.stage.skin_mod").to_owned(),
            native_excludes: None,
        }],
    }))
}

fn download_vanilla_skin_libraries(version_dir: &Path, entries: &[Value]) -> Result<(), String> {
    let minecraft_dir = version_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let jobs = entries
        .iter()
        .map(|library| vanilla_skin_library_job(minecraft_dir, library))
        .collect::<Result<Vec<_>, _>>()?;
    let required_bytes = jobs.iter().fold(0u64, |required, job| {
        if file_matches_download(
            &job.destination,
            job.sha1.as_deref().unwrap_or_default(),
            job.size,
        ) {
            required
        } else {
            required.saturating_add(job.size.unwrap_or_default())
        }
    });
    check_available_disk_space(minecraft_dir, required_bytes)?;
    let mut no_progress = |_| {};
    let total = jobs.len();
    for (index, job) in jobs.into_iter().enumerate() {
        download_to_file(
            &job.url,
            &job.destination,
            job.sha1.as_deref(),
            job.size,
            DownloadProgress {
                stage: t("progress.stage.skin_mod"),
                index,
                total,
            },
            &mut no_progress,
        )?;
    }
    Ok(())
}

fn append_vanilla_skin_arguments(
    arguments: &mut Value,
    descriptor_arguments: &Value,
    kind: &str,
) -> Result<Vec<Value>, String> {
    let descriptor_key = kind.to_ascii_uppercase();
    let empty_additions = Vec::new();
    let additions = descriptor_arguments
        .get(&descriptor_key)
        .map(|value| {
            value
                .as_array()
                .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())
        })
        .transpose()?
        .unwrap_or(&empty_additions);
    let arguments = arguments
        .as_object_mut()
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let target = arguments
        .entry(kind.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let mut appended = Vec::new();
    for addition in additions {
        if !target.contains(addition) {
            target.push(addition.clone());
            appended.push(addition.clone());
        }
    }
    Ok(appended)
}

fn apply_vanilla_skin_descriptor(
    version: &mut Value,
    additional: &mut Value,
    descriptor: &Value,
) -> Result<(), String> {
    let main_class = descriptor
        .get("mainClass")
        .and_then(Value::as_str)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let original_marker = additional.get(VANILLA_SKIN_MARKER).cloned();
    let original_main_class = original_marker
        .as_ref()
        .and_then(|marker| marker.get("originalMainClass"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            version
                .get("mainClass")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let mut added_libraries = original_marker
        .as_ref()
        .and_then(|marker| marker.get("addedLibraries"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut added_game_arguments = original_marker
        .as_ref()
        .and_then(|marker| marker.get("addedGameArguments"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut added_jvm_arguments = original_marker
        .as_ref()
        .and_then(|marker| marker.get("addedJvmArguments"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let existing_libraries = version
        .get("libraries")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
    let skin_libraries = vanilla_skin_library_entries_for_profile(descriptor, &existing_libraries)?;
    let libraries = version
        .get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
    for library in skin_libraries {
        let name = library
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let exists = libraries
            .iter()
            .any(|existing| existing.get("name").and_then(Value::as_str) == Some(&name));
        if !exists {
            libraries.push(library);
            let name = Value::String(name);
            if !added_libraries.contains(&name) {
                added_libraries.push(name);
            }
        }
    }

    let mut arguments = version
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({"game": [], "jvm": []}));
    let default_arguments = if main_class == "net.minecraft.launchwrapper.Launch" {
        json!({
            "GAME": [{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}],
            "JVM": []
        })
    } else {
        json!({"GAME": [], "JVM": []})
    };
    let descriptor_arguments = descriptor.get("arguments").unwrap_or(&default_arguments);
    for addition in append_vanilla_skin_arguments(&mut arguments, descriptor_arguments, "game")? {
        if !added_game_arguments.contains(&addition) {
            added_game_arguments.push(addition);
        }
    }
    for addition in append_vanilla_skin_arguments(&mut arguments, descriptor_arguments, "jvm")? {
        if !added_jvm_arguments.contains(&addition) {
            added_jvm_arguments.push(addition);
        }
    }
    version["arguments"] = arguments;
    version["mainClass"] = Value::String(main_class.to_owned());
    additional[VANILLA_SKIN_MARKER] = json!({
        "originalMainClass": original_main_class,
        "addedLibraries": added_libraries,
        "addedGameArguments": added_game_arguments,
        "addedJvmArguments": added_jvm_arguments
    });
    additional["activateSkinCapeForUserVersion"] = Value::Bool(true);
    additional["skinVersion"] = Value::Bool(false);
    Ok(())
}

fn remove_vanilla_skin_descriptor(
    version: &mut Value,
    additional: &mut Value,
) -> Result<(), String> {
    let Some(marker) = additional.get(VANILLA_SKIN_MARKER).cloned() else {
        additional["activateSkinCapeForUserVersion"] = Value::Bool(false);
        additional["skinVersion"] = Value::Bool(false);
        return Ok(());
    };
    let original_main_class = marker
        .get("originalMainClass")
        .and_then(Value::as_str)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let library_names = marker
        .get("addedLibraries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(libraries) = version.get_mut("libraries").and_then(Value::as_array_mut) {
        libraries.retain(|library| {
            let Some(name) = library.get("name").and_then(Value::as_str) else {
                return true;
            };
            !library_names
                .iter()
                .any(|saved| saved.as_str() == Some(name))
        });
    }
    let remove_arguments = |version: &mut Value, key: &str, marker_key: &str| {
        let Some(arguments) = version
            .get_mut("arguments")
            .and_then(Value::as_object_mut)
            .and_then(|arguments| arguments.get_mut(key))
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        let removals = marker
            .get(marker_key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        arguments.retain(|argument| !removals.contains(argument));
    };
    remove_arguments(version, "game", "addedGameArguments");
    remove_arguments(version, "jvm", "addedJvmArguments");
    version["mainClass"] = Value::String(original_main_class.to_owned());
    if let Some(object) = additional.as_object_mut() {
        object.remove(VANILLA_SKIN_MARKER);
    }
    additional["activateSkinCapeForUserVersion"] = Value::Bool(false);
    additional["skinVersion"] = Value::Bool(false);
    Ok(())
}

pub fn vanilla_tl_skin_cape_needs_setup(minecraft_dir: &Path, version_id: &str) -> bool {
    if validate_pack_name(version_id).is_err() {
        return false;
    }
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let Ok(additional) = read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json"))
    else {
        return false;
    };
    let pack_version = additional
        .get("modpack")
        .and_then(|modpack| modpack.get("version"));
    let regular_vanilla = pack_version
        .and_then(|version| version.get("minecraftVersionTypes"))
        .and_then(Value::as_array)
        .and_then(|types| types.first())
        .and_then(|loader| loader.get("id"))
        .and_then(Value::as_u64)
        == Some(0);
    let native_vanilla = crate::launcher::is_external_tlauncher_profile(minecraft_dir, version_id)
        && read_json_file::<Value>(&version_dir.join(format!("{version_id}.json"))).is_ok_and(
            |version| {
                matches!(
                    infer_local_pack_version(version_id, &version)
                        .loader
                        .as_str(),
                    "Vanilla" | "Vanilla + OptiFine"
                )
            },
        );
    (regular_vanilla || native_vanilla) && !vanilla_skin_is_configured(&version_dir, &additional)
}

pub fn vanilla_tl_skin_cape_needs_cleanup(minecraft_dir: &Path, version_id: &str) -> bool {
    if validate_pack_name(version_id).is_err() {
        return false;
    }
    let version_dir = minecraft_dir.join("versions").join(version_id);
    read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json")).is_ok_and(|additional| {
        additional
            .get("activateSkinCapeForUserVersion")
            .and_then(Value::as_bool)
            != Some(true)
            && additional.get(VANILLA_SKIN_MARKER).is_some()
    })
}

fn vanilla_skin_is_configured(version_dir: &Path, additional: &Value) -> bool {
    if additional
        .get("activateSkinCapeForUserVersion")
        .and_then(Value::as_bool)
        != Some(true)
    {
        return false;
    }
    let Some(version_id) = version_dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Ok(version) = read_json_file::<Value>(&version_dir.join(format!("{version_id}.json")))
    else {
        return false;
    };
    if version.get("id").and_then(Value::as_str) != Some(version_id)
        || version.get("mainClass").and_then(Value::as_str)
            != Some("net.minecraft.launchwrapper.Launch")
    {
        return false;
    }
    let Some(arguments) = version
        .get("arguments")
        .and_then(|arguments| arguments.get("game"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    let has_tweaker = arguments.iter().enumerate().any(|(index, argument)| {
        if argument.as_str() == Some("org.tlauncher.tweaker.Tweaker") {
            return true;
        }
        if argument.as_str() == Some("--tweakClass")
            && arguments.get(index + 1).and_then(Value::as_str)
                == Some("org.tlauncher.tweaker.Tweaker")
        {
            return true;
        }
        argument
            .get("values")
            .or_else(|| argument.get("value"))
            .is_some_and(|values| match values {
                Value::String(value) => value == "org.tlauncher.tweaker.Tweaker",
                Value::Array(values) => values
                    .iter()
                    .any(|value| value.as_str() == Some("org.tlauncher.tweaker.Tweaker")),
                _ => false,
            })
    });
    if !has_tweaker {
        return false;
    }
    let Some(libraries) = version.get("libraries").and_then(Value::as_array) else {
        return false;
    };
    let marked_names = additional
        .get(VANILLA_SKIN_MARKER)
        .and_then(|marker| marker.get("addedLibraries"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let required_names = if marked_names.is_empty() {
        libraries
            .iter()
            .filter_map(|library| library.get("name").and_then(Value::as_str))
            .filter(|name| name.starts_with("org.tlauncher:tl_skin_cape_"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    } else {
        marked_names
    };
    if required_names.is_empty() {
        return false;
    }
    let Some(minecraft_dir) = version_dir.parent().and_then(Path::parent) else {
        return false;
    };
    required_names.iter().all(|required| {
        libraries.iter().any(|library| {
            if library.get("name").and_then(Value::as_str) != Some(required) {
                return false;
            }
            let Some(path) = library
                .get("downloads")
                .and_then(|downloads| downloads.get("artifact"))
                .and_then(|artifact| artifact.get("path"))
                .or_else(|| {
                    library
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                })
                .and_then(Value::as_str)
            else {
                return false;
            };
            let relative = Path::new(path);
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
            {
                return false;
            }
            minecraft_dir
                .join("libraries")
                .join(relative.strip_prefix("libraries").unwrap_or(relative))
                .is_file()
        })
    })
}

pub(super) fn read_profile_version_metadata(
    minecraft_dir: &Path,
    version_id: &str,
) -> Result<Value, String> {
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let preferred = version_dir.join(format!("{version_id}.json"));
    if preferred.is_file() {
        return read_json_file(&preferred);
    }
    if let Some(files) = crate::launcher::profile_version_files(minecraft_dir, version_id) {
        return read_json_file(&files.metadata_path);
    }
    read_json_file(&preferred)
}

pub fn has_tl_skin_cape_support(minecraft_dir: &Path, version_id: &str) -> bool {
    if validate_pack_name(version_id).is_err() {
        return false;
    }
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let Ok(additional) = read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json"))
    else {
        return false;
    };
    let Some(pack_version) = additional
        .get("modpack")
        .and_then(|modpack| modpack.get("version"))
    else {
        let metadata = read_profile_version_metadata(minecraft_dir, version_id).ok();
        return crate::launcher::is_external_tlauncher_profile(minecraft_dir, version_id)
            && metadata.is_some_and(|version| {
                matches!(
                    infer_local_pack_version(version_id, &version)
                        .loader
                        .as_str(),
                    "Vanilla" | "Vanilla + OptiFine"
                ) && vanilla_skin_is_configured(&version_dir, &additional)
            });
    };
    let loader_id = pack_version
        .get("minecraftVersionTypes")
        .and_then(Value::as_array)
        .and_then(|loaders| loaders.first())
        .and_then(|loader| loader.get("id"))
        .and_then(Value::as_u64);
    if loader_id == Some(0) {
        return vanilla_skin_is_configured(&version_dir, &additional);
    }
    if additional.get("skinVersion").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    pack_version
        .get("mods")
        .and_then(Value::as_array)
        .is_some_and(|mods| {
            mods.iter().any(|entry| {
                is_tl_skin_cape_entry(entry)
                    && tl_skin_mod_file_path(entry)
                        .is_some_and(|relative| version_dir.join(relative).is_file())
            })
        })
}

pub fn inspect_modpack_version(
    minecraft_dir: &Path,
    version_id: &str,
) -> Result<ModpackVersionInfo, String> {
    validate_pack_name(version_id)?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let version = read_profile_version_metadata(minecraft_dir, version_id)?;
    let additional = read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json"))
        .unwrap_or_else(|_| json!({}));
    Ok(modpack_version_info(version_id, &version, &additional))
}

pub fn load_pack_loader_versions(
    minecraft_dir: &Path,
    version_id: &str,
) -> Result<Vec<LoaderVersion>, String> {
    validate_pack_name(version_id)?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let additional = read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json"))
        .unwrap_or_else(|_| json!({}));
    let spec = resolve_pack_spec(minecraft_dir, version_id, &additional)?;
    if spec.loader_type.id == 0 {
        return Ok(Vec::new());
    }
    load_loader_versions(&spec.game_version, &spec.loader_type)
}

pub fn update_modpack_loader<F>(
    minecraft_dir: &Path,
    version_id: &str,
    loader_version_id: u64,
    launch_settings: &PackLaunchSettings,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    validate_pack_name(version_id)?;
    if launch_settings.memory_mb < 512 {
        return Err(t("install.error.memory_too_low").to_owned());
    }
    let version_dir = minecraft_dir.join("versions").join(version_id);
    if !version_dir.is_dir() {
        return Err(tf!(
            "launcher.error.pack_folder_not_found",
            path = version_dir.display()
        ));
    }
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let original_additional =
        read_json_file::<Value>(&additional_path).unwrap_or_else(|_| json!({}));
    let old_skin_paths = original_additional
        .get("modpack")
        .and_then(|modpack| modpack.get("version"))
        .and_then(|version| version.get("mods"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| is_tl_skin_cape_entry(entry))
        .filter_map(tl_skin_mod_file_path)
        .collect::<Vec<_>>();
    let mut spec = resolve_pack_spec(minecraft_dir, version_id, &original_additional)?;
    let available = if spec.loader_type.id == 0 {
        Vec::new()
    } else {
        load_loader_versions(&spec.game_version, &spec.loader_type)?
    };
    if spec.loader_type.id == 0 {
        return Err(t("repair.error.no_loader_build").to_owned());
    }
    spec.loader_version = available
        .into_iter()
        .find(|version| version.id == loader_version_id)
        .ok_or_else(|| t("repair.error.no_loader_build").to_owned())?;
    spec.use_launcher_memory = launch_settings.use_launcher_memory;
    spec.memory_mb = launch_settings.memory_mb;
    spec.tl_skin_cape = launch_settings.tl_skin_cape;

    let versions_dir = minecraft_dir.join("versions");
    let stage_dir = versions_dir.join(format!(".{version_id}.updating-{}", unique_suffix()));
    fs::create_dir(&stage_dir)
        .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;
    let result = (|| {
        create_modpack_inner(minecraft_dir, &stage_dir, &spec, &mut progress)?;
        let staged_additional_path = stage_dir.join("TLauncherAdditional.json");
        let mut staged_additional: Value = read_json_file(&staged_additional_path)?;
        merge_preserved_modpack_metadata(&original_additional, &mut staged_additional);
        write_json_atomically(&staged_additional_path, &staged_additional)?;

        let mut replacements = vec![
            (
                PathBuf::from(format!("{version_id}.json")),
                PathBuf::from(format!("{version_id}.json")),
            ),
            (
                PathBuf::from(format!("{version_id}.jar")),
                PathBuf::from(format!("{version_id}.jar")),
            ),
            (
                PathBuf::from("TLauncherAdditional.json"),
                PathBuf::from("TLauncherAdditional.json"),
            ),
            (PathBuf::from("natives"), PathBuf::from("natives")),
        ];
        if let Some(mods) = staged_additional
            .get("modpack")
            .and_then(|modpack| modpack.get("version"))
            .and_then(|version| version.get("mods"))
            .and_then(Value::as_array)
        {
            for entry in mods.iter().filter(|entry| is_tl_skin_cape_entry(entry)) {
                if let Some(relative) = tl_skin_mod_file_path(entry) {
                    if stage_dir.join(&relative).is_file() {
                        replacements.push((relative.clone(), relative));
                    }
                }
            }
        }
        replace_profile_files_transactionally(&stage_dir, &version_dir, &replacements)
    })();
    if result.is_ok() {
        let updated_additional =
            read_json_file::<Value>(&version_dir.join("TLauncherAdditional.json"))
                .unwrap_or_else(|_| json!({}));
        let active_skin_paths = updated_additional
            .get("modpack")
            .and_then(|modpack| modpack.get("version"))
            .and_then(|version| version.get("mods"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|entry| is_tl_skin_cape_entry(entry))
            .filter_map(tl_skin_mod_file_path)
            .collect::<HashSet<_>>();
        for old_path in old_skin_paths {
            if !active_skin_paths.contains(&old_path) {
                let _ = fs::remove_file(version_dir.join(old_path));
            }
        }
    }
    let _ = fs::remove_dir_all(&stage_dir);
    result
}

fn merge_preserved_modpack_metadata(original: &Value, updated: &mut Value) {
    if let (Some(original), Some(updated)) = (original.as_object(), updated.as_object_mut()) {
        for (key, value) in original {
            if key != "modpack" && !updated.contains_key(key) {
                updated.insert(key.clone(), value.clone());
            }
        }
    }
    let Some(original_modpack) = original.get("modpack").and_then(Value::as_object) else {
        return;
    };
    if !updated.get("modpack").is_some_and(Value::is_object) {
        updated["modpack"] = json!({});
    }
    let updated_modpack = updated["modpack"].as_object_mut().unwrap();
    for (key, value) in original_modpack {
        if key != "version" && !updated_modpack.contains_key(key) {
            updated_modpack.insert(key.clone(), value.clone());
        }
    }
    let Some(original_version) = original_modpack.get("version") else {
        return;
    };
    if !updated_modpack.get("version").is_some_and(Value::is_object) {
        updated_modpack.insert("version".to_owned(), json!({}));
    }
    let updated_version = updated_modpack.get_mut("version").unwrap();
    for key in ["mods", "resourcePacks", "maps", "shaderpacks"] {
        let Some(old_entries) = original_version.get(key).and_then(Value::as_array) else {
            continue;
        };
        if !updated_version.get(key).is_some_and(Value::is_array) {
            updated_version[key] = Value::Array(Vec::new());
        }
        let entries = updated_version[key].as_array_mut().unwrap();
        for entry in old_entries {
            if key == "mods" && is_tl_skin_cape_entry(entry) {
                continue;
            }
            if !entries.contains(entry) {
                entries.push(entry.clone());
            }
        }
    }
}

fn replace_profile_files_transactionally(
    stage_dir: &Path,
    version_dir: &Path,
    replacements: &[(PathBuf, PathBuf)],
) -> Result<(), String> {
    let backup_dir = stage_dir.join(".rollback");
    fs::create_dir_all(&backup_dir)
        .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;
    let mut committed: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for (index, (staged_relative, target_relative)) in replacements.iter().enumerate() {
        let staged = stage_dir.join(staged_relative);
        let target = version_dir.join(target_relative);
        if !staged.is_file() && !staged.is_dir() {
            rollback_profile_files(&committed);
            return Err(tf!(
                "file.error.read",
                path = staged.display(),
                error = "missing staged file"
            ));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                rollback_profile_files(&committed);
                tf!("download.error.create_folder", error = error)
            })?;
        }
        let backup = if target.exists() {
            let path = backup_dir.join(index.to_string());
            if let Err(error) = fs::rename(&target, &path) {
                rollback_profile_files(&committed);
                return Err(tf!(
                    "file.error.finalize",
                    path = target.display(),
                    error = error
                ));
            }
            Some(path)
        } else {
            None
        };
        if let Err(error) = fs::rename(&staged, &target) {
            if let Some(backup) = &backup {
                let _ = fs::rename(backup, &target);
            }
            rollback_profile_files(&committed);
            return Err(tf!(
                "file.error.finalize",
                path = target.display(),
                error = error
            ));
        }
        committed.push((target, backup));
    }
    Ok(())
}

fn rollback_profile_files(committed: &[(PathBuf, Option<PathBuf>)]) {
    for (target, backup) in committed.iter().rev() {
        if target.is_dir() {
            let _ = fs::remove_dir_all(target);
        } else {
            let _ = fs::remove_file(target);
        }
        if let Some(backup) = backup {
            let _ = fs::rename(backup, target);
        }
    }
}

fn modpack_version_info(
    version_id: &str,
    version: &Value,
    additional: &Value,
) -> ModpackVersionInfo {
    let pack_version = additional
        .get("modpack")
        .and_then(|modpack| modpack.get("version"));
    let metadata_text = |key: &str| {
        pack_version
            .and_then(|data| data.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let game_version = pack_version
        .and_then(|data| data.get("gameVersionDTO"))
        .and_then(|game| game.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    let loader = pack_version
        .and_then(|data| data.get("minecraftVersionTypes"))
        .and_then(Value::as_array)
        .and_then(|loaders| loaders.first())
        .and_then(|loader| loader.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    let mut inferred = infer_local_pack_version(version_id, version);
    let is_optifine = inferred.loader.eq_ignore_ascii_case("vanilla + optifine");
    if let Some(game_version) = game_version {
        inferred.game_version = game_version;
    }
    if let Some(loader) = loader.filter(|_| !is_optifine) {
        inferred.loader = loader;
    }
    if let Some(loader_version) = metadata_text("minecraftVersionName").filter(|_| !is_optifine) {
        inferred.loader_version = loader_version;
    } else if let Some(loader_version) = pack_version
        .and_then(|data| data.get("minecraftVersionName"))
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .filter(|_| !is_optifine)
    {
        inferred.loader_version = loader_version.to_owned();
    }
    inferred
}

fn version_uses_integrated_optifine(version_id: &str, version: &Value) -> bool {
    infer_local_pack_version(version_id, version).loader == "Vanilla + OptiFine"
}

fn infer_local_pack_version(version_id: &str, version: &Value) -> ModpackVersionInfo {
    let libraries = version
        .get("libraries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let coordinates = libraries
        .iter()
        .filter_map(|library| library.get("name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    if let Some(coordinate) = coordinates
        .iter()
        .find(|name| name.starts_with("optifine:OptiFine:"))
    {
        let build = coordinate.split(':').nth(2).unwrap_or_default();
        let (game_version, optifine_version) = build.split_once('_').unwrap_or((build, ""));
        return ModpackVersionInfo {
            game_version: game_version.to_owned(),
            loader: "Vanilla + OptiFine".to_owned(),
            loader_version: optifine_version.to_owned(),
        };
    }
    if let Some(coordinate) = coordinates.iter().find(|name| {
        name.starts_with("net.minecraftforge:fmlloader:")
            || name.starts_with("net.minecraftforge:forge:")
    }) {
        let build = coordinate.split(':').nth(2).unwrap_or_default();
        if let Some((game, loader_version)) = build.split_once('-') {
            return ModpackVersionInfo {
                game_version: game.to_owned(),
                loader: "Forge".to_owned(),
                loader_version: loader_version.to_owned(),
            };
        }
    }
    if let Some(coordinate) = coordinates
        .iter()
        .find(|name| name.starts_with("net.fabricmc:fabric-loader:"))
    {
        let loader_version = coordinate.split(':').nth(2).unwrap_or_default();
        return ModpackVersionInfo {
            game_version: version
                .get("inheritsFrom")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| version_id.split('-').next().map(str::to_owned))
                .unwrap_or_default(),
            loader: "Fabric".to_owned(),
            loader_version: loader_version.to_owned(),
        };
    }
    if let Some(coordinate) = coordinates
        .iter()
        .find(|name| name.starts_with("org.quiltmc:quilt-loader:"))
    {
        let loader_version = coordinate.split(':').nth(2).unwrap_or_default();
        return ModpackVersionInfo {
            game_version: version
                .get("inheritsFrom")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| version_id.split('-').next().map(str::to_owned))
                .unwrap_or_default(),
            loader: "Quilt".to_owned(),
            loader_version: loader_version.to_owned(),
        };
    }
    ModpackVersionInfo {
        game_version: version
            .get("inheritsFrom")
            .and_then(Value::as_str)
            .or_else(|| version.get("assets").and_then(Value::as_str))
            .map(str::to_owned)
            .or_else(|| version_id.split('-').next().map(str::to_owned))
            .unwrap_or_default(),
        loader: "Vanilla".to_owned(),
        loader_version: "Vanilla".to_owned(),
    }
}

fn resolve_pack_spec(
    minecraft_dir: &Path,
    version_id: &str,
    additional: &Value,
) -> Result<CreateSpec, String> {
    if let Ok(spec) = repair_spec_from_additional(version_id, additional) {
        return Ok(spec);
    }
    let version = read_profile_version_metadata(minecraft_dir, version_id)?;
    let info = modpack_version_info(version_id, &version, additional);
    if info.loader.eq_ignore_ascii_case("vanilla")
        || info.loader.eq_ignore_ascii_case("vanilla + optifine")
    {
        let modpack = additional.get("modpack");
        let memory_mb = modpack
            .and_then(|modpack| modpack.get("memory"))
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value >= 512)
            .unwrap_or(4096);
        return Ok(CreateSpec {
            name: version_id.to_owned(),
            loader_type: LoaderType {
                id: 0,
                name: "Vanilla".to_owned(),
            },
            game_version: GameVersion {
                id: 0,
                name: info.game_version,
            },
            loader_version: LoaderVersion {
                id: 0,
                name: "Vanilla".to_owned(),
                maturity: None,
            },
            use_launcher_memory: modpack
                .and_then(|modpack| modpack.get("modpackMemory"))
                .and_then(Value::as_bool)
                != Some(true),
            memory_mb,
            tl_skin_cape: additional.get("skinVersion").and_then(Value::as_bool) == Some(true)
                || additional
                    .get("activateSkinCapeForUserVersion")
                    .and_then(Value::as_bool)
                    == Some(true),
        });
    }
    let catalog = load_catalog()?;
    let loader_type = catalog
        .loader_types
        .iter()
        .find(|loader| loader.name.eq_ignore_ascii_case(&info.loader))
        .cloned()
        .ok_or_else(|| t("repair.error.no_loader_type").to_owned())?;
    let game_version = catalog
        .game_versions
        .get(&loader_type.id)
        .and_then(|games| {
            games
                .iter()
                .find(|game| game.name == info.game_version)
                .or_else(|| {
                    games
                        .iter()
                        .find(|game| version_id.starts_with(&format!("{}-", game.name)))
                })
        })
        .cloned()
        .ok_or_else(|| t("repair.error.no_game_version").to_owned())?;
    let loader_version = if loader_type.id == 0 {
        LoaderVersion {
            id: 0,
            name: "Vanilla".to_owned(),
            maturity: None,
        }
    } else {
        load_loader_versions(&game_version, &loader_type)?
            .into_iter()
            .find(|candidate| {
                candidate.name.eq_ignore_ascii_case(&info.loader_version)
                    || candidate
                        .name
                        .ends_with(&format!("-{}", info.loader_version))
            })
            .ok_or_else(|| t("repair.error.no_loader_build").to_owned())?
    };
    let modpack = additional.get("modpack");
    let memory_mb = modpack
        .and_then(|modpack| modpack.get("memory"))
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 512)
        .unwrap_or(4096);
    Ok(CreateSpec {
        name: version_id.to_owned(),
        loader_type,
        game_version,
        loader_version,
        use_launcher_memory: modpack
            .and_then(|modpack| modpack.get("modpackMemory"))
            .and_then(Value::as_bool)
            != Some(true),
        memory_mb,
        tl_skin_cape: additional.get("skinVersion").and_then(Value::as_bool) == Some(true)
            || additional
                .get("activateSkinCapeForUserVersion")
                .and_then(Value::as_bool)
                == Some(true),
    })
}

fn ensure_modpack_version_metadata(additional: &mut Value, version_id: &str, spec: &CreateSpec) {
    if !additional.get("modpack").is_some_and(Value::is_object) {
        additional["modpack"] = json!({});
    }
    additional["modpack"]["name"] = Value::String(version_id.to_owned());
    if !additional["modpack"]
        .get("version")
        .is_some_and(Value::is_object)
    {
        additional["modpack"]["version"] = json!({"mods": []});
    }
    let pack_version = &mut additional["modpack"]["version"];
    pack_version["gameVersionDTO"] = json!({
        "id": spec.game_version.id,
        "name": spec.game_version.name
    });
    pack_version["minecraftVersionTypes"] = json!([{
        "id": spec.loader_type.id,
        "name": spec.loader_type.name.to_lowercase()
    }]);
    pack_version["minecraftVersionName"] = json!({
        "id": spec.loader_version.id,
        "name": spec.loader_version.name
    });
    if !pack_version.get("mods").is_some_and(Value::is_array) {
        pack_version["mods"] = Value::Array(Vec::new());
    }
}

pub fn set_tl_skin_cape(
    minecraft_dir: &Path,
    version_id: &str,
    enabled: bool,
) -> Result<(), String> {
    validate_pack_name(version_id)?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    if !version_dir.is_dir() {
        return Err(tf!(
            "launcher.error.pack_folder_not_found",
            path = version_dir.display()
        ));
    }
    set_tl_skin_cape_in_pack_dir(
        &version_dir,
        enabled,
        crate::launcher::is_external_tlauncher_profile(minecraft_dir, version_id),
    )
}

fn set_tl_skin_cape_in_pack_dir(
    version_dir: &Path,
    enabled: bool,
    external_tlauncher_profile: bool,
) -> Result<(), String> {
    set_tl_skin_cape_in_pack_dir_with_metadata(
        version_dir,
        enabled,
        external_tlauncher_profile,
        None,
    )
}

fn set_tl_skin_cape_in_pack_dir_with_metadata(
    version_dir: &Path,
    enabled: bool,
    external_tlauncher_profile: bool,
    preloaded_metadata: Option<Value>,
) -> Result<(), String> {
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let mut additional: Value = read_json_file(&additional_path)?;
    let original_additional = additional.clone();
    let version_id = additional
        .get("modpack")
        .and_then(|modpack| modpack.get("name"))
        .and_then(Value::as_str)
        .filter(|name| validate_pack_name(name).is_ok())
        .map(str::to_owned)
        .or_else(|| {
            version_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .ok_or_else(|| t("repair.error.no_modpack_metadata").to_owned())?;
    let minecraft_dir = version_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| t("repair.error.no_modpack_metadata").to_owned())?;
    let spec = resolve_pack_spec(minecraft_dir, &version_id, &additional)?;
    if spec.loader_type.id == 0 {
        if !external_tlauncher_profile {
            ensure_modpack_version_metadata(&mut additional, &version_id, &spec);
        }
        return set_vanilla_skin_cape(
            version_dir,
            &additional_path,
            &mut additional,
            &version_id,
            &spec.game_version.name,
            enabled,
            preloaded_metadata,
        );
    }
    if external_tlauncher_profile {
        return Err(t("install.error.skin_mod_unavailable").to_owned());
    }
    let old_entries: Vec<Value> = additional
        .get("modpack")
        .and_then(|modpack| modpack.get("version"))
        .and_then(|version| version.get("mods"))
        .and_then(Value::as_array)
        .map(|mods| {
            mods.iter()
                .filter(|entry| is_tl_skin_cape_entry(entry))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    ensure_modpack_version_metadata(&mut additional, &version_id, &spec);
    let game_version_id = spec.game_version.id;
    let loader_type_id = spec.loader_type.id;
    additional["activateSkinCapeForUserVersion"] = Value::Bool(false);

    if enabled {
        let entity = match preloaded_metadata {
            Some(entity) => entity,
            None => get_json_optional_404(&format!(
                "{MPS_API}client/gameentities/{TL_SKIN_CAPE_MOD_ID}/installing?gameversion={game_version_id}&minecraftVersionType={loader_type_id}&type=MOD"
            ))?
            .ok_or_else(|| t("install.error.skin_mod_unavailable").to_owned())?,
        };
        if entity.get("id").and_then(Value::as_u64) != Some(TL_SKIN_CAPE_MOD_ID) {
            return Err(t("install.error.skin_mod_invalid_metadata").to_owned());
        }
        let mod_version = entity
            .get("version")
            .ok_or_else(|| t("install.error.skin_mod_unavailable").to_owned())?;
        let compatible_game = mod_version
            .get("gameVersionsDTO")
            .and_then(Value::as_array)
            .is_some_and(|versions| {
                versions.iter().any(|version| {
                    version.get("id").and_then(Value::as_u64) == Some(game_version_id)
                })
            });
        let compatible_loader = mod_version
            .get("minecraftVersionTypes")
            .and_then(Value::as_array)
            .is_some_and(|loaders| {
                loaders
                    .iter()
                    .any(|loader| loader.get("id").and_then(Value::as_u64) == Some(loader_type_id))
            });
        if !compatible_game || !compatible_loader {
            return Err(t("install.error.skin_mod_unavailable").to_owned());
        }
        let metadata = mod_version
            .get("metadata")
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let relative_mod_path = metadata
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let mod_path = safe_tl_skin_mod_path(relative_mod_path)?;
        let sha1 = metadata
            .get("sha1")
            .and_then(Value::as_str)
            .filter(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let size = metadata
            .get("size")
            .and_then(Value::as_u64)
            .filter(|size| *size > 0 && *size <= MAX_DOWNLOAD_BYTES)
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let relative_url = metadata
            .get("url")
            .and_then(Value::as_str)
            .filter(|url| url.starts_with("/mods/"))
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        safe_tl_skin_mod_path(relative_url.trim_start_matches('/'))?;
        let url = format!("https://tlmods.org/files{relative_url}");
        let destination = version_dir.join(&mod_path);
        let mut no_progress = |_| {};
        download_to_file(
            &url,
            &destination,
            Some(sha1),
            Some(size),
            DownloadProgress {
                stage: t("progress.stage.skin_mod"),
                index: 0,
                total: 1,
            },
            &mut no_progress,
        )?;

        let mut mod_entry = entity;
        if let Some(object) = mod_entry.as_object_mut() {
            object.insert(
                "stateGameElement".to_owned(),
                Value::String("active".to_owned()),
            );
            object.insert("userInstall".to_owned(), Value::Bool(false));
            object.insert("populateStatus".to_owned(), Value::Bool(false));
        }
        replace_tl_skin_cape_entry(&mut additional, Some(mod_entry))?;
        additional["skinVersion"] = Value::Bool(true);
        crate::launcher::write_json_atomically(&additional_path, &additional)?;
        for entry in old_entries {
            if let Some(old_path) = tl_skin_mod_file_path(&entry) {
                let old_file = version_dir.join(old_path);
                if old_file != destination && old_file.is_file() {
                    if let Err(error) = std::fs::remove_file(&old_file) {
                        let _ = crate::launcher::write_json_atomically(
                            &additional_path,
                            &original_additional,
                        );
                        let _ = std::fs::remove_file(&destination);
                        return Err(tf!(
                            "install.error.skin_mod_remove",
                            path = old_file.display(),
                            error = error
                        ));
                    }
                }
            }
        }
        Ok(())
    } else {
        replace_tl_skin_cape_entry(&mut additional, None)?;
        additional["skinVersion"] = Value::Bool(false);
        crate::launcher::write_json_atomically(&additional_path, &additional)?;
        for entry in old_entries {
            if let Some(old_path) = tl_skin_mod_file_path(&entry) {
                let old_file = version_dir.join(old_path);
                if old_file.is_file() {
                    if let Err(error) = std::fs::remove_file(&old_file) {
                        let _ = crate::launcher::write_json_atomically(
                            &additional_path,
                            &original_additional,
                        );
                        return Err(tf!(
                            "install.error.skin_mod_remove",
                            path = old_file.display(),
                            error = error
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

fn set_vanilla_skin_cape(
    version_dir: &Path,
    additional_path: &Path,
    additional: &mut Value,
    version_id: &str,
    game_version: &str,
    enabled: bool,
    preloaded_descriptor: Option<Value>,
) -> Result<(), String> {
    let version_path = version_dir.join(format!("{version_id}.json"));
    let original_version_bytes = std::fs::read(&version_path).map_err(|error| {
        tf!(
            "file.error.read",
            path = version_path.display(),
            error = error
        )
    })?;
    let mut version: Value = serde_json::from_slice(&original_version_bytes).map_err(|error| {
        tf!(
            "file.error.invalid_json",
            path = version_path.display(),
            error = error
        )
    })?;

    if enabled {
        let descriptor = match preloaded_descriptor {
            Some(descriptor) => descriptor,
            None => find_vanilla_skin_descriptor(game_version)?
                .ok_or_else(|| t("install.error.skin_mod_unavailable").to_owned())?,
        };
        let profile_libraries = version
            .get("libraries")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
        let libraries = vanilla_skin_library_entries_for_profile(&descriptor, &profile_libraries)?;
        download_vanilla_skin_libraries(version_dir, &libraries)?;
        apply_vanilla_skin_descriptor(&mut version, additional, &descriptor)?;
    } else {
        remove_vanilla_skin_descriptor(&mut version, additional)?;
    }

    crate::launcher::write_json_atomically(&version_path, &version)?;
    if let Err(error) = crate::launcher::write_json_atomically(additional_path, additional) {
        let _ = std::fs::write(&version_path, original_version_bytes);
        return Err(error);
    }
    Ok(())
}

fn replace_tl_skin_cape_entry(
    additional: &mut Value,
    replacement: Option<Value>,
) -> Result<(), String> {
    let version = additional
        .get_mut("modpack")
        .and_then(|modpack| modpack.get_mut("version"))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| t("repair.error.no_loader_version_metadata").to_owned())?;
    let mods = version
        .entry("mods")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    mods.retain(|entry| !is_tl_skin_cape_entry(entry));
    if let Some(entry) = replacement {
        mods.push(entry);
    }
    Ok(())
}

fn is_tl_skin_cape_entry(entry: &Value) -> bool {
    entry.get("id").and_then(Value::as_u64) == Some(TL_SKIN_CAPE_MOD_ID)
        || entry.get("uuid").and_then(Value::as_str) == Some(TL_SKIN_CAPE_MOD_UUID)
}

fn safe_tl_skin_mod_path(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if value.contains('\\')
        || value.contains(':')
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || path.components().next() != Some(Component::Normal(std::ffi::OsStr::new("mods")))
    {
        return Err(t("install.error.skin_mod_invalid_metadata").to_owned());
    }
    Ok(path.to_owned())
}

fn tl_skin_mod_file_path(entry: &Value) -> Option<PathBuf> {
    let path = entry
        .get("version")?
        .get("metadata")?
        .get("path")?
        .as_str()?;
    let path = safe_tl_skin_mod_path(path).ok()?;
    path.file_name()?
        .to_string_lossy()
        .starts_with("tl_skin_cape_")
        .then_some(path)
}

fn download_files_parallel<F>(
    jobs: Vec<DownloadJob>,
    stage: &'static str,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let total = jobs.len();
    if total == 0 {
        return Ok(());
    }
    // Keep connection pressure modest; some third-party library mirrors reject bursts.
    let worker_count = total.min(4);
    let jobs = Arc::new(jobs);
    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let cancellation = current_install_cancellation();
    let (sender, receiver) = mpsc::channel::<DownloadMessage>();

    thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let jobs = Arc::clone(&jobs);
            let next = &next;
            let cancelled = &cancelled;
            let cancellation = cancellation.clone();
            scope.spawn(move || {
                let _cancellation_scope =
                    cancellation.as_ref().map(InstallCancellation::enter_scope);
                loop {
                    if cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    if let Err(error) = check_install_cancelled() {
                        cancelled.store(true, Ordering::Release);
                        let _ = sender.send(DownloadMessage::Finished(Err(error)));
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= jobs.len() {
                        break;
                    }
                    let job = &jobs[index];
                    let _ = sender.send(DownloadMessage::Progress(InstallProgress {
                        stage: stage.to_owned(),
                        completed: index,
                        total,
                        detail: job.detail.clone(),
                        fraction: index as f32 / total as f32,
                    }));
                    let result = download_to_file(
                        &job.url,
                        &job.destination,
                        job.sha1.as_deref(),
                        job.size,
                        DownloadProgress {
                            stage,
                            index,
                            total,
                        },
                        &mut |event| {
                            let _ = sender.send(DownloadMessage::Progress(event));
                        },
                    );
                    if result.is_err() {
                        cancelled.store(true, Ordering::Release);
                    }
                    let _ = sender.send(DownloadMessage::Finished(result));
                }
                let _ = sender.send(DownloadMessage::WorkerStopped);
            });
        }
        drop(sender);
        let mut workers_stopped = 0;
        let mut completed = 0;
        let mut first_error = None;
        while workers_stopped < worker_count {
            match receiver.recv() {
                Ok(DownloadMessage::Progress(event)) => progress(event),
                Ok(DownloadMessage::Finished(result)) => {
                    completed += 1;
                    if let Err(error) = result {
                        first_error.get_or_insert(error);
                    }
                }
                Ok(DownloadMessage::WorkerStopped) => workers_stopped += 1,
                Err(_) => break,
            }
        }
        if let Some(error) = first_error {
            Err(tf!(
                "download.error.stage_failed",
                stage = stage,
                error = error
            ))
        } else if completed != total {
            Err(tf!(
                "download.error.workers_stopped",
                stage = stage,
                completed = completed,
                total = total
            ))
        } else {
            Ok(())
        }
    })
}

fn finalize_download_file(temporary: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(temporary, destination)
}

fn write_bytes_atomically(destination: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = destination
        .parent()
        .ok_or_else(|| t("download.error.no_parent_folder").to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let temporary = destination.with_file_name(format!(
        ".{}.prplauncher.{}.{}.{}.part",
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        std::process::id(),
        unique_suffix(),
        DOWNLOAD_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temporary, bytes).map_err(|error| tf!("download.error.write", error = error))?;
    if let Err(error) = finalize_download_file(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(tf!("download.error.finalize", error = error));
    }
    Ok(())
}

fn request_download_with_retries(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut last_error = None;
    for attempt in 0..4 {
        match http_agent()
            .get(url)
            .header(
                "User-Agent",
                "prplauncher/0.1.0 (Minecraft modpack installer)",
            )
            .call()
        {
            Ok(response) => return Ok(response),
            Err(error @ ureq::Error::StatusCode(_)) => {
                return Err(tf!(
                    "download.error.request_failed",
                    url = url,
                    error = error
                ));
            }
            Err(error) => {
                last_error = Some(error);
                if attempt < 3 {
                    let delay = Duration::from_millis(500 * (1 << attempt));
                    let deadline = Instant::now() + delay;
                    while Instant::now() < deadline {
                        check_install_cancelled()?;
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    }
    let error = last_error
        .map(|error| error.to_string())
        .unwrap_or_else(|| "request failed".to_owned());
    Err(tf!(
        "download.error.request_failed",
        url = url,
        error = error
    ))
}

fn download_to_file<F>(
    url: &str,
    destination: &Path,
    expected_sha1: Option<&str>,
    expected_size: Option<u64>,
    download_progress: DownloadProgress<'_>,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let DownloadProgress {
        stage,
        index,
        total,
    } = download_progress;
    check_install_cancelled()?;
    if expected_sha1.is_some_and(|hash| file_matches_download(destination, hash, expected_size)) {
        notify(
            progress,
            stage,
            index + 1,
            total,
            &tf!(
                "download.detail.verified_cached",
                file = destination
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ),
        );
        return Ok(());
    }
    let parent = destination
        .parent()
        .ok_or_else(|| t("download.error.no_parent_folder").to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let temporary = destination.with_file_name(format!(
        ".{}.prplauncher.{}.{}.{}.part",
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        std::process::id(),
        unique_suffix(),
        DOWNLOAD_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let url = require_https_url(url)?;
    let mut response = request_download_with_retries(&url)?;
    let advertised_size = response
        .headers()
        .get("content-length")
        .and_then(|header| header.to_str().ok())
        .and_then(|size| size.parse::<u64>().ok());
    if advertised_size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES)
        || expected_size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES)
    {
        return Err(tf!("download.error.too_large", url = url));
    }
    let total_bytes = expected_size.or(advertised_size);
    let mut reader = response.body_mut().as_reader();
    let mut file = File::create(&temporary)
        .map_err(|error| tf!("download.error.create_temp", error = error))?;
    let mut hasher = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_reported = 0u64;
    loop {
        if let Err(error) = check_install_cancelled() {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        let count = reader
            .read(&mut buffer)
            .map_err(|error| tf!("download.error.interrupted", url = url, error = error))?;
        if count == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(count as u64);
        if downloaded > MAX_DOWNLOAD_BYTES || total_bytes.is_some_and(|size| downloaded > size) {
            let _ = fs::remove_file(&temporary);
            return Err(tf!("download.error.size_exceeds", url = url));
        }
        file.write_all(&buffer[..count])
            .map_err(|error| tf!("download.error.write", error = error))?;
        hasher.update(&buffer[..count]);
        if downloaded.saturating_sub(last_reported) >= 1024 * 1024 {
            let detail = total_bytes
                .map(|size| {
                    tf!(
                        "download.detail.progress_total",
                        downloaded = downloaded / 1_048_576,
                        size = size / 1_048_576
                    )
                })
                .unwrap_or_else(|| {
                    tf!(
                        "download.detail.progress",
                        downloaded = downloaded / 1_048_576
                    )
                });
            notify(progress, stage, index, total, &detail);
            last_reported = downloaded;
        }
    }
    check_install_cancelled()?;
    file.flush()
        .map_err(|error| tf!("download.error.flush", error = error))?;
    drop(file);
    if expected_size.is_some_and(|size| downloaded != size) {
        let _ = fs::remove_file(&temporary);
        return Err(tf!("download.error.size_mismatch", url = url));
    }
    if let Some(expected) = expected_sha1 {
        let actual = format_sha1(hasher.finalize().as_slice());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&temporary);
            return Err(tf!(
                "download.error.sha1_mismatch",
                url = url,
                expected = expected,
                actual = actual
            ));
        }
    }
    if let Err(error) = finalize_download_file(&temporary, destination) {
        if expected_sha1.is_some_and(|sha1| file_matches_download(destination, sha1, expected_size))
        {
            let _ = fs::remove_file(&temporary);
        } else {
            let _ = fs::remove_file(&temporary);
            return Err(tf!("download.error.finalize", error = error));
        }
    }
    notify(
        progress,
        stage,
        index + 1,
        total,
        &tf!(
            "download.detail.verified",
            file = destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        ),
    );
    Ok(())
}

fn get_bytes<F>(
    url: &str,
    expected_sha1: Option<&str>,
    expected_size: Option<u64>,
    stage: &str,
    progress: &mut F,
) -> Result<Vec<u8>, String>
where
    F: FnMut(InstallProgress),
{
    if expected_size.is_some_and(|size| size > MAX_JSON_BYTES as u64) {
        return Err(tf!("download.error.metadata_too_large", url = url));
    }
    let url = require_https_url(url)?;
    let mut response = http_agent()
        .get(&url)
        .header(
            "User-Agent",
            "prplauncher/0.1.0 (Minecraft modpack installer)",
        )
        .call()
        .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| tf!("download.error.read_response", url = url, error = error))?;
    if bytes.len() > MAX_JSON_BYTES {
        return Err(tf!("download.error.metadata_response_too_large", url = url));
    }
    if expected_size.is_some_and(|size| bytes.len() as u64 != size) {
        return Err(tf!("download.error.metadata_size_mismatch", url = url));
    }
    if let Some(expected) = expected_sha1 {
        verify_sha1(&bytes, expected, &url)?;
    }
    notify(
        progress,
        stage,
        1,
        1,
        &tf!("download.detail.received_verified", bytes = bytes.len()),
    );
    Ok(bytes)
}

fn get_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T, String> {
    let mut response = http_agent()
        .get(url)
        .header("User-Agent", "prplauncher/0.1.0 (Minecraft launcher)")
        .call()
        .map_err(|error| tf!("api.error.request_failed", url = url, error = error))?;
    let mut body = String::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_string(&mut body)
        .map_err(|error| tf!("api.error.read_response", error = error))?;
    if body.len() > MAX_JSON_BYTES {
        return Err(t("api.error.response_too_large").to_owned());
    }
    serde_json::from_str(&body).map_err(|error| tf!("api.error.invalid_json", error = error))
}

fn is_http_not_found(error: &ureq::Error) -> bool {
    matches!(error, ureq::Error::StatusCode(404))
}

fn get_json_optional_404<T: for<'de> Deserialize<'de>>(url: &str) -> Result<Option<T>, String> {
    let mut response = match http_agent()
        .get(url)
        .header("User-Agent", "prplauncher/0.1.0 (Minecraft launcher)")
        .call()
    {
        Ok(response) => response,
        Err(error) if is_http_not_found(&error) => return Ok(None),
        Err(error) => {
            return Err(tf!("api.error.request_failed", url = url, error = error));
        }
    };
    let mut body = String::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_string(&mut body)
        .map_err(|error| tf!("api.error.read_response", error = error))?;
    if body.len() > MAX_JSON_BYTES {
        return Err(t("api.error.response_too_large").to_owned());
    }
    serde_json::from_str(&body)
        .map(Some)
        .map_err(|error| tf!("api.error.invalid_json", error = error))
}

fn read_json_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let bytes = fs::read(path)
        .map_err(|error| tf!("file.error.read", path = path.display(), error = error))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        tf!(
            "file.error.invalid_json",
            path = path.display(),
            error = error
        )
    })
}

fn verify_sha1(bytes: &[u8], expected: &str, label: &str) -> Result<(), String> {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    let actual = format_sha1(hasher.finalize().as_slice());
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(tf!(
            "file.error.sha1_mismatch",
            label = label,
            expected = expected,
            actual = actual
        ))
    }
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|error| tf!("file.error.read", path = path.display(), error = error))?;
    let mut hasher = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| tf!("file.error.hash", path = path.display(), error = error))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format_sha1(hasher.finalize().as_slice()))
}

fn format_sha1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn extract_natives(
    archive_path: &Path,
    destination: &Path,
    excludes: Option<&[String]>,
) -> Result<(), String> {
    let file = File::open(archive_path)
        .map_err(|error| tf!("natives.error.open_archive", error = error))?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        tf!(
            "natives.error.invalid_archive",
            path = archive_path.display(),
            error = error
        )
    })?;
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| tf!("natives.error.read_entry", error = error))?;
        if entry.is_dir() {
            continue;
        }
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };
        let relative_string = relative.to_string_lossy().replace('\\', "/");
        if relative_string.starts_with("META-INF/")
            || excludes
                .is_some_and(|items| items.iter().any(|item| relative_string.starts_with(item)))
        {
            continue;
        }
        expanded = expanded.saturating_add(entry.size());
        if expanded > MAX_NATIVE_EXPANDED_BYTES {
            return Err(tf!(
                "natives.error.expands_too_large",
                path = archive_path.display()
            ));
        }
        let output = destination.join(&relative);
        let parent = output
            .parent()
            .ok_or_else(|| t("natives.error.no_parent_folder").to_owned())?;
        fs::create_dir_all(parent)
            .map_err(|error| tf!("natives.error.create_folder", error = error))?;
        let mut file =
            File::create(&output).map_err(|error| tf!("natives.error.extract", error = error))?;
        std::io::copy(&mut entry, &mut file)
            .map_err(|error| tf!("natives.error.extract", error = error))?;
    }
    Ok(())
}

fn calculate_required_space(
    known_download_bytes: u64,
    unknown_size_files: usize,
    expanded_bytes: u64,
) -> Result<u64, String> {
    if known_download_bytes == 0 && unknown_size_files == 0 && expanded_bytes == 0 {
        return Ok(0);
    }
    let unknown_reserve = MAX_DOWNLOAD_BYTES
        .checked_mul(unknown_size_files as u64)
        .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?;
    known_download_bytes
        .checked_add(unknown_reserve)
        .and_then(|bytes| bytes.checked_add(expanded_bytes))
        .and_then(|bytes| bytes.checked_add(DISK_SPACE_SAFETY_MARGIN))
        .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())
}

fn estimate_download_space(
    jobs: &mut [DownloadJob],
    expanded_bytes: u64,
) -> Result<DiskSpaceEstimate, String> {
    let mut known_download_bytes = 0u64;
    let mut unknown_size_files = 0usize;

    for job in jobs {
        let cached_and_verified = job
            .sha1
            .as_deref()
            .is_some_and(|sha1| file_matches_download(&job.destination, sha1, job.size));
        if cached_and_verified {
            continue;
        }
        if job.size.is_none() {
            job.size = probe_download_size(&job.url);
        }
        if job.size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
            return Err(tf!("download.error.too_large", url = job.url));
        }
        if let Some(size) = job.size {
            known_download_bytes = known_download_bytes
                .checked_add(size)
                .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?;
        } else {
            unknown_size_files = unknown_size_files
                .checked_add(1)
                .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?;
        }
    }

    let required_space_bytes =
        calculate_required_space(known_download_bytes, unknown_size_files, expanded_bytes)?;
    Ok(DiskSpaceEstimate {
        known_download_bytes,
        unknown_size_files,
        required_space_bytes,
    })
}

fn probe_download_size(url: &str) -> Option<u64> {
    let url = require_https_url(url).ok()?;
    http_agent()
        .head(&url)
        .header(
            "User-Agent",
            "prplauncher/0.1.0 (Minecraft modpack installer)",
        )
        .call()
        .ok()?
        .headers()
        .get("content-length")
        .and_then(|header| header.to_str().ok())
        .and_then(|size| size.parse::<u64>().ok())
}

fn ensure_available_space(
    available: u64,
    required: u64,
    unknown_size_files: usize,
) -> Result<(), String> {
    if available < required {
        let required_mib = (required.saturating_add(1_048_575)) / 1_048_576;
        let available_mib = available / 1_048_576;
        return Err(if unknown_size_files == 0 {
            tf!(
                "disk.error.not_enough_space",
                required = required_mib,
                available = available_mib
            )
        } else {
            tf!(
                "disk.error.unknown_sizes",
                required = required_mib,
                available = available_mib,
                count = unknown_size_files
            )
        });
    }
    Ok(())
}

fn check_available_disk_space(path: &Path, required: u64) -> Result<(), String> {
    check_available_disk_space_with_unknown(path, required, 0)
}

fn check_available_disk_space_for_estimate(
    path: &Path,
    estimate: DiskSpaceEstimate,
) -> Result<(), String> {
    check_available_disk_space_with_unknown(
        path,
        estimate.required_space_bytes,
        estimate.unknown_size_files,
    )
}

fn check_available_disk_space_with_unknown(
    path: &Path,
    required: u64,
    unknown_size_files: usize,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut available_to_caller = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free_bytes = 0u64;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(
                directory_name: *const u16,
                free_bytes_available: *mut u64,
                total_number_of_bytes: *mut u64,
                total_number_of_free_bytes: *mut u64,
            ) -> i32;
        }
        // SAFETY: wide_path is NUL-terminated and the output pointers refer to initialized u64 values.
        let success = unsafe {
            GetDiskFreeSpaceExW(
                wide_path.as_ptr(),
                &mut available_to_caller,
                &mut total_bytes,
                &mut total_free_bytes,
            )
        };
        if success == 0 {
            return Err(tf!("disk.error.check_failed", path = path.display()));
        }
        ensure_available_space(available_to_caller, required, unknown_size_files)?;
    }
    #[cfg(not(windows))]
    let _ = (path, required, unknown_size_files);
    Ok(())
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(900)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .https_only(true)
            .build();
        config.into()
    })
}

fn require_https_url(url: &str) -> Result<String, String> {
    let normalized = if let Some(rest) = url.strip_prefix("http://res.tlauncher.org/unb/libraries/")
    {
        format!("https://cdn-res.tlauncher.org/libraries/{rest}")
    } else if let Some(rest) = url.strip_prefix("http://res.tlauncher.org/libraries/") {
        format!("https://cdn-res.tlauncher.org/libraries/{rest}")
    } else {
        url.to_owned()
    };
    if !normalized.starts_with("https://") {
        return Err(tf!("file.error.https_only", url = url));
    }
    Ok(normalized)
}

fn write_json_atomically(path: &Path, value: &Value) -> Result<(), String> {
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| tf!("file.error.encode_json", error = error))?;
    fs::write(&temporary, bytes).map_err(|error| {
        tf!(
            "file.error.write",
            path = temporary.display(),
            error = error
        )
    })?;
    fs::rename(&temporary, path)
        .map_err(|error| tf!("file.error.finalize", path = path.display(), error = error))
}

fn unique_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .unwrap_or_else(|_| "1".to_owned())
}

fn notify<F>(progress: &mut F, stage: &str, completed: usize, total: usize, detail: &str)
where
    F: FnMut(InstallProgress),
{
    let fraction = if total == 0 {
        0.0
    } else {
        completed as f32 / total as f32
    };
    progress(InstallProgress {
        stage: stage.to_owned(),
        completed,
        total,
        detail: detail.to_owned(),
        fraction,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_cancellation_is_scoped_to_the_worker_and_observed() {
        let cancellation = InstallCancellation::new();
        assert!(check_install_cancelled().is_ok());
        cancellation.cancel();
        let result = with_install_cancellation(cancellation, check_install_cancelled);
        assert_eq!(result, Err(t("install.error.cancelled").to_owned()));
        assert!(check_install_cancelled().is_ok());
    }

    #[test]
    fn download_finalization_replaces_existing_file_without_a_delete_gap() {
        let root = std::env::temp_dir().join(format!(
            "prplauncher-download-replace-test-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        fs::create_dir_all(&root).unwrap();
        let temporary = root.join("download.part");
        let destination = root.join("client.jar");
        fs::write(&temporary, b"new file").unwrap();
        fs::write(&destination, b"old file").unwrap();

        finalize_download_file(&temporary, &destination).unwrap();

        assert_eq!(fs::read(&destination).unwrap(), b"new file");
        assert!(!temporary.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repair_detects_partially_missing_native_extractions() {
        let root = std::env::temp_dir().join(format!(
            "prplauncher-native-repair-test-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let archive_path = root.join("native.jar");
        let natives_dir = root.join("natives");
        fs::create_dir_all(&natives_dir).unwrap();
        assert!(natives_dir.is_dir());
        let file = File::create(&archive_path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("first.dll", options).unwrap();
        archive.write_all(b"first").unwrap();
        archive.start_file("second.dll", options).unwrap();
        archive.write_all(b"second").unwrap();
        archive.finish().unwrap();
        fs::write(natives_dir.join("first.dll"), b"first").unwrap();
        fs::write(natives_dir.join("second.dll"), b"second").unwrap();
        let extractions = vec![NativeExtraction {
            archive: archive_path,
            excludes: None,
        }];

        assert_eq!(count_missing_native_files(&extractions, &natives_dir), 0);
        fs::remove_file(natives_dir.join("second.dll")).unwrap();
        assert!(natives_dir.is_dir());
        assert_eq!(count_missing_native_files(&extractions, &natives_dir), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incomplete_tlauncher_metadata_falls_back_to_forge_coordinates() {
        let version = json!({
            "id": "1.20.1-prp",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "libraries": [{"name": "net.minecraftforge:fmlloader:1.20.1-47.4.32"}]
        });
        let additional = json!({"modpack": {"memory": 4096}});

        let info = modpack_version_info("1.20.1-prp", &version, &additional);

        assert_eq!(info.game_version, "1.20.1");
        assert_eq!(info.loader, "Forge");
        assert_eq!(info.loader_version, "47.4.32");
    }

    #[test]
    fn vanilla_optifine_version_is_inferred_from_its_library_coordinate() {
        let version = json!({
            "id": "OptiFine 26.2",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "assets": "32",
            "libraries": [
                {"name": "optifine:OptiFine:26.2_HD_U_K2_pre5"},
                {"name": "optifine:launchwrapper-of:2.3"}
            ]
        });

        let info = infer_local_pack_version("OptiFine 26.2", &version);

        assert_eq!(info.game_version, "26.2");
        assert_eq!(info.loader, "Vanilla + OptiFine");
        assert_eq!(info.loader_version, "HD_U_K2_pre5");
    }

    #[test]
    fn official_optifine_catalog_filters_and_deduplicates_matching_builds() {
        let html = r#"
            <a href="https://optifine.net/adloadx?f=OptiFine_1.20.1_HD_U_I6.jar">Download</a>
            <a href="https://optifine.net/adloadx?f=OptiFine_1.20.1_HD_U_I6.jar">Mirror</a>
            <a href="https://optifine.net/adloadx?f=preview_OptiFine_1.20.1_HD_U_I7_pre1.jar">Preview</a>
            <a href="https://optifine.net/adloadx?f=OptiFine_1.19.4_HD_U_I4.jar">Other MC</a>
        "#;

        let versions = parse_optifine_versions(html, "1.20.1");

        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].name, "HD U I6");
        assert_eq!(
            versions[0].maturity.as_deref(),
            Some("OptiFine_1.20.1_HD_U_I6.jar")
        );
        assert!(versions[1]
            .maturity
            .as_deref()
            .unwrap()
            .starts_with("preview_"));
        assert_eq!(
            versions[1].maturity.as_deref(),
            Some("preview_OptiFine_1.20.1_HD_U_I7_pre1.jar")
        );
    }

    #[test]
    fn optifine_builds_are_bound_to_their_vanilla_version() {
        assert!(optifine_file_matches_game_version(
            "OptiFine_1.20.1_HD_U_I6.jar",
            "1.20.1"
        ));
        assert!(optifine_file_matches_game_version(
            "OptiFine_1.8.0_HD_U_I7.jar",
            "1.8"
        ));
        assert!(!optifine_file_matches_game_version(
            "OptiFine_1.19.4_HD_U_I4.jar",
            "1.20.1"
        ));
    }

    #[test]
    fn optifine_installer_method_matches_minecraft_generation() {
        assert!(!minecraft_version_uses_optifine_installer("1.13.2"));
        assert!(minecraft_version_uses_optifine_installer("1.14"));
        assert!(minecraft_version_uses_optifine_installer("26.2"));
        assert!(minecraft_version_uses_optifine_installer("24w14a"));
    }

    #[test]
    fn legacy_optifine_metadata_points_to_the_downloaded_installer_artifact() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-optifine-legacy-meta-{}",
            unique_suffix()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let installer = directory.join("OptiFine.jar");
        std::fs::write(&installer, b"installer jar bytes").unwrap();

        let metadata = legacy_optifine_metadata(
            "OptiFine_1.12.2_HD_U_C8.jar",
            &installer,
            "https://optifine.net/downloadx?f=OptiFine_1.12.2_HD_U_C8.jar&x=test",
        )
        .unwrap();

        assert_eq!(metadata["mainClass"], "net.minecraft.launchwrapper.Launch");
        assert_eq!(
            metadata["libraries"][0]["name"],
            "optifine:OptiFine:1.12.2_HD_U_C8"
        );
        assert_eq!(
            metadata["libraries"][0]["downloads"]["artifact"]["path"],
            "optifine/OptiFine/1.12.2_HD_U_C8/OptiFine-1.12.2_HD_U_C8.jar"
        );
        assert_eq!(
            metadata["libraries"][0]["downloads"]["artifact"]["size"],
            19
        );
        assert_eq!(
            metadata["arguments"]["game"],
            json!(["--tweakClass", "optifine.OptiFineTweaker"])
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn optifine_library_metadata_has_repairable_tlauncher_artifacts() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-optifine-artifact-meta-{}",
            unique_suffix()
        ));
        let libraries_dir = directory.join("libraries");
        let installer = directory.join("installer.jar");
        let optifine_library =
            libraries_dir.join("optifine/OptiFine/1.20.1_HD_U_I6/OptiFine-1.20.1_HD_U_I6.jar");
        let launchwrapper_library =
            libraries_dir.join("optifine/launchwrapper-of/2.3/launchwrapper-of-2.3.jar");
        std::fs::create_dir_all(optifine_library.parent().unwrap()).unwrap();
        std::fs::create_dir_all(launchwrapper_library.parent().unwrap()).unwrap();
        std::fs::write(&installer, b"installer bytes").unwrap();
        std::fs::write(&optifine_library, b"installer bytes").unwrap();
        std::fs::write(&launchwrapper_library, b"wrapper bytes").unwrap();
        let mut metadata = json!({
            "libraries": [
                {"name": "optifine:OptiFine:1.20.1_HD_U_I6"},
                {"name": "optifine:launchwrapper-of:2.3"}
            ]
        });

        complete_optifine_library_metadata(
            &mut metadata,
            &libraries_dir,
            &installer,
            "https://optifine.net/downloadx?f=installer.jar&x=test",
        )
        .unwrap();

        assert_eq!(
            metadata["libraries"][0]["downloads"]["artifact"]["url"],
            "https://optifine.net/downloadx?f=installer.jar&x=test"
        );
        assert_eq!(
            metadata["libraries"][1]["downloads"]["artifact"]["path"],
            "optifine/launchwrapper-of/2.3/launchwrapper-of-2.3.jar"
        );
        assert_eq!(
            metadata["libraries"][1]["downloads"]["artifact"]["url"],
            "https://cdn-res.tlauncher.org/libraries/optifine/launchwrapper-of/2.3/launchwrapper-of-2.3.jar"
        );
        assert_eq!(
            metadata["libraries"][1]["downloads"]["artifact"]["size"],
            13
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn optifine_metadata_uses_launchwrapper_with_optifine_tweaker_first() {
        let mut metadata = json!({
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [
                {"name": "optifine:OptiFine:1.20.1_HD_U_I6"},
                {"name": "optifine:launchwrapper-of:2.3"}
            ],
            "arguments": {
                "game": [
                    "--tweakClass", "net.minecraft.launchwrapper.VanillaTweaker",
                    "--tweakClass", "org.tlauncher.tweaker.Tweaker",
                    "--username", "test"
                ],
                "jvm": []
            }
        });

        finalize_optifine_metadata(&mut metadata);

        assert_eq!(metadata["mainClass"], "net.minecraft.launchwrapper.Launch");
        assert_eq!(
            metadata["arguments"]["game"],
            json!([
                "--tweakClass",
                "optifine.OptiFineTweaker",
                "--tweakClass",
                "org.tlauncher.tweaker.Tweaker",
                "--username",
                "test"
            ])
        );
    }

    #[test]
    fn optifine_legacy_library_artifacts_are_normalized_for_prp_repair() {
        let merged = merge_optifine_profile_libraries(
            &[],
            &[json!({
                "name": "optifine:OptiFine:26.2_HD_U_K2_pre5",
                "artifact": {
                    "sha1": "0123456789012345678901234567890123456789",
                    "size": 15,
                    "path": "optifine/OptiFine/26.2_HD_U_K2_pre5/OptiFine-26.2_HD_U_K2_pre5.jar",
                    "url": "http://res.tlauncher.org/unb/libraries/optifine/OptiFine/26.2_HD_U_K2_pre5/OptiFine-26.2_HD_U_K2_pre5.jar"
                }
            })],
        );

        assert_eq!(merged[0]["artifact"]["size"], 15);
        assert_eq!(merged[0]["downloads"]["artifact"]["size"], 15);
        assert_eq!(
            merged[0]["downloads"]["artifact"]["path"],
            "optifine/OptiFine/26.2_HD_U_K2_pre5/OptiFine-26.2_HD_U_K2_pre5.jar"
        );
    }

    #[test]
    fn external_optifine_profile_resolves_without_rewriting_tlauncher_additional() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-native-optifine-test-{}",
            unique_suffix()
        ));
        let version_dir = directory.join("versions").join("OptiFine 26.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        let version = json!({
            "id": "OptiFine 26.2",
            "type": "modified",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "assets": "32",
            "libraries": [
                {"name": "optifine:OptiFine:26.2_HD_U_K2_pre5"},
                {"name": "optifine:launchwrapper-of:2.3"}
            ]
        });
        write_json_atomically(&version_dir.join("OptiFine 26.2.json"), &version).unwrap();
        let original_additional =
            br#"{"source":"local_version_repo","updatedTime":"keep-exact-bytes"}"#;
        let additional_path = version_dir.join("TLauncherAdditional.json");
        std::fs::write(&additional_path, original_additional).unwrap();
        let additional = read_json_file::<Value>(&additional_path).unwrap();

        let spec = resolve_pack_spec(&directory, "OptiFine 26.2", &additional).unwrap();
        let info = modpack_version_info("OptiFine 26.2", &version, &additional);

        assert_eq!(spec.loader_type.id, 0);
        assert_eq!(spec.game_version.name, "26.2");
        assert_eq!(info.loader, "Vanilla + OptiFine");
        assert_eq!(
            std::fs::read(&additional_path).unwrap(),
            original_additional
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn external_optifine_skin_state_is_read_from_tlauncher_metadata() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-optifine-skin-state-{}",
            unique_suffix()
        ));
        let version_dir = directory.join("versions").join("OptiFine 26.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        let metadata_path = version_dir.join("OptiFine 26.2.json");
        write_json_atomically(
            &metadata_path,
            &json!({
                "id": "OptiFine 26.2",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "libraries": [
                    {"name": "optifine:OptiFine:26.2_HD_U_K2_pre5"},
                    {"name": "optifine:launchwrapper-of:2.3"}
                ]
            }),
        )
        .unwrap();
        let additional_path = version_dir.join("TLauncherAdditional.json");
        write_json_atomically(
            &additional_path,
            &json!({"source":"local_version_repo","activateSkinCapeForUserVersion":true}),
        )
        .unwrap();
        assert!(vanilla_tl_skin_cape_needs_setup(
            &directory,
            "OptiFine 26.2"
        ));
        assert!(!has_tl_skin_cape_support(&directory, "OptiFine 26.2"));

        let skin_library = directory
            .join("libraries")
            .join("org/tlauncher/tl_skin_cape_26.2/1.39/tl_skin_cape_26.2-1.39.jar");
        std::fs::create_dir_all(skin_library.parent().unwrap()).unwrap();
        std::fs::write(&skin_library, b"skin library").unwrap();
        let mut metadata: Value = read_json_file(&metadata_path).unwrap();
        metadata["libraries"].as_array_mut().unwrap().push(json!({
            "name": "org.tlauncher:tl_skin_cape_26.2:1.39",
            "downloads": {"artifact": {"path": "org/tlauncher/tl_skin_cape_26.2/1.39/tl_skin_cape_26.2-1.39.jar"}}
        }));
        metadata["arguments"] = json!({
            "game": [{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}],
            "jvm": []
        });
        write_json_atomically(&metadata_path, &metadata).unwrap();
        let mut additional: Value = read_json_file(&additional_path).unwrap();
        additional[VANILLA_SKIN_MARKER] = json!({
            "addedLibraries": ["org.tlauncher:tl_skin_cape_26.2:1.39"]
        });
        write_json_atomically(&additional_path, &additional).unwrap();
        assert!(!vanilla_tl_skin_cape_needs_setup(
            &directory,
            "OptiFine 26.2"
        ));
        assert!(has_tl_skin_cape_support(&directory, "OptiFine 26.2"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn vanilla_skin_tweaker_is_appended_without_removing_optifine_tweaker() {
        let mut version = json!({
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [],
            "arguments": {"game": ["--tweakClass", "optifine.OptiFineTweaker"], "jvm": []}
        });
        let mut additional = json!({});
        let descriptor = json!({
            "name": "org.tlauncher:tl_skin_cape_26.2:1.39",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "arguments": {
                "GAME": [{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}],
                "JVM": []
            },
            "artifact": {
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 1,
                "path": "org/tlauncher/tl_skin_cape/test.jar",
                "url": "https://cdn-res.tlauncher.org/libraries/org/tlauncher/tl_skin_cape/test.jar"
            },
            "requires": []
        });

        apply_vanilla_skin_descriptor(&mut version, &mut additional, &descriptor).unwrap();

        let arguments = version["arguments"]["game"].as_array().unwrap();
        assert!(arguments.contains(&json!("optifine.OptiFineTweaker")));
        assert!(arguments.iter().any(|argument| {
            argument
                .get("values")
                .and_then(Value::as_array)
                .is_some_and(|values| values.contains(&json!("org.tlauncher.tweaker.Tweaker")))
        }));
        remove_vanilla_skin_descriptor(&mut version, &mut additional).unwrap();
        assert_eq!(
            version["arguments"]["game"],
            json!(["--tweakClass", "optifine.OptiFineTweaker"])
        );
        assert_eq!(version["mainClass"], "net.minecraft.launchwrapper.Launch");
    }

    #[test]
    fn missing_tlauncher_loader_metadata_can_be_rebuilt_without_losing_settings() {
        let mut additional = json!({
            "modpack": {"memory": 6144, "modpackMemory": true},
            "customField": "keep"
        });
        let spec = CreateSpec {
            name: "1.20.1-prp".to_owned(),
            loader_type: LoaderType {
                id: 1,
                name: "Forge".to_owned(),
            },
            game_version: GameVersion {
                id: 46,
                name: "1.20.1".to_owned(),
            },
            loader_version: LoaderVersion {
                id: 4462,
                name: "47.4.32".to_owned(),
                maturity: None,
            },
            use_launcher_memory: false,
            memory_mb: 6144,
            tl_skin_cape: false,
        };

        ensure_modpack_version_metadata(&mut additional, "1.20.1-prp", &spec);

        assert_eq!(additional["modpack"]["name"], "1.20.1-prp");
        assert_eq!(additional["modpack"]["memory"], 6144);
        assert_eq!(additional["modpack"]["modpackMemory"], true);
        assert_eq!(
            additional["modpack"]["version"]["gameVersionDTO"]["name"],
            "1.20.1"
        );
        assert_eq!(
            additional["modpack"]["version"]["minecraftVersionTypes"][0]["id"],
            1
        );
        assert_eq!(additional["customField"], "keep");
    }

    #[test]
    fn loader_update_replaces_only_core_files_and_preserves_user_mods() {
        let root =
            std::env::temp_dir().join(format!("prplauncher-update-success-{}", unique_suffix()));
        let stage = root.join("stage");
        let target = root.join("target");
        std::fs::create_dir_all(stage.join("natives")).unwrap();
        std::fs::create_dir_all(target.join("natives")).unwrap();
        std::fs::create_dir_all(target.join("mods")).unwrap();
        std::fs::write(stage.join("pack.json"), b"new metadata").unwrap();
        std::fs::write(stage.join("natives/new.dll"), b"new native").unwrap();
        std::fs::write(target.join("pack.json"), b"old metadata").unwrap();
        std::fs::write(target.join("natives/old.dll"), b"old native").unwrap();
        std::fs::write(target.join("mods/keep.jar"), b"user mod").unwrap();
        let replacements = [
            (PathBuf::from("pack.json"), PathBuf::from("pack.json")),
            (PathBuf::from("natives"), PathBuf::from("natives")),
        ];

        replace_profile_files_transactionally(&stage, &target, &replacements).unwrap();

        assert_eq!(
            std::fs::read(target.join("pack.json")).unwrap(),
            b"new metadata"
        );
        assert_eq!(
            std::fs::read(target.join("natives/new.dll")).unwrap(),
            b"new native"
        );
        assert!(!target.join("natives/old.dll").exists());
        assert_eq!(
            std::fs::read(target.join("mods/keep.jar")).unwrap(),
            b"user mod"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loader_update_rolls_back_on_missing_stage_file() {
        let root =
            std::env::temp_dir().join(format!("prplauncher-update-test-{}", unique_suffix()));
        let stage = root.join("stage");
        let target = root.join("target");
        std::fs::create_dir_all(stage.join("natives")).unwrap();
        std::fs::create_dir_all(target.join("natives")).unwrap();
        std::fs::create_dir_all(target.join("mods")).unwrap();
        std::fs::write(stage.join("pack.json"), b"new metadata").unwrap();
        std::fs::write(stage.join("natives/new.dll"), b"new native").unwrap();
        std::fs::write(target.join("pack.json"), b"old metadata").unwrap();
        std::fs::write(target.join("natives/old.dll"), b"old native").unwrap();
        std::fs::write(target.join("mods/keep.jar"), b"user mod").unwrap();
        let replacements = [
            (PathBuf::from("pack.json"), PathBuf::from("pack.json")),
            (PathBuf::from("missing.jar"), PathBuf::from("pack.jar")),
            (PathBuf::from("natives"), PathBuf::from("natives")),
        ];

        assert!(replace_profile_files_transactionally(&stage, &target, &replacements).is_err());

        assert_eq!(
            std::fs::read(target.join("pack.json")).unwrap(),
            b"old metadata"
        );
        assert_eq!(
            std::fs::read(target.join("natives/old.dll")).unwrap(),
            b"old native"
        );
        assert_eq!(
            std::fs::read(target.join("mods/keep.jar")).unwrap(),
            b"user mod"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_tlauncher_metadata_marks_profile_as_modpack() {
        let spec = CreateSpec {
            name: "1.20.1-prp".to_owned(),
            loader_type: LoaderType {
                id: 1,
                name: "Forge".to_owned(),
            },
            game_version: GameVersion {
                id: 46,
                name: "1.20.1".to_owned(),
            },
            loader_version: LoaderVersion {
                id: 4462,
                name: "47.4.32".to_owned(),
                maturity: None,
            },
            use_launcher_memory: true,
            memory_mb: 4096,
            tl_skin_cape: false,
        };

        let mut version_metadata = json!({
            "id": "1.20.1-prp",
            "additionalFiles": [{"path": "libraries/example.jar"}]
        });
        let additional_files = take_tlauncher_additional_files(&mut version_metadata);
        let additional = tlauncher_additional_value(&spec, additional_files.as_ref());

        assert_eq!(additional["modpack"]["name"], "1.20.1-prp");
        assert_eq!(additional["modpack"]["userInstall"], false);
        assert_eq!(
            additional["modpack"]["version"]["minecraftVersionTypes"][0]["name"],
            "forge"
        );
        assert!(version_metadata.get("additionalFiles").is_none());
        assert_eq!(
            additional["additionalFiles"][0]["path"],
            "libraries/example.jar"
        );
    }

    #[test]
    fn skin_mod_metadata_replaces_only_the_tlauncher_skin_entry() {
        let mut additional = json!({
            "modpack": {
                "version": {
                    "mods": [
                        {"id": 7, "name": "unrelated"},
                        {"id": TL_SKIN_CAPE_MOD_ID, "name": "old TL skin mod"}
                    ]
                }
            }
        });
        replace_tl_skin_cape_entry(
            &mut additional,
            Some(json!({"id": TL_SKIN_CAPE_MOD_ID, "name": "TL skin and cape"})),
        )
        .unwrap();

        let mods = additional["modpack"]["version"]["mods"].as_array().unwrap();
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0]["id"], 7);
        assert_eq!(mods[1]["name"], "TL skin and cape");
    }

    #[test]
    fn skin_cape_requirements_reuse_profile_libraries_by_maven_artifact_key() {
        let descriptor = json!({
            "name": "org.tlauncher:tl_skin_cape_old:1.39",
            "artifact": {"path":"org/tlauncher/tl_skin_cape_old/1.39/mod.jar"},
            "requires": [
                {"name":"net.sf.jopt-simple:jopt-simple:5.0.3","artifact":{"path":"net/sf/jopt-simple/jopt-simple/5.0.3/jopt-simple-5.0.3.jar"}},
                {"name":"net.minecraft:launchwrapper:1.12","artifact":{"path":"net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar"}},
                {"name":"org.ow2.asm:asm:6.2","artifact":{"path":"org/ow2/asm/asm/6.2/asm-6.2.jar"}}
            ]
        });
        let profile_libraries = vec![
            json!({"name":"net.sf.jopt-simple:jopt-simple:4.6"}),
            json!({"name":"net.minecraft:launchwrapper:1.12"}),
        ];

        let entries =
            vanilla_skin_library_entries_for_profile(&descriptor, &profile_libraries).unwrap();

        let names = entries
            .iter()
            .filter_map(|library| library.get("name").and_then(Value::as_str))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["org.tlauncher:tl_skin_cape_old:1.39", "org.ow2.asm:asm:6.2"]
        );
    }

    #[test]
    fn legacy_jinput_platform_downloads_only_its_windows_classifier() {
        let metadata = json!({
            "name": "net.java.jinput:jinput-platform:2.0.5",
            "natives": {"windows": "natives-windows"},
            "downloads": {
                "classifiers": {
                    "natives-windows": {
                        "sha1": "0123456789012345678901234567890123456789",
                        "size": 42,
                        "path": "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-windows.jar",
                        "url": "https://libraries.minecraft.net/net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-windows.jar"
                    }
                }
            }
        });

        let (downloads, _) = library_download_items(&metadata).unwrap();

        assert_eq!(downloads.len(), 1);
        assert!(downloads[0].1);
        assert!(downloads[0]
            .0
            .url
            .ends_with("jinput-platform-2.0.5-natives-windows.jar"));
    }

    #[test]
    fn native_library_with_an_artifact_keeps_both_artifact_and_classifier() {
        let metadata = json!({
            "name": "net.java.jinput:jinput:2.0.5",
            "natives": {"windows": "natives-windows"},
            "downloads": {
                "artifact": {
                    "sha1": "0123456789012345678901234567890123456789",
                    "size": 42,
                    "path": "net/java/jinput/jinput/2.0.5/jinput-2.0.5.jar",
                    "url": "https://libraries.minecraft.net/net/java/jinput/jinput/2.0.5/jinput-2.0.5.jar"
                },
                "classifiers": {
                    "natives-windows": {
                        "sha1": "1123456789012345678901234567890123456789",
                        "size": 24,
                        "path": "net/java/jinput/jinput/2.0.5/jinput-2.0.5-natives-windows.jar",
                        "url": "https://libraries.minecraft.net/net/java/jinput/jinput/2.0.5/jinput-2.0.5-natives-windows.jar"
                    }
                }
            }
        });

        let (downloads, _) = library_download_items(&metadata).unwrap();

        assert_eq!(downloads.len(), 2);
        assert!(!downloads[0].1);
        assert!(downloads[1].1);
    }

    #[test]
    fn windows_x64_library_selection_skips_x86_native_archives() {
        let x86_library = json!({
            "name": "org.lwjgl:lwjgl:3.4.1:natives-windows-x86",
            "rules": [{"action":"allow", "os":{"name":"windows"}}],
            "downloads": {"artifact": {
                "path":"org/lwjgl/lwjgl/3.4.1/lwjgl-3.4.1-natives-windows-x86.jar",
                "url":"https://libraries.example.invalid/lwjgl-x86.jar"
            }}
        });
        let x64_library = json!({
            "name": "org.lwjgl:lwjgl:3.4.1:natives-windows",
            "rules": [{"action":"allow", "os":{"name":"windows"}}]
        });

        assert!(!library_rules_allow_windows(&x86_library));
        assert!(library_rules_allow_windows(&x64_library));
        assert!(library_download_items(&x86_library).unwrap().0.is_empty());
    }

    #[test]
    fn optional_skin_cape_lookup_treats_only_http_404_as_unsupported() {
        assert!(is_http_not_found(&ureq::Error::StatusCode(404)));
        assert!(!is_http_not_found(&ureq::Error::StatusCode(500)));
    }

    #[test]
    fn old_vanilla_skin_metadata_accepts_official_mojang_library_dependencies() {
        let descriptor = json!({
            "name": "org.tlauncher:tl_skin_cape_1.12.2:1.39",
            "artifact": {
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 100,
                "path": "org/tlauncher/tl_skin_cape_1.12.2/1.39/tl_skin_cape_1.12.2-1.39.jar",
                "url": "http://res.tlauncher.org/unb/libraries/org/tlauncher/tl_skin_cape_1.12.2/1.39/tl_skin_cape_1.12.2-1.39.jar"
            },
            "requires": [{
                "name": "net.sf.jopt-simple:jopt-simple:5.0.3",
                "artifact": {
                    "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 78,
                    "path": "net/sf/jopt-simple/jopt-simple/5.0.3/jopt-simple-5.0.3.jar",
                    "url": "https://libraries.minecraft.net/net/sf/jopt-simple/jopt-simple/5.0.3/jopt-simple-5.0.3.jar"
                }
            }]
        });
        let entries = vanilla_skin_library_entries(&descriptor).unwrap();
        let game_dir = PathBuf::from("unused-game-directory");
        let jobs = entries
            .iter()
            .map(|entry| vanilla_skin_library_job(&game_dir, entry))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert_eq!(jobs.len(), 2);
        assert!(jobs[0]
            .url
            .starts_with("https://cdn-res.tlauncher.org/libraries/"));
        assert_eq!(
            jobs[1].url,
            "https://libraries.minecraft.net/net/sf/jopt-simple/jopt-simple/5.0.3/jopt-simple-5.0.3.jar"
        );
        assert!(!is_allowed_vanilla_skin_library_url(
            "https://libraries.minecraft.net.evil.example/libraries/x.jar"
        ));
    }

    #[test]
    fn tl_skin_mod_paths_must_stay_inside_mods() {
        assert_eq!(
            safe_tl_skin_mod_path("mods/tl_skin_cape_forge.jar").unwrap(),
            PathBuf::from("mods/tl_skin_cape_forge.jar")
        );
        assert!(safe_tl_skin_mod_path("mods/../outside.jar").is_err());
        assert!(safe_tl_skin_mod_path("mods\\\\outside.jar").is_err());
        assert!(safe_tl_skin_mod_path("C:/outside.jar").is_err());
    }

    #[test]
    fn vanilla_skin_descriptor_is_added_and_removed_without_losing_other_launch_args() {
        let mut version = json!({
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [],
            "arguments": {
                "game": [{"values": ["--username", "${auth_player_name}"]}],
                "jvm": []
            }
        });
        let mut additional = json!({});
        let descriptor = json!({
            "name": "org.tlauncher:tl_skin_cape_26.4.1:1.39",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "arguments": {
                "GAME": [{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}],
                "JVM": [{"values": ["--add-exports", "jdk.naming.dns/com.sun.jndi.dns=java.naming"]}]
            },
            "artifact": {
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 1,
                "path": "org/tlauncher/tl_skin_cape/test.jar",
                "url": "http://res.tlauncher.org/unb/libraries/org/tlauncher/tl_skin_cape/test.jar"
            },
            "requires": []
        });

        apply_vanilla_skin_descriptor(&mut version, &mut additional, &descriptor).unwrap();
        assert_eq!(version["mainClass"], "net.minecraft.launchwrapper.Launch");
        assert_eq!(version["libraries"].as_array().unwrap().len(), 1);
        assert_eq!(version["arguments"]["game"].as_array().unwrap().len(), 2);
        assert!(additional.get(VANILLA_SKIN_MARKER).is_some());
        assert_eq!(additional["activateSkinCapeForUserVersion"], true);

        remove_vanilla_skin_descriptor(&mut version, &mut additional).unwrap();
        assert_eq!(version["mainClass"], "net.minecraft.client.main.Main");
        assert!(version["libraries"].as_array().unwrap().is_empty());
        assert_eq!(version["arguments"]["game"].as_array().unwrap().len(), 1);
        assert!(additional.get(VANILLA_SKIN_MARKER).is_none());
        assert_eq!(additional["activateSkinCapeForUserVersion"], false);
    }

    #[test]
    fn vanilla_skin_descriptor_without_arguments_uses_the_tlauncher_tweaker() {
        let mut version = json!({
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [],
            "arguments": {"game": [], "jvm": []}
        });
        let mut additional = json!({});
        let descriptor = json!({
            "name": "org.tlauncher:tl_skin_cape_1.16.5:1.39",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "artifact": {
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 1,
                "path": "org/tlauncher/tl_skin_cape_1.16.5/1.39/tl_skin_cape_1.16.5-1.39.jar",
                "url": "http://res.tlauncher.org/unb/libraries/org/tlauncher/tl_skin_cape_1.16.5/1.39/tl_skin_cape_1.16.5-1.39.jar"
            },
            "requires": []
        });

        apply_vanilla_skin_descriptor(&mut version, &mut additional, &descriptor).unwrap();

        assert_eq!(version["mainClass"], "net.minecraft.launchwrapper.Launch");
        assert_eq!(
            version["arguments"]["game"][0]["values"],
            json!(["--tweakClass", "org.tlauncher.tweaker.Tweaker"])
        );
        assert_eq!(
            additional[VANILLA_SKIN_MARKER]["addedGameArguments"],
            json!([{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}])
        );
    }

    #[test]
    fn vanilla_skin_needs_setup_detects_a_flag_only_profile() {
        let directory =
            std::env::temp_dir().join(format!("prplauncher-vanilla-skin-test-{}", unique_suffix()));
        let version_dir = directory.join("versions").join("vanilla-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("TLauncherAdditional.json"),
            br#"{"modpack":{"name":"vanilla-test","version":{"minecraftVersionTypes":[{"id":0,"name":"vanilla"}]}},"activateSkinCapeForUserVersion":true}"#,
        )
        .unwrap();
        std::fs::write(
            version_dir.join("vanilla-test.json"),
            br#"{"id":"vanilla-test","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        assert!(vanilla_tl_skin_cape_needs_setup(&directory, "vanilla-test"));

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn vanilla_skin_badge_requires_tweaker_libraries_and_real_files() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-vanilla-badge-test-{}",
            unique_suffix()
        ));
        let version_dir = directory.join("versions").join("vanilla-pack");
        let library_path = directory
            .join("libraries")
            .join("org/tlauncher/tl_skin_cape_26.4.1/1.39/tl_skin_cape_26.4.1-1.39.jar");
        std::fs::create_dir_all(version_dir.as_path()).unwrap();
        std::fs::create_dir_all(library_path.parent().unwrap()).unwrap();
        std::fs::write(&library_path, b"vanilla tl skin").unwrap();
        let mut additional = json!({
            "activateSkinCapeForUserVersion": true,
            "modpack": {"name": "vanilla-pack", "version": {"minecraftVersionTypes": [{"id": 0}]}}
        });
        additional[VANILLA_SKIN_MARKER] = json!({
            "addedLibraries": ["org.tlauncher:tl_skin_cape_26.4.1:1.39"]
        });
        write_json_atomically(&version_dir.join("TLauncherAdditional.json"), &additional).unwrap();
        let version = json!({
            "id": "vanilla-pack",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "arguments": {"game": [{"values": ["--tweakClass", "org.tlauncher.tweaker.Tweaker"]}]},
            "libraries": [{
                "name": "org.tlauncher:tl_skin_cape_26.4.1:1.39",
                "downloads": {"artifact": {"path": "org/tlauncher/tl_skin_cape_26.4.1/1.39/tl_skin_cape_26.4.1-1.39.jar"}}
            }]
        });
        write_json_atomically(&version_dir.join("vanilla-pack.json"), &version).unwrap();
        assert!(has_tl_skin_cape_support(&directory, "vanilla-pack"));

        std::fs::remove_file(library_path).unwrap();
        assert!(!has_tl_skin_cape_support(&directory, "vanilla-pack"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn skin_badge_requires_metadata_and_the_installed_mod_file() {
        let directory =
            std::env::temp_dir().join(format!("prplauncher-skin-badge-test-{}", unique_suffix()));
        let version_dir = directory.join("versions").join("fabric-pack");
        let mods_dir = version_dir.join("mods");
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(mods_dir.join("tl_skin_cape_fabric.jar"), b"mod").unwrap();
        let additional = json!({
            "skinVersion": true,
            "modpack": {
                "version": {
                    "minecraftVersionTypes": [{"id": 2, "name": "fabric"}],
                    "mods": [{
                        "id": TL_SKIN_CAPE_MOD_ID,
                        "uuid": TL_SKIN_CAPE_MOD_UUID,
                        "version": {"metadata": {"path": "mods/tl_skin_cape_fabric.jar"}}
                    }]
                }
            }
        });
        write_json_atomically(&version_dir.join("TLauncherAdditional.json"), &additional).unwrap();
        assert!(has_tl_skin_cape_support(&directory, "fabric-pack"));
        std::fs::remove_file(mods_dir.join("tl_skin_cape_fabric.jar")).unwrap();
        assert!(!has_tl_skin_cape_support(&directory, "fabric-pack"));

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn vanilla_skin_choice_uses_the_tlauncher_user_version_flag() {
        let spec = CreateSpec {
            name: "vanilla-skin-test".to_owned(),
            loader_type: LoaderType {
                id: 0,
                name: "Vanilla".to_owned(),
            },
            game_version: GameVersion {
                id: 74,
                name: "26.4.1".to_owned(),
            },
            loader_version: LoaderVersion {
                id: 0,
                name: "Vanilla".to_owned(),
                maturity: None,
            },
            use_launcher_memory: true,
            memory_mb: 4096,
            tl_skin_cape: true,
        };
        let additional = tlauncher_additional_value(&spec, None);
        assert_eq!(additional["activateSkinCapeForUserVersion"], true);
        assert_eq!(additional["skinVersion"], false);
    }

    #[test]
    fn combines_official_and_fabric_metadata_without_losing_client_download() {
        let mut loader = json!({
            "id":"fabric-loader-test",
            "type":"release",
            "inheritsFrom":"1.21.11",
            "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.20.1"}],
            "arguments":{"jvm":["-DFabricMcEmu= net.minecraft.client.main.Main "],"game":[]}
        });
        let base = json!({
            "id":"1.21.11",
            "type":"release",
            "mainClass":"net.minecraft.client.main.Main",
            "downloads":{"client":{"url":"https://example.test/client.jar","sha1":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size":12}},
            "assetIndex":{"id":"test-index","url":"https://example.test/index.json","sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","size":20},
            "assets":"test-index",
            "javaVersion":{"component":"java-runtime-delta","majorVersion":21},
            "libraries":[{"name":"org.example:base:1.0"}],
            "arguments":{"game":["--username","${auth_player_name}"],"jvm":["-Xmx2G"]}
        });
        merge_version_metadata(&mut loader, base, "test-pack", "1.21.11").unwrap();
        assert_eq!(loader["id"], "test-pack");
        assert_eq!(loader["type"], "modified");
        assert_eq!(
            loader["mainClass"],
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );
        assert_eq!(
            loader["downloads"]["client"]["sha1"],
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(loader["assetIndex"]["id"], "test-index");
        assert_eq!(loader["javaVersion"]["majorVersion"], 21);
        assert_eq!(loader["libraries"].as_array().unwrap().len(), 2);
        assert_eq!(loader["arguments"]["game"][0]["values"][0], "--username");
        assert_eq!(
            loader["arguments"]["jvm"][1]["values"][0],
            "-DFabricMcEmu= net.minecraft.client.main.Main "
        );
        assert!(loader.get("inheritsFrom").is_none());
    }

    #[test]
    fn repairs_unquoted_dotted_inherits_from_in_legacy_tlauncher_json() {
        let parsed = parse_tlauncher_metadata(
            r#"{"id":"forge-old","inheritsFrom":1.6.3,"mainClass":"net.minecraft.launchwrapper.Launch"}"#,
        )
        .unwrap();

        assert_eq!(parsed["inheritsFrom"], "1.6.3");
    }

    #[test]
    fn does_not_rewrite_unrelated_invalid_json_values() {
        assert!(parse_tlauncher_metadata(r#"{"value":1.2.3}"#).is_err());
    }

    #[test]
    fn merges_loader_legacy_arguments_without_duplicating_vanilla_arguments() {
        let vanilla_arguments = "--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --versionType ${version_type}";
        let mut loader = json!({
            "id":"forge-loader-test",
            "type":"release",
            "inheritsFrom":"1.12.2",
            "mainClass":"net.minecraft.launchwrapper.Launch",
            "libraries":[{"name":"net.minecraftforge:forge:1.12.2-14.23.5.2859"}],
            "minecraftArguments":"--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --versionType Forge --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker"
        });
        let base = json!({
            "id":"1.12.2",
            "type":"release",
            "mainClass":"net.minecraft.client.main.Main",
            "downloads":{"client":{"url":"https://example.test/client.jar","sha1":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size":12}},
            "assetIndex":{"id":"test-index","url":"https://example.test/index.json","sha1":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","size":20},
            "assets":"1.12",
            "libraries":[{"name":"net.sf.jopt-simple:jopt-simple:4.6"}],
            "minecraftArguments":vanilla_arguments
        });

        merge_version_metadata(&mut loader, base, "forge-pack", "1.12.2").unwrap();

        let game_arguments = argument_values(&loader["arguments"], "game");
        assert!(game_arguments.windows(2).any(|pair| {
            pair == [
                "--tweakClass",
                "net.minecraftforge.fml.common.launcher.FMLTweaker",
            ]
        }));
        assert!(game_arguments
            .windows(2)
            .any(|pair| pair == ["--versionType", "Forge"]));
        assert_eq!(
            game_arguments
                .iter()
                .filter(|argument| argument.as_str() == "--username")
                .count(),
            1
        );
        assert!(loader.get("minecraftArguments").is_none());
    }

    #[test]
    fn merges_structured_and_legacy_loader_arguments_together() {
        let mut loader = json!({
            "mainClass":"net.minecraft.launchwrapper.Launch",
            "arguments":{"game":[{"values":["--tweakClass","org.example.StructuredTweaker"]}]},
            "minecraftArguments":"--tweakClass org.example.LegacyTweaker"
        });
        let base = json!({
            "mainClass":"net.minecraft.client.main.Main",
            "downloads":{"client":{"url":"https://example.test/client.jar"}},
            "minecraftArguments":"--username Alex"
        });

        merge_version_metadata(&mut loader, base, "mixed-loader-pack", "1.12.2").unwrap();

        let game_arguments = argument_values(&loader["arguments"], "game");
        assert!(game_arguments
            .windows(2)
            .any(|pair| { pair == ["--tweakClass", "org.example.StructuredTweaker"] }));
        assert!(game_arguments
            .windows(2)
            .any(|pair| { pair == ["--tweakClass", "org.example.LegacyTweaker"] }));
    }

    #[test]
    fn vanilla_argument_arrays_are_normalized_for_launcher_parsing() {
        let mut metadata = json!({
            "arguments": {
                "game": ["--username", "${auth_player_name}"],
                "jvm": ["-Xmx2G"]
            }
        });
        normalize_metadata_arguments(&mut metadata);
        assert_eq!(metadata["arguments"]["game"][0]["values"][0], "--username");
        assert_eq!(
            metadata["arguments"]["game"][1]["values"][0],
            "${auth_player_name}"
        );
        assert_eq!(metadata["arguments"]["jvm"][0]["values"][0], "-Xmx2G");

        let mut legacy = json!({"minecraftArguments":"--username Alex --demo"});
        normalize_metadata_arguments(&mut legacy);
        assert_eq!(legacy["arguments"]["game"][0]["values"][0], "--username");
        assert!(legacy.get("minecraftArguments").is_none());
    }

    #[test]
    fn runtime_configuration_selects_windows_x64_components() {
        let config: RuntimeConfiguration = serde_json::from_value(json!({
            "windows-x64": {
                "java-runtime-epsilon": [{
                    "manifest": {
                        "sha1": "0123456789abcdef0123456789abcdef01234567",
                        "size": 12,
                        "url": "https://piston-meta.mojang.com/v1/packages/0123456789abcdef0123456789abcdef01234567/manifest.json"
                    }
                }]
            }
        }))
        .unwrap();
        let entries = config.windows_x64.get("java-runtime-epsilon").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].manifest.size, 12);
    }

    #[test]
    fn disk_space_estimate_reserves_the_download_cap_for_unknown_sizes() {
        let mut jobs = vec![DownloadJob {
            url: "file://size-unavailable".to_owned(),
            destination: PathBuf::from("missing-file.bin"),
            sha1: None,
            size: None,
            detail: "unknown".to_owned(),
            native_excludes: None,
        }];

        let estimate = estimate_download_space(&mut jobs, 0).unwrap();

        assert_eq!(estimate.known_download_bytes, 0);
        assert_eq!(estimate.unknown_size_files, 1);
        assert_eq!(
            estimate.required_space_bytes,
            MAX_DOWNLOAD_BYTES + DISK_SPACE_SAFETY_MARGIN
        );
    }

    #[test]
    fn disk_space_estimate_skips_a_verified_cached_dependency() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("prplauncher-space-test-{stamp}"));
        std::fs::create_dir_all(&directory).unwrap();
        let cached = directory.join("verified.bin");
        std::fs::write(&cached, b"verified").unwrap();
        let sha1 = format_sha1(Sha1::digest(b"verified").as_slice());
        let mut jobs = vec![DownloadJob {
            url: "file://cached".to_owned(),
            destination: cached,
            sha1: Some(sha1),
            size: Some(8),
            detail: "cached".to_owned(),
            native_excludes: None,
        }];

        let estimate = estimate_download_space(&mut jobs, 0).unwrap();

        assert_eq!(estimate, DiskSpaceEstimate::default());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn disk_space_preflight_refuses_insufficient_space_and_discloses_unknown_sizes() {
        let error = ensure_available_space(64, 128, 2).unwrap_err();
        assert!(error.contains("2"));
        assert!(ensure_available_space(128, 128, 2).is_ok());
    }

    #[test]
    fn disk_space_requirement_adds_known_unknown_and_extraction_reserves() {
        let required = calculate_required_space(100, 2, 300).unwrap();
        assert_eq!(
            required,
            100 + 2 * MAX_DOWNLOAD_BYTES + 300 + DISK_SPACE_SAFETY_MARGIN
        );
        assert!(calculate_required_space(u64::MAX, 1, 0).is_err());
    }

    #[test]
    fn repair_estimate_counts_only_unverified_missing_files() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("prplauncher-repair-test-{stamp}"));
        std::fs::create_dir_all(&directory).unwrap();
        let existing = directory.join("existing.bin");
        std::fs::write(&existing, b"verified contents").unwrap();
        let existing_sha1 = format_sha1(Sha1::digest(b"verified contents").as_slice());
        let mut plan = ProfileRepairPlan {
            version_id: "test".to_owned(),
            missing_files: 0,
            download_bytes: 0,
            unknown_size_files: 0,
            required_space_bytes: 0,
            files: Vec::new(),
            native_extractions: Vec::new(),
            natives_dir: directory.join("natives"),
            runtime_java: None,
        };
        queue_repair_file(
            DownloadJob {
                url: "https://example.test/existing.bin".to_owned(),
                destination: existing,
                sha1: Some(existing_sha1),
                size: Some(17),
                detail: "existing".to_owned(),
                native_excludes: None,
            },
            &mut plan,
        );
        queue_repair_file(
            DownloadJob {
                url: "https://example.test/missing.bin".to_owned(),
                destination: directory.join("missing.bin"),
                sha1: Some("0123456789abcdef0123456789abcdef01234567".to_owned()),
                size: Some(23),
                detail: "missing".to_owned(),
                native_excludes: None,
            },
            &mut plan,
        );
        assert_eq!(plan.missing_files(), 1);
        assert_eq!(plan.download_bytes(), 23);
        assert_eq!(plan.files.len(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn runtime_manifest_paths_reject_traversal_and_accept_java_paths() {
        assert_eq!(
            safe_runtime_relative_path("bin/java.exe").unwrap(),
            PathBuf::from("bin/java.exe")
        );
        assert!(safe_runtime_relative_path("../outside.dll").is_err());
        assert!(safe_runtime_relative_path("bin\\java.exe").is_err());
        assert!(safe_runtime_relative_path("C:/outside.dll").is_err());
    }

    #[test]
    fn repair_metadata_enriches_only_libraries_used_by_the_existing_profile() {
        let local = vec![json!({
            "name":"org.example:chosen:1.0",
            "rules":[{"action":"allow","os":{"name":"windows"}}]
        })];
        let remote = vec![
            json!({
                "name":"org.example:chosen:1.0",
                "downloads":{"artifact":{"url":"https://libraries.minecraft.net/chosen.jar","sha1":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","size":12}}
            }),
            json!({"name":"org.example:unused:2.0"}),
        ];
        let merged = enrich_local_libraries(&local, &remote);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0]["name"], "org.example:chosen:1.0");
        assert_eq!(merged[0]["downloads"]["artifact"]["size"], 12);
        assert_eq!(merged[0]["rules"][0]["os"]["name"], "windows");
    }

    #[test]
    fn repair_spec_reads_profile_loader_ids_without_touching_profile_files() {
        let additional = json!({
            "modpack": {
                "memory": 4096,
                "modpackMemory": false,
                "version": {
                    "gameVersionDTO": {"id": 74, "name": "26.4.1"},
                    "minecraftVersionName": {"id": 106238, "name": "0.20.1"},
                    "minecraftVersionTypes": [{"id": 2, "name": "fabric"}]
                }
            }
        });
        let spec = repair_spec_from_additional("none", &additional).unwrap();
        assert_eq!(spec.name, "none");
        assert_eq!(spec.loader_type.id, 2);
        assert_eq!(spec.game_version.name, "26.4.1");
        assert_eq!(spec.loader_version.id, 106238);
        assert!(spec.use_launcher_memory);
        assert_eq!(spec.memory_mb, 4096);
    }

    #[test]
    fn runtime_manifest_download_urls_are_limited_to_mojang_hosts() {
        assert!(validate_runtime_metadata_url(
            "https://piston-meta.mojang.com/v1/packages/a/manifest.json",
            "piston-meta.mojang.com"
        )
        .is_ok());
        assert!(validate_runtime_metadata_url(
            "https://piston-data.mojang.com/v1/objects/a/java.exe",
            "piston-data.mojang.com"
        )
        .is_ok());
        assert!(validate_runtime_metadata_url(
            "https://example.invalid/java.exe",
            "piston-data.mojang.com"
        )
        .is_err());
    }

    #[test]
    fn upgrades_tlauncher_library_url_and_rejects_other_http() {
        assert_eq!(
            require_https_url("http://res.tlauncher.org/unb/libraries/net/fabricmc/loader.jar")
                .unwrap(),
            "https://cdn-res.tlauncher.org/libraries/net/fabricmc/loader.jar"
        );
        assert!(require_https_url("http://untrusted.invalid/file.jar").is_err());
    }

    #[test]
    fn rejects_path_traversal_modpack_names() {
        assert!(validate_pack_name("safe_pack").is_ok());
        assert!(validate_pack_name("../outside").is_err());
        assert!(validate_pack_name("C:\\outside").is_err());
    }
}
