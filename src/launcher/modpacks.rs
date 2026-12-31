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

    let profile_files = profile_version_files(minecraft_dir, old_id)
        .ok_or_else(|| t("launch.error.version_id_mismatch").to_owned())?;
    let metadata_id = profile_files.id;
    let old_json = source.join(profile_files.metadata_path.file_name().unwrap_or_default());
    let old_jar = source.join(
        profile_files
            .client_jar_path
            .file_name()
            .unwrap_or_default(),
    );
    let old_json_bytes = std::fs::read(&old_json)
        .map_err(|error| tf!("file.error.read", path = old_json.display(), error = error))?;
    let mut version: Value = serde_json::from_slice(&old_json_bytes).map_err(|error| {
        tf!(
            "file.error.invalid_json",
            path = old_json.display(),
            error = error
        )
    })?;
    if version.get("id").and_then(Value::as_str) != Some(metadata_id.as_str()) {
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
    if version
        .get("jar")
        .and_then(Value::as_str)
        .is_some_and(|jar_id| jar_id == old_id || jar_id == metadata_id)
    {
        version["jar"] = Value::String(new_id.to_owned());
    }
    if let Some(additional) = additional.as_mut() {
        if additional
            .get("jar")
            .and_then(Value::as_str)
            .is_some_and(|jar_id| jar_id == old_id || jar_id == metadata_id)
        {
            additional["jar"] = Value::String(new_id.to_owned());
            additional_changed = true;
        }
        if additional
            .get("modpack")
            .and_then(|modpack| modpack.get("name"))
            .and_then(Value::as_str)
            .is_some_and(|name| name == old_id || name == metadata_id)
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
    let old_json_in_target = target.join(old_json.file_name().unwrap_or_default());
    let old_jar_in_target = target.join(old_jar.file_name().unwrap_or_default());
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

pub fn copy_modpack(minecraft_dir: &Path, source_id: &str, new_id: &str) -> Result<(), String> {
    validate_modpack_id(source_id)?;
    validate_modpack_id(new_id)?;
    if source_id == new_id {
        return Err(tf!("install.error.version_exists", name = new_id));
    }
    let versions_dir = minecraft_dir
        .join("versions")
        .canonicalize()
        .map_err(|error| tf!("launcher.error.open_versions", error = error))?;
    let requested_source = versions_dir.join(source_id);
    let source_metadata = std::fs::symlink_metadata(&requested_source)
        .map_err(|error| tf!("launcher.error.pack_folder_missing", error = error))?;
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(t("launcher.error.pack_not_directory").to_owned());
    }
    let source = requested_source
        .canonicalize()
        .map_err(|error| tf!("launcher.error.verify_pack_path", error = error))?;
    if source.parent() != Some(versions_dir.as_path()) {
        return Err(t("launcher.error.pack_outside_versions").to_owned());
    }
    let target = versions_dir.join(new_id);
    match std::fs::symlink_metadata(&target) {
        Ok(_) => return Err(tf!("install.error.version_exists", name = new_id)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(tf!("launcher.error.verify_pack_path", error = error));
        }
    }
    let profile_files = profile_version_files(minecraft_dir, source_id)
        .ok_or_else(|| t("launch.error.version_id_mismatch").to_owned())?;
    let metadata_filename = profile_files
        .metadata_path
        .file_name()
        .ok_or_else(|| t("launch.error.version_id_mismatch").to_owned())?;
    let jar_filename = profile_files
        .client_jar_path
        .file_name()
        .ok_or_else(|| t("launch.error.version_id_mismatch").to_owned())?;
    let source_metadata_id = profile_files.id;
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = versions_dir.join(format!(".prplauncher-copy-{}-{suffix}", std::process::id()));
    std::fs::create_dir(&staging).map_err(|error| {
        tf!(
            "launcher.error.create_folder",
            path = staging.display(),
            error = error
        )
    })?;
    let result = (|| {
        copy_directory_contents(&source, &staging)?;
        let staged_metadata = staging.join(metadata_filename);
        let staged_jar = staging.join(jar_filename);
        let new_metadata = staging.join(format!("{new_id}.json"));
        let new_jar = staging.join(format!("{new_id}.jar"));
        if (staged_metadata != new_metadata && new_metadata.exists())
            || (staged_jar != new_jar && new_jar.exists())
        {
            return Err(tf!("install.error.version_exists", name = new_id));
        }
        let metadata_bytes = std::fs::read(&staged_metadata).map_err(|error| {
            tf!(
                "file.error.read",
                path = staged_metadata.display(),
                error = error
            )
        })?;
        let mut version: Value = serde_json::from_slice(&metadata_bytes).map_err(|error| {
            tf!(
                "file.error.invalid_json",
                path = staged_metadata.display(),
                error = error
            )
        })?;
        if version.get("id").and_then(Value::as_str) != Some(source_metadata_id.as_str()) {
            return Err(t("launch.error.version_id_mismatch").to_owned());
        }
        version["id"] = Value::String(new_id.to_owned());
        if version
            .get("jar")
            .and_then(Value::as_str)
            .is_some_and(|jar_id| jar_id == source_id || jar_id == source_metadata_id)
        {
            version["jar"] = Value::String(new_id.to_owned());
        }
        let encoded = serde_json::to_vec_pretty(&version)
            .map_err(|error| tf!("file.error.encode_json", error = error))?;
        std::fs::write(&new_metadata, encoded).map_err(|error| {
            tf!(
                "file.error.write",
                path = new_metadata.display(),
                error = error
            )
        })?;
        if staged_metadata != new_metadata {
            std::fs::remove_file(&staged_metadata).map_err(|error| {
                tf!(
                    "file.error.write",
                    path = staged_metadata.display(),
                    error = error
                )
            })?;
        }
        if staged_jar != new_jar {
            std::fs::rename(&staged_jar, &new_jar).map_err(|error| {
                tf!(
                    "file.error.finalize",
                    path = new_jar.display(),
                    error = error
                )
            })?;
        }
        let additional_path = staging.join("TLauncherAdditional.json");
        if additional_path.is_file() {
            let bytes = std::fs::read(&additional_path)
                .map_err(|error| tf!("launcher.error.read_pack_settings", error = error))?;
            let mut additional: Value = serde_json::from_slice(&bytes)
                .map_err(|error| tf!("launcher.error.invalid_pack_settings", error = error))?;
            let mut additional_changed = false;
            if additional
                .get("jar")
                .and_then(Value::as_str)
                .is_some_and(|jar_id| jar_id == source_id || jar_id == source_metadata_id)
            {
                additional["jar"] = Value::String(new_id.to_owned());
                additional_changed = true;
            }
            if additional.get("modpack").is_some_and(Value::is_object) {
                additional["modpack"]["name"] = Value::String(new_id.to_owned());
                additional_changed = true;
            }
            if additional_changed {
                write_json_atomically(&additional_path, &additional)?;
            }
        }
        let copied_summary: PackSummary =
            serde_json::from_slice(&std::fs::read(&new_metadata).map_err(|error| {
                tf!(
                    "file.error.read",
                    path = new_metadata.display(),
                    error = error
                )
            })?)
            .map_err(|error| {
                tf!(
                    "file.error.invalid_json",
                    path = new_metadata.display(),
                    error = error
                )
            })?;
        if copied_summary.id != new_id
            || !copied_summary.version_type.eq_ignore_ascii_case("modified")
            || copied_summary.main_class.trim().is_empty()
            || !new_jar.is_file()
        {
            return Err(t("launch.error.version_id_mismatch").to_owned());
        }
        std::fs::rename(&staging, &target)
            .map_err(|error| tf!("install.error.finalize_pack_folder", error = error))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

fn copy_directory_contents(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(source).map_err(|error| {
        tf!(
            "launcher.error.copy_pack_entry",
            path = source.display(),
            error = error
        )
    })? {
        let entry = entry.map_err(|error| {
            tf!(
                "launcher.error.copy_pack_entry",
                path = source.display(),
                error = error
            )
        })?;
        let source_path = entry.path();
        let target_path = destination.join(entry.file_name());
        let metadata = std::fs::symlink_metadata(&source_path).map_err(|error| {
            tf!(
                "launcher.error.copy_pack_entry",
                path = source_path.display(),
                error = error
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(tf!(
                "launcher.error.copy_pack_symlink",
                path = source_path.display()
            ));
        }
        if metadata.is_dir() {
            std::fs::create_dir(&target_path).map_err(|error| {
                tf!(
                    "launcher.error.copy_pack_entry",
                    path = target_path.display(),
                    error = error
                )
            })?;
            copy_directory_contents(&source_path, &target_path)?;
        } else if metadata.is_file() {
            std::fs::copy(&source_path, &target_path).map_err(|error| {
                tf!(
                    "launcher.error.copy_pack_entry",
                    path = source_path.display(),
                    error = error
                )
            })?;
        } else {
            return Err(tf!(
                "launcher.error.copy_pack_symlink",
                path = source_path.display()
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_modpack_id(name: &str) -> Result<(), String> {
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

pub(super) fn path_without_windows_extended_prefix(path: &Path) -> PathBuf {
    let path_text = path.to_string_lossy();
    if let Some(unc_path) = path_text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc_path}"))
    } else if let Some(dos_path) = path_text.strip_prefix(r"\\?\") {
        PathBuf::from(dos_path)
    } else {
        path.to_owned()
    }
}

pub fn open_profile_game_folder(settings: &LauncherSettings) -> Result<(), String> {
    let path = profile_game_directory(&settings.minecraft_dir, &settings.selected_modpack);
    if !path.is_dir() {
        return Err(tf!(
            "launcher.error.profile_game_folder_not_found",
            path = path.display()
        ));
    }
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| tf!("launcher.error.open_explorer", error = error))
}
