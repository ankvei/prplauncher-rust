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
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod accounts;
mod launch;
mod modpacks;
pub(crate) use accounts::write_json_atomically;
pub use accounts::{
    discover_modpacks, initialize_workspace, is_external_tlauncher_profile, load_free_profile,
    load_pack_launch_settings, load_settings, profile_game_directory, profile_kind,
    profile_version_files, save_free_nickname, save_pack_launch_settings, save_settings,
    ProfileKind,
};
#[cfg(test)]
use accounts::{local_pack_settings_path, local_profile_path, offline_uuid};
pub use launch::{check_installation, launch_and_wait, spawn_game_timed};
#[cfg(test)]
use launch::{ensure_classpath_argument, ensure_natives_argument};
pub use modpacks::{
    copy_modpack, move_modpack_to_recycle_bin, open_profile_game_folder, rename_modpack,
};
use modpacks::{path_without_windows_extended_prefix, validate_modpack_id};

pub fn spawn_game(settings: &LauncherSettings) -> Result<Child, String> {
    launch::spawn_game_timed(settings).map(|(child, _)| child)
}
const DEFAULT_WIDTH: u32 = 800;
const DEFAULT_HEIGHT: u32 = 450;
const DEFAULT_MEMORY_MB: u32 = 4096;
const MIN_MEMORY_MB: u32 = 512;
#[cfg(windows)]
const MEMORY_RESERVE_MB: u64 = 2048;

#[cfg(windows)]
fn read_default_https_browser() -> Option<String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        #[link_name = "RegOpenKeyExW"]
        fn reg_open_key_ex_w(
            key: *mut c_void,
            sub_key: *const u16,
            options: u32,
            access: u32,
            result: *mut *mut c_void,
        ) -> i32;
        #[link_name = "RegQueryValueExW"]
        fn reg_query_value_ex_w(
            key: *mut c_void,
            value_name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            data_size: *mut u32,
        ) -> i32;
        #[link_name = "RegCloseKey"]
        fn reg_close_key(key: *mut c_void) -> i32;
    }

    const KEY_QUERY_VALUE: u32 = 0x0001;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    let key_path = OsStr::new(
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
    )
    .encode_wide()
    .chain(Some(0))
    .collect::<Vec<_>>();
    let value_name = OsStr::new("ProgId")
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let current_user = (-2_147_483_647isize) as *mut c_void;
    let mut key = ptr::null_mut();
    // SAFETY: the key path and output pointer remain valid for the call.
    if unsafe {
        reg_open_key_ex_w(
            current_user,
            key_path.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    } != 0
    {
        return None;
    }

    let mut value_type = 0;
    let mut data_size = 0;
    // SAFETY: null data requests the size and type of the registry value.
    let query_status = unsafe {
        reg_query_value_ex_w(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            &mut value_type,
            ptr::null_mut(),
            &mut data_size,
        )
    };
    if query_status != 0 || !matches!(value_type, REG_SZ | REG_EXPAND_SZ) || data_size < 2 {
        // SAFETY: `key` was opened successfully above.
        unsafe { reg_close_key(key) };
        return None;
    }

    let mut wide = vec![0u16; data_size as usize / 2];
    // SAFETY: the UTF-16 buffer is aligned and large enough for the queried value.
    let query_status = unsafe {
        reg_query_value_ex_w(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            &mut value_type,
            wide.as_mut_ptr().cast::<u8>(),
            &mut data_size,
        )
    };
    // SAFETY: `key` was opened successfully above and is closed exactly once.
    unsafe { reg_close_key(key) };
    if query_status != 0 {
        return None;
    }
    Some(
        String::from_utf16_lossy(&wide)
            .trim_end_matches('\0')
            .to_owned(),
    )
}

#[cfg(windows)]
fn chromium_download_directory(user_data: &Path) -> Option<PathBuf> {
    let profile_name = std::fs::read(user_data.join("Local State"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| {
            value
                .get("profile")?
                .get("last_used")?
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Default".to_owned());
    let profile = Path::new(&profile_name);
    if profile.is_absolute()
        || profile
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    let preferences = std::fs::read(user_data.join(profile).join("Preferences")).ok()?;
    let value: Value = serde_json::from_slice(&preferences).ok()?;
    let directory = value
        .get("download")?
        .get("default_directory")?
        .as_str()?
        .trim();
    let directory = PathBuf::from(directory);
    (directory.is_absolute() && directory.is_dir()).then_some(directory)
}

#[cfg(windows)]
fn firefox_download_directory(roaming: &Path) -> Option<PathBuf> {
    let profiles_ini =
        std::fs::read_to_string(roaming.join(r"Mozilla\Firefox\profiles.ini")).ok()?;
    let mut sections = Vec::<HashMap<String, String>>::new();
    for line in profiles_ini.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            sections.push(HashMap::new());
        } else if let Some((key, value)) = line.split_once('=') {
            if let Some(section) = sections.last_mut() {
                section.insert(key.trim().to_owned(), value.trim().to_owned());
            }
        }
    }
    let profile = sections
        .iter()
        .find(|section| section.get("Default").is_some_and(|value| value == "1"))
        .or_else(|| {
            sections.iter().find(|section| {
                section
                    .get("Name")
                    .is_some_and(|value| value == "default-release")
            })
        })?;
    let profile_path = PathBuf::from(profile.get("Path")?);
    let profile_path = if profile.get("IsRelative").is_some_and(|value| value == "0") {
        profile_path
    } else {
        roaming.join(r"Mozilla\Firefox").join(profile_path)
    };
    let prefs = std::fs::read_to_string(profile_path.join("prefs.js")).ok()?;
    let value = prefs.lines().find_map(|line| {
        let (_, value) = line.split_once("\"browser.download.dir\"")?;
        let value = value.trim().strip_prefix(',')?.trim();
        let value = value.strip_suffix(");")?.trim();
        serde_json::from_str::<String>(value).ok()
    })?;
    let path = PathBuf::from(value);
    (path.is_absolute() && path.is_dir()).then_some(path)
}

pub fn browser_download_directory(preferred: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = preferred.filter(|path| path.is_dir()) {
        return Some(path.to_owned());
    }
    #[cfg(windows)]
    if let Some(browser) = read_default_https_browser() {
        let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roaming = env::var_os("APPDATA").map(PathBuf::from);
        let directory = match browser.to_ascii_lowercase().as_str() {
            "chromehtml" => local
                .as_deref()
                .map(|base| base.join(r"Google\Chrome\User Data"))
                .and_then(|path| chromium_download_directory(&path)),
            "msedgehtm" | "microsoftedgehtm" => local
                .as_deref()
                .map(|base| base.join(r"Microsoft\Edge\User Data"))
                .and_then(|path| chromium_download_directory(&path)),
            "bravehtml" => local
                .as_deref()
                .map(|base| base.join(r"BraveSoftware\Brave-Browser\User Data"))
                .and_then(|path| chromium_download_directory(&path)),
            "vivaldihtml" => local
                .as_deref()
                .map(|base| base.join(r"Vivaldi\User Data"))
                .and_then(|path| chromium_download_directory(&path)),
            "firefoxurl" => roaming.as_deref().and_then(firefox_download_directory),
            _ => None,
        };
        if directory.is_some() {
            return directory;
        }
    }
    env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|home| home.join("Downloads"))
        .filter(|path| path.is_dir())
}

#[cfg(windows)]
fn total_physical_memory_mb() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        _length: u32,
        _memory_load: u32,
        total_physical: u64,
        _available_physical: u64,
        _total_page_file: u64,
        _available_page_file: u64,
        _total_virtual: u64,
        _available_virtual: u64,
        _available_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "GlobalMemoryStatusEx"]
        fn global_memory_status_ex(buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        _length: std::mem::size_of::<MemoryStatusEx>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` has the layout required by MEMORYSTATUSEX and remains
    // valid for the duration of the synchronous Windows API call.
    (unsafe { global_memory_status_ex(&mut status) } != 0)
        .then_some(status.total_physical / (1024 * 1024))
}

pub fn max_memory_mb() -> u32 {
    #[cfg(windows)]
    let max = total_physical_memory_mb()
        .map(|total| total.saturating_sub(MEMORY_RESERVE_MB))
        .unwrap_or(16_384);
    #[cfg(not(windows))]
    let max = 16_384;

    let even_max = max.min(u32::MAX as u64) as u32 / 2 * 2;
    even_max.max(MIN_MEMORY_MB)
}

pub fn memory_presets(max_memory_mb: u32) -> Vec<u32> {
    const INITIAL: &[u32] = &[512, 1024, 2048, 4096, 6144, 8192, 12_288, 16_384];
    let maximum = max_memory_mb.max(MIN_MEMORY_MB) / 2 * 2;
    let mut values = INITIAL
        .iter()
        .copied()
        .take_while(|value| *value <= maximum)
        .collect::<Vec<_>>();
    let mut last = values.last().copied().unwrap_or(MIN_MEMORY_MB);
    let mut increment = 8192u32;
    let mut additions_at_increment = 0;
    while last < maximum {
        let next = last.saturating_add(increment);
        if next > maximum || next <= last {
            break;
        }
        values.push(next);
        last = next;
        additions_at_increment += 1;
        if additions_at_increment == 2 {
            increment = increment.saturating_mul(2);
            additions_at_increment = 0;
        }
    }
    if values.last().copied() != Some(maximum) {
        values.push(maximum);
    }
    values
}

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
    #[serde(default)]
    pub curseforge_api_key: Option<String>,
    #[serde(default)]
    pub curseforge_download_directory: Option<PathBuf>,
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
            curseforge_api_key: None,
            curseforge_download_directory: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PackLaunchSettings {
    pub use_launcher_memory: bool,
    pub use_launcher_java: bool,
    pub use_launcher_arguments: bool,
    pub memory_mb: u32,
    pub java_path: Option<PathBuf>,
    pub minecraft_arguments: String,
    pub tl_skin_cape: bool,
}

impl Default for PackLaunchSettings {
    fn default() -> Self {
        Self {
            use_launcher_memory: true,
            use_launcher_java: true,
            use_launcher_arguments: true,
            memory_mb: DEFAULT_MEMORY_MB,
            java_path: None,
            minecraft_arguments: String::new(),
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
    minecraft_arguments: Option<String>,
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
    #[serde(default)]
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
    natives: Option<HashMap<String, String>>,
    downloads: Option<Value>,
}

impl Library {
    fn has_only_native_classifier(&self) -> bool {
        self.natives
            .as_ref()
            .is_some_and(|natives| natives.contains_key("windows"))
            && self
                .downloads
                .as_ref()
                .and_then(|downloads| downloads.get("artifact"))
                .is_none()
    }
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

fn tlauncher_has_neoforge_client_artifacts(version_dir: &Path) -> bool {
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let Ok(bytes) = std::fs::read(additional_path) else {
        return false;
    };
    let Ok(additional) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    additional
        .get("additionalFiles")
        .and_then(Value::as_array)
        .is_some_and(|files| {
            files.iter().any(|entry| {
                entry
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| {
                        let relative = Path::new(path);
                        is_neoforge_client_patch(relative)
                            || is_neoforge_patched_minecraft(relative)
                            || is_neoforge_universal(relative)
                    })
            })
        })
}

fn tlauncher_has_forge_client_artifacts(version_dir: &Path) -> bool {
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let Ok(bytes) = std::fs::read(additional_path) else {
        return false;
    };
    let Ok(additional) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    additional
        .get("additionalFiles")
        .and_then(Value::as_array)
        .is_some_and(|files| {
            files.iter().any(|entry| {
                entry
                    .get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| is_forge_client_patch(Path::new(path)))
            })
        })
}

fn tlauncher_has_transformed_client(version_dir: &Path) -> bool {
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let Ok(bytes) = std::fs::read(additional_path) else {
        return false;
    };
    let Ok(additional) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    additional
        .get("additionalFiles")
        .and_then(Value::as_array)
        .is_some_and(|files| {
            files.iter().any(|entry| {
                let Some(path) = entry.get("path").and_then(Value::as_str) else {
                    return false;
                };
                let relative = Path::new(path);
                is_minecraft_client_srg(relative)
                    || is_neoforge_patched_minecraft(relative)
                    || is_forge_client_patch(relative)
            })
        })
}

fn is_neoforge_client_extra(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("client-") && name.ends_with("-extra.jar"))
        && path
            .to_string_lossy()
            .replace('\\', "/")
            .contains("/net/minecraft/client/")
}

#[cfg(test)]
fn is_jar_signature_file(name: &str) -> bool {
    let normalized = name.replace('\\', "/");
    let upper = normalized.to_ascii_uppercase();
    if !upper.starts_with("META-INF/") {
        return false;
    }
    let file_name = upper.rsplit('/').next().unwrap_or_default();
    file_name.starts_with("SIG-")
        || [".SF", ".RSA", ".DSA", ".EC"]
            .iter()
            .any(|extension| file_name.ends_with(extension))
}

#[cfg(test)]
fn neoforge_manifest_dists(manifest: &str) -> Option<&str> {
    manifest.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("Minecraft-Dists")
            .then_some(value.trim())
    })
}

#[cfg(test)]
fn manifest_has_neoforge_client_dist(manifest: &str) -> bool {
    neoforge_manifest_dists(manifest).is_some_and(|dists| {
        dists
            .split_whitespace()
            .any(|dist| dist.eq_ignore_ascii_case("client"))
    })
}

#[cfg(test)]
fn neoforge_client_extra_manifest(manifest: Option<&str>) -> Result<String, String> {
    let Some(manifest) = manifest else {
        return Ok("Manifest-Version: 1.0\r\nMinecraft-Dists: client\r\n\r\n".to_owned());
    };
    if neoforge_manifest_dists(manifest).is_some() {
        return Err(t("launch.error.neoforge_extra_wrong_dist").to_owned());
    }

    let normalized = manifest.replace("\r\n", "\n");
    let (main_section, remaining_sections) = normalized
        .split_once("\n\n")
        .unwrap_or((normalized.trim_end_matches('\n'), ""));
    Ok(format!(
        "{}\r\nMinecraft-Dists: client\r\n\r\n{}",
        main_section.replace('\n', "\r\n"),
        remaining_sections.replace('\n', "\r\n")
    ))
}

#[cfg(test)]
fn patch_neoforge_client_extra(source: &Path, version_dir: &Path) -> Result<PathBuf, String> {
    let file = std::fs::File::open(source)
        .map_err(|error| tf!("launch.error.read_neoforge_client_extra", error = error))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| tf!("launch.error.read_neoforge_client_extra", error = error))?;
    let manifest = match archive.by_name("META-INF/MANIFEST.MF") {
        Ok(mut entry) => {
            let mut manifest = String::new();
            entry
                .read_to_string(&mut manifest)
                .map_err(|error| tf!("launch.error.read_neoforge_client_extra", error = error))?;
            Some(manifest)
        }
        Err(zip::result::ZipError::FileNotFound) => None,
        Err(error) => {
            return Err(tf!(
                "launch.error.read_neoforge_client_extra",
                error = error
            ));
        }
    };
    if let Some(manifest) = manifest.as_deref() {
        if neoforge_manifest_dists(manifest).is_some() {
            return if manifest_has_neoforge_client_dist(manifest) {
                Ok(source.to_owned())
            } else {
                Err(t("launch.error.neoforge_extra_wrong_dist").to_owned())
            };
        }
    }
    let has_classes = (0..archive.len()).any(|index| {
        archive
            .by_index(index)
            .is_ok_and(|entry| entry.name().ends_with(".class"))
    });
    if has_classes {
        return Err(t("launch.error.neoforge_extra_has_classes").to_owned());
    }
    let manifest = neoforge_client_extra_manifest(manifest.as_deref())?;

    let source_bytes = std::fs::read(source)
        .map_err(|error| tf!("launch.error.read_neoforge_client_extra", error = error))?;
    let source_hash = Sha1::digest(&source_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    drop(source_bytes);
    let patch_dir = version_dir.join(".prplauncher");
    std::fs::create_dir_all(&patch_dir)
        .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
    let destination = patch_dir.join(format!("client-extra-{source_hash}.prplauncher.jar"));
    if destination.exists() {
        if destination.is_file() {
            if let Ok(file) = std::fs::File::open(&destination) {
                if let Ok(mut archive) = zip::ZipArchive::new(file) {
                    if let Ok(mut entry) = archive.by_name("META-INF/MANIFEST.MF") {
                        let mut manifest = String::new();
                        if entry.read_to_string(&mut manifest).is_ok()
                            && manifest_has_neoforge_client_dist(&manifest)
                        {
                            return Ok(destination);
                        }
                    }
                }
            }
        }
        return Err(t("launch.error.neoforge_extra_cache_invalid").to_owned());
    }
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = patch_dir.join(format!("client-extra-{suffix}.tmp"));
    let result = (|| {
        let output = std::fs::File::create(&temporary)
            .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
        let mut writer = zip::ZipWriter::new(output);
        let options = zip::write::SimpleFileOptions::default();
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|error| tf!("launch.error.read_neoforge_client_extra", error = error))?;
            let name = entry.name().to_owned();
            if name.eq_ignore_ascii_case("META-INF/MANIFEST.MF") || is_jar_signature_file(&name) {
                continue;
            }
            if entry.is_dir() {
                writer.add_directory(name, options).map_err(|error| {
                    tf!("launch.error.write_neoforge_client_extra", error = error)
                })?;
            } else {
                writer.start_file(name, options).map_err(|error| {
                    tf!("launch.error.write_neoforge_client_extra", error = error)
                })?;
                std::io::copy(&mut entry, &mut writer).map_err(|error| {
                    tf!("launch.error.write_neoforge_client_extra", error = error)
                })?;
            }
        }
        writer
            .start_file("META-INF/MANIFEST.MF", options)
            .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
        writer
            .write_all(manifest.as_bytes())
            .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
        writer
            .finish()
            .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    std::fs::rename(&temporary, &destination)
        .map_err(|error| tf!("launch.error.write_neoforge_client_extra", error = error))?;
    Ok(destination)
}

fn normalized_library_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn is_minecraft_client_srg(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/minecraft/client/")
        && normalized
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("client-") && name.ends_with("-srg.jar"))
}

fn is_minecraft_client_slim(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/minecraft/client/")
        && normalized
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("client-") && name.ends_with("-slim.jar"))
}

fn is_forge_client_patch(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/minecraftforge/forge/")
        && normalized
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("forge-") && name.ends_with("-client.jar"))
}

fn is_neoforge_client_patch(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/neoforged/neoforge/")
        && normalized
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("neoforge-") && name.ends_with("-client.jar"))
}

fn is_neoforge_universal(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/neoforged/neoforge/")
        && normalized
            .rsplit('/')
            .next()
            .is_some_and(|name| name.starts_with("neoforge-") && name.ends_with("-universal.jar"))
}

fn is_neoforge_patched_minecraft(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/neoforged/minecraft-client-patched/")
        && normalized.rsplit('/').next().is_some_and(|name| {
            name.starts_with("minecraft-client-patched-") && name.ends_with(".jar")
        })
}

fn is_neoforge_installer_artifact(path: &Path) -> bool {
    let normalized = normalized_library_path(path);
    normalized.starts_with("libraries/net/neoforged/installertools/")
        || normalized.starts_with("libraries/net/neoforged/javadoctor/")
        || normalized.starts_with("libraries/net/neoforged/AutoRenamingTool/")
        || normalized.starts_with("libraries/net/neoforged/srgutils/")
}

fn is_neoforge_game_artifact(path: &Path) -> bool {
    is_minecraft_client_srg(path)
        || is_minecraft_client_slim(path)
        || is_neoforge_client_extra(path)
        || is_neoforge_client_patch(path)
        || is_neoforge_universal(path)
        || is_neoforge_patched_minecraft(path)
}

fn additional_jar_paths(version_dir: &Path, minecraft_dir: &Path) -> Result<Vec<PathBuf>, String> {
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

fn tlauncher_additional_classpath(
    minecraft_dir: &Path,
    version_dir: &Path,
    neoforge_runtime: bool,
) -> Result<Vec<PathBuf>, String> {
    let additional = additional_jar_paths(version_dir, minecraft_dir)?;
    let has_transformed_client = tlauncher_has_transformed_client(version_dir);
    let has_forge_client = tlauncher_has_forge_client_artifacts(version_dir);
    let mut result = Vec::new();
    for path in additional {
        let relative = path.strip_prefix(minecraft_dir).unwrap_or(&path);
        if neoforge_runtime
            && (is_neoforge_game_artifact(relative) || is_neoforge_installer_artifact(relative))
        {
            // NeoForge's GameLocator loads these files directly from libraries/. Putting them on
            // the bootstrap classpath either duplicates the Minecraft module or triggers dev-mode
            // distribution cleaning for an installed production profile.
            continue;
        }
        if has_forge_client && is_minecraft_client_srg(relative) {
            // Forge's `*-client.jar` already contains the transformed game classes.
            // Keep the Forge client artifact and avoid loading the duplicate SRG client jar.
            continue;
        }
        if has_transformed_client && is_minecraft_client_slim(relative) {
            continue;
        }
        if !result.contains(&path) {
            result.push(path);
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

fn read_class_u16(bytes: &[u8], offset: &mut usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let value = u16::from_be_bytes(bytes.get(*offset..end)?.try_into().ok()?);
    *offset = end;
    Some(value)
}

fn module_name_from_descriptor(bytes: &[u8]) -> Option<String> {
    if bytes.get(..4)? != [0xca, 0xfe, 0xba, 0xbe] {
        return None;
    }
    let mut offset = 8;
    let constant_pool_count = read_class_u16(bytes, &mut offset)?;
    let mut utf8 = HashMap::<u16, String>::new();
    let mut module_name_indices = Vec::new();
    let mut index = 1;
    while index < constant_pool_count {
        let tag = *bytes.get(offset)?;
        offset += 1;
        match tag {
            1 => {
                let length = usize::from(read_class_u16(bytes, &mut offset)?);
                let end = offset.checked_add(length)?;
                let text = std::str::from_utf8(bytes.get(offset..end)?)
                    .ok()?
                    .to_owned();
                utf8.insert(index, text);
                offset = end;
            }
            3 | 4 => offset = offset.checked_add(4)?,
            5 | 6 => {
                offset = offset.checked_add(8)?;
                index += 1;
            }
            7 | 8 | 16 | 20 => {
                read_class_u16(bytes, &mut offset)?;
            }
            19 => module_name_indices.push(read_class_u16(bytes, &mut offset)?),
            9 | 10 | 11 | 12 | 17 | 18 => offset = offset.checked_add(4)?,
            15 => offset = offset.checked_add(3)?,
            _ => return None,
        }
        if offset > bytes.len() {
            return None;
        }
        index += 1;
    }
    module_name_indices
        .into_iter()
        .find_map(|name_index| utf8.remove(&name_index))
}

fn automatic_module_name_from_manifest(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut current = String::new();
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        if let Some(continuation) = line.strip_prefix(' ') {
            current.push_str(continuation);
            continue;
        }
        if let Some((key, value)) = current.split_once(':') {
            if key.eq_ignore_ascii_case("Automatic-Module-Name") {
                return Some(value.trim().to_owned());
            }
        }
        current.clear();
        current.push_str(line);
    }
    current.split_once(':').and_then(|(key, value)| {
        key.eq_ignore_ascii_case("Automatic-Module-Name")
            .then(|| value.trim().to_owned())
    })
}

fn derived_automatic_module_name(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_str()?.strip_suffix(".jar")?;
    let stem = file_name
        .char_indices()
        .find_map(|(index, character)| {
            (character == '-')
                .then(|| file_name.get(index + 1..))
                .flatten()
                .filter(|suffix| suffix.chars().next().is_some_and(|c| c.is_ascii_digit()))
                .map(|_| &file_name[..index])
        })
        .unwrap_or(file_name);
    let mut normalized = String::new();
    for character in stem.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            normalized.push(character);
        } else if !normalized.ends_with('.') {
            normalized.push('.');
        }
    }
    let normalized = normalized.trim_matches('.');
    (!normalized.is_empty()).then(|| normalized.to_owned())
}

fn module_name_from_jar(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    for descriptor_path in ["module-info.class", "META-INF/versions/9/module-info.class"] {
        if let Ok(mut entry) = archive.by_name(descriptor_path) {
            let mut bytes = Vec::new();
            if entry.read_to_end(&mut bytes).is_ok() {
                if let Some(name) = module_name_from_descriptor(&bytes) {
                    return Some(name);
                }
            }
        }
    }
    if let Ok(mut entry) = archive.by_name("META-INF/MANIFEST.MF") {
        let mut bytes = Vec::new();
        if entry.read_to_end(&mut bytes).is_ok() {
            if let Some(name) = automatic_module_name_from_manifest(&bytes) {
                return Some(name);
            }
        }
    }
    derived_automatic_module_name(path)
}

fn maven_artifact_key(path: &Path) -> Option<String> {
    let components = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let library_root = components
        .iter()
        .rposition(|component| component == "libraries")?;
    let maven = components.get(library_root + 1..)?;
    if maven.len() < 4 {
        return None;
    }
    let artifact_index = maven.len() - 3;
    let group = maven[..artifact_index].join(".");
    Some(format!("{group}:{}", maven[artifact_index]))
}

pub(super) fn filter_classpath_by_module_path(
    classpath: Vec<PathBuf>,
    module_path: &[PathBuf],
) -> Vec<PathBuf> {
    if module_path.is_empty() {
        return classpath;
    }
    let mut module_names = HashMap::<String, PathBuf>::new();
    let mut module_artifacts = HashMap::<String, PathBuf>::new();
    for path in module_path {
        if let Some(name) = module_name_from_jar(path) {
            module_names.entry(name).or_insert_with(|| path.clone());
        }
        if let Some(artifact) = maven_artifact_key(path) {
            module_artifacts
                .entry(artifact)
                .or_insert_with(|| path.clone());
        }
    }

    classpath
        .into_iter()
        .filter(|path| {
            let module_provider = module_name_from_jar(path)
                .and_then(|name| module_names.get(&name).map(|provider| (name, provider)))
                .filter(|(_, provider)| provider.as_path() != path.as_path());
            let artifact_provider = maven_artifact_key(path)
                .and_then(|artifact| {
                    module_artifacts
                        .get(&artifact)
                        .map(|provider| (artifact, provider))
                })
                .filter(|(_, provider)| provider.as_path() != path.as_path());
            let Some((reason, provider)) = module_provider
                .map(|(name, provider)| (format!("module {name}"), provider))
                .or(artifact_provider)
            else {
                return true;
            };
            eprintln!(
                "Skipping classpath JAR {}: {reason} is already supplied by module path JAR {}",
                path.display(),
                provider.display()
            );
            false
        })
        .collect()
}

fn minecraft_package_conflicts(classpath: &[PathBuf]) -> Vec<String> {
    let mut providers = HashMap::<String, HashSet<String>>::new();
    for path in classpath {
        let Ok(file) = std::fs::File::open(path) else {
            continue;
        };
        let Ok(mut archive) = zip::ZipArchive::new(file) else {
            continue;
        };
        let mut packages = HashSet::new();
        for index in 0..archive.len() {
            let Ok(entry) = archive.by_index(index) else {
                continue;
            };
            let name = entry.name();
            if !name.starts_with("net/minecraft/") || !name.ends_with(".class") {
                continue;
            }
            if let Some((package, _)) = name.rsplit_once('/') {
                packages.insert(package.replace('/', "."));
            }
        }
        let provider = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        for package in packages {
            providers
                .entry(package)
                .or_default()
                .insert(provider.clone());
        }
    }

    let mut conflicts = providers
        .into_iter()
        .filter_map(|(package, mut files)| {
            if files.len() < 2 {
                return None;
            }
            let mut files = files.drain().collect::<Vec<_>>();
            files.sort();
            Some(format!("{package}: {}", files.join(", ")))
        })
        .collect::<Vec<_>>();
    conflicts.sort();
    conflicts
}

fn build_profile_classpath(
    minecraft_dir: &Path,
    version_dir: &Path,
    version: &Version,
    patch_neoforge_extra: bool,
) -> Result<Vec<PathBuf>, String> {
    let include_vanilla_client = !tlauncher_has_transformed_client(version_dir);
    let mut classpath =
        build_classpath(minecraft_dir, version_dir, version, include_vanilla_client)?;
    classpath.extend(tlauncher_additional_classpath(
        minecraft_dir,
        version_dir,
        patch_neoforge_extra,
    )?);
    let mut seen = HashSet::new();
    classpath.retain(|path| seen.insert(path.clone()));
    Ok(classpath)
}

pub(crate) fn is_unsupported_windows_native_classifier(name: &str) -> bool {
    let Some(classifier) = name.split(':').nth(3) else {
        return false;
    };
    classifier.contains("natives-windows")
        && (classifier.contains("arm64")
            || classifier.contains("aarch64")
            || classifier.ends_with("-x86"))
}

fn build_classpath(
    minecraft_dir: &Path,
    version_dir: &Path,
    version: &Version,
    include_vanilla_client: bool,
) -> Result<Vec<PathBuf>, String> {
    let has_tlauncher_skin_cape = version.libraries.iter().any(|library| {
        library.name.starts_with("org.tlauncher:tl_skin_cape_")
            || library.name.starts_with("org.tlauncher:tlskincape_")
    });
    let mut skin_cape_compatibility_libraries = Vec::new();
    let mut classpath = Vec::new();
    for library in &version.libraries {
        if is_unsupported_windows_native_classifier(&library.name)
            || !rules_allow(library.rules.as_deref(), &HashMap::new())?
        {
            continue;
        }
        // Keep OS-specific native classifier jars on the classpath. Recent
        // Minecraft versions (26.x) publish these as separate libraries without
        // a `natives` map; LWJGL extracts its DLLs from the classpath jars.
        let jar = minecraft_dir.join(maven_jar_path(&library.name)?);
        if !jar.is_file() {
            if library.has_only_native_classifier() {
                continue;
            }
            return Err(tf!("launch.error.library_missing", path = jar.display()));
        }
        if has_tlauncher_skin_cape
            && library
                .name
                .starts_with("net.sf.jopt-simple:jopt-simple:5.")
        {
            skin_cape_compatibility_libraries.push(jar);
        } else {
            classpath.push(jar);
        }
    }
    skin_cape_compatibility_libraries.append(&mut classpath);
    let mut classpath = skin_cape_compatibility_libraries;
    let game_jar = version_dir.join(format!("{}.jar", version.id));
    if !game_jar.is_file() {
        return Err(tf!(
            "launch.error.game_jar_missing",
            path = game_jar.display()
        ));
    }
    if include_vanilla_client {
        classpath.push(game_jar);
    }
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
            *argument = argument.replace(*placeholder, value);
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

fn argument_groups(tokens: &[String]) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let mut group = vec![tokens[index].clone()];
        if tokens[index].starts_with("--")
            && tokens
                .get(index + 1)
                .is_some_and(|next| !next.starts_with("--"))
        {
            group.push(tokens[index + 1].clone());
            index += 1;
        }
        groups.push(group);
        index += 1;
    }
    groups
}

pub(crate) fn legacy_argument_additions(base: &[String], loader: &[String]) -> Vec<String> {
    let base_groups = argument_groups(base);
    let loader_groups = argument_groups(loader);
    let mut lcs = vec![vec![0usize; loader_groups.len() + 1]; base_groups.len() + 1];
    for base_index in (0..base_groups.len()).rev() {
        for loader_index in (0..loader_groups.len()).rev() {
            lcs[base_index][loader_index] =
                if base_groups[base_index] == loader_groups[loader_index] {
                    lcs[base_index + 1][loader_index + 1] + 1
                } else {
                    lcs[base_index + 1][loader_index].max(lcs[base_index][loader_index + 1])
                };
        }
    }

    let mut additions = Vec::new();
    let (mut base_index, mut loader_index) = (0, 0);
    while loader_index < loader_groups.len() {
        if base_index < base_groups.len() && base_groups[base_index] == loader_groups[loader_index]
        {
            base_index += 1;
            loader_index += 1;
        } else if base_index < base_groups.len()
            && lcs[base_index + 1][loader_index] > lcs[base_index][loader_index + 1]
        {
            base_index += 1;
        } else {
            additions.extend(loader_groups[loader_index].iter().cloned());
            loader_index += 1;
        }
    }
    additions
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
    use std::fs::File;

    #[test]
    fn memory_presets_follow_the_requested_progression_and_end_at_the_cap() {
        assert_eq!(
            memory_presets(16_384),
            vec![512, 1024, 2048, 4096, 6144, 8192, 12_288, 16_384]
        );
        assert_eq!(
            memory_presets(32_768),
            vec![512, 1024, 2048, 4096, 6144, 8192, 12_288, 16_384, 24_576, 32_768]
        );
        let presets = memory_presets(14_336);
        assert_eq!(presets.last(), Some(&14_336));
        assert!(presets
            .iter()
            .all(|value| value % 2 == 0 && *value <= 14_336));
    }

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

    fn write_test_archive(path: &Path, entries: &[(&str, &[u8])]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for (name, bytes) in entries {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn java_paths_strip_windows_extended_dos_prefix() {
        assert_eq!(
            path_without_windows_extended_prefix(Path::new(r"\\?\C:\Games\.minecraft")),
            PathBuf::from(r"C:\Games\.minecraft")
        );
    }

    #[test]
    fn windows_x64_native_filter_excludes_x86_and_arm_archives() {
        assert!(is_unsupported_windows_native_classifier(
            "org.lwjgl:lwjgl:3.4.1:natives-windows-x86"
        ));
        assert!(is_unsupported_windows_native_classifier(
            "org.lwjgl:lwjgl:3.4.1:natives-windows-arm64"
        ));
        assert!(is_unsupported_windows_native_classifier(
            "org.lwjgl:lwjgl:3.4.1:natives-windows-aarch64"
        ));
        assert!(!is_unsupported_windows_native_classifier(
            "org.lwjgl:lwjgl:3.4.1:natives-windows"
        ));
        assert!(!is_unsupported_windows_native_classifier(
            "org.lwjgl:lwjgl:3.4.1"
        ));
    }

    #[test]
    fn java_paths_convert_windows_extended_unc_prefix() {
        assert_eq!(
            path_without_windows_extended_prefix(Path::new(r"\\?\UNC\server\share\minecraft")),
            PathBuf::from(r"\\server\share\minecraft")
        );
    }

    #[test]
    fn profile_game_directory_distinguishes_versions_from_modpacks() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("OptiFine 26.1.2");
        let modpack_dir = directory.join("versions").join("modpack4.1");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::create_dir_all(&modpack_dir).unwrap();
        std::fs::write(
            version_dir.join("TLauncherAdditional.json"),
            br#"{"source":"local_version_repo","jar":"26.1.2","skinVersion":false}"#,
        )
        .unwrap();
        std::fs::write(
            modpack_dir.join("TLauncherAdditional.json"),
            br#"{"jar":"26.4.1","modpack":{"name":"modpack4.1","version":{"minecraftVersionTypes":[{"id":2,"name":"fabric"}]}}}"#,
        )
        .unwrap();

        assert_eq!(
            profile_kind(&directory, "OptiFine 26.1.2"),
            ProfileKind::Version
        );
        assert_eq!(profile_kind(&directory, "modpack4.1"), ProfileKind::Modpack);
        assert!(is_external_tlauncher_profile(&directory, "OptiFine 26.1.2"));
        assert!(!is_external_tlauncher_profile(&directory, "modpack4.1"));
        assert_eq!(
            profile_game_directory(&directory, "OptiFine 26.1.2"),
            directory
        );
        assert_eq!(
            profile_game_directory(&directory, "modpack4.1"),
            modpack_dir
        );
        apply_game_language(&profile_game_directory(&directory, "OptiFine 26.1.2"), "ru").unwrap();
        apply_game_language(&profile_game_directory(&directory, "modpack4.1"), "en").unwrap();
        assert_eq!(
            std::fs::read_to_string(directory.join("options.txt")).unwrap(),
            "lang:ru_ru\n"
        );
        assert!(!version_dir.join("options.txt").exists());
        assert_eq!(
            std::fs::read_to_string(modpack_dir.join("options.txt")).unwrap(),
            "lang:en_us\n"
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn discovers_a_copied_profile_folder_with_original_metadata_and_client_names() {
        let directory = temp_directory();
        let profile_dir = directory.join("versions").join("test - copy");
        std::fs::create_dir_all(profile_dir.join("mods")).unwrap();
        std::fs::write(
            profile_dir.join("test.json"),
            r#"{"id":"test","type":"modified","mainClass":"net.minecraft.client.main.Main"}"#,
        )
        .unwrap();
        std::fs::write(profile_dir.join("test.jar"), b"client jar").unwrap();
        std::fs::write(profile_dir.join("mods/example.jar"), b"mod").unwrap();

        let packs = discover_modpacks(&directory);
        assert_eq!(
            packs
                .iter()
                .map(|pack| pack.id.as_str())
                .collect::<Vec<_>>(),
            vec!["test - copy"]
        );
        assert_eq!(
            profile_kind(&directory, "test - copy"),
            ProfileKind::Modpack
        );
        assert_eq!(
            profile_version_files(&directory, "test - copy").unwrap().id,
            "test"
        );
        assert_eq!(
            profile_game_directory(&directory, "test - copy"),
            profile_dir
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn copy_modpack_creates_an_independent_renamed_profile() {
        let directory = temp_directory();
        let source = directory.join("versions").join("test - copy");
        std::fs::create_dir_all(source.join("mods")).unwrap();
        std::fs::write(
            source.join("test.json"),
            r#"{"id":"test","type":"modified","mainClass":"net.minecraft.client.main.Main","jar":"test","libraries":[]}"#,
        )
        .unwrap();
        std::fs::write(source.join("test.jar"), b"client jar").unwrap();
        std::fs::write(source.join("mods/example.jar"), b"mod").unwrap();
        std::fs::write(
            source.join("TLauncherAdditional.json"),
            r#"{"modpack":{"name":"test"}}"#,
        )
        .unwrap();

        copy_modpack(&directory, "test - copy", "test - copy 2").unwrap();

        let destination = directory.join("versions").join("test - copy 2");
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(destination.join("test - copy 2.json")).unwrap())
                .unwrap();
        let additional: serde_json::Value = serde_json::from_slice(
            &std::fs::read(destination.join("TLauncherAdditional.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata["id"], "test - copy 2");
        assert_eq!(metadata["jar"], "test - copy 2");
        assert_eq!(additional["modpack"]["name"], "test - copy 2");
        assert_eq!(
            std::fs::read(destination.join("test - copy 2.jar")).unwrap(),
            b"client jar"
        );
        assert_eq!(
            std::fs::read(destination.join("mods/example.jar")).unwrap(),
            b"mod"
        );
        assert!(source.join("test.json").is_file());
        assert!(source.join("test.jar").is_file());

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn modpack_metadata_keeps_renamed_profiles_isolated() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("renamed-profile");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("TLauncherAdditional.json"),
            br#"{"modpack":{"name":"old-profile"}}"#,
        )
        .unwrap();

        assert_eq!(
            profile_kind(&directory, "renamed-profile"),
            ProfileKind::Modpack
        );
        assert_eq!(
            profile_game_directory(&directory, "renamed-profile"),
            version_dir
        );
        assert!(is_external_tlauncher_profile(&directory, "renamed-profile"));

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn default_settings_do_not_preselect_a_fake_modpack() {
        assert!(LauncherSettings::default().selected_modpack.is_empty());
    }

    #[test]
    fn manual_curseforge_download_directory_is_persistent_and_optional() {
        let settings = LauncherSettings {
            curseforge_download_directory: Some(PathBuf::from(r"C:\Users\Alex\Downloads")),
            ..LauncherSettings::default()
        };
        let bytes = serde_json::to_vec(&settings).unwrap();
        let loaded: LauncherSettings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            loaded.curseforge_download_directory,
            settings.curseforge_download_directory
        );

        let legacy: LauncherSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(legacy.curseforge_download_directory, None);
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
            ..PackLaunchSettings::default()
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

        let classpath = tlauncher_additional_classpath(&directory, &version_dir, false).unwrap();

        assert_eq!(classpath, vec![library]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn neoforge_classpath_leaves_minecraft_artifacts_for_the_game_locator() {
        let minecraft_dir = temp_directory();
        let version_dir = minecraft_dir.join("versions").join("neoforge-test");
        let runtime_relative = PathBuf::from("libraries/net/neoforged/bus/7.2.0/bus-7.2.0.jar");
        let artifacts = [
            "libraries/net/minecraft/client/1.20.4-20240627.114801/client-1.20.4-20240627.114801-srg.jar",
            "libraries/net/minecraft/client/1.20.4-20240627.114801/client-1.20.4-20240627.114801-slim.jar",
            "libraries/net/minecraft/client/1.20.4-20240627.114801/client-1.20.4-20240627.114801-extra.jar",
            "libraries/net/neoforged/neoforge/20.4.253/neoforge-20.4.253-client.jar",
            "libraries/net/neoforged/neoforge/20.4.253/neoforge-20.4.253-universal.jar",
            "libraries/net/neoforged/minecraft-client-patched/21.11.48/minecraft-client-patched-21.11.48.jar",
            "libraries/net/neoforged/installertools/installertools/2.1.2/installertools-2.1.2.jar",
            "libraries/net/neoforged/javadoctor/spec/2.0.0/spec-2.0.0.jar"
        ];
        let mut additional_files = Vec::new();
        for path in artifacts {
            let relative = PathBuf::from(path);
            let absolute = minecraft_dir.join(&relative);
            std::fs::create_dir_all(absolute.parent().unwrap()).unwrap();
            std::fs::write(&absolute, b"artifact").unwrap();
            additional_files.push(json!({"path":relative.to_string_lossy()}));
        }
        let runtime_library = minecraft_dir.join(&runtime_relative);
        std::fs::create_dir_all(runtime_library.parent().unwrap()).unwrap();
        std::fs::write(&runtime_library, b"runtime library").unwrap();
        additional_files.push(json!({"path":runtime_relative.to_string_lossy()}));
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":additional_files}),
        )
        .unwrap();

        let classpath = tlauncher_additional_classpath(&minecraft_dir, &version_dir, true).unwrap();

        assert_eq!(classpath, vec![runtime_library]);
        assert!(tlauncher_has_neoforge_client_artifacts(&version_dir));
        assert!(tlauncher_has_transformed_client(&version_dir));
        assert!(minecraft_package_conflicts(&classpath).is_empty());
        std::fs::remove_dir_all(minecraft_dir).unwrap();
    }

    #[test]
    fn modern_neoforge_patched_client_is_not_a_classpath_module_or_vanilla_client_fallback() {
        let minecraft_dir = temp_directory();
        let version_dir = minecraft_dir.join("versions").join("neoforge-modern");
        let patched_relative = PathBuf::from(
            "libraries/net/neoforged/minecraft-client-patched/21.11.48/minecraft-client-patched-21.11.48.jar",
        );
        let patched = minecraft_dir.join(&patched_relative);
        std::fs::create_dir_all(patched.parent().unwrap()).unwrap();
        std::fs::write(&patched, b"official patched client").unwrap();
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("neoforge-modern.jar"), b"vanilla client").unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[{"path":patched_relative.to_string_lossy()}]}),
        )
        .unwrap();
        let version = Version {
            id: "neoforge-modern".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "net.neoforged.fml.startup.Client".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            minecraft_arguments: None,
            libraries: Vec::new(),
        };

        let classpath =
            build_profile_classpath(&minecraft_dir, &version_dir, &version, true).unwrap();

        assert!(tlauncher_has_transformed_client(&version_dir));
        assert!(tlauncher_has_neoforge_client_artifacts(&version_dir));
        assert!(!classpath.contains(&patched));
        assert!(!classpath.contains(&version_dir.join("neoforge-modern.jar")));
        std::fs::remove_dir_all(minecraft_dir).unwrap();
    }

    #[test]
    fn forge_additional_classpath_keeps_forge_client_and_tools_but_omits_duplicate_srg_client() {
        let minecraft_dir = temp_directory();
        let version_dir = minecraft_dir.join("versions").join("forge-test");
        let client =
            minecraft_dir.join("libraries/net/minecraft/client/1.20.1/client-1.20.1-srg.jar");
        let forge_client = minecraft_dir.join(
            "libraries/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-client.jar",
        );
        let install_tool = minecraft_dir
            .join("libraries/net/minecraftforge/installertools/1.0/installertools-1.0.jar");
        for path in [&client, &forge_client, &install_tool] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"archive").unwrap();
        }
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":"libraries/net/minecraft/client/1.20.1/client-1.20.1-srg.jar"},
                {"path":"libraries/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-client.jar"},
                {"path":"libraries/net/minecraftforge/installertools/1.0/installertools-1.0.jar"}
            ]}),
        )
        .unwrap();

        let classpath =
            tlauncher_additional_classpath(&minecraft_dir, &version_dir, false).unwrap();

        assert_eq!(classpath, vec![forge_client, install_tool]);
        assert!(!classpath.contains(&client));
        std::fs::remove_dir_all(minecraft_dir).unwrap();
    }

    #[test]
    fn classpath_jars_already_supplied_by_module_path_are_removed_by_module_name() {
        let root = temp_directory();
        let module_asm = root.join("libraries/org/ow2/asm/asm/9.8/asm-9.8.jar");
        let classpath_asm = root.join("libraries/org/ow2/asm/asm/9.6/asm-9.6.jar");
        let unrelated = root.join("libraries/org/example/runtime/1.0/runtime-1.0.jar");
        let fabric_loader =
            root.join("libraries/net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar");
        for (path, module_name) in [
            (&module_asm, "org.objectweb.asm"),
            (&classpath_asm, "org.objectweb.asm"),
            (&unrelated, "org.example.runtime"),
            (&fabric_loader, "net.fabricmc.loader"),
        ] {
            write_test_archive(
                path,
                &[
                    (
                        "META-INF/MANIFEST.MF",
                        format!(
                            "Manifest-Version: 1.0\r\nAutomatic-Module-Name: {module_name}\r\n\r\n"
                        )
                        .as_bytes(),
                    ),
                    ("example/Library.class", b"class bytes"),
                ],
            );
        }

        let module_path = vec![module_asm.clone()];
        let filtered = filter_classpath_by_module_path(
            vec![
                classpath_asm.clone(),
                module_asm.clone(),
                unrelated.clone(),
                fabric_loader.clone(),
            ],
            &module_path,
        );

        assert_eq!(
            filtered,
            vec![module_path[0].clone(), unrelated, fabric_loader]
        );
        assert!(classpath_asm.is_file());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn module_name_is_read_from_a_modular_jar_descriptor() {
        let name = b"org.example.module";
        let mut class_file = vec![
            0xca, 0xfe, 0xba, 0xbe, // magic
            0, 0, // minor version
            0, 53, // major version
            0, 3, // constant pool count
            1, // CONSTANT_Utf8
        ];
        class_file.extend_from_slice(&(name.len() as u16).to_be_bytes());
        class_file.extend_from_slice(name);
        class_file.extend_from_slice(&[19, 0, 1]); // CONSTANT_Module -> UTF8 #1

        assert_eq!(
            module_name_from_descriptor(&class_file).as_deref(),
            Some("org.example.module")
        );
    }

    #[test]
    fn windows_paths_with_forward_and_backward_separators_compare_equal() {
        assert_eq!(
            Path::new(r"C:\game\libraries\asm.jar"),
            Path::new("C:/game/libraries/asm.jar")
        );
    }

    #[test]
    fn module_path_parser_supports_short_long_and_upgrade_options() {
        let module_path = PathBuf::from(r"C:\game\libraries\asm.jar");
        let upgrade_path = PathBuf::from(r"C:\game\libraries\upgrade.jar");
        let long_path = PathBuf::from(r"C:\game\libraries\long-path.jar");
        let java_args = vec![
            "-p".to_owned(),
            module_path.to_string_lossy().into_owned(),
            format!("--module-path={}", long_path.display()),
            format!("--upgrade-module-path={}", upgrade_path.display()),
        ];

        assert_eq!(
            launch::module_path_entries(&java_args),
            vec![module_path, long_path, upgrade_path]
        );
    }

    #[test]
    fn minecraft_module_conflict_diagnostic_lists_package_and_jar_providers_only() {
        let directory = temp_directory();
        let first = directory.join("client-srg.jar");
        let second = directory.join("neoforge-client.jar");
        write_test_archive(
            &first,
            &[("net/minecraft/recipebook/Book.class", b"client")],
        );
        write_test_archive(
            &second,
            &[("net/minecraft/recipebook/Book.class", b"patch")],
        );

        let conflicts = minecraft_package_conflicts(&[first, second]);

        assert_eq!(
            conflicts,
            vec!["net.minecraft.recipebook: client-srg.jar, neoforge-client.jar"]
        );
        assert!(!conflicts.join(" ").contains("access_token"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn integrated_optifine_profiles_use_the_launchwrapper_entrypoint() {
        let optifine_libraries = vec![Library {
            name: "optifine:launchwrapper-of:2.3".to_owned(),
            rules: None,
            natives: None,
            downloads: None,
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
            natives: None,
            downloads: None,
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
        let x86_native_jar = native_library.join("lwjgl-3.4.3-natives-windows-x86.jar");
        std::fs::write(&native_jar, b"native classifier jar").unwrap();
        std::fs::write(&x86_native_jar, b"32-bit native classifier jar").unwrap();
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
            minecraft_arguments: None,
            libraries: vec![
                Library {
                    name: "org.lwjgl:lwjgl:3.4.3:natives-windows".to_owned(),
                    rules: Some(vec![Rule {
                        action: "allow".to_owned(),
                        os: Some(OsRule {
                            name: Some("windows".to_owned()),
                            arch: None,
                        }),
                        features: None,
                    }]),
                    natives: None,
                    downloads: None,
                },
                Library {
                    name: "org.lwjgl:lwjgl:3.4.3:natives-windows-x86".to_owned(),
                    rules: Some(vec![Rule {
                        action: "allow".to_owned(),
                        os: Some(OsRule {
                            name: Some("windows".to_owned()),
                            arch: None,
                        }),
                        features: None,
                    }]),
                    natives: None,
                    downloads: None,
                },
            ],
        };

        let classpath = build_classpath(&directory, &version_dir, &version, true).unwrap();
        assert!(classpath.contains(&native_jar));
        assert!(!classpath.contains(&x86_native_jar));
        assert_eq!(classpath.len(), 2);

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn neoforge_transformed_client_metadata_is_detected_without_version_specific_rules() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("neoforge-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":"libraries/net/minecraft/client/1.20.4/client-1.20.4-srg.jar"},
                {"path":"libraries/net/minecraft/client/1.20.4/client-1.20.4-extra.jar"}
            ]}),
        )
        .unwrap();

        assert!(tlauncher_has_transformed_client(&version_dir));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn client_extra_manifest_patch_is_profile_local_and_preserves_resources() {
        let directory = temp_directory();
        let source = directory.join("client-1.21.7-client-extra.jar");
        std::fs::create_dir_all(&directory).unwrap();
        let source_file = std::fs::File::create(&source).unwrap();
        let mut archive = zip::ZipWriter::new(source_file);
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("META-INF/MANIFEST.MF", options).unwrap();
        archive
            .write_all(b"Manifest-Version: 1.0\r\nMain-Class: net.minecraft.client.Main\r\n\r\n")
            .unwrap();
        archive.start_file("META-INF/MOJANGCS.SF", options).unwrap();
        archive.write_all(b"signature metadata").unwrap();
        archive
            .start_file("assets/minecraft/test.txt", options)
            .unwrap();
        archive.write_all(b"client resources").unwrap();
        archive.finish().unwrap();

        let version_dir = directory.join("versions").join("neoforge-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        let patched = patch_neoforge_client_extra(&source, &version_dir).unwrap();

        assert_ne!(patched, source);
        assert!(source.is_file());
        let file = std::fs::File::open(&patched).unwrap();
        let mut patched_archive = zip::ZipArchive::new(file).unwrap();
        let mut manifest = String::new();
        patched_archive
            .by_name("META-INF/MANIFEST.MF")
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        assert!(manifest_has_neoforge_client_dist(&manifest));
        assert!(patched_archive.by_name("META-INF/MOJANGCS.SF").is_err());
        let mut resource = String::new();
        patched_archive
            .by_name("assets/minecraft/test.txt")
            .unwrap()
            .read_to_string(&mut resource)
            .unwrap();
        assert_eq!(resource, "client resources");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn invalid_existing_client_extra_compatibility_copy_is_never_overwritten() {
        let directory = temp_directory();
        let source = directory.join("client-extra.jar");
        write_test_archive(&source, &[("assets/minecraft/lang/en_us.json", b"{}")]);
        let version_dir = directory.join("versions").join("neoforge-test");
        let patch_dir = version_dir.join(".prplauncher");
        std::fs::create_dir_all(&patch_dir).unwrap();
        let source_bytes = std::fs::read(&source).unwrap();
        let source_hash = Sha1::digest(source_bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let destination = patch_dir.join(format!("client-extra-{source_hash}.prplauncher.jar"));
        let existing = b"preserve existing profile data";
        std::fs::write(&destination, existing).unwrap();

        assert!(patch_neoforge_client_extra(&source, &version_dir).is_err());
        assert_eq!(std::fs::read(destination).unwrap(), existing);
        assert!(source.is_file());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn neoforge_client_extra_with_classes_is_not_silently_relabelled() {
        let directory = temp_directory();
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("client-extra.jar");
        let file = std::fs::File::create(&source).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .start_file(
                "net/minecraft/client/Test.class",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(b"class bytes").unwrap();
        archive.finish().unwrap();
        let version_dir = directory.join("versions").join("neoforge-test");
        std::fs::create_dir_all(&version_dir).unwrap();

        assert!(patch_neoforge_client_extra(&source, &version_dir).is_err());
        assert!(!version_dir.join(".prplauncher").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn transformed_client_classpath_excludes_intermediate_slim_jar() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("neoforge-test");
        let srg_relative =
            PathBuf::from("libraries/net/minecraft/client/1.20.4/client-1.20.4-srg.jar");
        let slim_relative =
            PathBuf::from("libraries/net/minecraft/client/1.20.4/client-1.20.4-slim.jar");
        for relative in [&srg_relative, &slim_relative] {
            let path = directory.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"client artifact").unwrap();
        }
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":srg_relative.to_string_lossy()},
                {"path":slim_relative.to_string_lossy()}
            ]}),
        )
        .unwrap();

        let classpath = tlauncher_additional_classpath(&directory, &version_dir, false).unwrap();

        assert_eq!(classpath, vec![directory.join(srg_relative)]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn forge_transformed_client_replaces_the_duplicate_srg_client_jar() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("forge-test");
        let vanilla_jar = version_dir.join("forge-test.jar");
        let srg_relative = PathBuf::from(
            "libraries/net/minecraft/client/1.20.1-20230612.114412/client-1.20.1-20230612.114412-srg.jar",
        );
        let forge_relative = PathBuf::from(
            "libraries/net/minecraftforge/forge/1.20.1-47.4.0/forge-1.20.1-47.4.0-client.jar",
        );
        let srg_jar = directory.join(&srg_relative);
        let forge_jar = directory.join(&forge_relative);
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::create_dir_all(srg_jar.parent().unwrap()).unwrap();
        std::fs::create_dir_all(forge_jar.parent().unwrap()).unwrap();
        std::fs::write(&vanilla_jar, b"vanilla client").unwrap();
        for path in [&srg_jar, &forge_jar] {
            let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
            archive
                .start_file(
                    "net/minecraft/client/Main.class",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            archive.write_all(b"class bytes").unwrap();
            archive.finish().unwrap();
        }
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":srg_relative.to_string_lossy()},
                {"path":forge_relative.to_string_lossy()}
            ]}),
        )
        .unwrap();
        let version = Version {
            id: "forge-test".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            minecraft_arguments: None,
            libraries: Vec::new(),
        };

        let classpath = build_profile_classpath(&directory, &version_dir, &version, false).unwrap();

        assert!(tlauncher_has_forge_client_artifacts(&version_dir));
        assert!(tlauncher_has_transformed_client(&version_dir));
        assert_eq!(classpath, vec![forge_jar]);
        assert!(minecraft_package_conflicts(&classpath).is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn neoforge_runtime_is_detected_from_client_additional_artifacts() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("neoforge-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":"libraries/net/neoforged/neoforge/20.4.253/neoforge-20.4.253-client.jar"},
                {"path":"libraries/net/neoforged/neoforge/20.4.253/neoforge-20.4.253-universal.jar"}
            ]}),
        )
        .unwrap();

        assert!(tlauncher_has_neoforge_client_artifacts(&version_dir));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unrelated_additional_jars_do_not_mark_a_transformed_client() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("other-loader");
        std::fs::create_dir_all(&version_dir).unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[
                {"path":"libraries/org/example/library/1.0/library-1.0.jar"},
                {"path":"libraries/net/minecraft/client/1.20.4/client-1.20.4-extra.jar"}
            ]}),
        )
        .unwrap();

        assert!(!tlauncher_has_transformed_client(&version_dir));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn build_classpath_can_omit_vanilla_client_when_a_loader_supplies_a_transformed_client() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("neoforge-test");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("neoforge-test.jar"), b"vanilla client jar").unwrap();
        let version = Version {
            id: "neoforge-test".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            minecraft_arguments: None,
            libraries: Vec::new(),
        };

        let classpath = build_classpath(&directory, &version_dir, &version, false).unwrap();

        assert!(classpath.is_empty());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn profile_classpath_uses_transformed_client_instead_of_vanilla_client_jar() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("neoforge-test");
        let vanilla_jar = version_dir.join("neoforge-test.jar");
        let srg_relative =
            PathBuf::from("libraries/net/minecraft/client/1.20.4/client-1.20.4-srg.jar");
        let srg_jar = directory.join(&srg_relative);
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::create_dir_all(srg_jar.parent().unwrap()).unwrap();
        std::fs::write(&vanilla_jar, b"vanilla client jar").unwrap();
        std::fs::write(&srg_jar, b"transformed client jar").unwrap();
        write_json_atomically(
            &version_dir.join("TLauncherAdditional.json"),
            &json!({"additionalFiles":[{"path":srg_relative.to_string_lossy()}]}),
        )
        .unwrap();
        let version = Version {
            id: "neoforge-test".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "cpw.mods.bootstraplauncher.BootstrapLauncher".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            minecraft_arguments: None,
            libraries: Vec::new(),
        };

        let classpath = build_profile_classpath(&directory, &version_dir, &version, false).unwrap();

        assert!(classpath.contains(&srg_jar));
        assert!(!classpath.contains(&vanilla_jar));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_native_only_library_does_not_require_a_missing_main_artifact() {
        let directory = temp_directory();
        let version_dir = directory.join("versions").join("test");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("test.jar"), b"client jar").unwrap();
        let version = Version {
            id: "test".to_owned(),
            version_type: Some("modified".to_owned()),
            main_class: "net.minecraft.launchwrapper.Launch".to_owned(),
            assets: Some("test".to_owned()),
            asset_index: AssetIndex {
                id: "test".to_owned(),
            },
            java_version: None,
            arguments: Arguments {
                game: Vec::new(),
                jvm: Vec::new(),
            },
            minecraft_arguments: None,
            libraries: vec![Library {
                name: "net.java.jinput:jinput-platform:2.0.5".to_owned(),
                rules: None,
                natives: Some(HashMap::from([(
                    "windows".to_owned(),
                    "natives-windows".to_owned(),
                )])),
                downloads: Some(json!({
                    "classifiers": {
                        "natives-windows": {
                            "path": "net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-windows.jar"
                        }
                    }
                })),
            }],
        };

        let classpath = build_classpath(&directory, &version_dir, &version, true).unwrap();

        assert_eq!(classpath, vec![version_dir.join("test.jar")]);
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
            use_launcher_java: false,
            use_launcher_arguments: false,
            memory_mb: 6144,
            java_path: Some(PathBuf::from(r"C:\Java\bin\java.exe")),
            minecraft_arguments: "--server example.test".to_owned(),
            tl_skin_cape: true,
        };
        save_pack_launch_settings(&directory, "modpack-test", &requested).unwrap();
        let loaded = load_pack_launch_settings(&directory, "modpack-test");
        assert!(!loaded.use_launcher_memory);
        assert!(!loaded.use_launcher_java);
        assert!(!loaded.use_launcher_arguments);
        assert_eq!(loaded.memory_mb, 6144);
        assert_eq!(
            loaded.java_path,
            Some(PathBuf::from(r"C:\Java\bin\java.exe"))
        );
        assert_eq!(loaded.minecraft_arguments, "--server example.test");
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["custom"], "preserve");
        assert_eq!(saved["modpack"]["modpackMemory"], true);
        assert_eq!(saved["modpack"]["useLauncherJava"], false);
        assert_eq!(saved["modpack"]["useLauncherArguments"], false);
        assert_eq!(saved["modpack"]["javaPath"], r"C:\Java\bin\java.exe");
        assert_eq!(
            saved["modpack"]["minecraftArguments"],
            "--server example.test"
        );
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
            ..PackLaunchSettings::default()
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
            ..PackLaunchSettings::default()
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
    fn legacy_user_properties_placeholders_resolve_to_empty_json_maps() {
        let substitutions = HashMap::from([
            ("${user_properties}", "{}"),
            ("${profile_properties}", "{}"),
        ]);
        let mut arguments = vec![
            "--userProperties".to_owned(),
            "${user_properties}".to_owned(),
            "--profileProperties".to_owned(),
            "${profile_properties}".to_owned(),
        ];

        replace_all(&mut arguments, &substitutions);

        assert_eq!(
            arguments,
            vec!["--userProperties", "{}", "--profileProperties", "{}"]
        );
    }

    #[test]
    fn legacy_jvm_metadata_gets_native_library_path() {
        let mut java_args = Vec::new();

        ensure_natives_argument(&mut java_args, "C:\\game\\natives");

        assert_eq!(java_args, vec!["-Djava.library.path=C:\\game\\natives"]);
    }

    #[test]
    fn existing_native_library_path_is_not_replaced() {
        let mut java_args = vec!["-Djava.library.path=C:\\existing".to_owned()];

        ensure_natives_argument(&mut java_args, "C:\\computed");

        assert_eq!(java_args, vec!["-Djava.library.path=C:\\existing"]);
    }

    #[test]
    fn legacy_jvm_metadata_gets_an_explicit_classpath() {
        let mut java_args = Vec::new();

        ensure_classpath_argument(&mut java_args, "C:\\game\\libraries\\test.jar");

        assert_eq!(java_args, vec!["-cp", "C:\\game\\libraries\\test.jar"]);
    }

    #[test]
    fn an_existing_classpath_argument_is_not_duplicated() {
        let mut java_args = vec![
            "-Xmx4096M".to_owned(),
            "-cp".to_owned(),
            "existing".to_owned(),
        ];

        ensure_classpath_argument(&mut java_args, "computed");

        assert_eq!(java_args, vec!["-Xmx4096M", "-cp", "existing"]);
    }

    #[test]
    fn an_empty_classpath_argument_is_filled() {
        let mut java_args = vec!["-classpath".to_owned(), String::new()];

        ensure_classpath_argument(&mut java_args, "computed");

        assert_eq!(java_args, vec!["-classpath", "computed"]);
    }

    #[test]
    fn legacy_forge_arguments_in_existing_version_metadata_are_deserialized() {
        let version: Version = serde_json::from_value(json!({
            "id":"kikil",
            "mainClass":"net.minecraft.launchwrapper.Launch",
            "assetIndex":{"id":"1.12"},
            "arguments":{"game":[{"values":["--username","Alex"]}],"jvm":[]},
            "minecraftArguments":"--username Alex --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker",
            "libraries":[]
        }))
        .unwrap();
        let base = select_arguments(&version.arguments.game, &HashMap::new()).unwrap();
        let legacy = split_arguments(version.minecraft_arguments.as_deref().unwrap());

        let additions = legacy_argument_additions(&base, &legacy);

        assert_eq!(
            additions,
            vec![
                "--tweakClass",
                "net.minecraftforge.fml.common.launcher.FMLTweaker"
            ]
        );
    }

    #[test]
    fn legacy_loader_arguments_keep_only_loader_specific_option_groups() {
        let vanilla = split_arguments(
            "--username Alex --version kikil --gameDir game --versionType modified",
        );
        let loader = split_arguments(
            "--username Alex --version kikil --gameDir game --versionType Forge --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker",
        );

        let additions = legacy_argument_additions(&vanilla, &loader);

        assert_eq!(
            additions,
            vec![
                "--versionType",
                "Forge",
                "--tweakClass",
                "net.minecraftforge.fml.common.launcher.FMLTweaker"
            ]
        );
    }

    #[test]
    fn legacy_loader_argument_diff_skips_shared_arguments_and_preserves_duplicate_tweakers() {
        let vanilla = split_arguments("--username Alex --tweakClass net.minecraft.VanillaTweaker");
        let loader = split_arguments(
            "--username Alex --tweakClass net.minecraft.VanillaTweaker --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker",
        );

        let additions = legacy_argument_additions(&vanilla, &loader);

        assert_eq!(
            additions,
            vec![
                "--tweakClass",
                "net.minecraftforge.fml.common.launcher.FMLTweaker"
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
