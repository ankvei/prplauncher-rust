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
use super::*;

pub fn load_settings() -> LauncherSettings {
    let path = settings_path();
    let mut settings = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<LauncherSettings>(&bytes).ok())
        .unwrap_or_default();
    if let Some(secret) = settings.curseforge_api_key.as_deref() {
        settings.curseforge_api_key = ely::unprotect_account_secret(secret).ok();
    }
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
    let mut stored = settings.clone();
    if let Some(secret) = stored.curseforge_api_key.as_deref() {
        stored.curseforge_api_key = Some(ely::protect_account_secret(secret)?);
    }
    let bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|error| tf!("launcher.error.settings_serialize", error = error))?;
    std::fs::write(&path, bytes).map_err(|error| tf!("launcher.error.settings_save", error = error))
}

pub(super) fn settings_path() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("prplauncher")
        .join("settings.json")
}

pub(super) fn local_profile_path(minecraft_dir: &Path) -> PathBuf {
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

pub(super) fn local_pack_settings_path(minecraft_dir: &Path, version_id: &str) -> PathBuf {
    minecraft_dir
        .join("versions")
        .join(version_id)
        .join("PRPLauncherSettings.json")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileKind {
    Version,
    Modpack,
}

/// Determines whether a TLauncher profile has its own isolated game directory.
/// Modpacks have a `modpack` object in TLauncherAdditional.json; ordinary game
/// versions (including standalone OptiFine) do not. Keep isolation even if a
/// user has renamed the profile folder without updating the metadata name.
pub fn profile_kind(minecraft_dir: &Path, version_id: &str) -> ProfileKind {
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let additional_path = version_dir.join("TLauncherAdditional.json");
    let additional = std::fs::read(additional_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if additional
        .as_ref()
        .and_then(|value| value.get("modpack"))
        .is_some_and(Value::is_object)
    {
        return ProfileKind::Modpack;
    }
    let Some(files) = profile_version_files(minecraft_dir, version_id) else {
        return ProfileKind::Version;
    };
    let has_modrinth_marker = version_dir
        .join(".prplauncher")
        .join("modrinth.json")
        .is_file();
    let has_isolated_game_data = ["mods", "config", "resourcepacks", "shaderpacks", "saves"]
        .iter()
        .any(|name| {
            std::fs::symlink_metadata(version_dir.join(name))
                .is_ok_and(|metadata| metadata.file_type().is_dir())
        });
    if files.id != version_id || has_isolated_game_data || has_modrinth_marker {
        ProfileKind::Modpack
    } else {
        ProfileKind::Version
    }
}

#[derive(Clone, Debug)]
pub struct ProfileVersionFiles {
    pub id: String,
    pub metadata_path: PathBuf,
    pub client_jar_path: PathBuf,
}

fn resolve_profile_version_files(
    version_dir: &Path,
    preferred_id: &str,
) -> Option<ProfileVersionFiles> {
    let preferred_json = version_dir.join(format!("{preferred_id}.json"));
    if let Some(files) = inspect_profile_version_file(version_dir, &preferred_json) {
        return Some(files);
    }
    let entries = std::fs::read_dir(version_dir).ok()?;
    let mut candidates = entries
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            if !file_type.is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
                || entry.path() == preferred_json
            {
                return None;
            }
            Some(entry.path())
        })
        .collect::<Vec<_>>();
    candidates.sort();
    candidates
        .iter()
        .find_map(|path| inspect_profile_version_file(version_dir, path))
}

fn inspect_profile_version_file(
    version_dir: &Path,
    metadata_path: &Path,
) -> Option<ProfileVersionFiles> {
    let metadata = std::fs::symlink_metadata(metadata_path).ok()?;
    if !metadata.file_type().is_file() {
        return None;
    }
    let summary: PackSummary = serde_json::from_slice(&std::fs::read(metadata_path).ok()?).ok()?;
    if !summary.version_type.eq_ignore_ascii_case("modified")
        || validate_modpack_id(&summary.id).is_err()
    {
        return None;
    }
    let client_jar_path = version_dir.join(format!("{}.jar", summary.id));
    let jar_metadata = std::fs::symlink_metadata(&client_jar_path).ok()?;
    if !jar_metadata.file_type().is_file() {
        return None;
    }
    Some(ProfileVersionFiles {
        id: summary.id,
        metadata_path: metadata_path.to_owned(),
        client_jar_path,
    })
}

pub fn profile_version_files(
    minecraft_dir: &Path,
    version_id: &str,
) -> Option<ProfileVersionFiles> {
    if validate_modpack_id(version_id).is_err() {
        return None;
    }
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let metadata = std::fs::symlink_metadata(&version_dir).ok()?;
    if !metadata.file_type().is_dir() {
        return None;
    }
    resolve_profile_version_files(&version_dir, version_id)
}

pub fn profile_game_directory(minecraft_dir: &Path, version_id: &str) -> PathBuf {
    match profile_kind(minecraft_dir, version_id) {
        ProfileKind::Version => minecraft_dir.to_owned(),
        ProfileKind::Modpack => minecraft_dir.join("versions").join(version_id),
    }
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
    let use_launcher_java = modpack
        .get("useLauncherJava")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let use_launcher_arguments = modpack
        .get("useLauncherArguments")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let memory_mb = modpack
        .get("memory")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 512)
        .unwrap_or(DEFAULT_MEMORY_MB);
    let java_path = modpack
        .get("javaPath")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let minecraft_arguments = modpack
        .get("minecraftArguments")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    PackLaunchSettings {
        use_launcher_memory,
        use_launcher_java,
        use_launcher_arguments,
        memory_mb,
        java_path,
        minecraft_arguments,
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
    value["modpack"]["useLauncherJava"] = Value::Bool(settings.use_launcher_java);
    value["modpack"]["useLauncherArguments"] = Value::Bool(settings.use_launcher_arguments);
    value["modpack"]["memory"] = Value::Number(settings.memory_mb.into());
    value["modpack"]["javaPath"] = settings
        .java_path
        .as_ref()
        .map(|path| Value::String(path.display().to_string()))
        .unwrap_or(Value::Null);
    value["modpack"]["minecraftArguments"] = Value::String(settings.minecraft_arguments.clone());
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
        if validate_modpack_id(&id).is_err() {
            continue;
        }
        let folder = entry.path();
        if resolve_profile_version_files(&folder, &id).is_some_and(|files| {
            std::fs::read(&files.metadata_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<PackSummary>(&bytes).ok())
                .is_some_and(|summary| !summary.main_class.trim().is_empty())
        }) {
            packs.push(ModpackInfo { id });
        }
    }
    packs.sort_by(|left, right| natural_pack_order(&left.id, &right.id));
    packs
}

pub(super) fn natural_pack_order(left: &str, right: &str) -> std::cmp::Ordering {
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

pub(super) fn load_legacy_free_profile(minecraft_dir: &Path) -> Result<FreeProfile, String> {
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

pub(super) fn offline_uuid(username: &str) -> String {
    let mut digest = Md5::new();
    digest.update(b"OfflinePlayer:");
    digest.update(username.as_bytes());
    let mut bytes: [u8; 16] = digest.finalize().into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn read_profiles(minecraft_dir: &Path) -> Result<TlauncherProfiles, String> {
    let path = minecraft_dir.join("TLauncherProfiles.json");
    serde_json::from_slice(
        &std::fs::read(path)
            .map_err(|error| tf!("launcher.error.read_tlauncher_profile", error = error))?,
    )
    .map_err(|error| tf!("launcher.error.parse_tlauncher_profile", error = error))
}

pub(super) fn free_profile_key(profiles: &TlauncherProfiles) -> Result<String, String> {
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
