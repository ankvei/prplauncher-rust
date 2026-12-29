use crate::ely;
use crate::lang::{self, t, tf};
use md5::{Digest, Md5};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{json, Value};
use sha1::Sha1;
use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 450;
const DEFAULT_MEMORY_MB: u32 = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherSettings {
    pub minecraft_dir: PathBuf,
    pub selected_modpack: String,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub use_launcher_language: bool,
    pub launcher_language: String,
    pub minecraft_arguments: String,
    pub java_path: Option<PathBuf>,
    pub memory_mb: u32,
    pub hide_launcher_during_game: bool,
    #[serde(default)]
    pub active_ely_account: Option<String>,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        let minecraft_dir = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".minecraft");
        Self {
            minecraft_dir,
            selected_modpack: String::new(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            fullscreen: false,
            use_launcher_language: false,
            launcher_language: lang::detect_system_language().to_owned(),
            minecraft_arguments: String::new(),
            java_path: None,
            memory_mb: DEFAULT_MEMORY_MB,
            hide_launcher_during_game: true,
            active_ely_account: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PackLaunchSettings {
    pub use_launcher_memory: bool,
    pub memory_mb: u32,
    pub tl_skin_cape: bool,
}

impl Default for PackLaunchSettings {
    fn default() -> Self {
        Self {
            use_launcher_memory: true,
            memory_mb: DEFAULT_MEMORY_MB,
            tl_skin_cape: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModpackInfo {
    pub id: String,
}

#[derive(Clone, Debug)]
pub struct FreeProfile {
    pub username: String,
    pub uuid: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct LocalPlayerProfile {
    username: String,
    uuid: String,
}

pub struct InstallationInfo {
    pub version_id: String,
    pub main_class: String,
    pub java: PathBuf,
    pub natives: PathBuf,
    pub game_dir: PathBuf,
    pub classpath_entries: usize,
    pub asset_index_id: String,
    pub asset_count: usize,
    pub auth_source: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct LaunchTimings {
    pub preparation: Duration,
    pub asset_validation: Duration,
    pub spawn: Duration,
    pub used_cached_ely_skin: bool,
}

struct LaunchPlan {
    info: InstallationInfo,
    java_args: Vec<String>,
    game_args: Vec<String>,
    asset_validation: Duration,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    id: String,
    #[serde(rename = "type")]
    version_type: Option<String>,
    main_class: String,
    assets: Option<String>,
    asset_index: AssetIndex,
    java_version: Option<JavaVersion>,
    arguments: Arguments,
    libraries: Vec<Library>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JavaVersion {
    component: String,
    major_version: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackSummary {
    id: String,
    #[serde(rename = "type")]
    version_type: String,
    main_class: String,
}

#[derive(Debug, Deserialize)]
struct AssetIndex {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Arguments {
    game: Vec<LaunchArgument>,
    jvm: Vec<LaunchArgument>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum ArgumentValues {
    One(String),
    Many(Vec<String>),
}

impl ArgumentValues {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(value) => vec![value],
            Self::Many(values) => values,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum LaunchArgument {
    Simple(String),
    Detailed(LaunchArgumentDetails),
}

#[derive(Debug, Deserialize)]
struct LaunchArgumentDetails {
    #[serde(alias = "value")]
    values: ArgumentValues,
    rules: Option<Vec<Rule>>,
}

#[derive(Debug, Deserialize)]
struct Library {
    name: String,
    rules: Option<Vec<Rule>>,
}

#[derive(Debug, Deserialize)]
struct Rule {
    action: String,
    os: Option<OsRule>,
    features: Option<HashMap<String, bool>>,
}

#[derive(Debug, Deserialize)]
struct OsRule {
    name: Option<String>,
    arch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TlauncherProfiles {
    #[serde(rename = "selectedAccountUUID")]
    selected_account_uuid: String,
    #[serde(rename = "freeAccountUUID")]
    free_account_uuid: Option<String>,
    accounts: HashMap<String, LocalAccount>,
}

#[derive(Debug, Deserialize)]
struct LocalAccount {
    username: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    uuid: Option<String>,
    #[serde(rename = "type")]
    account_type: Option<String>,
}

struct AuthContext {
    player_name: String,
    player_uuid: String,
    access_token: String,
    source: &'static str,
    java_agent: Option<(PathBuf, String)>,
}

#[derive(Debug, Deserialize)]
struct AssetIndexFile {
    objects: HashMap<String, AssetObject>,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: Option<u64>,
}

pub fn load_settings() -> LauncherSettings {
    let path = settings_path();
    let mut settings = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<LauncherSettings>(&bytes).ok())
        .unwrap_or_default();
    let packs = discover_modpacks(&settings.minecraft_dir);
    if !packs
        .iter()
        .any(|pack| pack.id == settings.selected_modpack)
    {
        settings.selected_modpack = packs.last().map(|pack| pack.id.clone()).unwrap_or_default();
    }
    settings
}

pub fn save_settings(settings: &LauncherSettings) -> Result<(), String> {
    let path = settings_path();
    let parent = path
        .parent()
        .ok_or_else(|| t("launcher.error.settings_dir").to_owned())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| tf!("launcher.error.settings_create_dir", error = error))?;
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|error| tf!("launcher.error.settings_serialize", error = error))?;
    std::fs::write(&path, bytes).map_err(|error| tf!("launcher.error.settings_save", error = error))
}

fn settings_path() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("prplauncher")
        .join("settings.json")
}

fn local_profile_path(minecraft_dir: &Path) -> PathBuf {
    minecraft_dir.join(".prplauncher").join("profile.json")
}

pub fn initialize_workspace(settings: &LauncherSettings) -> Result<bool, String> {
    let minecraft_dir = &settings.minecraft_dir;
    let launcher_dir = minecraft_dir.join(".prplauncher");
    let marker_path = launcher_dir.join("launcher.json");
    let initialized = std::fs::read(&marker_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|value| value["schemaVersion"].as_u64() == Some(1));

    for directory in [
        minecraft_dir.to_path_buf(),
        minecraft_dir.join("versions"),
        minecraft_dir.join("libraries"),
        minecraft_dir.join("assets"),
        minecraft_dir.join("assets/indexes"),
        minecraft_dir.join("assets/objects"),
        minecraft_dir.join("runtime"),
        minecraft_dir.join("logs"),
        minecraft_dir.join("saves"),
        minecraft_dir.join("resourcepacks"),
        launcher_dir.clone(),
    ] {
        std::fs::create_dir_all(&directory).map_err(|error| {
            tf!(
                "launcher.error.create_folder",
                path = directory.display(),
                error = error
            )
        })?;
    }

    if !settings_path().is_file() {
        save_settings(settings)?;
    }
    let profile_path = local_profile_path(minecraft_dir);
    if !profile_path.is_file() {
        let empty_profile = serde_json::to_value(LocalPlayerProfile::default())
            .map_err(|error| tf!("launcher.error.prepare_local_profile", error = error))?;
        write_json_atomically(&profile_path, &empty_profile)?;
    }
    if !initialized {
        write_json_atomically(&marker_path, &json!({"schemaVersion": 1}))?;
    }
    Ok(!initialized)
}

fn local_pack_settings_path(minecraft_dir: &Path, version_id: &str) -> PathBuf {
    minecraft_dir
        .join("versions")
        .join(version_id)
        .join("PRPLauncherSettings.json")
}

pub fn is_external_tlauncher_profile(minecraft_dir: &Path, version_id: &str) -> bool {
    let path = minecraft_dir
        .join("versions")
        .join(version_id)
        .join("TLauncherAdditional.json");
    let value = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let Some(value) = value else {
        return true;
    };
    let modpack_name = value
        .get("modpack")
        .and_then(|modpack| modpack.get("name"))
        .and_then(Value::as_str);
    modpack_name != Some(version_id)
}

pub fn load_pack_launch_settings(minecraft_dir: &Path, version_id: &str) -> PackLaunchSettings {
    let external_profile = is_external_tlauncher_profile(minecraft_dir, version_id);
    let tla_path = minecraft_dir
        .join("versions")
        .join(version_id)
        .join("TLauncherAdditional.json");
    if external_profile {
        let mut settings = std::fs::read(local_pack_settings_path(minecraft_dir, version_id))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PackLaunchSettings>(&bytes).ok())
            .unwrap_or_default();
        settings.tl_skin_cape = std::fs::read(tla_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|value| {
                value
                    .get("activateSkinCapeForUserVersion")
                    .and_then(Value::as_bool)
                    == Some(true)
                    || value.get("skinVersion").and_then(Value::as_bool) == Some(true)
            });
        return settings;
    }
    let Ok(bytes) = std::fs::read(tla_path) else {
        return PackLaunchSettings::default();
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return PackLaunchSettings::default();
    };
    let modpack = &value["modpack"];
    let use_launcher_memory = modpack.get("modpackMemory").and_then(Value::as_bool) != Some(true);
    let memory_mb = modpack
        .get("memory")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 512)
        .unwrap_or(DEFAULT_MEMORY_MB);
    PackLaunchSettings {
        use_launcher_memory,
        memory_mb,
        tl_skin_cape: value.get("skinVersion").and_then(Value::as_bool) == Some(true)
            || value
                .get("activateSkinCapeForUserVersion")
                .and_then(Value::as_bool)
                == Some(true),
    }
}

pub fn save_pack_launch_settings(
    minecraft_dir: &Path,
    version_id: &str,
    settings: &PackLaunchSettings,
) -> Result<(), String> {
    if version_id.trim().is_empty() {
        return Ok(());
    }
    validate_modpack_id(version_id)?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    if !version_dir.is_dir() {
        return Ok(());
    }
    if is_external_tlauncher_profile(minecraft_dir, version_id) {
        let path = local_pack_settings_path(minecraft_dir, version_id);
        let local = serde_json::to_value(settings).map_err(|error| {
            tf!(
                "launcher.error.serialize_json",
                path = path.display(),
                error = error
            )
        })?;
        return write_json_atomically(&path, &local);
    }
    let path = version_dir.join("TLauncherAdditional.json");
    let mut value = if path.is_file() {
        serde_json::from_slice::<Value>(
            &std::fs::read(&path)
                .map_err(|error| tf!("launcher.error.read_pack_settings", error = error))?,
        )
        .map_err(|error| tf!("launcher.error.invalid_pack_settings", error = error))?
    } else {
        json!({"modpack": {}})
    };
    if !value.get("modpack").is_some_and(Value::is_object) {
        value["modpack"] = Value::Object(serde_json::Map::new());
    }
    value["modpack"]["modpackMemory"] = Value::Bool(!settings.use_launcher_memory);
    value["modpack"]["memory"] = Value::Number(settings.memory_mb.into());
    let vanilla = value["modpack"]["version"]["minecraftVersionTypes"][0]["id"].as_u64() == Some(0);
    value["activateSkinCapeForUserVersion"] = Value::Bool(settings.tl_skin_cape && vanilla);
    value["skinVersion"] = Value::Bool(settings.tl_skin_cape && !vanilla);
    write_json_atomically(&path, &value)
}

pub(crate) fn write_json_atomically(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        tf!(
            "launcher.error.serialize_json",
            path = path.display(),
            error = error
        )
    })?;
    let temporary = path.with_extension("json.prplauncher.tmp");
    std::fs::write(&temporary, bytes)
        .map_err(|error| tf!("launcher.error.write_temp_json", error = error))?;
    if path.exists() {
        let backup = path.with_extension("json.prplauncher.bak");
        std::fs::copy(path, &backup).map_err(|error| {
            tf!(
                "launcher.error.backup_json",
                path = path.display(),
                error = error
            )
        })?;
        if let Err(error) = std::fs::remove_file(path) {
            let _ = std::fs::remove_file(&temporary);
            let _ = std::fs::remove_file(&backup);
            return Err(tf!(
                "launcher.error.replace_json",
                path = path.display(),
                error = error
            ));
        }
        if let Err(error) = std::fs::rename(&temporary, path) {
            let _ = std::fs::copy(&backup, path);
            let _ = std::fs::remove_file(&temporary);
            return Err(tf!(
                "launcher.error.update_json",
                path = path.display(),
                error = error
            ));
        }
        let _ = std::fs::remove_file(backup);
        Ok(())
    } else {
        std::fs::rename(&temporary, path).map_err(|error| {
            tf!(
                "launcher.error.finalize_json",
                path = path.display(),
                error = error
            )
        })
    }
}

pub fn discover_modpacks(minecraft_dir: &Path) -> Vec<ModpackInfo> {
    let versions_dir = minecraft_dir.join("versions");
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        let folder = entry.path();
        let metadata_path = folder.join(format!("{id}.json"));
        let jar_path = folder.join(format!("{id}.jar"));
        if !jar_path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(metadata_path) else {
            continue;
        };
        let Ok(meta) = serde_json::from_slice::<PackSummary>(&bytes) else {
            continue;
        };
        if meta.id != id
            || !meta.version_type.eq_ignore_ascii_case("modified")
            || meta.main_class.trim().is_empty()
        {
            continue;
        }
        packs.push(ModpackInfo { id });
    }
    packs.sort_by(|left, right| natural_pack_order(&left.id, &right.id));
    packs
}

fn natural_pack_order(left: &str, right: &str) -> std::cmp::Ordering {
    let number = |id: &str| id.strip_prefix("modpack").unwrap_or(id).parse::<f32>();
    match (number(left), number(right)) {
        (Ok(left), Ok(right)) => left.total_cmp(&right),
        _ => left.cmp(right),
    }
}

pub fn load_free_profile(minecraft_dir: &Path) -> Result<FreeProfile, String> {
    let local_path = local_profile_path(minecraft_dir);
    if let Ok(bytes) = std::fs::read(&local_path) {
        if let Ok(profile) = serde_json::from_slice::<LocalPlayerProfile>(&bytes) {
            if !profile.username.trim().is_empty() && !profile.uuid.trim().is_empty() {
                return Ok(FreeProfile {
                    username: profile.username,
                    uuid: profile.uuid,
                });
            }
        }
    }
    load_legacy_free_profile(minecraft_dir)
}

fn load_legacy_free_profile(minecraft_dir: &Path) -> Result<FreeProfile, String> {
    let profiles = read_profiles(minecraft_dir)?;
    let profile_id = free_profile_key(&profiles)?;
    let account = profiles
        .accounts
        .get(&profile_id)
        .ok_or_else(|| t("launcher.error.free_account_missing").to_owned())?;
    if account
        .account_type
        .as_deref()
        .is_some_and(|kind| !kind.eq_ignore_ascii_case("free"))
    {
        return Err(t("launcher.error.account_not_free").to_owned());
    }
    let username = account
        .display_name
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or(account.username.as_deref())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| t("launcher.error.profile_no_nickname").to_owned())?;
    let uuid = account
        .uuid
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| t("launcher.error.profile_no_uuid").to_owned())?;
    Ok(FreeProfile {
        username: username.to_owned(),
        uuid: uuid.to_owned(),
    })
}

pub fn save_free_nickname(minecraft_dir: &Path, nickname: &str) -> Result<FreeProfile, String> {
    let nickname = nickname.trim();
    if nickname.is_empty()
        || nickname.len() > 16
        || !nickname
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(t("nickname.invalid").to_owned());
    }

    let local_path = local_profile_path(minecraft_dir);
    if let Ok(bytes) = std::fs::read(&local_path) {
        if let Ok(profile) = serde_json::from_slice::<LocalPlayerProfile>(&bytes) {
            if profile.username == nickname && !profile.uuid.trim().is_empty() {
                return Ok(FreeProfile {
                    username: profile.username,
                    uuid: profile.uuid,
                });
            }
        }
    }

    let uuid = match load_free_profile(minecraft_dir) {
        Ok(profile) if !profile.uuid.trim().is_empty() => profile.uuid,
        _ => offline_uuid(nickname),
    };
    let parent = local_path
        .parent()
        .ok_or_else(|| t("launcher.error.local_profile_dir").to_owned())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| tf!("launcher.error.local_profile_create_dir", error = error))?;
    let profile = LocalPlayerProfile {
        username: nickname.to_owned(),
        uuid: uuid.clone(),
    };
    let value = serde_json::to_value(profile)
        .map_err(|error| tf!("launcher.error.local_profile_save", error = error))?;
    write_json_atomically(&local_path, &value)?;
    Ok(FreeProfile {
        username: nickname.to_owned(),
        uuid,
    })
}

fn offline_uuid(username: &str) -> String {
    let mut digest = Md5::new();
    digest.update(b"OfflinePlayer:");
    digest.update(username.as_bytes());
    let mut bytes: [u8; 16] = digest.finalize().into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_profiles(minecraft_dir: &Path) -> Result<TlauncherProfiles, String> {
    let path = minecraft_dir.join("TLauncherProfiles.json");
    serde_json::from_slice(
        &std::fs::read(path)
            .map_err(|error| tf!("launcher.error.read_tlauncher_profile", error = error))?,
    )
    .map_err(|error| tf!("launcher.error.parse_tlauncher_profile", error = error))
}

fn free_profile_key(profiles: &TlauncherProfiles) -> Result<String, String> {
    if let Some(id) = profiles.free_account_uuid.as_ref() {
        if profiles.accounts.contains_key(id) {
            return Ok(id.clone());
        }
    }
    if profiles
        .accounts
        .contains_key(&profiles.selected_account_uuid)
    {
        return Ok(profiles.selected_account_uuid.clone());
    }
    Err(t("launcher.error.no_selected_profile").to_owned())
}

pub fn check_installation(settings: &LauncherSettings) -> Result<InstallationInfo, String> {
    build_plan(settings).map(|plan| plan.info)
}

pub fn spawn_game(settings: &LauncherSettings) -> Result<Child, String> {
    spawn_game_timed(settings).map(|(child, _)| child)
}

pub fn spawn_game_timed(settings: &LauncherSettings) -> Result<(Child, LaunchTimings), String> {
    let preparation_started = Instant::now();
    let offline_skin_server = prepare_ely_launch(settings)?;
    let plan = build_plan_with_offline_skin(settings, offline_skin_server.as_deref())?;
    if settings.use_launcher_language {
        apply_game_language(&plan.info.game_dir, &settings.launcher_language)?;
    }
    let preparation = preparation_started.elapsed();
    let asset_validation = plan.asset_validation;

    let mut command = Command::new(&plan.info.java);
    command
        .args(&plan.java_args)
        .arg(&plan.info.main_class)
        .args(&plan.game_args)
        .current_dir(&plan.info.game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let spawn_started = Instant::now();
    let child = command
        .spawn()
        .map_err(|error| tf!("launch.error.spawn_java", error = error))?;
    let spawn = spawn_started.elapsed();
    Ok((
        child,
        LaunchTimings {
            preparation,
            asset_validation,
            spawn,
            used_cached_ely_skin: offline_skin_server.is_some(),
        },
    ))
}

pub fn launch_and_wait(settings: &LauncherSettings) -> Result<u8, String> {
    let mut child = spawn_game(settings)?;
    let stdout_reader = child
        .stdout
        .take()
        .map(|stream| spawn_console_reader(stream, false));
    let stderr_reader = child
        .stderr
        .take()
        .map(|stream| spawn_console_reader(stream, true));
    let status: ExitStatus = child
        .wait()
        .map_err(|error| tf!("launch.error.wait_game", error = error))?;
    if let Some(reader) = stdout_reader {
        let _ = reader.join();
    }
    if let Some(reader) = stderr_reader {
        let _ = reader.join();
    }
    Ok(status.code().unwrap_or(1) as u8)
}

fn spawn_console_reader<R: Read + Send + 'static>(reader: R, is_error: bool) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&bytes);
                    if is_error {
                        let _ = std::io::stderr().lock().write_all(line.as_bytes());
                    } else {
                        let _ = std::io::stdout().lock().write_all(line.as_bytes());
                    }
                }
            }
        }
    })
}

fn build_plan(settings: &LauncherSettings) -> Result<LaunchPlan, String> {
    build_plan_with_offline_skin(settings, None)
}

fn build_plan_with_offline_skin(
    settings: &LauncherSettings,
    offline_skin_server: Option<&str>,
) -> Result<LaunchPlan, String> {
    if !cfg!(target_os = "windows") {
        return Err(t("launch.error.only_windows").to_owned());
    }
    let minecraft_dir = &settings.minecraft_dir;
    let version_dir = minecraft_dir
        .join("versions")
        .join(&settings.selected_modpack);
    let version_file = version_dir.join(format!("{}.json", settings.selected_modpack));
    let version: Version =
        serde_json::from_slice(&std::fs::read(&version_file).map_err(|error| {
            tf!(
                "launch.error.read_version",
                version = settings.selected_modpack,
                error = error
            )
        })?)
        .map_err(|error| tf!("launch.error.invalid_version_json", error = error))?;
    if version.id != settings.selected_modpack {
        return Err(t("launch.error.version_id_mismatch").to_owned());
    }
    let main_class = resolved_main_class(&version.main_class, &version.libraries);
    let java = settings.java_path.clone().unwrap_or_else(|| {
        let component = version
            .java_version
            .as_ref()
            .map(|java| java.component.as_str())
            .unwrap_or("java-runtime-epsilon");
        minecraft_dir
            .join("runtime")
            .join(component)
            .join("windows")
            .join(component)
            .join("bin/java.exe")
    });
    if !java.is_file() {
        let required = version
            .java_version
            .as_ref()
            .map(|java| match java.major_version {
                Some(major) => tf!(
                    "launch.required.java",
                    major = major,
                    component = java.component
                ),
                None => tf!("launch.required.runtime", component = java.component),
            })
            .unwrap_or_default();
        return Err(tf!(
            "launch.error.java_missing",
            required = required,
            path = java.display()
        ));
    }
    if settings.width == 0 || settings.height == 0 {
        return Err(t("launch.error.zero_resolution").to_owned());
    }
    if settings.memory_mb < 512 {
        return Err(t("launch.error.memory_too_low").to_owned());
    }

    let mut classpath = build_classpath(minecraft_dir, &version)?;
    classpath.extend(tlauncher_additional_classpath(minecraft_dir, &version_dir)?);
    let mut seen_classpath = HashSet::new();
    classpath.retain(|path| seen_classpath.insert(path.clone()));
    let classpath = classpath
        .iter()
        .map(|path| path_without_windows_extended_prefix(path))
        .collect::<Vec<_>>();
    let natives_dir = version_dir.join("natives");
    if !natives_dir.is_dir()
        || crate::versions::missing_profile_native_files(minecraft_dir, &settings.selected_modpack)?
            > 0
    {
        return Err(tf!(
            "launch.error.natives_missing",
            path = natives_dir.display()
        ));
    }
    let asset_index_id = version
        .assets
        .as_deref()
        .unwrap_or(&version.asset_index.id)
        .to_owned();
    let asset_index_path = minecraft_dir
        .join("assets")
        .join("indexes")
        .join(format!("{asset_index_id}.json"));
    let asset_index: AssetIndexFile = serde_json::from_slice(
        &std::fs::read(&asset_index_path)
            .map_err(|error| tf!("launch.error.read_asset_index", error = error))?,
    )
    .map_err(|error| tf!("launch.error.invalid_asset_index", error = error))?;
    let asset_validation_started = Instant::now();
    let missing_assets = count_missing_assets(minecraft_dir, &asset_index);
    let asset_validation = asset_validation_started.elapsed();
    if missing_assets > 0 {
        return Err(tf!("launch.error.missing_assets", count = missing_assets));
    }
    let auth = load_auth(settings, offline_skin_server)?;
    let game_dir = path_without_windows_extended_prefix(
        &version_dir
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_pack_folder", error = error))?,
    );
    let assets_dir = path_without_windows_extended_prefix(
        &minecraft_dir
            .join("assets")
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_assets_folder", error = error))?,
    );
    let natives_dir = path_without_windows_extended_prefix(
        &natives_dir
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_natives_folder", error = error))?,
    );
    let classpath_string = std::env::join_paths(&classpath)
        .map_err(|error| tf!("launch.error.build_classpath", error = error))?
        .to_string_lossy()
        .into_owned();
    let library_dir = path_without_windows_extended_prefix(&minecraft_dir.join("libraries"));
    let resolution_width = settings.width.to_string();
    let resolution_height = settings.height.to_string();
    let pack_settings = load_pack_launch_settings(minecraft_dir, &settings.selected_modpack);
    let memory = if pack_settings.use_launcher_memory {
        settings.memory_mb
    } else {
        pack_settings.memory_mb
    }
    .clamp(512, 16384);
    let memory = format!("-Xmx{}M", memory);

    let mut substitutions = HashMap::new();
    substitutions.insert("${auth_player_name}", auth.player_name.as_str());
    substitutions.insert("${auth_uuid}", auth.player_uuid.as_str());
    substitutions.insert("${auth_access_token}", auth.access_token.as_str());
    substitutions.insert("${clientid}", "null");
    substitutions.insert("${auth_xuid}", "null");
    substitutions.insert("${version_name}", version.id.as_str());
    substitutions.insert(
        "${version_type}",
        version.version_type.as_deref().unwrap_or("release"),
    );
    substitutions.insert("${game_directory}", path_to_str(&game_dir)?);
    substitutions.insert("${assets_root}", path_to_str(&assets_dir)?);
    substitutions.insert("${assets_index_name}", asset_index_id.as_str());
    substitutions.insert("${resolution_width}", resolution_width.as_str());
    substitutions.insert("${resolution_height}", resolution_height.as_str());
    substitutions.insert("${natives_directory}", path_to_str(&natives_dir)?);
    substitutions.insert("${classpath}", classpath_string.as_str());
    substitutions.insert("${legacyClassPath}", classpath_string.as_str());
    substitutions.insert("${classpath_separator}", ";");
    substitutions.insert("${library_directory}", path_to_str(&library_dir)?);
    substitutions.insert("${launcher_name}", "prplauncher");
    substitutions.insert("${launcher_version}", env!("CARGO_PKG_VERSION"));
    substitutions.insert("${quickPlayPath}", "");
    substitutions.insert("${quickPlaySingleplayer}", "");
    substitutions.insert("${quickPlayMultiplayer}", "");
    substitutions.insert("${quickPlayRealms}", "");

    let features = HashMap::from([
        ("is_demo_user".to_string(), false),
        ("has_custom_resolution".to_string(), true),
        ("has_quick_plays_support".to_string(), false),
        ("is_quick_play_singleplayer".to_string(), false),
        ("is_quick_play_multiplayer".to_string(), false),
        ("is_quick_play_realms".to_string(), false),
    ]);
    let mut java_args = select_arguments(&version.arguments.jvm, &features)?;
    java_args.retain(|argument| !argument.starts_with("-Xmx"));
    java_args.push(memory);
    replace_all(&mut java_args, &substitutions);
    if let Some((agent, server)) = &auth.java_agent {
        let agent = path_without_windows_extended_prefix(agent);
        let agent = path_to_str(&agent)?;
        java_args.push(format!("-javaagent:{agent}={server}"));
    }
    let mut game_args = select_arguments(&version.arguments.game, &features)?;
    replace_all(&mut game_args, &substitutions);
    ensure_optifine_tweaker(main_class, &version.libraries, &mut game_args);
    if settings.fullscreen && !game_args.iter().any(|arg| arg == "--fullscreen") {
        game_args.push("--fullscreen".to_owned());
    }
    game_args.extend(split_arguments(&settings.minecraft_arguments));

    Ok(LaunchPlan {
        info: InstallationInfo {
            version_id: version.id,
            main_class: main_class.to_owned(),
            java,
            natives: natives_dir,
            game_dir,
            classpath_entries: classpath.len(),
            asset_index_id,
            asset_count: asset_index.objects.len(),
            auth_source: auth.source,
        },
        java_args,
        game_args,
        asset_validation,
    })
}

pub fn rename_modpack(minecraft_dir: &Path, old_id: &str, new_id: &str) -> Result<(), String> {
    validate_modpack_id(old_id)?;
    validate_modpack_id(new_id)?;
    if old_id == new_id {
        return Ok(());
    }

    let versions_dir = minecraft_dir
        .join("versions")
        .canonicalize()
        .map_err(|error| tf!("launcher.error.open_versions", error = error))?;
    let source_path = versions_dir.join(old_id);
    let source_metadata = std::fs::symlink_metadata(&source_path)
        .map_err(|error| tf!("launcher.error.pack_folder_missing", error = error))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(t("launcher.error.pack_not_directory").to_owned());
    }
    let source = source_path
        .canonicalize()
        .map_err(|error| tf!("launcher.error.verify_pack_path", error = error))?;
    if source.parent() != Some(versions_dir.as_path()) {
        return Err(t("launcher.error.pack_outside_versions").to_owned());
    }
    let target = versions_dir.join(new_id);
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(tf!("install.error.version_exists", name = new_id));
    }

    let old_json = source.join(format!("{old_id}.json"));
    let old_json_metadata = std::fs::symlink_metadata(&old_json)
        .map_err(|error| tf!("file.error.read", path = old_json.display(), error = error))?;
    if old_json_metadata.file_type().is_symlink() || !old_json_metadata.is_file() {
        return Err(tf!(
            "file.error.read",
            path = old_json.display(),
            error = "not a regular file"
        ));
    }
    let old_jar = source.join(format!("{old_id}.jar"));
    let old_json_bytes = std::fs::read(&old_json)
        .map_err(|error| tf!("file.error.read", path = old_json.display(), error = error))?;
    let mut version: Value = serde_json::from_slice(&old_json_bytes).map_err(|error| {
        tf!(
            "file.error.invalid_json",
            path = old_json.display(),
            error = error
        )
    })?;
    if version.get("id").and_then(Value::as_str) != Some(old_id) {
        return Err(t("launch.error.version_id_mismatch").to_owned());
    }
    let jar_metadata = std::fs::symlink_metadata(&old_jar)
        .map_err(|error| tf!("file.error.read", path = old_jar.display(), error = error))?;
    if jar_metadata.file_type().is_symlink() || !jar_metadata.is_file() {
        return Err(t("launcher.error.pack_not_directory").to_owned());
    }

    let additional_path = source.join("TLauncherAdditional.json");
    let additional_bytes = match std::fs::symlink_metadata(&additional_path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(tf!(
                "launcher.error.invalid_pack_settings",
                error = "not a regular file"
            ));
        }
        Ok(_) => Some(
            std::fs::read(&additional_path)
                .map_err(|error| tf!("launcher.error.read_pack_settings", error = error))?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(tf!("launcher.error.read_pack_settings", error = error)),
    };
    let mut additional = additional_bytes
        .as_ref()
        .map(|bytes| serde_json::from_slice::<Value>(bytes))
        .transpose()
        .map_err(|error| tf!("launcher.error.invalid_pack_settings", error = error))?;
    let mut additional_changed = false;

    version["id"] = Value::String(new_id.to_owned());
    if version.get("jar").and_then(Value::as_str) == Some(old_id) {
        version["jar"] = Value::String(new_id.to_owned());
    }
    if let Some(additional) = additional.as_mut() {
        if additional
            .get("modpack")
            .and_then(|modpack| modpack.get("name"))
            .and_then(Value::as_str)
            == Some(old_id)
        {
            additional["modpack"]["name"] = Value::String(new_id.to_owned());
            additional_changed = true;
        }
    }

    let rename_stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary_json = source.join(format!(".{new_id}.rename-{rename_stamp}.json"));
    let bytes = serde_json::to_vec_pretty(&version)
        .map_err(|error| tf!("file.error.encode_json", error = error))?;
    if let Err(error) = std::fs::write(&temporary_json, bytes) {
        let _ = std::fs::remove_file(&temporary_json);
        return Err(tf!(
            "file.error.write",
            path = temporary_json.display(),
            error = error
        ));
    }

    if let Err(error) = std::fs::rename(&source, &target) {
        let _ = std::fs::remove_file(&temporary_json);
        return Err(tf!("install.error.finalize_pack_folder", error = error));
    }

    let new_json = target.join(format!("{new_id}.json"));
    let new_jar = target.join(format!("{new_id}.jar"));
    let old_json_in_target = target.join(format!("{old_id}.json"));
    let old_jar_in_target = target.join(format!("{old_id}.jar"));
    let temporary_in_target = target.join(temporary_json.file_name().unwrap_or_default());
    let result = (|| {
        std::fs::rename(&old_jar_in_target, &new_jar).map_err(|error| {
            tf!(
                "file.error.finalize",
                path = new_jar.display(),
                error = error
            )
        })?;
        std::fs::rename(&temporary_in_target, &new_json).map_err(|error| {
            tf!(
                "file.error.finalize",
                path = new_json.display(),
                error = error
            )
        })?;
        std::fs::remove_file(&old_json_in_target).map_err(|error| {
            tf!(
                "file.error.write",
                path = old_json_in_target.display(),
                error = error
            )
        })?;
        if additional_changed {
            if let Some(additional) = additional.as_ref() {
                write_json_atomically(&target.join("TLauncherAdditional.json"), additional)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::write(&old_json_in_target, &old_json_bytes);
        let _ = std::fs::remove_file(&new_json);
        let _ = std::fs::rename(&new_jar, &old_jar_in_target);
        if additional_changed {
            if let Some(bytes) = additional_bytes.as_ref() {
                let _ = std::fs::write(target.join("TLauncherAdditional.json"), bytes);
            }
        }
        let _ = std::fs::remove_file(&temporary_in_target);
        let _ = std::fs::rename(&target, &source);
        return Err(error);
    }
    Ok(())
}

fn validate_modpack_id(name: &str) -> Result<(), String> {
    if name.trim() != name
        || name.is_empty()
        || name.len() > 48
        || name.starts_with('.')
        || name.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
        })
        || Path::new(name)
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(t("launcher.error.invalid_pack_name").to_owned());
    }
    Ok(())
}

pub fn move_modpack_to_recycle_bin(minecraft_dir: &Path, version_id: &str) -> Result<(), String> {
    if version_id.is_empty()
        || version_id == "."
        || version_id == ".."
        || version_id.bytes().any(|byte| {
            matches!(
                byte,
                b'/' | b'\\' | b':' | b'<' | b'>' | b'"' | b'|' | b'?' | b'*'
            )
        })
    {
        return Err(t("launcher.error.invalid_pack_name").to_owned());
    }
    let versions_dir = minecraft_dir
        .join("versions")
        .canonicalize()
        .map_err(|error| tf!("launcher.error.open_versions", error = error))?;
    let requested_source = versions_dir.join(version_id);
    let source_metadata = std::fs::symlink_metadata(&requested_source)
        .map_err(|error| tf!("launcher.error.pack_folder_missing", error = error))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(t("launcher.error.pack_not_directory").to_owned());
    }
    let source = requested_source
        .canonicalize()
        .map_err(|error| tf!("launcher.error.verify_pack_path", error = error))?;
    if source.parent() != Some(versions_dir.as_path()) || !source.is_dir() {
        return Err(t("launcher.error.pack_outside_versions").to_owned());
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        #[repr(C)]
        struct ShellFileOperation {
            hwnd: *mut std::ffi::c_void,
            operation: u32,
            from: *const u16,
            to: *const u16,
            flags: u16,
            aborted: i32,
            name_mappings: *mut std::ffi::c_void,
            progress_title: *const u16,
        }

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn SHFileOperationW(operation: *mut ShellFileOperation) -> i32;
        }

        const FO_DELETE: u32 = 3;
        const FOF_ALLOWUNDO: u16 = 0x0040;
        let shell_source = path_without_windows_extended_prefix(&source);
        let mut source_wide: Vec<u16> = shell_source.as_os_str().encode_wide().collect();
        source_wide.extend([0, 0]);
        let mut operation = ShellFileOperation {
            hwnd: ptr::null_mut(),
            operation: FO_DELETE,
            from: source_wide.as_ptr(),
            to: ptr::null(),
            flags: FOF_ALLOWUNDO,
            aborted: 0,
            name_mappings: ptr::null_mut(),
            progress_title: ptr::null(),
        };
        // SAFETY: all pointers in the operation refer to live, NUL-terminated buffers
        // for the duration of the synchronous Windows Shell call.
        let result = unsafe { SHFileOperationW(&mut operation) };
        if result != 0 {
            return Err(tf!("launcher.error.recycle_failed", code = result));
        }
        if operation.aborted != 0 {
            return Err(t("launcher.error.recycle_cancelled").to_owned());
        }
        if source.exists() {
            return Err(t("launcher.error.recycle_still_there").to_owned());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = source;
        Err(t("launcher.error.recycle_only_windows").to_owned())
    }
}

fn path_without_windows_extended_prefix(path: &Path) -> PathBuf {
    let path_text = path.to_string_lossy();
    if let Some(unc_path) = path_text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc_path}"))
    } else if let Some(dos_path) = path_text.strip_prefix(r"\\?\") {
        PathBuf::from(dos_path)
    } else {
        path.to_owned()
    }
}

pub fn open_modpack_folder(settings: &LauncherSettings) -> Result<(), String> {
    let path = settings
        .minecraft_dir
        .join("versions")
        .join(&settings.selected_modpack);
    if !path.is_dir() {
        return Err(tf!(
            "launcher.error.pack_folder_not_found",
            path = path.display()
        ));
    }
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| tf!("launcher.error.open_explorer", error = error))
}

fn env_auth_values() -> Result<Option<(String, String, String)>, String> {
    let env_names = ["MC_PLAYER_NAME", "MC_PLAYER_UUID", "MC_ACCESS_TOKEN"];
    let provided = env_names.map(|name| env::var(name).ok());
    let provided_count = provided.iter().filter(|value| value.is_some()).count();
    if provided_count == env_names.len() {
        let values = provided.map(|value| value.unwrap_or_default());
        if values.iter().any(|value| value.trim().is_empty()) {
            return Err(t("launch.error.mc_env_empty").to_owned());
        }
        return Ok(Some((
            values[0].clone(),
            values[1].clone(),
            values[2].clone(),
        )));
    }
    if provided_count != 0 {
        return Err(t("launch.error.mc_env_incomplete").to_owned());
    }
    Ok(None)
}

fn prepare_ely_launch(settings: &LauncherSettings) -> Result<Option<String>, String> {
    if env_auth_values()?.is_some() {
        return Ok(None);
    }
    let Some(active_id) = settings.active_ely_account.as_deref() else {
        return Ok(None);
    };
    let mut accounts = ely::load_accounts()?;
    let index = accounts
        .iter()
        .position(|account| account.id == active_id)
        .ok_or_else(|| t("ely.error.account_missing").to_owned())?;
    let account = accounts[index].clone();
    match ely::refresh_account(&account) {
        Ok(refreshed) => {
            accounts[index] = refreshed;
            ely::save_accounts(&accounts)?;
            ely::ensure_authlib_injector()?;
            Ok(None)
        }
        Err(refresh_error) => {
            if !ely::has_valid_authlib_injector() {
                return Err(refresh_error);
            }
            let Some(skin) = ely::load_cached_skin(&account.id) else {
                return Err(refresh_error);
            };
            let server = ely::start_cached_skin_service(&account.id, &account.username, &skin)?;
            Ok(Some(server))
        }
    }
}

fn load_auth(
    settings: &LauncherSettings,
    offline_skin_server: Option<&str>,
) -> Result<AuthContext, String> {
    if let Some((player_name, player_uuid, access_token)) = env_auth_values()? {
        return Ok(AuthContext {
            player_name,
            player_uuid,
            access_token,
            source: t("launch.auth_source_env"),
            java_agent: None,
        });
    }
    if let Some(active_id) = settings.active_ely_account.as_deref() {
        let accounts = ely::load_accounts()?;
        let account = ely::find_account(&accounts, active_id)
            .cloned()
            .ok_or_else(|| t("ely.error.account_missing").to_owned())?;
        return Ok(AuthContext {
            player_name: account.username,
            player_uuid: account.id,
            access_token: account.access_token,
            source: if offline_skin_server.is_some() {
                t("launch.auth_source_ely_cached")
            } else {
                t("launch.auth_source_ely")
            },
            java_agent: Some((
                ely::injector_path(),
                offline_skin_server.unwrap_or("ely.by").to_owned(),
            )),
        });
    }
    let profile = load_free_profile(&settings.minecraft_dir)?;
    Ok(AuthContext {
        player_name: profile.username,
        player_uuid: profile.uuid,
        access_token: "null".to_owned(),
        source: t("launch.auth_source_free"),
        java_agent: None,
    })
}

/// Updates the `lang:` entry in the modpack's `options.txt` while preserving
/// every other line and the original line endings.
fn apply_game_language(game_dir: &Path, language_id: &str) -> Result<(), String> {
    let code = lang::minecraft_code(language_id);
    let path = game_dir.join("options.txt");
    let existing = match std::fs::read(&path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(tf!(
                "launch.error.read_options",
                path = path.display(),
                error = error
            ))
        }
    };
    let updated = options_with_language(existing.as_deref(), code);
    if existing.as_deref() == Some(updated.as_str()) {
        return Ok(());
    }
    ely::replace_file_atomically(&path, updated.as_bytes()).map_err(|error| {
        tf!(
            "launch.error.write_options",
            path = path.display(),
            error = error
        )
    })
}

fn options_with_language(existing: Option<&str>, code: &str) -> String {
    let Some(text) = existing else {
        return format!("lang:{code}\n");
    };
    if text.is_empty() {
        return format!("lang:{code}\n");
    }
    let crlf = text.contains("\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut lines = Vec::new();
    let mut replaced = false;
    for raw in text.split('\n') {
        let content = raw.strip_suffix('\r').unwrap_or(raw);
        if content.starts_with("lang:") {
            if !replaced {
                lines.push(format!(
                    "lang:{code}{}",
                    if raw.ends_with('\r') { "\r" } else { "" }
                ));
                replaced = true;
            }
        } else {
            lines.push(raw.to_owned());
        }
    }
    let mut result = lines.join("\n");
    if !replaced {
        if text.ends_with('\n') {
            result.push_str(&format!("lang:{code}{eol}"));
        } else {
            result.push_str(eol);
            result.push_str(&format!("lang:{code}{eol}"));
        }
    }
    result
}

fn tlauncher_additional_classpath(
    minecraft_dir: &Path,
    version_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let Ok(bytes) = std::fs::read(additional_path) else {
        return Ok(Vec::new());
    };
    let Ok(additional) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(Vec::new());
    };
    let Some(files) = additional.get("additionalFiles").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for entry in files {
        let Some(path) = entry.get("path").and_then(Value::as_str) else {
            continue;
        };
        let relative = Path::new(path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
            || relative.components().next()
                != Some(std::path::Component::Normal(std::ffi::OsStr::new(
                    "libraries",
                )))
            || !relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("jar"))
        {
            continue;
        }
        let library = minecraft_dir.join(relative);
        if !library.is_file() {
            return Err(tf!(
                "launch.error.library_missing",
                path = library.display()
            ));
        }
        if !result.contains(&library) {
            result.push(library);
        }
    }
    Ok(result)
}

fn optifine_launchwrapper_present(libraries: &[Library]) -> bool {
    libraries
        .iter()
        .any(|library| library.name.starts_with("optifine:launchwrapper-of:"))
}

fn resolved_main_class<'a>(main_class: &'a str, libraries: &[Library]) -> &'a str {
    if optifine_launchwrapper_present(libraries) {
        "net.minecraft.launchwrapper.Launch"
    } else {
        main_class
    }
}

fn ensure_optifine_tweaker(main_class: &str, libraries: &[Library], game_args: &mut Vec<String>) {
    if main_class != "net.minecraft.launchwrapper.Launch"
        || !libraries.iter().any(|library| {
            library.name.starts_with("optifine:OptiFine:")
                || library.name.starts_with("optifine:launchwrapper-of:")
        })
    {
        return;
    }
    const OPTIFINE_TWEAKER: &str = "optifine.OptiFineTweaker";
    const VANILLA_TWEAKER: &str = "net.minecraft.launchwrapper.VanillaTweaker";
    // OptiFine must be the primary LaunchWrapper tweaker so its class-name remapper
    // is registered before TLauncher tweaks attempt to load the game's rendering classes.

    let mut tweak_classes = Vec::new();
    let mut non_tweak_arguments = Vec::with_capacity(game_args.len());
    let mut first_tweak_position = None;
    let mut index = 0;
    while index < game_args.len() {
        if game_args[index] == "--tweakClass" {
            first_tweak_position.get_or_insert(non_tweak_arguments.len());
            if let Some(class_name) = game_args.get(index + 1) {
                tweak_classes.push(class_name.clone());
                index += 2;
                continue;
            }
        }
        non_tweak_arguments.push(game_args[index].clone());
        index += 1;
    }

    if tweak_classes.iter().any(|class| class == OPTIFINE_TWEAKER) {
        tweak_classes.retain(|class| class != VANILLA_TWEAKER);
    } else if let Some(vanilla_index) = tweak_classes
        .iter()
        .position(|class| class == VANILLA_TWEAKER)
    {
        tweak_classes[vanilla_index] = OPTIFINE_TWEAKER.to_owned();
    } else {
        tweak_classes.push(OPTIFINE_TWEAKER.to_owned());
    }
    let mut seen = HashSet::new();
    tweak_classes.retain(|class| seen.insert(class.clone()));
    let Some(optifine_index) = tweak_classes
        .iter()
        .position(|class| class == OPTIFINE_TWEAKER)
    else {
        return;
    };
    if optifine_index != 0 {
        let optifine_tweaker = tweak_classes.remove(optifine_index);
        tweak_classes.insert(0, optifine_tweaker);
    }

    let insertion = first_tweak_position
        .unwrap_or(0)
        .min(non_tweak_arguments.len());
    let mut ordered_arguments =
        Vec::with_capacity(non_tweak_arguments.len() + tweak_classes.len() * 2);
    ordered_arguments.extend(non_tweak_arguments.drain(..insertion));
    for class_name in tweak_classes {
        ordered_arguments.push("--tweakClass".to_owned());
        ordered_arguments.push(class_name);
    }
    ordered_arguments.extend(non_tweak_arguments);
    *game_args = ordered_arguments;
}

fn build_classpath(minecraft_dir: &Path, version: &Version) -> Result<Vec<PathBuf>, String> {
    let mut classpath = Vec::new();
    for library in &version.libraries {
        if !rules_allow(library.rules.as_deref(), &HashMap::new())? {
            continue;
        }
        // Keep OS-specific native classifier jars on the classpath. Recent
        // Minecraft versions (26.x) publish these as separate libraries without
        // a `natives` map; LWJGL extracts its DLLs from the classpath jars.
        let jar = minecraft_dir.join(maven_jar_path(&library.name)?);
        if !jar.is_file() {
            return Err(tf!("launch.error.library_missing", path = jar.display()));
        }
        classpath.push(jar);
    }
    let game_jar = minecraft_dir
        .join("versions")
        .join(&version.id)
        .join(format!("{}.jar", version.id));
    if !game_jar.is_file() {
        return Err(tf!(
            "launch.error.game_jar_missing",
            path = game_jar.display()
        ));
    }
    classpath.push(game_jar);
    Ok(classpath)
}

fn maven_jar_path(name: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(tf!("launch.error.invalid_maven_name", name = name));
    }
    let group = parts[0].replace('.', "\\");
    let artifact = parts[1];
    let version = parts[2];
    let classifier = parts
        .get(3)
        .map(|value| format!("-{value}"))
        .unwrap_or_default();
    let mut path = PathBuf::from("libraries");
    path.push(group);
    path.push(artifact);
    path.push(version);
    path.push(format!("{artifact}-{version}{classifier}.jar"));
    Ok(path)
}

fn select_arguments(
    arguments: &[LaunchArgument],
    features: &HashMap<String, bool>,
) -> Result<Vec<String>, String> {
    let mut selected = Vec::new();
    for argument in arguments {
        match argument {
            LaunchArgument::Simple(value) => selected.push(value.clone()),
            LaunchArgument::Detailed(argument) => {
                if rules_allow(argument.rules.as_deref(), features)? {
                    selected.extend(argument.values.clone().into_vec());
                }
            }
        }
    }
    Ok(selected)
}

fn rules_allow(rules: Option<&[Rule]>, features: &HashMap<String, bool>) -> Result<bool, String> {
    let Some(rules) = rules else {
        return Ok(true);
    };
    let mut allowed = false;
    for rule in rules {
        let mut matches = true;
        if let Some(os) = &rule.os {
            if os.name.as_deref().is_some_and(|name| name != "windows") {
                matches = false;
            }
            if let Some(arch) = os.arch.as_deref() {
                let current = env::consts::ARCH;
                let arch_matches = match arch {
                    "x86" => current == "x86",
                    "x86_64" | "amd64" => current == "x86_64",
                    "arm64" | "aarch64" => current == "aarch64",
                    _ => false,
                };
                if !arch_matches {
                    matches = false;
                }
            }
        }
        if let Some(required_features) = &rule.features {
            for (name, value) in required_features {
                if features.get(name).copied().unwrap_or(false) != *value {
                    matches = false;
                    break;
                }
            }
        }
        if matches {
            match rule.action.as_str() {
                "allow" => allowed = true,
                "disallow" => allowed = false,
                other => return Err(tf!("launch.error.unsupported_rule", rule = other)),
            }
        }
    }
    Ok(allowed)
}

fn replace_all(arguments: &mut [String], substitutions: &HashMap<&str, &str>) {
    for argument in arguments {
        for (placeholder, value) in substitutions {
            *argument = argument.replace(*placeholder, *value);
        }
    }
}

fn split_arguments(input: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    for character in input.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && quote.is_some() {
            escaped = true;
            continue;
        }
        if let Some(active_quote) = quote {
            if character == active_quote {
                quote = None;
            } else {
                current.push(character);
            }
        } else if character == '\'' || character == '"' {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

fn count_missing_assets(minecraft_dir: &Path, index: &AssetIndexFile) -> usize {
    let mut unique_assets = HashMap::<&str, Option<u64>>::new();
    for asset in index.objects.values() {
        unique_assets.entry(&asset.hash).or_insert(asset.size);
    }

    unique_assets
        .into_iter()
        .filter(|(hash, size)| {
            if hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return true;
            }
            let path = minecraft_dir
                .join("assets/objects")
                .join(&hash[..2])
                .join(hash);
            !asset_file_matches(&path, hash, *size)
        })
        .count()
}

fn asset_file_matches(path: &Path, expected_hash: &str, expected_size: Option<u64>) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || expected_size.is_some_and(|size| metadata.len() != size) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hasher = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => hasher.update(&buffer[..count]),
            Err(_) => return false,
        }
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
        .eq_ignore_ascii_case(expected_hash)
}

fn path_to_str(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| tf!("launch.error.path_not_utf8", path = path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_directory() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!(
            "prplauncher-profile-test-{}-{stamp}",
            std::process::id()
        ))
    }

    #[test]
    fn java_paths_strip_windows_extended_dos_prefix() {
        assert_eq!(
            path_without_windows_extended_prefix(Path::new(r"\\?\C:\Games\.minecraft")),
            PathBuf::from(r"C:\Games\.minecraft")
        );
    }

    #[test]
    fn java_paths_convert_windows_extended_unc_prefix() {
        assert_eq!(
            path_without_windows_extended_prefix(Path::new(r"\\?\UNC\server\share\minecraft")),
            PathBuf::from(r"\\server\share\minecraft")
        );
    }

    #[test]
    fn default_settings_do_not_preselect_a_fake_modpack() {
        assert!(LauncherSettings::default().selected_modpack.is_empty());
    }

    #[test]
    fn renaming_modpack_updates_folder_json_jar_and_tlauncher_name() {
        let directory = temp_directory();
        let old_dir = directory.join("versions").join("old-pack");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("old-pack.jar"), b"client jar").unwrap();
        std::fs::write(
            old_dir.join("old-pack.json"),
            br#"{"id":"old-pack","type":"modified","jar":"old-pack"}"#,
        )
        .unwrap();
        std::fs::write(
            old_dir.join("TLauncherAdditional.json"),
            br#"{"modpack":{"name":"old-pack","version":{"mods":[]}},"skinVersion":true,"custom":"preserve"}"#,
        )
        .unwrap();

        rename_modpack(&directory, "old-pack", "new-pack").unwrap();

        let new_dir = directory.join("versions").join("new-pack");
        assert!(!old_dir.exists());
        assert!(new_dir.join("new-pack.jar").is_file());
        assert!(!new_dir.join("old-pack.jar").exists());
        let version: Value =
            serde_json::from_slice(&std::fs::read(new_dir.join("new-pack.json")).unwrap()).unwrap();
        assert_eq!(version["id"], "new-pack");
        assert_eq!(version["jar"], "new-pack");
        let additional: Value = serde_json::from_slice(
            &std::fs::read(new_dir.join("TLauncherAdditional.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(additional["modpack"]["name"], "new-pack");
        assert_eq!(additional["skinVersion"], true);
        assert_eq!(additional["custom"], "preserve");

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn renaming_native_tlauncher_profile_keeps_additional_json_bytes_unchanged() {
        let directory = temp_directory();
        let old_dir = directory.join("versions").join("OptiFine 26.2");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("OptiFine 26.2.jar"), b"optifine client").unwrap();
        std::fs::write(
            old_dir.join("OptiFine 26.2.json"),
            br#"{"id":"OptiFine 26.2","type":"modified","mainClass":"net.minecraft.launchwrapper.Launch"}"#,
        )
        .unwrap();
        let original_additional = br#"{
  "source": "local_version_repo",
  "activateSkinCapeForUserVersion": false,
  "updatedTime": "keep-exact-bytes"
}"#;
        let additional_path = old_dir.join("TLauncherAdditional.json");
        std::fs::write(&additional_path, original_additional).unwrap();

        rename_modpack(&directory, "OptiFine 26.2", "OptiFine renamed").unwrap();

        assert_eq!(
            std::fs::read(
                directory
                    .join("versions")
                    .join("OptiFine renamed")
                    .join("TLauncherAdditional.json")
            )
            .unwrap(),
            original_additional
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn native_tlauncher_pack_settings_are_saved_locally_without_touching_additional_json() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("OptiFine 26.2");
        std::fs::create_dir_all(&version_dir).unwrap();
        let additional_path = version_dir.join("TLauncherAdditional.json");
        let original_additional = br#"{"source":"local_version_repo","updatedTime":"keep","activateSkinCapeForUserVersion":true}"#;
        std::fs::write(&additional_path, original_additional).unwrap();
        assert!(is_external_tlauncher_profile(&directory, "OptiFine 26.2"));

        let requested = PackLaunchSettings {
            use_launcher_memory: false,
            memory_mb: 6144,
            tl_skin_cape: false,
        };
        save_pack_launch_settings(&directory, "OptiFine 26.2", &requested).unwrap();

        assert_eq!(
            std::fs::read(&additional_path).unwrap(),
            original_additional
        );
        let loaded = load_pack_launch_settings(&directory, "OptiFine 26.2");
        assert_eq!(loaded.memory_mb, 6144);
        assert!(loaded.tl_skin_cape);
        assert!(local_pack_settings_path(&directory, "OptiFine 26.2").is_file());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn additional_jar_files_are_added_to_classpath_without_non_jars_or_unsafe_paths() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("native-profile");
        let library = directory
            .join("libraries")
            .join("net/minecraftforge/bootstrap/2.1.8/bootstrap-2.1.8.jar");
        std::fs::create_dir_all(version_dir.as_path()).unwrap();
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(&library, b"bootstrap jar").unwrap();
        std::fs::write(
            version_dir.join("TLauncherAdditional.json"),
            serde_json::to_vec(&json!({"additionalFiles": [
                {"path": "libraries/net/minecraftforge/bootstrap/2.1.8/bootstrap-2.1.8.jar"},
                {"path": "libraries/net/minecraft/client/26.2/client-mappings.tsrg"},
                {"path": "libraries/../../outside.jar"}
            ]}))
            .unwrap(),
        )
        .unwrap();

        let classpath = tlauncher_additional_classpath(&directory, &version_dir).unwrap();

        assert_eq!(classpath, vec![library]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn integrated_optifine_profiles_use_the_launchwrapper_entrypoint() {
        let optifine_libraries = vec![Library {
            name: "optifine:launchwrapper-of:2.3".to_owned(),
            rules: None,
        }];
        assert_eq!(
            resolved_main_class("net.minecraft.client.main.Main", &optifine_libraries),
            "net.minecraft.launchwrapper.Launch"
        );
        assert_eq!(
            resolved_main_class("net.minecraft.client.main.Main", &[]),
            "net.minecraft.client.main.Main"
        );
    }

    #[test]
    fn optifine_profiles_replace_or_add_the_optifine_tweaker() {
        let libraries = vec![Library {
            name: "optifine:launchwrapper-of:2.3".to_owned(),
            rules: None,
        }];
        let mut vanilla_tweaker = vec![
            "--tweakClass".to_owned(),
            "net.minecraft.launchwrapper.VanillaTweaker".to_owned(),
        ];
        ensure_optifine_tweaker(
            "net.minecraft.launchwrapper.Launch",
            &libraries,
            &mut vanilla_tweaker,
        );
        assert_eq!(vanilla_tweaker[1], "optifine.OptiFineTweaker");

        let mut no_tweaker = Vec::new();
        ensure_optifine_tweaker(
            "net.minecraft.launchwrapper.Launch",
            &libraries,
            &mut no_tweaker,
        );
        assert_eq!(no_tweaker, vec!["--tweakClass", "optifine.OptiFineTweaker"]);

        let mut tlauncher_first = vec![
            "--tweakClass".to_owned(),
            "org.tlauncher.tweaker.Tweaker".to_owned(),
            "--username".to_owned(),
            "player".to_owned(),
            "--tweakClass".to_owned(),
            "optifine.OptiFineTweaker".to_owned(),
        ];
        ensure_optifine_tweaker(
            "net.minecraft.launchwrapper.Launch",
            &libraries,
            &mut tlauncher_first,
        );
        assert_eq!(
            &tlauncher_first[..4],
            [
                "--tweakClass",
                "optifine.OptiFineTweaker",
                "--tweakClass",
                "org.tlauncher.tweaker.Tweaker"
            ]
        );
        assert_eq!(&tlauncher_first[4..], ["--username", "player"]);

        let mut vanilla_and_optifine = vec![
            "--tweakClass".to_owned(),
            "net.minecraft.launchwrapper.VanillaTweaker".to_owned(),
            "--tweakClass".to_owned(),
            "optifine.OptiFineTweaker".to_owned(),
        ];
        ensure_optifine_tweaker(
            "net.minecraft.launchwrapper.Launch",
            &libraries,
            &mut vanilla_and_optifine,
        );
        assert_eq!(
            vanilla_and_optifine,
            vec!["--tweakClass", "optifine.OptiFineTweaker"]
        );
    }

    #[test]
    fn rename_modpack_rejects_invalid_or_existing_target_names() {
        let directory = temp_directory();
        let old_dir = directory.join("versions").join("old-pack");
        let target_dir = directory.join("versions").join("taken");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        assert!(rename_modpack(&directory, "old-pack", "../outside").is_err());
        assert!(rename_modpack(&directory, "old-pack", "taken").is_err());
        assert!(old_dir.is_dir());

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn recycle_bin_move_rejects_paths_that_could_escape_versions() {
        let root = temp_directory();
        assert!(move_modpack_to_recycle_bin(&root, "../outside").is_err());
        assert!(move_modpack_to_recycle_bin(&root, "C:\\outside").is_err());
    }

    #[test]
    fn migrates_a_legacy_nickname_without_modifying_tlauncher_data() {
        let directory = temp_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let legacy_file = directory.join("TLauncherProfiles.json");
        let original = r#"{
            "clientToken":"keep-client-token",
            "selectedAccountUUID":"free-key",
            "freeAccountUUID":"free-key",
            "accounts":{
                "free-key":{"username":"before","userID":"before","displayName":"before","uuid":"stable-uuid","type":"free","skinType":"TLAUNCHER","customField":"keep-me"},
                "official-key":{"username":"signed-in","accessToken":"keep-secret","uuid":"official-uuid"}
            }
        }"#;
        std::fs::write(&legacy_file, original).unwrap();

        let profile = save_free_nickname(&directory, "after_name").unwrap();

        assert_eq!(profile.username, "after_name");
        assert_eq!(profile.uuid, "stable-uuid");
        assert_eq!(std::fs::read_to_string(&legacy_file).unwrap(), original);
        let saved: LocalPlayerProfile =
            serde_json::from_slice(&std::fs::read(local_profile_path(&directory)).unwrap())
                .unwrap();
        assert_eq!(saved.username, "after_name");
        assert_eq!(saved.uuid, "stable-uuid");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn offline_uuid_matches_minecraft_name_uuid_algorithm() {
        assert_eq!(offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
    }

    #[test]
    fn offline_nickname_works_without_any_tlauncher_profile() {
        let directory = temp_directory();
        std::fs::create_dir_all(&directory).unwrap();

        let first = save_free_nickname(&directory, "player_one").unwrap();
        let renamed = save_free_nickname(&directory, "player_two").unwrap();
        let loaded = load_free_profile(&directory).unwrap();

        assert_eq!(first.uuid.len(), 32);
        assert_eq!(renamed.uuid, first.uuid);
        assert_eq!(loaded.username, "player_two");
        assert!(!directory.join("TLauncherProfiles.json").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn saving_an_unchanged_nickname_does_not_rewrite_the_local_profile() {
        let directory = temp_directory();
        let profile_path = local_profile_path(&directory);
        std::fs::create_dir_all(profile_path.parent().unwrap()).unwrap();
        let original = br#"{"username":"same","uuid":"stable-uuid"}"#;
        std::fs::write(&profile_path, original).unwrap();

        let profile = save_free_nickname(&directory, "same").unwrap();

        assert_eq!(profile.username, "same");
        assert_eq!(std::fs::read(&profile_path).unwrap(), original);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn native_classifier_jars_remain_on_the_modern_minecraft_classpath() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("test");
        let native_library = directory.join("libraries").join("org/lwjgl/lwjgl/3.4.3");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::create_dir_all(&native_library).unwrap();
        let native_jar = native_library.join("lwjgl-3.4.3-natives-windows.jar");
        std::fs::write(&native_jar, b"native classifier jar").unwrap();
        std::fs::write(version_dir.join("test.jar"), b"client jar").unwrap();

        let version = Version {
            id: "test".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "net.minecraft.client.main.Main".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            libraries: vec![Library {
                name: "org.lwjgl:lwjgl:3.4.3:natives-windows".to_owned(),
                rules: Some(vec![Rule {
                    action: "allow".to_owned(),
                    os: Some(OsRule {
                        name: Some("windows".to_owned()),
                        arch: None,
                    }),
                    features: None,
                }]),
            }],
        };

        let classpath = build_classpath(&directory, &version).unwrap();
        assert!(classpath.contains(&native_jar));
        assert_eq!(classpath.len(), 2);

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pack_memory_settings_round_trip_without_discarding_extra_metadata() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("modpack-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        let path = version_dir.join("TLauncherAdditional.json");
        std::fs::write(
            &path,
            r#"{"modpack":{"name":"modpack-test","memory":0,"modpackMemory":false},"custom":"preserve"}"#,
        )
        .unwrap();

        let requested = PackLaunchSettings {
            use_launcher_memory: false,
            memory_mb: 6144,
            tl_skin_cape: true,
        };
        save_pack_launch_settings(&directory, "modpack-test", &requested).unwrap();
        let loaded = load_pack_launch_settings(&directory, "modpack-test");
        assert!(!loaded.use_launcher_memory);
        assert_eq!(loaded.memory_mb, 6144);
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["custom"], "preserve");
        assert_eq!(saved["modpack"]["modpackMemory"], true);
        assert_eq!(saved["skinVersion"], true);
        assert!(loaded.tl_skin_cape);

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn vanilla_pack_settings_keep_the_tlauncher_activation_flag() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("vanilla-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        let path = version_dir.join("TLauncherAdditional.json");
        std::fs::write(
            &path,
            r#"{"modpack":{"name":"vanilla-test","version":{"minecraftVersionTypes":[{"id":0,"name":"vanilla"}] }},"activateSkinCapeForUserVersion":false,"skinVersion":false}"#,
        )
        .unwrap();

        let requested = PackLaunchSettings {
            use_launcher_memory: true,
            memory_mb: 4096,
            tl_skin_cape: true,
        };
        save_pack_launch_settings(&directory, "vanilla-test", &requested).unwrap();
        let loaded = load_pack_launch_settings(&directory, "vanilla-test");
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(loaded.tl_skin_cape);
        assert_eq!(saved["activateSkinCapeForUserVersion"], true);
        assert_eq!(saved["skinVersion"], false);

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn saving_pack_memory_without_existing_pack_folder_is_a_noop() {
        let directory = temp_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let settings = PackLaunchSettings {
            use_launcher_memory: false,
            memory_mb: 6144,
            tl_skin_cape: false,
        };
        save_pack_launch_settings(&directory, "", &settings).unwrap();
        save_pack_launch_settings(&directory, "none", &settings).unwrap();
        assert!(!directory.join("versions").exists());

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_assets_are_not_hidden_by_a_stale_success_marker() {
        let directory = temp_directory();
        let assets = directory.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join(".prplauncher-assets-ok"), "stale marker").unwrap();
        let index = AssetIndexFile {
            objects: HashMap::from([(
                "missing".to_owned(),
                AssetObject {
                    hash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                    size: None,
                },
            )]),
        };
        assert_eq!(count_missing_assets(&directory, &index), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_asset_with_the_expected_size_is_reported_as_missing() {
        let directory = temp_directory();
        let mut hasher = Sha1::new();
        hasher.update(b"good");
        let hash = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let asset_path = directory
            .join("assets/objects")
            .join(&hash[..2])
            .join(&hash);
        std::fs::create_dir_all(asset_path.parent().unwrap()).unwrap();
        std::fs::write(&asset_path, b"evil").unwrap();
        let index = AssetIndexFile {
            objects: HashMap::from([(
                "test".to_owned(),
                AssetObject {
                    hash,
                    size: Some(4),
                },
            )]),
        };

        assert_eq!(count_missing_assets(&directory, &index), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn no_console_child_keeps_stdout_and_stderr_pipes() {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let mut command = Command::new("cmd.exe");
        command
            .args(["/C", "echo prplauncher-no-console-probe"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        let output = command.output().unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("prplauncher-no-console-probe"));
    }

    #[test]
    fn launch_arguments_accept_both_legacy_strings_and_structured_values() {
        let arguments: Vec<LaunchArgument> = serde_json::from_value(json!([
            "--username",
            "${auth_player_name}",
            {
                "rules":[{"action":"allow","features":{"is_demo_user":true}}],
                "value":"--demo"
            },
            {"values":["--version", "${version_name}"]}
        ]))
        .unwrap();
        let features = HashMap::from([("is_demo_user".to_owned(), true)]);
        let selected = select_arguments(&arguments, &features).unwrap();
        assert_eq!(
            selected,
            vec![
                "--username",
                "${auth_player_name}",
                "--demo",
                "--version",
                "${version_name}"
            ]
        );
    }

    #[test]
    fn additional_arguments_keep_quoted_values_together() {
        assert_eq!(
            split_arguments("--server example.test --name \"hello world\""),
            vec!["--server", "example.test", "--name", "hello world"]
        );
    }

    #[test]
    fn language_options_replace_only_the_lang_line_and_keep_crlf() {
        let existing = "version:3955\r\nlang:en_us\r\nfov:0.0\r\nrenderDistance:12\r\n";
        let updated = options_with_language(Some(existing), "ru_ru");
        assert_eq!(
            updated,
            "version:3955\r\nlang:ru_ru\r\nfov:0.0\r\nrenderDistance:12\r\n"
        );
    }

    #[test]
    fn language_options_append_when_missing_and_create_new_files() {
        assert_eq!(options_with_language(None, "ru_ru"), "lang:ru_ru\n");
        assert_eq!(
            options_with_language(Some("fov:0.0\nrenderDistance:12\n"), "ru_ru"),
            "fov:0.0\nrenderDistance:12\nlang:ru_ru\n"
        );
        assert_eq!(
            options_with_language(Some("fov:0.0\r\nrenderDistance:12"), "en_us"),
            "fov:0.0\r\nrenderDistance:12\r\nlang:en_us\r\n"
        );
    }

    #[test]
    fn language_options_drop_duplicate_lang_lines() {
        let existing = "lang:en_us\nfov:0.0\nlang:de_de\n";
        assert_eq!(
            options_with_language(Some(existing), "ru_ru"),
            "lang:ru_ru\nfov:0.0\n"
        );
    }

    #[test]
    fn applying_game_language_creates_and_updates_the_pack_options_file() {
        let directory = temp_directory();
        std::fs::create_dir_all(&directory).unwrap();

        apply_game_language(&directory, "ru").unwrap();
        let options_path = directory.join("options.txt");
        assert_eq!(
            std::fs::read_to_string(&options_path).unwrap(),
            "lang:ru_ru\n"
        );

        std::fs::write(&options_path, "lang:en_us\nfov:0.0\n").unwrap();
        apply_game_language(&directory, "en").unwrap();
        assert_eq!(
            std::fs::read_to_string(&options_path).unwrap(),
            "lang:en_us\nfov:0.0\n"
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn old_settings_files_without_an_ely_account_still_load() {
        let settings: LauncherSettings = serde_json::from_str(
            r#"{"minecraft_dir":"C:\\games\\.minecraft","selected_modpack":"modpack1"}"#,
        )
        .unwrap();
        assert_eq!(settings.active_ely_account, None);
        assert_eq!(settings.selected_modpack, "modpack1");
    }
}
