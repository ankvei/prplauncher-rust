use crate::lang::{t, tf};
use crate::launcher::PackLaunchSettings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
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

const MPS_API: &str = "https://mps.tlauncher.org/api/";
const MOJANG_MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const TLAUNCHER_VERSION: &str = "2.9361";
const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_NATIVE_EXPANDED_BYTES: u64 = 256 * 1024 * 1024;
pub const OPTIFINE_PROFILE_LOADER_ID: u64 = u64::MAX;
pub const OPTIFINE_INSTALLER_LOADER_ID: u64 = u64::MAX - 1;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_profile_label: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OptiFineProfile {
    pub version_id: String,
    pub game_version: String,
    pub build: String,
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
    files: Vec<DownloadJob>,
    native_extractions: Vec<NativeExtraction>,
    natives_dir: PathBuf,
    runtime_java: Option<PathBuf>,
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

pub fn load_catalog() -> Result<Catalog, String> {
    let loader_types: Vec<LoaderType> = get_json(&format!(
        "{MPS_API}minecraftversiontypes?lv={TLAUNCHER_VERSION}"
    ))?;
    if loader_types.is_empty() {
        return Err(t("catalog.error.no_loader_types").to_owned());
    }
    let mut game_versions = HashMap::new();
    for loader in &loader_types {
        let versions: Vec<GameVersion> = get_json(&format!(
            "{MPS_API}gameversions?minecraftVersionType={}&lv={TLAUNCHER_VERSION}",
            loader.id
        ))?;
        game_versions.insert(loader.id, versions);
    }
    Ok(Catalog {
        loader_types,
        game_versions,
    })
}

pub fn discover_optifine_profiles(minecraft_dir: &Path) -> Vec<OptiFineProfile> {
    let Ok(entries) = fs::read_dir(minecraft_dir.join("versions")) else {
        return Vec::new();
    };
    let mut profiles = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let version_id = entry.file_name().to_string_lossy().into_owned();
        if validate_pack_name(&version_id).is_err() {
            continue;
        }
        let version_dir = entry.path();
        let Ok(metadata) = read_json_file::<Value>(&version_dir.join(format!("{version_id}.json")))
        else {
            continue;
        };
        if metadata.get("id").and_then(Value::as_str) != Some(&version_id)
            || metadata.get("mainClass").and_then(Value::as_str)
                != Some("net.minecraft.launchwrapper.Launch")
        {
            continue;
        }
        let jar = version_dir.join(format!("{version_id}.jar"));
        if !fs::symlink_metadata(&jar)
            .is_ok_and(|metadata| !metadata.file_type().is_symlink() && metadata.is_file())
        {
            continue;
        }
        let info = infer_local_pack_version(&version_id, &metadata);
        if info.loader != "Vanilla + OptiFine" || info.game_version.is_empty() {
            continue;
        }
        let has_optifine_launchwrapper = metadata
            .get("libraries")
            .and_then(Value::as_array)
            .is_some_and(|libraries| {
                libraries.iter().any(|library| {
                    library
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.starts_with("optifine:launchwrapper-of:"))
                })
            });
        if !has_optifine_launchwrapper {
            continue;
        }
        profiles.push(OptiFineProfile {
            version_id,
            game_version: info.game_version,
            build: info.loader_version,
        });
    }
    profiles.sort_by(|left, right| {
        right
            .game_version
            .cmp(&left.game_version)
            .then_with(|| left.version_id.cmp(&right.version_id))
    });
    profiles
}

pub fn load_loader_versions(
    game_version: &GameVersion,
    loader: &LoaderType,
) -> Result<Vec<LoaderVersion>, String> {
    let mut versions: Vec<LoaderVersion> = get_json(&format!(
        "{MPS_API}gameversions/{}/minecraftversiontypes/{}",
        game_version.id, loader.id
    ))?;
    versions.sort_by(|left, right| {
        let priority = |version: &LoaderVersion| match version.maturity.as_deref() {
            Some(value) if value.contains("recomme") => 2,
            Some(value) if value.contains("latest") => 1,
            _ => 0,
        };
        priority(right).cmp(&priority(left))
    });
    Ok(versions)
}

pub fn load_optifine_versions(game_version: &GameVersion) -> Result<Vec<LoaderVersion>, String> {
    let html = fetch_optifine_html("https://optifine.net/downloads")?;
    let versions = parse_optifine_versions(&html, &game_version.name);
    if versions.is_empty() {
        return Err(tf!(
            "create.optifine_versions_missing",
            game = game_version.name
        ));
    }
    Ok(versions)
}

fn fetch_optifine_html(url: &str) -> Result<String, String> {
    let url = require_https_url(url)?;
    let mut response = http_agent()
        .get(&url)
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .header("Accept-Language", "en-US,en;q=0.5")
        .header("X-Requested-With", "XMLHttpRequest")
        .call()
        .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
    let html = response
        .body_mut()
        .read_to_string()
        .map_err(|error| tf!("download.error.read_response", url = url, error = error))?;
    if html.len() > MAX_JSON_BYTES {
        return Err(tf!("download.error.metadata_response_too_large", url = url));
    }
    Ok(html)
}

fn parse_optifine_versions(html: &str, game_version: &str) -> Vec<LoaderVersion> {
    let bytes = html.as_bytes();
    let mut versions = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = 0;
    while let Some(relative_end) = bytes[cursor..]
        .windows(b".jar".len())
        .position(|window| window == b".jar")
    {
        let end = cursor + relative_end + b".jar".len();
        let search_start = end.saturating_sub(256);
        let snippet = &bytes[search_start..end];
        let Some(optifine_start) = snippet
            .windows(b"OptiFine_".len())
            .rposition(|window| window == b"OptiFine_")
        else {
            cursor = end;
            continue;
        };
        let mut start = search_start + optifine_start;
        if start >= b"preview_".len() && &bytes[start - b"preview_".len()..start] == b"preview_" {
            start -= b"preview_".len();
        }
        let Ok(filename) = std::str::from_utf8(&bytes[start..end]) else {
            cursor = end;
            continue;
        };
        if !seen.insert(filename.to_owned()) {
            cursor = end;
            continue;
        }
        let Some(name_start) = filename
            .find("OptiFine_")
            .map(|index| index + "OptiFine_".len())
        else {
            cursor = end;
            continue;
        };
        let tail = &filename[name_start..filename.len() - ".jar".len()];
        let Some(build_start) = tail.find("_HD_U") else {
            cursor = end;
            continue;
        };
        let inherited = normalize_optifine_game_version(&tail[..build_start]);
        if inherited != game_version {
            cursor = end;
            continue;
        }
        let build = tail[build_start + "_HD_U".len()..]
            .trim_start_matches('_')
            .replace('_', " ");
        if build.is_empty() {
            cursor = end;
            continue;
        }
        let preview = filename.starts_with("preview_");
        let label = format!("HD U {build}");
        let name = if preview {
            format!("{} ({})", label, t("create.optifine_preview"))
        } else {
            label
        };
        versions.push(LoaderVersion {
            id: versions.len() as u64,
            name,
            // The official catalog does not expose a stable numeric build ID. Keep the
            // validated installer file name here so creation uses the exact selected build.
            maturity: Some(filename.to_owned()),
        });
        cursor = end;
    }
    versions
}

fn normalize_optifine_game_version(version: &str) -> String {
    if let Some(base) = version.strip_suffix(".0") {
        if base.matches('.').count() == 1 {
            return base.to_owned();
        }
    }
    version.to_owned()
}

pub fn inspect_latest_profile() -> Result<String, String> {
    let catalog = load_catalog()?;
    let loader = catalog
        .loader_types
        .iter()
        .find(|loader| loader.name.eq_ignore_ascii_case("fabric"))
        .or_else(|| catalog.loader_types.first())
        .ok_or_else(|| t("catalog.error.no_loader_types").to_owned())?;
    let game = catalog
        .game_versions
        .get(&loader.id)
        .and_then(|versions| versions.first())
        .ok_or_else(|| tf!("catalog.error.no_game_versions", loader = loader.name))?;
    let loaders = load_loader_versions(game, loader)?;
    let loader_version = loaders.first().ok_or_else(|| {
        tf!(
            "catalog.error.no_loader_versions",
            loader = loader.name,
            game = game.name
        )
    })?;
    let combined = fetch_combined_metadata(loader, game, loader_version, "catalog-check")?;
    let libraries = combined
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| t("catalog.error.missing_library_list").to_owned())?;
    let windows_library_entries: Vec<&Value> = libraries
        .iter()
        .filter(|library| library_rules_allow_windows(library))
        .collect();
    let mut download_artifacts = 0usize;
    for library in &windows_library_entries {
        let (items, _) = library_download_items(library)?;
        for (download, _, _) in items {
            require_https_url(&download.url)?;
            if download.sha1.is_none() {
                return Err(tf!(
                    "catalog.error.library_no_sha1",
                    library = library
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_else(|| t("common.unknown"))
                ));
            }
            download_artifacts += 1;
        }
    }
    let windows_libraries = windows_library_entries.len();
    let client: DownloadInfo = serde_json::from_value(
        combined
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .cloned()
            .ok_or_else(|| t("catalog.error.no_client_jar").to_owned())?,
    )
    .map_err(|error| tf!("catalog.error.client_metadata", error = error))?;
    let asset_index: AssetIndexInfo = serde_json::from_value(
        combined
            .get("assetIndex")
            .cloned()
            .ok_or_else(|| t("catalog.error.no_asset_index").to_owned())?,
    )
    .map_err(|error| tf!("catalog.error.asset_index_metadata", error = error))?;
    let main_class = combined
        .get("mainClass")
        .and_then(Value::as_str)
        .ok_or_else(|| t("catalog.error.no_main_class").to_owned())?;
    let runtime = combined
        .get("javaVersion")
        .and_then(|java| java.get("component"))
        .and_then(Value::as_str)
        .ok_or_else(|| t("catalog.error.no_java_runtime").to_owned())?;
    if windows_libraries == 0
        || client.sha1.is_none()
        || asset_index.sha1.is_none()
        || !client.url.starts_with("https://")
        || !asset_index.url.starts_with("https://")
    {
        return Err(t("catalog.error.missing_integrity").to_owned());
    }
    Ok(tf!(
        "catalog.installer_summary",
        loader = loader.name,
        game = game.name,
        loader_version = loader_version.name,
        main_class = main_class,
        windows_libraries = windows_libraries,
        artifacts = download_artifacts,
        runtime = runtime,
        asset_index = asset_index.id
    ))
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
    let mut combined: Value = serde_json::from_str(&remote.value)
        .map_err(|error| tf!("meta.error.loader_invalid_json", error = error))?;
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

pub fn create_modpack<F>(
    minecraft_dir: &Path,
    spec: &CreateSpec,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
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
    match result {
        Ok(()) => {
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
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&stage_dir);
            Err(error)
        }
    }
}

pub fn create_optifine_modpack<F>(
    minecraft_dir: &Path,
    source_profile_id: &str,
    spec: &CreateSpec,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    validate_pack_name(&spec.name)?;
    validate_pack_name(source_profile_id)?;
    if spec.memory_mb < 512 {
        return Err(t("install.error.memory_too_low").to_owned());
    }
    if spec.loader_type.id != 0 {
        return Err(t("create.optifine_profile_missing").to_owned());
    }
    let source_dir = minecraft_dir.join("versions").join(source_profile_id);
    let source_dir_metadata = fs::symlink_metadata(&source_dir).map_err(|error| {
        tf!(
            "file.error.read",
            path = source_dir.display(),
            error = error
        )
    })?;
    if source_dir_metadata.file_type().is_symlink() || !source_dir_metadata.is_dir() {
        return Err(tf!(
            "file.error.read",
            path = source_dir.display(),
            error = "not a regular folder"
        ));
    }
    let source_metadata_path = source_dir.join(format!("{source_profile_id}.json"));
    let source_metadata: Value = read_json_file(&source_metadata_path)?;
    if source_metadata.get("id").and_then(Value::as_str) != Some(source_profile_id) {
        return Err(t("repair.error.metadata_id_mismatch").to_owned());
    }
    let source_info = infer_local_pack_version(source_profile_id, &source_metadata);
    if source_info.loader != "Vanilla + OptiFine"
        || source_info.game_version != spec.game_version.name
    {
        return Err(t("create.optifine_profile_missing").to_owned());
    }
    let source_jar = source_dir.join(format!("{source_profile_id}.jar"));
    let source_jar_metadata = fs::symlink_metadata(&source_jar).map_err(|error| {
        tf!(
            "file.error.read",
            path = source_jar.display(),
            error = error
        )
    })?;
    if source_jar_metadata.file_type().is_symlink() || !source_jar_metadata.is_file() {
        return Err(tf!(
            "file.error.read",
            path = source_jar.display(),
            error = "not a regular file"
        ));
    }
    let source_additional: Value =
        match read_json_file(&source_dir.join("TLauncherAdditional.json")) {
            Ok(additional) => additional,
            Err(_) => json!({}),
        };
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
        create_modpack_inner(minecraft_dir, &stage_dir, spec, &mut progress)?;
        let staged_metadata_path = stage_dir.join(format!("{}.json", spec.name));
        let mut metadata: Value = read_json_file(&staged_metadata_path)?;
        let generated_libraries = metadata
            .get("libraries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let profile_libraries = source_metadata
            .get("libraries")
            .and_then(Value::as_array)
            .ok_or_else(|| t("repair.error.local_no_library_list").to_owned())?;
        let libraries = merge_optifine_profile_libraries(&generated_libraries, profile_libraries);
        metadata["libraries"] = Value::Array(libraries.clone());
        for key in ["assetIndex", "assets", "javaVersion", "logging"] {
            if let Some(value) = source_metadata.get(key) {
                metadata[key] = value.clone();
            }
        }
        if source_metadata.get("arguments").is_some() {
            metadata["arguments"] = source_metadata["arguments"].clone();
        }
        if let Some(main_class) = source_metadata.get("mainClass") {
            metadata["mainClass"] = main_class.clone();
        }
        if let Some(client) = source_metadata
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .cloned()
        {
            metadata["downloads"]["client"] = client;
        }
        metadata["id"] = Value::String(spec.name.clone());
        metadata["type"] = Value::String("modified".to_owned());

        let mut repair_plan = ProfileRepairPlan {
            version_id: spec.name.clone(),
            missing_files: 0,
            download_bytes: 0,
            files: Vec::new(),
            native_extractions: Vec::new(),
            natives_dir: stage_dir.join("natives"),
            runtime_java: None,
        };
        plan_repair_libraries(minecraft_dir, &libraries, &mut repair_plan)?;
        plan_repair_additional_files(minecraft_dir, &source_additional, &mut repair_plan)?;
        if !repair_plan.files.is_empty() || !repair_plan.native_extractions.is_empty() {
            execute_profile_repair(repair_plan, &mut progress)?;
        }

        let staged_jar = stage_dir.join(format!("{}.jar", spec.name));
        fs::copy(&source_jar, &staged_jar).map_err(|error| {
            tf!(
                "file.error.write",
                path = staged_jar.display(),
                error = error
            )
        })?;
        write_json_atomically(&staged_metadata_path, &metadata)?;

        let staged_additional_path = stage_dir.join("TLauncherAdditional.json");
        let mut additional: Value = read_json_file(&staged_additional_path)?;
        merge_optifine_profile_additional(&source_additional, &mut additional);
        write_json_atomically(&staged_additional_path, &additional)?;
        if spec.tl_skin_cape {
            set_tl_skin_cape_in_pack_dir(&stage_dir, true, false)?;
        }
        if !staged_jar.is_file()
            || !staged_metadata_path.is_file()
            || !stage_dir.join("natives").is_dir()
        {
            return Err(t("install.error.final_validation").to_owned());
        }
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
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    result
}

pub fn create_optifine_installation<F>(
    minecraft_dir: &Path,
    spec: &CreateSpec,
    optifine_file: &str,
    mut progress: F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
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
        create_modpack_inner(minecraft_dir, &stage_dir, &vanilla_spec, &mut progress)?;
        let staged_metadata_path = stage_dir.join(format!("{}.json", spec.name));
        let vanilla_metadata: Value = read_json_file(&staged_metadata_path)?;
        let java_component = vanilla_metadata
            .get("javaVersion")
            .and_then(|java| java.get("component"))
            .and_then(Value::as_str)
            .unwrap_or("java-runtime-epsilon");
        let mut runtime_plan = ProfileRepairPlan {
            version_id: spec.name.clone(),
            missing_files: 0,
            download_bytes: 0,
            files: Vec::new(),
            native_extractions: Vec::new(),
            natives_dir: stage_dir.join("natives"),
            runtime_java: None,
        };
        plan_repair_runtime(minecraft_dir, java_component, &mut runtime_plan)?;
        if runtime_plan.download_bytes > 0 {
            check_available_disk_space(
                minecraft_dir,
                runtime_plan
                    .download_bytes
                    .saturating_add(128 * 1024 * 1024),
            )?;
        }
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
        fs::create_dir_all(&installer_root)
            .map_err(|error| tf!("install.error.create_stage_folder", error = error))?;
        let install_result = (|| {
            let installer_jar = installer_root.join(optifine_file);
            let installer_download_url =
                download_optifine_installer(optifine_file, &installer_jar, &mut progress)?;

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

fn download_optifine_installer<F>(
    file_name: &str,
    destination: &Path,
    progress: &mut F,
) -> Result<String, String>
where
    F: FnMut(InstallProgress),
{
    validate_optifine_file_name(file_name)?;
    notify(
        progress,
        t("progress.stage.optifine_installer"),
        0,
        1,
        file_name,
    );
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

    let mut errors = Vec::new();
    for url in urls {
        let _ = fs::remove_file(destination);
        match download_to_file(
            &url,
            destination,
            None,
            None,
            t("progress.stage.optifine_installer"),
            0,
            1,
            progress,
        ) {
            Ok(()) => match File::open(destination) {
                Ok(file) => match ZipArchive::new(file) {
                    Ok(mut archive) => {
                        if archive.by_name("optifine/Installer.class").is_ok() {
                            return Ok(url);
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

fn merge_optifine_profile_additional(source: &Value, target: &mut Value) {
    let (Some(source), Some(target)) = (source.as_object(), target.as_object_mut()) else {
        return;
    };
    for (key, value) in source {
        if matches!(
            key.as_str(),
            "modpack"
                | "activateSkinCapeForUserVersion"
                | "skinVersion"
                | "jar"
                | "source"
                | "additionalFiles"
        ) {
            continue;
        }
        target.entry(key.clone()).or_insert_with(|| value.clone());
    }
    if let Some(files) = source.get("additionalFiles") {
        target.insert("additionalFiles".to_owned(), files.clone());
    }
}

const TL_SKIN_CAPE_MOD_ID: u64 = 10_000_020;
const TL_SKIN_CAPE_MOD_UUID: &str = "cd3ef9ea-62dd-11e6-b39e-002590a1379b";
const TLAUNCHER_LIBRARIES_INDEX: &str =
    "https://repo.tlauncher.org/update/downloads/libraries/org/tlauncher/authlib/libraries-1.7.json";
const VANILLA_SKIN_MARKER: &str = "prplauncherVanillaSkinCape";

fn find_vanilla_skin_descriptor(game_version: &str) -> Result<Value, String> {
    let catalog: Value = get_json(TLAUNCHER_LIBRARIES_INDEX)?;
    catalog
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
        .cloned()
        .ok_or_else(|| t("install.error.skin_mod_unavailable").to_owned())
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

fn download_vanilla_skin_libraries(version_dir: &Path, entries: &[Value]) -> Result<(), String> {
    let minecraft_dir = version_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
    let libraries_dir = minecraft_dir.join("libraries");
    let mut downloads = Vec::new();
    let mut required_bytes = 0u64;
    for library in entries {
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
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let size = download
            .size
            .filter(|size| *size > 0 && *size <= MAX_DOWNLOAD_BYTES)
            .ok_or_else(|| t("install.error.skin_mod_invalid_metadata").to_owned())?;
        let url = require_https_url(&download.url)?;
        if !url.starts_with("https://cdn-res.tlauncher.org/libraries/") {
            return Err(t("install.error.skin_mod_invalid_metadata").to_owned());
        }
        let destination = libraries_dir.join(library_relative_path(library, &download)?);
        if !file_matches_download(&destination, sha1, Some(size)) {
            required_bytes = required_bytes.saturating_add(size);
        }
        downloads.push((url, destination, sha1.to_owned(), size));
    }
    check_available_disk_space(minecraft_dir, required_bytes)?;
    let mut no_progress = |_| {};
    let total = downloads.len();
    for (index, (url, destination, sha1, size)) in downloads.into_iter().enumerate() {
        download_to_file(
            &url,
            &destination,
            Some(&sha1),
            Some(size),
            t("progress.stage.skin_mod"),
            index,
            total,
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

    let libraries = version
        .get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
    for library in vanilla_skin_library_entries(descriptor)? {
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
        let metadata = read_json_file::<Value>(&version_dir.join(format!("{version_id}.json")));
        return crate::launcher::is_external_tlauncher_profile(minecraft_dir, version_id)
            && metadata.is_ok_and(|version| {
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
    let version = read_json_file::<Value>(&version_dir.join(format!("{version_id}.json")))?;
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
        let (game_version, optifine_version) = build
            .split_once('_')
            .map(|(game, build)| (game, build))
            .unwrap_or((build, ""));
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
    let version = read_json_file::<Value>(
        &minecraft_dir
            .join("versions")
            .join(version_id)
            .join(format!("{version_id}.json")),
    )?;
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
                local_profile_id: None,
                local_profile_label: None,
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
        let entity: Value = get_json(&format!(
            "{MPS_API}client/gameentities/{TL_SKIN_CAPE_MOD_ID}/installing?gameversion={game_version_id}&minecraftVersionType={loader_type_id}&type=MOD"
        ))?;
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
            t("progress.stage.skin_mod"),
            0,
            1,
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
        let descriptor = find_vanilla_skin_descriptor(game_version)?;
        let libraries = vanilla_skin_library_entries(&descriptor)?;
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

pub fn inspect_profile_repair(
    minecraft_dir: &Path,
    version_id: &str,
    custom_java: Option<&Path>,
) -> Result<ProfileRepairPlan, String> {
    validate_pack_name(version_id)?;
    if custom_java.is_some_and(|path| !path.is_file()) {
        return Err(t("repair.error.custom_java_missing").to_owned());
    }

    let version_dir = minecraft_dir.join("versions").join(version_id);
    let metadata_path = version_dir.join(format!("{version_id}.json"));
    let local_metadata: Value = read_json_file(&metadata_path)?;
    if local_metadata.get("id").and_then(Value::as_str) != Some(version_id) {
        return Err(t("repair.error.metadata_id_mismatch").to_owned());
    }
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let additional: Value = match std::fs::read(&additional_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| tf!("repair.error.cannot_determine_source", error = error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(tf!("repair.error.cannot_determine_source", error = error)),
    };
    let external_tlauncher_profile =
        crate::launcher::is_external_tlauncher_profile(minecraft_dir, version_id);
    let integrated_optifine = version_uses_integrated_optifine(version_id, &local_metadata);
    let spec = resolve_pack_spec(minecraft_dir, version_id, &additional)?;
    let combined = fetch_combined_metadata(
        &spec.loader_type,
        &spec.game_version,
        &spec.loader_version,
        version_id,
    )?;

    let mut plan = ProfileRepairPlan {
        version_id: version_id.to_owned(),
        missing_files: 0,
        download_bytes: 0,
        files: Vec::new(),
        native_extractions: Vec::new(),
        natives_dir: version_dir.join("natives"),
        runtime_java: None,
    };
    let remote_libraries = combined
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| t("repair.error.remote_no_library_list").to_owned())?;
    let local_libraries = local_metadata
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| t("repair.error.local_no_library_list").to_owned())?;
    let local_libraries = merge_optifine_profile_libraries(&[], local_libraries);
    let libraries = enrich_local_libraries(&local_libraries, remote_libraries);
    plan_repair_libraries(minecraft_dir, &libraries, &mut plan)?;
    plan_repair_additional_files(minecraft_dir, &additional, &mut plan)?;
    if !external_tlauncher_profile && !integrated_optifine {
        plan_repair_client(minecraft_dir, version_id, &combined, &mut plan)?;
    }
    plan_repair_assets(minecraft_dir, &combined, &mut plan)?;
    if custom_java.is_none() {
        let component = combined
            .get("javaVersion")
            .and_then(|java| java.get("component"))
            .and_then(Value::as_str)
            .or_else(|| {
                local_metadata
                    .get("javaVersion")
                    .and_then(|java| java.get("component"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("java-runtime-epsilon");
        plan_repair_runtime(minecraft_dir, component, &mut plan)?;
    }
    if !plan.natives_dir.is_dir()
        || std::fs::read_dir(&plan.natives_dir).is_ok_and(|mut entries| entries.next().is_none())
    {
        plan.missing_files = plan
            .missing_files
            .saturating_add(plan.native_extractions.len());
    }
    if plan.download_bytes > 0 {
        check_available_disk_space(
            minecraft_dir,
            plan.download_bytes.saturating_add(128 * 1024 * 1024),
        )?;
    }
    Ok(plan)
}

pub fn execute_profile_repair<F>(plan: ProfileRepairPlan, mut progress: F) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    if !plan.files.is_empty() {
        download_files_parallel(
            plan.files,
            t("progress.stage.restoring_game_files"),
            &mut progress,
        )?;
    }
    if !plan.native_extractions.is_empty() {
        std::fs::create_dir_all(&plan.natives_dir)
            .map_err(|error| tf!("repair.error.create_natives_folder", error = error))?;
        let total = plan.native_extractions.len();
        for (index, extraction) in plan.native_extractions.iter().enumerate() {
            extract_natives(
                &extraction.archive,
                &plan.natives_dir,
                extraction.excludes.as_deref(),
            )?;
            notify(
                &mut progress,
                t("progress.stage.restoring_natives"),
                index + 1,
                total,
                extraction
                    .archive
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
            );
        }
    }
    if let Some(java) = &plan.runtime_java {
        if !java.is_file() {
            return Err(tf!(
                "repair.error.java_still_missing",
                path = java.display()
            ));
        }
    }
    Ok(())
}

fn enrich_local_libraries(local: &[Value], remote: &[Value]) -> Vec<Value> {
    local
        .iter()
        .map(|entry| {
            let name = entry.get("name").and_then(Value::as_str);
            let Some(remote_entry) = name.and_then(|name| {
                remote
                    .iter()
                    .find(|candidate| candidate.get("name").and_then(Value::as_str) == Some(name))
            }) else {
                return entry.clone();
            };
            let mut merged = remote_entry.clone();
            if let (Some(merged), Some(local)) = (merged.as_object_mut(), entry.as_object()) {
                for (key, value) in local {
                    merged.insert(key.clone(), value.clone());
                }
            }
            merged
        })
        .collect()
}

fn plan_repair_additional_files(
    minecraft_dir: &Path,
    additional: &Value,
    plan: &mut ProfileRepairPlan,
) -> Result<(), String> {
    let Some(files) = additional.get("additionalFiles").and_then(Value::as_array) else {
        return Ok(());
    };
    for entry in files {
        let mut download: DownloadInfo = serde_json::from_value(entry.clone())
            .map_err(|error| tf!("repair.error.cannot_determine_source", error = error))?;
        let relative = library_relative_path(entry, &download)?;
        let destination = minecraft_dir.join("libraries").join(relative);
        if plan.files.iter().any(|job| job.destination == destination)
            || existing_file_matches_metadata(&destination, download.sha1.as_deref(), download.size)
        {
            continue;
        }
        resolve_download_integrity(&mut download)?;
        queue_repair_file(
            DownloadJob {
                url: download.url,
                destination,
                sha1: download.sha1,
                size: download.size,
                detail: t("common.library").to_owned(),
                native_excludes: None,
            },
            plan,
        );
    }
    Ok(())
}

fn repair_spec_from_additional(version_id: &str, additional: &Value) -> Result<CreateSpec, String> {
    let modpack = additional
        .get("modpack")
        .ok_or_else(|| t("repair.error.no_modpack_metadata").to_owned())?;
    let version = modpack
        .get("version")
        .ok_or_else(|| t("repair.error.no_loader_version_metadata").to_owned())?;
    let loader = version
        .get("minecraftVersionTypes")
        .and_then(Value::as_array)
        .and_then(|loaders| loaders.first())
        .ok_or_else(|| t("repair.error.no_loader_type").to_owned())?;
    let game = version
        .get("gameVersionDTO")
        .ok_or_else(|| t("repair.error.no_game_version").to_owned())?;
    let loader_version = version
        .get("minecraftVersionName")
        .ok_or_else(|| t("repair.error.no_loader_build").to_owned())?;
    let number = |value: &Value, key: &str, label: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(|| tf!("repair.error.invalid_id", label = label))
    };
    let name = |value: &Value, key: &str, label: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| tf!("repair.error.missing_name", label = label))
    };
    let loader_label = t("repair.label.loader");
    let game_label = t("repair.label.game_version");
    let loader_version_label = t("repair.label.loader_version");
    let loader_id = number(loader, "id", loader_label)?;
    let game_id = number(game, "id", game_label)?;
    let loader_version_id = number(loader_version, "id", loader_version_label)?;
    let memory_mb = modpack
        .get("memory")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 512)
        .unwrap_or(4096);
    Ok(CreateSpec {
        name: version_id.to_owned(),
        loader_type: LoaderType {
            id: loader_id,
            name: name(loader, "name", loader_label)?,
        },
        game_version: GameVersion {
            id: game_id,
            name: name(game, "name", game_label)?,
            local_profile_id: None,
            local_profile_label: None,
        },
        loader_version: LoaderVersion {
            id: loader_version_id,
            name: name(loader_version, "name", loader_version_label)?,
            maturity: None,
        },
        use_launcher_memory: modpack.get("modpackMemory").and_then(Value::as_bool) != Some(true),
        memory_mb,
        tl_skin_cape: additional.get("skinVersion").and_then(Value::as_bool) == Some(true)
            || additional
                .get("activateSkinCapeForUserVersion")
                .and_then(Value::as_bool)
                == Some(true),
    })
}

fn plan_repair_libraries(
    minecraft_dir: &Path,
    libraries: &[Value],
    plan: &mut ProfileRepairPlan,
) -> Result<(), String> {
    let libraries_dir = minecraft_dir.join("libraries");
    let mut seen = HashSet::new();
    for library in libraries {
        if !library_rules_allow_windows(library) {
            continue;
        }
        let name = library
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| t("library.error.no_coordinate").to_owned())?;
        let (mut downloads, inherited_excludes) = library_download_items(library)?;
        if name.split(':').nth(3).is_some_and(|classifier| {
            classifier.contains("natives-windows-arm64")
                || classifier.contains("natives-windows-aarch64")
        }) {
            let classifier = name.split(':').nth(3).unwrap_or_default();
            let download = parse_classifier_download(library, classifier)
                .or_else(|_| fallback_library_download(library, Some(classifier)))?;
            downloads.push((download, false, inherited_excludes.clone()));
        }
        for (mut download, extract_native, excludes) in downloads {
            let relative = library_relative_path(library, &download)?;
            let destination = libraries_dir.join(relative);
            if !seen.insert(destination.clone()) {
                continue;
            }
            if !existing_file_matches_metadata(
                &destination,
                download.sha1.as_deref(),
                download.size,
            ) {
                resolve_download_integrity(&mut download)?;
                queue_repair_file(
                    DownloadJob {
                        url: download.url,
                        destination: destination.clone(),
                        sha1: download.sha1,
                        size: download.size,
                        detail: name.to_owned(),
                        native_excludes: None,
                    },
                    plan,
                );
            }
            if extract_native {
                plan.native_extractions.push(NativeExtraction {
                    archive: destination,
                    excludes: excludes.or(inherited_excludes.clone()),
                });
            }
        }
    }
    Ok(())
}

fn plan_repair_client(
    minecraft_dir: &Path,
    version_id: &str,
    metadata: &Value,
    plan: &mut ProfileRepairPlan,
) -> Result<(), String> {
    let mut client: DownloadInfo = serde_json::from_value(
        metadata
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .cloned()
            .ok_or_else(|| t("repair.error.no_client_jar_download").to_owned())?,
    )
    .map_err(|error| tf!("repair.error.client_metadata", error = error))?;
    let destination = minecraft_dir
        .join("versions")
        .join(version_id)
        .join(format!("{version_id}.jar"));
    if !existing_file_matches_metadata(&destination, client.sha1.as_deref(), client.size) {
        resolve_download_integrity(&mut client)?;
        queue_repair_file(
            DownloadJob {
                url: client.url,
                destination,
                sha1: client.sha1,
                size: client.size,
                detail: t("detail.minecraft_client_jar").to_owned(),
                native_excludes: None,
            },
            plan,
        );
    }
    Ok(())
}

fn plan_repair_assets(
    minecraft_dir: &Path,
    metadata: &Value,
    plan: &mut ProfileRepairPlan,
) -> Result<(), String> {
    let mut index_info: AssetIndexInfo = serde_json::from_value(
        metadata
            .get("assetIndex")
            .cloned()
            .ok_or_else(|| t("repair.error.no_asset_index").to_owned())?,
    )
    .map_err(|error| tf!("repair.error.asset_index_metadata", error = error))?;
    if index_info.sha1.is_none() {
        index_info.sha1 = hash_from_mojang_object_url(&index_info.url);
    }
    let index_path = minecraft_dir
        .join("assets")
        .join("indexes")
        .join(format!("{}.json", index_info.id));
    let index_valid = index_path.is_file()
        && index_info.sha1.as_deref().is_some_and(|sha1| {
            index_info.size.is_none_or(|size| {
                std::fs::metadata(&index_path)
                    .map(|metadata| metadata.len() == size)
                    .unwrap_or(false)
            }) && hash_file_matches(&index_path, sha1)
        });
    let index: AssetIndex = if index_valid {
        read_json_file(&index_path)?
    } else {
        if index_info.sha1.is_none() {
            return Err(t("repair.error.asset_index_no_sha1").to_owned());
        }
        let index_bytes = get_bytes(
            &index_info.url,
            index_info.sha1.as_deref(),
            index_info.size,
            t("progress.stage.asset_index_metadata"),
            &mut |_| {},
        )?;
        serde_json::from_slice(&index_bytes)
            .map_err(|error| tf!("repair.error.asset_index_invalid_json", error = error))?
    };
    if !index_valid {
        let size = index_info.size;
        let sha1 = index_info
            .sha1
            .clone()
            .ok_or_else(|| t("repair.error.asset_index_metadata_no_sha1").to_owned())?;
        queue_repair_file(
            DownloadJob {
                url: index_info.url,
                destination: index_path,
                sha1: Some(sha1),
                size,
                detail: t("detail.minecraft_asset_index").to_owned(),
                native_excludes: None,
            },
            plan,
        );
    }

    let objects_dir = minecraft_dir.join("assets").join("objects");
    let mut unique = HashMap::<String, Option<u64>>::new();
    for object in index.objects.values() {
        if object.hash.len() != 40 || !object.hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(tf!("repair.error.asset_invalid_sha1", hash = object.hash));
        }
        unique.entry(object.hash.clone()).or_insert(object.size);
    }
    for (hash, size) in unique {
        let path = objects_dir.join(&hash[..2]).join(&hash);
        let valid = path.is_file()
            && size.is_none_or(|size| {
                std::fs::metadata(&path)
                    .map(|metadata| metadata.len() == size)
                    .unwrap_or(false)
            })
            && hash_file_matches(&path, &hash);
        if !valid {
            if size.is_none() {
                return Err(tf!("repair.error.asset_no_size", hash = hash));
            }
            queue_repair_file(
                DownloadJob {
                    url: format!(
                        "https://resources.download.minecraft.net/{}/{hash}",
                        &hash[..2]
                    ),
                    destination: path,
                    sha1: Some(hash),
                    size,
                    detail: t("detail.minecraft_asset").to_owned(),
                    native_excludes: None,
                },
                plan,
            );
        }
    }
    Ok(())
}

fn plan_repair_runtime(
    minecraft_dir: &Path,
    component: &str,
    plan: &mut ProfileRepairPlan,
) -> Result<(), String> {
    if component.is_empty()
        || !component
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(tf!(
            "repair.error.unsafe_runtime_component",
            component = component
        ));
    }
    let config_url = "https://rescl.tl.vg/b/jvm/java_configuration.json";
    let config: RuntimeConfiguration = get_json(config_url)?;
    let candidates = config
        .windows_x64
        .get(component)
        .ok_or_else(|| tf!("repair.error.runtime_no_entry", component = component))?;
    let candidate = candidates
        .last()
        .ok_or_else(|| tf!("repair.error.runtime_no_release", component = component))?;
    validate_runtime_metadata_url(&candidate.manifest.url, "piston-meta.mojang.com")?;
    if candidate.manifest.size > MAX_JSON_BYTES as u64 {
        return Err(t("repair.error.runtime_manifest_too_large").to_owned());
    }
    let manifest_bytes = get_bytes(
        &candidate.manifest.url,
        Some(&candidate.manifest.sha1),
        Some(candidate.manifest.size),
        t("progress.stage.runtime_manifest"),
        &mut |_| {},
    )?;
    let manifest: RuntimeManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| tf!("repair.error.runtime_manifest_invalid_json", error = error))?;
    if manifest.files.len() > 10_000 {
        return Err(t("repair.error.runtime_manifest_too_many_files").to_owned());
    }
    let runtime_root = minecraft_dir
        .join("runtime")
        .join(component)
        .join("windows")
        .join(component);
    let mut found_java = false;
    for (relative, entry) in manifest.files {
        match entry.kind.as_str() {
            "directory" => continue,
            "file" => {}
            other => return Err(tf!("repair.error.runtime_unsupported_entry", entry = other)),
        }
        let relative_path = safe_runtime_relative_path(&relative)?;
        let mut download = entry
            .downloads
            .and_then(|downloads| downloads.raw)
            .ok_or_else(|| tf!("repair.error.runtime_no_download", file = relative))?;
        validate_runtime_metadata_url(&download.url, "piston-data.mojang.com")?;
        if download.sha1.as_deref().is_none_or(|hash| hash.len() != 40) || download.size.is_none() {
            return Err(tf!(
                "repair.error.runtime_incomplete_integrity",
                file = relative
            ));
        }
        let destination = runtime_root.join(relative_path);
        if relative == "bin/java.exe" {
            found_java = true;
            plan.runtime_java = Some(destination.clone());
        }
        let size = download.size.unwrap_or_default();
        if !file_matches_download(&destination, download.sha1.as_deref().unwrap(), Some(size)) {
            queue_repair_file(
                DownloadJob {
                    url: download.url,
                    destination,
                    sha1: download.sha1.take(),
                    size: Some(size),
                    detail: tf!(
                        "detail.java_runtime_file",
                        component = component,
                        file = relative
                    ),
                    native_excludes: None,
                },
                plan,
            );
        }
    }
    if !found_java {
        return Err(tf!(
            "repair.error.runtime_no_java_exe",
            component = component
        ));
    }
    Ok(())
}

fn existing_file_matches_metadata(path: &Path, sha1: Option<&str>, size: Option<u64>) -> bool {
    if !path.is_file() {
        return false;
    }
    if size.is_some_and(|size| {
        std::fs::metadata(path)
            .map(|metadata| metadata.len() != size)
            .unwrap_or(true)
    }) {
        return false;
    }
    sha1.is_none_or(|sha1| hash_file_matches(path, sha1))
}

fn queue_repair_file(job: DownloadJob, plan: &mut ProfileRepairPlan) {
    if file_matches_download(
        &job.destination,
        job.sha1.as_deref().unwrap_or_default(),
        job.size,
    ) {
        return;
    }
    plan.missing_files += 1;
    plan.download_bytes = plan
        .download_bytes
        .saturating_add(job.size.unwrap_or_default());
    plan.files.push(job);
}

fn resolve_download_integrity(download: &mut DownloadInfo) -> Result<(), String> {
    download.url = require_https_url(&download.url)?;
    if download.sha1.is_none() {
        let url = require_https_url(&format!("{}.sha1", download.url))?;
        let mut response = http_agent()
            .get(&url)
            .header("User-Agent", "prplauncher/0.1.0 (Minecraft repair)")
            .call()
            .map_err(|error| {
                tf!(
                    "download.error.sha1_request",
                    url = download.url,
                    error = error
                )
            })?;
        let mut sidecar = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(256)
            .read_to_end(&mut sidecar)
            .map_err(|error| {
                tf!(
                    "download.error.sha1_read",
                    url = download.url,
                    error = error
                )
            })?;
        if sidecar.len() == 256 {
            return Err(tf!("download.error.sha1_too_long", url = download.url));
        }
        let text = String::from_utf8_lossy(&sidecar);
        let hash = text.split_whitespace().next().unwrap_or_default();
        if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(tf!("download.error.sha1_invalid", url = download.url));
        }
        download.sha1 = Some(hash.to_ascii_lowercase());
    }
    if download
        .sha1
        .as_deref()
        .is_none_or(|hash| hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(tf!(
            "download.error.metadata_invalid_sha1",
            url = download.url
        ));
    }
    if download.size.is_none() {
        let url = require_https_url(&download.url)?;
        let response = http_agent()
            .head(&url)
            .header("User-Agent", "prplauncher/0.1.0 (Minecraft repair)")
            .call()
            .map_err(|error| {
                tf!(
                    "download.error.size_request",
                    url = download.url,
                    error = error
                )
            })?;
        download.size = response
            .headers()
            .get("content-length")
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        if download.size.is_none() {
            return Err(tf!("download.error.no_size", url = download.url));
        }
    }
    if download.size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
        return Err(tf!(
            "download.error.too_large_dependency",
            url = download.url
        ));
    }
    Ok(())
}

fn hash_from_mojang_object_url(url: &str) -> Option<String> {
    let after_package = url.split("/packages/").nth(1)?;
    let hash = after_package.split('/').next()?;
    (hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

fn safe_runtime_relative_path(value: &str) -> Result<PathBuf, String> {
    if value.contains('\\') || value.contains(':') {
        return Err(tf!("runtime.error.unsafe_path", value = value));
    }
    let path = Path::new(value);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(tf!("runtime.error.unsafe_path", value = value));
    }
    Ok(path.to_owned())
}

fn validate_runtime_metadata_url(url: &str, host: &str) -> Result<(), String> {
    let prefix = format!("https://{host}/");
    if !url.starts_with(&prefix) {
        return Err(tf!("runtime.error.unexpected_host", url = url));
    }
    Ok(())
}

fn file_matches_download(path: &Path, sha1: &str, size: Option<u64>) -> bool {
    if !path.is_file() {
        return false;
    }
    if size.is_some_and(|size| {
        std::fs::metadata(path).map(|metadata| metadata.len()).ok() != Some(size)
    }) {
        return false;
    }
    !sha1.is_empty() && hash_file_matches(path, sha1)
}

fn hash_file_matches(path: &Path, expected: &str) -> bool {
    hash_file(path)
        .map(|actual| actual.eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

fn create_modpack_inner<F>(
    minecraft_dir: &Path,
    stage_dir: &Path,
    spec: &CreateSpec,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    notify(
        progress,
        t("progress.stage.checking"),
        0,
        7,
        t("progress.detail.validating_versions"),
    );
    let mut loader_metadata = fetch_combined_metadata(
        &spec.loader_type,
        &spec.game_version,
        &spec.loader_version,
        &spec.name,
    )?;

    let mut libraries = loader_metadata
        .get("libraries")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| t("install.error.no_libraries_list").to_owned())?;
    deduplicate_libraries(&mut libraries);
    loader_metadata["libraries"] = Value::Array(libraries.clone());

    let libraries_dir = minecraft_dir.join("libraries");
    let natives_dir = stage_dir.join("natives");
    fs::create_dir_all(&libraries_dir)
        .map_err(|error| tf!("install.error.create_libraries_folder", error = error))?;
    fs::create_dir_all(&natives_dir)
        .map_err(|error| tf!("repair.error.create_natives_folder", error = error))?;

    let applicable: Vec<Value> = libraries
        .iter()
        .filter(|library| library_rules_allow_windows(library))
        .cloned()
        .collect();
    if applicable.is_empty() {
        return Err(t("install.error.no_windows_libraries").to_owned());
    }

    let mut library_jobs = Vec::new();
    let mut native_jobs = Vec::new();
    let mut seen_library_destinations = HashSet::new();
    for library in &applicable {
        let (download, native_excludes) = library_download_items(library)?;
        for (download, extract_native, excludes) in download {
            let destination = libraries_dir.join(library_relative_path(library, &download)?);
            if !seen_library_destinations.insert(destination.clone()) {
                continue;
            }
            let job = DownloadJob {
                url: download.url,
                destination: destination.clone(),
                sha1: download.sha1,
                size: download.size,
                detail: library
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| t("common.library"))
                    .to_owned(),
                native_excludes: excludes.or_else(|| native_excludes.clone()),
            };
            if extract_native {
                native_jobs.push((destination, job));
            } else {
                library_jobs.push(job);
            }
        }
    }
    let mut all_library_jobs = library_jobs;
    all_library_jobs.extend(native_jobs.iter().map(|(_, job)| clone_download_job(job)));
    download_files_parallel(all_library_jobs, t("progress.stage.libraries"), progress)?;
    for (archive, job) in native_jobs {
        extract_natives(&archive, &natives_dir, job.native_excludes.as_deref())?;
    }

    let client: DownloadInfo = serde_json::from_value(
        loader_metadata
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .cloned()
            .ok_or_else(|| t("install.error.no_client_jar").to_owned())?,
    )
    .map_err(|error| tf!("catalog.error.client_metadata", error = error))?;
    let client_dest = stage_dir.join(format!("{}.jar", spec.name));
    download_to_file(
        &client.url,
        &client_dest,
        client.sha1.as_deref(),
        client.size,
        t("progress.stage.minecraft_client"),
        0,
        1,
        progress,
    )?;

    let asset_index: AssetIndexInfo = serde_json::from_value(
        loader_metadata
            .get("assetIndex")
            .cloned()
            .ok_or_else(|| t("install.error.no_asset_index").to_owned())?,
    )
    .map_err(|error| tf!("install.error.asset_index_metadata", error = error))?;
    let assets_dir = minecraft_dir.join("assets");
    let indexes_dir = assets_dir.join("indexes");
    fs::create_dir_all(&indexes_dir)
        .map_err(|error| tf!("install.error.create_indexes_folder", error = error))?;
    let asset_index_dest = indexes_dir.join(format!("{}.json", asset_index.id));
    download_to_file(
        &asset_index.url,
        &asset_index_dest,
        asset_index.sha1.as_deref(),
        asset_index.size,
        t("progress.stage.asset_index"),
        0,
        1,
        progress,
    )?;
    let index: AssetIndex = read_json_file(&asset_index_dest)?;
    let objects_dir = assets_dir.join("objects");
    let mut unique_assets = HashMap::<String, Option<u64>>::new();
    for object in index.objects.values() {
        if object.hash.len() != 40 || !object.hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(tf!("repair.error.asset_invalid_sha1", hash = object.hash));
        }
        unique_assets
            .entry(object.hash.clone())
            .or_insert(object.size);
    }
    let total_assets = unique_assets.len();
    let mut required_asset_bytes = 128 * 1024 * 1024u64;
    for (hash, size) in &unique_assets {
        let prefix = &hash[..2];
        let path = objects_dir.join(prefix).join(hash);
        let expected_size = size.unwrap_or_default();
        let cached = expected_size > 0
            && path.is_file()
            && fs::metadata(&path).map(|metadata| metadata.len()).ok() == Some(expected_size);
        if !cached {
            required_asset_bytes = required_asset_bytes.saturating_add(expected_size);
        }
    }
    check_available_disk_space(minecraft_dir, required_asset_bytes)?;
    let asset_jobs = unique_assets
        .into_iter()
        .map(|(hash, size)| {
            let prefix = &hash[..2];
            DownloadJob {
                url: format!("https://resources.download.minecraft.net/{prefix}/{hash}"),
                destination: objects_dir.join(prefix).join(&hash),
                sha1: Some(hash),
                size,
                detail: t("detail.minecraft_asset").to_owned(),
                native_excludes: None,
            }
        })
        .collect();
    download_files_parallel(asset_jobs, t("progress.stage.game_assets"), progress)?;
    notify(
        progress,
        t("progress.stage.game_assets"),
        total_assets,
        total_assets,
        t("progress.detail.assets_verified"),
    );

    loader_metadata["id"] = Value::String(spec.name.clone());
    loader_metadata["type"] = Value::String("modified".to_owned());
    let additional_files = take_tlauncher_additional_files(&mut loader_metadata);
    if let Some(object) = loader_metadata.as_object_mut() {
        object.remove("inheritsFrom");
        object.remove("jar");
    }
    let metadata_path = stage_dir.join(format!("{}.json", spec.name));
    write_json_atomically(&metadata_path, &loader_metadata)?;
    write_tlauncher_additional(stage_dir, spec, additional_files.as_ref())?;
    write_basic_modpack_files(stage_dir)?;
    if spec.tl_skin_cape {
        set_tl_skin_cape_in_pack_dir(stage_dir, true, false)?;
    }
    notify(
        progress,
        t("progress.stage.final_checks"),
        0,
        1,
        t("progress.detail.checking_profile"),
    );
    if !client_dest.is_file() || !metadata_path.is_file() || !natives_dir.is_dir() {
        return Err(t("install.error.final_validation").to_owned());
    }
    notify(
        progress,
        t("progress.stage.final_checks"),
        1,
        1,
        t("progress.detail.validation_passed"),
    );
    Ok(())
}

fn clone_download_job(job: &DownloadJob) -> DownloadJob {
    DownloadJob {
        url: job.url.clone(),
        destination: job.destination.clone(),
        sha1: job.sha1.clone(),
        size: job.size,
        detail: job.detail.clone(),
        native_excludes: job.native_excludes.clone(),
    }
}

fn library_rules_allow_windows(library: &Value) -> bool {
    let Some(rules) = library.get("rules").and_then(Value::as_array) else {
        return true;
    };
    let mut allowed = false;
    for rule in rules {
        let os = rule.get("os");
        let name_matches = os
            .and_then(|os| os.get("name"))
            .and_then(Value::as_str)
            .is_none_or(|name| name == "windows");
        let arch_matches = os
            .and_then(|os| os.get("arch"))
            .and_then(Value::as_str)
            .is_none_or(|arch| arch == "x86_64" || arch == "amd64");
        if name_matches && arch_matches {
            allowed = rule.get("action").and_then(Value::as_str) == Some("allow");
        }
    }
    allowed
}

fn library_download_items(
    library: &Value,
) -> Result<
    (
        Vec<(DownloadInfo, bool, Option<Vec<String>>)>,
        Option<Vec<String>>,
    ),
    String,
> {
    let name = library
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| t("library.error.no_coordinate").to_owned())?;
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(tf!("library.error.invalid_coordinate", name = name));
    }
    let downloads = library.get("downloads");
    let artifacts = downloads.and_then(|downloads| downloads.get("artifact"));
    let classifier = parts.get(3).copied().unwrap_or_default();
    let extract_excludes = library
        .get("extract")
        .and_then(|extract| extract.get("exclude"))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
    let mut result = Vec::new();
    let is_explicit_windows_native = classifier.contains("natives-windows");

    if is_explicit_windows_native {
        if classifier.contains("arm64") || classifier.contains("aarch64") {
            return Ok((result, extract_excludes));
        }
        let artifact = parse_download_info(artifacts.cloned())
            .or_else(|| parse_classifier_download(library, classifier).ok())
            .or_else(|| fallback_library_download(library, Some(classifier)).ok())
            .ok_or_else(|| tf!("library.error.no_native_download", name = name))?;
        result.push((artifact, true, extract_excludes.clone()));
    } else {
        let artifact = parse_download_info(artifacts.cloned())
            .or_else(|| fallback_library_download(library, parts.get(3).copied()).ok())
            .ok_or_else(|| tf!("library.error.no_artifact_download", name = name))?;
        result.push((artifact, false, extract_excludes.clone()));

        if let Some(native_classifier) = library
            .get("natives")
            .and_then(|natives| natives.get("windows"))
            .and_then(Value::as_str)
        {
            let native_classifier = native_classifier.replace("${arch}", "64");
            let classifiers = downloads.and_then(|downloads| downloads.get("classifiers"));
            let selected = classifiers
                .and_then(|classifiers| classifiers.get(&native_classifier))
                .cloned()
                .or_else(|| {
                    classifiers.and_then(|classifiers| {
                        classifiers.as_object()?.iter().find_map(|(key, value)| {
                            (key.contains("natives-windows")
                                && !key.contains("arm64")
                                && !key.contains("aarch64"))
                            .then(|| value.clone())
                        })
                    })
                });
            let native_download = parse_download_info(selected)
                .or_else(|| fallback_library_download(library, Some(&native_classifier)).ok())
                .ok_or_else(|| tf!("library.error.no_windows_native", name = name))?;
            result.push((native_download, true, extract_excludes.clone()));
        }
    }
    Ok((result, extract_excludes))
}

fn parse_download_info(value: Option<Value>) -> Option<DownloadInfo> {
    value.and_then(|value| serde_json::from_value(value).ok())
}

fn parse_classifier_download(library: &Value, classifier: &str) -> Result<DownloadInfo, String> {
    let selected = library
        .get("downloads")
        .and_then(|downloads| downloads.get("classifiers"))
        .and_then(|classifiers| classifiers.get(classifier))
        .cloned();
    parse_download_info(selected)
        .ok_or_else(|| t("library.error.no_classifier_download").to_owned())
}

fn fallback_library_download(
    library: &Value,
    classifier: Option<&str>,
) -> Result<DownloadInfo, String> {
    let name = library
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| t("library.error.no_coordinate").to_owned())?;
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(tf!("library.error.invalid_coordinate", name = name));
    }
    let classifier = classifier
        .map(|classifier| format!("-{classifier}"))
        .or_else(|| parts.get(3).map(|classifier| format!("-{classifier}")))
        .unwrap_or_default();
    let relative = format!(
        "{}/{}/{}/{}-{}{}.jar",
        parts[0].replace('.', "/"),
        parts[1],
        parts[2],
        parts[1],
        parts[2],
        classifier
    );
    let base = library
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("https://libraries.minecraft.net/");
    Ok(DownloadInfo {
        sha1: None,
        size: None,
        url: format!("{}{relative}", base.trim_end_matches('/').to_owned() + "/"),
        path: Some(relative),
    })
}

fn library_relative_path(library: &Value, download: &DownloadInfo) -> Result<PathBuf, String> {
    if let Some(path) = download.path.as_deref() {
        let path = Path::new(path);
        if path.is_absolute()
            || path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(tf!("library.error.unsafe_path", path = path.display()));
        }
        return Ok(path.strip_prefix("libraries").unwrap_or(path).to_owned());
    }
    fallback_library_download(library, None)
        .map(|download| PathBuf::from(download.path.unwrap_or_default().replace('/', "\\")))
}

fn merge_version_metadata(
    loader: &mut Value,
    base: Value,
    pack_name: &str,
    game_version: &str,
) -> Result<(), String> {
    let client = base
        .get("downloads")
        .and_then(|downloads| downloads.get("client"))
        .cloned()
        .ok_or_else(|| t("meta.error.no_client_jar").to_owned())?;
    let mut combined = base;
    let overlay_libraries = loader
        .get("libraries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut all_libraries = combined
        .get("libraries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    all_libraries.extend(overlay_libraries);
    deduplicate_libraries(&mut all_libraries);
    combined["libraries"] = Value::Array(all_libraries);

    let mut arguments = combined.get("arguments").cloned().unwrap_or_else(|| {
        let legacy = combined
            .get("minecraftArguments")
            .and_then(Value::as_str)
            .unwrap_or_default();
        json!({"game": split_legacy_arguments(legacy), "jvm": []})
    });
    normalize_argument_array(&mut arguments, "game");
    normalize_argument_array(&mut arguments, "jvm");
    if let Some(loader_args) = loader.get("arguments") {
        for kind in ["game", "jvm"] {
            let additions = loader_args
                .get(kind)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let target = arguments[kind]
                .as_array_mut()
                .expect("normalized argument list");
            target.extend(additions.into_iter().map(normalize_argument));
        }
    }
    combined["arguments"] = arguments;
    if let Some(main_class) = loader.get("mainClass").cloned() {
        combined["mainClass"] = main_class;
    }
    combined["id"] = Value::String(pack_name.to_owned());
    combined["type"] = Value::String("modified".to_owned());
    combined["jar"] = Value::String(game_version.to_owned());
    combined["downloads"]["client"] = client;

    if let Some(loader_object) = loader.as_object_mut() {
        for key in [
            "inheritsFrom",
            "downloads",
            "id",
            "type",
            "libraries",
            "arguments",
            "mainClass",
            "time",
            "releaseTime",
            "assets",
            "assetIndex",
            "javaVersion",
            "logging",
            "minimumLauncherVersion",
            "complianceLevel",
        ] {
            loader_object.remove(key);
        }
        for (key, value) in loader_object.clone() {
            combined[key] = value;
        }
    }
    *loader = combined;
    Ok(())
}

fn normalize_metadata_arguments(metadata: &mut Value) {
    let mut arguments = metadata.get("arguments").cloned().unwrap_or_else(|| {
        let legacy = metadata
            .get("minecraftArguments")
            .and_then(Value::as_str)
            .unwrap_or_default();
        json!({"game": split_legacy_arguments(legacy), "jvm": []})
    });
    normalize_argument_array(&mut arguments, "game");
    normalize_argument_array(&mut arguments, "jvm");
    metadata["arguments"] = arguments;
    if let Some(object) = metadata.as_object_mut() {
        object.remove("minecraftArguments");
    }
}

fn normalize_argument_array(arguments: &mut Value, kind: &str) {
    let values = arguments
        .get(kind)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    arguments[kind] = Value::Array(values.into_iter().map(normalize_argument).collect());
}

fn normalize_argument(value: Value) -> Value {
    if value.is_string() {
        json!({"values": [value]})
    } else if value.get("value").is_some() && value.get("values").is_none() {
        let mut object = value.as_object().cloned().unwrap_or_default();
        if let Some(value) = object.remove("value") {
            object.insert("values".to_owned(), value);
        }
        Value::Object(object)
    } else {
        value
    }
}

fn split_legacy_arguments(input: &str) -> Vec<Value> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for character in input.chars() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                current.push(character);
            }
        } else if character == '\'' || character == '"' {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !current.is_empty() {
                values.push(Value::String(std::mem::take(&mut current)));
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        values.push(Value::String(current));
    }
    values
}

fn deduplicate_libraries(libraries: &mut Vec<Value>) {
    let mut names = HashSet::new();
    libraries.reverse();
    libraries.retain(|library| {
        library
            .get("name")
            .and_then(Value::as_str)
            .map(|name| names.insert(name.to_owned()))
            .unwrap_or(false)
    });
    libraries.reverse();
}

fn take_tlauncher_additional_files(metadata: &mut Value) -> Option<Value> {
    let object = metadata.as_object_mut()?;
    if object.get("additionalFiles").is_some_and(Value::is_array) {
        object.remove("additionalFiles")
    } else {
        None
    }
}

fn tlauncher_additional_value(spec: &CreateSpec, additional_files: Option<&Value>) -> Value {
    let id = -(unique_suffix().parse::<i64>().unwrap_or(1).abs().max(1));
    let mut additional = json!({
        "activateSkinCapeForUserVersion": spec.tl_skin_cape && spec.loader_type.id == 0,
        "skipHashsumValidation": false,
        "tlauncherVersion": 0,
        "modpack": {
            "modpackMemory": !spec.use_launcher_memory,
            "memory": if spec.use_launcher_memory { 0 } else { spec.memory_mb },
            "id": id,
            "name": spec.name,
            "favorite": false,
            "version": {
                "mods": [],
                "resourcePacks": [],
                "maps": [],
                "shaderpacks": [],
                "gameVersionDTO": {"id": spec.game_version.id, "name": spec.game_version.name},
                "minecraftVersionName": {"id": spec.loader_version.id, "name": spec.loader_version.name},
                "id": id - 1,
                "name": "1.0",
                "available": false,
                "remove": false,
                "minecraftVersionTypes": [{"id": spec.loader_type.id, "name": spec.loader_type.name.to_lowercase()}]
            },
            "userInstall": false,
            "populateStatus": false,
            "available": false,
            "parser": false,
            "notExists": false,
            "totalComments": 0
        },
        "source": "local_version_repo",
        "jar": spec.game_version.name,
        "skinVersion": false
    });
    if let Some(additional_files) = additional_files {
        additional["additionalFiles"] = additional_files.clone();
    }
    additional
}

fn write_tlauncher_additional(
    stage_dir: &Path,
    spec: &CreateSpec,
    additional_files: Option<&Value>,
) -> Result<(), String> {
    let additional = tlauncher_additional_value(spec, additional_files);
    write_json_atomically(&stage_dir.join("TLauncherAdditional.json"), &additional)
}

fn write_basic_modpack_files(stage_dir: &Path) -> Result<(), String> {
    for folder in [
        "mods",
        "config",
        "resourcepacks",
        "shaderpacks",
        "saves",
        "logs",
        "screenshots",
    ] {
        fs::create_dir_all(stage_dir.join(folder)).map_err(|error| {
            tf!(
                "install.error.create_pack_folder",
                folder = folder,
                error = error
            )
        })?;
    }
    Ok(())
}

fn validate_pack_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err(t("install.error.name_length").to_owned());
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.starts_with('.')
        || trimmed.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
        })
    {
        return Err(t("install.error.name_invalid_chars").to_owned());
    }
    if Path::new(trimmed)
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(t("install.error.name_single_folder").to_owned());
    }
    Ok(())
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
    let worker_count = total.min(8);
    let jobs = Arc::new(jobs);
    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel::<DownloadMessage>();

    thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let jobs = Arc::clone(&jobs);
            let next = &next;
            let cancelled = &cancelled;
            scope.spawn(move || {
                loop {
                    if cancelled.load(Ordering::Acquire) {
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
                        stage,
                        index,
                        total,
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

fn download_to_file<F>(
    url: &str,
    destination: &Path,
    expected_sha1: Option<&str>,
    expected_size: Option<u64>,
    stage: &str,
    index: usize,
    total: usize,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    if let (Some(hash), Some(size)) = (expected_sha1, expected_size) {
        if destination.is_file()
            && fs::metadata(destination)
                .map(|metadata| metadata.len())
                .ok()
                == Some(size)
            && hash_file(destination)?.eq_ignore_ascii_case(hash)
        {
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
    }
    let parent = destination
        .parent()
        .ok_or_else(|| t("download.error.no_parent_folder").to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let temporary = destination.with_extension(format!(
        "{}.part",
        destination
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
    ));
    let url = require_https_url(url)?;
    let mut response = http_agent()
        .get(&url)
        .header(
            "User-Agent",
            "prplauncher/0.1.0 (Minecraft modpack installer)",
        )
        .call()
        .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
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
    if destination.exists() {
        fs::remove_file(destination)
            .map_err(|error| tf!("download.error.replace_existing", error = error))?;
    }
    fs::rename(&temporary, destination)
        .map_err(|error| tf!("download.error.finalize", error = error))?;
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
    if expected_size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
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
    let bytes = response
        .body_mut()
        .read_to_vec()
        .map_err(|error| tf!("download.error.read_response", url = url, error = error))?;
    if bytes.len() > MAX_JSON_BYTES && expected_size.is_none() {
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
        .map_err(|error| tf!("api.error.request_failed", error = error))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| tf!("api.error.read_response", error = error))?;
    if body.len() > MAX_JSON_BYTES {
        return Err(t("api.error.response_too_large").to_owned());
    }
    serde_json::from_str(&body).map_err(|error| tf!("api.error.invalid_json", error = error))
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

fn check_available_disk_space(path: &Path, required: u64) -> Result<(), String> {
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
        if available_to_caller < required {
            return Err(tf!(
                "disk.error.not_enough_space",
                required = required / 1_048_576,
                available = available_to_caller / 1_048_576
            ));
        }
    }
    #[cfg(not(windows))]
    let _ = (path, required);
    Ok(())
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(900)))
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
    fn installed_optifine_profiles_are_discovered_as_local_creation_sources() {
        let directory = std::env::temp_dir().join(format!(
            "prplauncher-optifine-source-test-{}",
            unique_suffix()
        ));
        let version_dir = directory.join("versions").join("OptiFine 26.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("OptiFine 26.2.jar"), b"optifine client").unwrap();
        write_json_atomically(
            &version_dir.join("OptiFine 26.2.json"),
            &json!({
                "id": "OptiFine 26.2",
                "type": "modified",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "libraries": [
                    {"name": "optifine:OptiFine:26.2_HD_U_K2_pre5"},
                    {"name": "optifine:launchwrapper-of:2.3"}
                ]
            }),
        )
        .unwrap();

        let profiles = discover_optifine_profiles(&directory);

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].version_id, "OptiFine 26.2");
        assert_eq!(profiles[0].game_version, "26.2");
        assert_eq!(profiles[0].build, "HD_U_K2_pre5");
        std::fs::remove_dir_all(directory).unwrap();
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
                local_profile_id: None,
                local_profile_label: None,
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
                local_profile_id: None,
                local_profile_label: None,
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
                local_profile_id: None,
                local_profile_label: None,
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
