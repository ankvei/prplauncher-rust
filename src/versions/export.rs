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
use std::fs::OpenOptions;
use std::io::{Read, Write};
use zip::write::SimpleFileOptions;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportFormat {
    #[default]
    Prism,
    Modrinth,
    CurseForge,
    GenericZip,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Modrinth => "mrpack",
            Self::Prism | Self::CurseForge | Self::GenericZip => "zip",
        }
    }
}

struct PackFile {
    source: PathBuf,
    relative: String,
    size: u64,
}

#[cfg(test)]
fn export_modpack(
    minecraft_dir: &Path,
    version_id: &str,
    destination: &Path,
    format: ExportFormat,
) -> Result<PathBuf, String> {
    export_modpack_with_progress(minecraft_dir, version_id, destination, format, |_| {})
}

pub fn export_modpack_with_progress<F>(
    minecraft_dir: &Path,
    version_id: &str,
    destination: &Path,
    format: ExportFormat,
    mut progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(InstallProgress),
{
    validate_pack_name(version_id)?;
    if crate::launcher::profile_kind(minecraft_dir, version_id)
        != crate::launcher::ProfileKind::Modpack
    {
        return Err(format!("{version_id} is not a modpack profile"));
    }
    let profile_dir = crate::launcher::profile_game_directory(minecraft_dir, version_id);
    let metadata = fs::symlink_metadata(&profile_dir).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "Modpack folder is not a regular directory: {}",
            profile_dir.display()
        ));
    }

    let info = inspect_modpack_version(minecraft_dir, version_id)?;
    if info.game_version.trim().is_empty() {
        return Err("Could not determine the Minecraft version for this modpack".to_owned());
    }
    if !matches!(
        info.loader.to_ascii_lowercase().as_str(),
        "vanilla" | "fabric" | "forge" | "neoforge" | "quilt"
    ) {
        return Err(format!(
            "Unsupported modpack loader for export: {}",
            info.loader
        ));
    }

    let destination = ensure_extension(destination, format.extension());
    let files = if format == ExportFormat::GenericZip {
        collect_full_zip_files(minecraft_dir, &profile_dir, version_id)?
    } else {
        collect_pack_files(&profile_dir, version_id)?
    };
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let canonical_profile = profile_dir
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let canonical_parent = parent.canonicalize().map_err(|error| error.to_string())?;
    if canonical_parent.starts_with(&canonical_profile) {
        return Err("Choose an export location outside the modpack folder".to_owned());
    }
    if let Ok(metadata) = fs::symlink_metadata(&destination) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "Export destination is not a regular file: {}",
                destination.display()
            ));
        }
    }
    let temp_path = temporary_sibling(&destination);
    let result = (|| {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|error| format!("Could not create temporary export: {error}"))?;
        let mut archive = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(1));

        match format {
            ExportFormat::Prism => {
                write_json_entry(
                    &mut archive,
                    "mmc-pack.json",
                    prism_manifest(version_id, &info),
                    options,
                )?;
                write_text_entry(
                    &mut archive,
                    "instance.cfg",
                    &prism_instance_config(version_id, minecraft_dir),
                    options,
                )?;
                write_pack_files(&mut archive, &files, ".minecraft/", options, &mut progress)?;
            }
            ExportFormat::Modrinth => {
                write_json_entry(
                    &mut archive,
                    "modrinth.index.json",
                    mrpack_manifest(version_id, &info),
                    options,
                )?;
                write_pack_files(&mut archive, &files, "overrides/", options, &mut progress)?;
            }
            ExportFormat::CurseForge => {
                write_json_entry(
                    &mut archive,
                    "manifest.json",
                    curseforge_manifest(version_id, &info),
                    options,
                )?;
                write_pack_files(&mut archive, &files, "overrides/", options, &mut progress)?;
            }
            ExportFormat::GenericZip => {
                write_pack_files(&mut archive, &files, "", options, &mut progress)?;
            }
        }
        archive
            .finish()
            .map_err(|error| format!("Could not finish export archive: {error}"))?;
        replace_export(&temp_path, &destination)?;
        Ok(destination.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn ensure_extension(path: &Path, extension: &str) -> PathBuf {
    if path.extension().is_none() {
        path.with_extension(extension)
    } else {
        path.to_owned()
    }
}

fn temporary_sibling(destination: &Path) -> PathBuf {
    let name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    destination.with_file_name(format!(".{name}.{}.tmp", unique_suffix()))
}

fn replace_export(temporary: &Path, destination: &Path) -> Result<(), String> {
    if !destination.exists() {
        return fs::rename(temporary, destination).map_err(|error| {
            format!(
                "Could not save export to {}: {error}",
                destination.display()
            )
        });
    }
    let backup = temporary.with_extension("backup");
    fs::rename(destination, &backup).map_err(|error| {
        format!(
            "Could not replace existing export {}: {error}",
            destination.display()
        )
    })?;
    if let Err(error) = fs::rename(temporary, destination) {
        let restore = fs::rename(&backup, destination);
        return match restore {
            Ok(()) => Err(format!("Could not save export: {error}")),
            Err(restore_error) => Err(format!(
                "Could not save export ({error}); the previous file remains at {} ({restore_error})",
                backup.display()
            )),
        };
    }
    fs::remove_file(&backup).map_err(|error| {
        format!(
            "Export was saved, but could not remove backup {}: {error}",
            backup.display()
        )
    })?;
    Ok(())
}

fn collect_full_zip_files(
    minecraft_dir: &Path,
    profile_dir: &Path,
    version_id: &str,
) -> Result<Vec<PackFile>, String> {
    let mut files = collect_pack_files(profile_dir, version_id)?;
    let mut seen = files
        .iter()
        .map(|file| file.relative.clone())
        .collect::<HashSet<_>>();
    let version_files = crate::launcher::profile_version_files(minecraft_dir, version_id)
        .ok_or_else(|| format!("Could not find installed game files for {version_id}"))?;
    let version_dir = profile_dir;
    for source in [
        version_files.metadata_path.clone(),
        version_files.client_jar_path.clone(),
        version_dir.join("TLauncherAdditional.json"),
    ] {
        let relative = source
            .strip_prefix(version_dir)
            .map_err(|error| error.to_string())?
            .to_str()
            .ok_or_else(|| format!("Modpack path is not valid Unicode: {}", source.display()))?
            .replace('\\', "/");
        add_extra_file(
            source,
            format!("versions/{version_id}/{relative}"),
            &mut files,
            &mut seen,
        )?;
    }

    let natives_dir = version_dir.join("natives");
    if natives_dir.exists() {
        let natives_metadata =
            fs::symlink_metadata(&natives_dir).map_err(|error| error.to_string())?;
        if natives_metadata.file_type().is_symlink() || !natives_metadata.is_dir() {
            return Err(format!(
                "Cannot export invalid natives folder: {}",
                natives_dir.display()
            ));
        }
        collect_extra_tree(
            &natives_dir,
            &natives_dir,
            &format!("versions/{version_id}/natives"),
            &mut files,
            &mut seen,
        )?;
    }

    let metadata_bytes = fs::read(&version_files.metadata_path).map_err(|error| {
        format!(
            "Could not read game and loader metadata {}: {error}",
            version_files.metadata_path.display()
        )
    })?;
    let metadata: Value = serde_json::from_slice(&metadata_bytes)
        .map_err(|error| format!("Invalid game and loader metadata: {error}"))?;
    if let Some(libraries) = metadata.get("libraries").and_then(Value::as_array) {
        for library in libraries
            .iter()
            .filter(|library| library_rules_allow_windows(library))
        {
            let (downloads, _) = library_download_items(library)?;
            for (download, _, _) in downloads {
                let library_relative = library_relative_path(library, &download)?;
                let library_path = library_relative
                    .to_str()
                    .ok_or_else(|| "Library path is not valid Unicode".to_owned())?
                    .replace('\\', "/");
                let source = minecraft_dir.join("libraries").join(&library_relative);
                if !source.is_file() {
                    return Err(format!(
                        "A game or loader library is missing; repair the modpack before exporting: {}",
                        source.display()
                    ));
                }
                add_extra_file(
                    source,
                    format!("libraries/{library_path}"),
                    &mut files,
                    &mut seen,
                )?;
            }
        }
    }
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
}

fn collect_extra_tree(
    root: &Path,
    directory: &Path,
    archive_prefix: &str,
    files: &mut Vec<PackFile>,
    seen: &mut HashSet<String>,
) -> Result<(), String> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| format!("Could not list {}: {error}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort();
    for path in entries {
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err(format!("Cannot export symbolic link: {}", path.display()));
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|error| error.to_string())?
            .to_str()
            .ok_or_else(|| format!("Modpack path is not valid Unicode: {}", path.display()))?
            .replace('\\', "/");
        let archive_path = format!("{archive_prefix}/{relative}");
        if metadata.is_dir() {
            collect_extra_tree(root, &path, archive_prefix, files, seen)?;
        } else if metadata.is_file() {
            add_extra_file(path, archive_path, files, seen)?;
        } else {
            return Err(format!("Cannot export special file: {}", path.display()));
        }
    }
    Ok(())
}

fn add_extra_file(
    source: PathBuf,
    relative: String,
    files: &mut Vec<PackFile>,
    seen: &mut HashSet<String>,
) -> Result<(), String> {
    crate::versions::modrinth::validate_relative_pack_path(&relative)?;
    let metadata = fs::symlink_metadata(&source).map_err(|error| {
        format!(
            "Required modpack file is missing {}: {error}",
            source.display()
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "Cannot export non-regular file: {}",
            source.display()
        ));
    }
    if seen.insert(relative.clone()) {
        files.push(PackFile {
            source,
            relative,
            size: metadata.len(),
        });
    }
    Ok(())
}

fn collect_pack_files(profile: &Path, version_id: &str) -> Result<Vec<PackFile>, String> {
    let mut files = Vec::new();
    collect_pack_files_inner(profile, profile, version_id, &mut files)?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
}

fn collect_pack_files_inner(
    profile: &Path,
    directory: &Path,
    version_id: &str,
    files: &mut Vec<PackFile>,
) -> Result<(), String> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| format!("Could not list {}: {error}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort();
    for path in entries {
        let relative_path = path
            .strip_prefix(profile)
            .map_err(|error| error.to_string())?;
        let relative = relative_path
            .to_str()
            .ok_or_else(|| {
                format!(
                    "Modpack path is not valid Unicode: {}",
                    relative_path.display()
                )
            })?
            .replace('\\', "/");
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err(format!("Cannot export symbolic link: {relative}"));
        }
        let first = relative.split('/').next().unwrap_or_default();
        if excluded_profile_entry(first, version_id) {
            continue;
        }
        if metadata.is_dir() {
            collect_pack_files_inner(profile, &path, version_id, files)?;
        } else if metadata.is_file() {
            crate::versions::modrinth::validate_relative_pack_path(&relative)?;
            files.push(PackFile {
                source: path,
                relative,
                size: metadata.len(),
            });
        } else {
            return Err(format!("Cannot export special file: {relative}"));
        }
    }
    Ok(())
}

fn excluded_profile_entry(relative: &str, version_id: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    lower == ".prplauncher"
        || matches!(
            lower.as_str(),
            "assets"
                | "libraries"
                | "natives"
                | "versions"
                | "logs"
                | "crash-reports"
                | "launcher_accounts.json"
                | "launcher_profiles.json"
                | "usercache.json"
                | "accounts.json"
        )
        || relative.eq_ignore_ascii_case("TLauncherAdditional.json")
        || relative.eq_ignore_ascii_case(&format!("{version_id}.json"))
        || relative.eq_ignore_ascii_case(&format!("{version_id}.jar"))
}

fn write_pack_files<W, F>(
    archive: &mut zip::ZipWriter<W>,
    files: &[PackFile],
    prefix: &str,
    options: SimpleFileOptions,
    progress: &mut F,
) -> Result<(), String>
where
    W: Write + std::io::Seek,
    F: FnMut(InstallProgress),
{
    const BUFFER_SIZE: usize = 256 * 1024;
    const PROGRESS_BYTES: u64 = 4 * 1024 * 1024;
    let total_bytes = files
        .iter()
        .fold(0u64, |total, file| total.saturating_add(file.size));
    let total_files = files.len();
    let mut copied_total = 0u64;
    let mut buffer = [0u8; BUFFER_SIZE];

    for (index, entry) in files.iter().enumerate() {
        check_install_cancelled()?;
        let archive_path = format!("{prefix}{}", entry.relative);
        let file_options = compression_options_for_path(options, &entry.relative);
        archive
            .start_file(&archive_path, file_options)
            .map_err(|error| format!("Could not add {archive_path} to export: {error}"))?;
        let mut input = File::open(&entry.source)
            .map_err(|error| format!("Could not read {}: {error}", entry.source.display()))?;
        let mut file_bytes = 0u64;
        let mut last_reported = copied_total;
        loop {
            check_install_cancelled()?;
            let count = input
                .read(&mut buffer)
                .map_err(|error| format!("Could not read {}: {error}", entry.source.display()))?;
            if count == 0 {
                break;
            }
            archive
                .write_all(&buffer[..count])
                .map_err(|error| format!("Could not write {archive_path}: {error}"))?;
            file_bytes = file_bytes.saturating_add(count as u64);
            copied_total = copied_total.saturating_add(count as u64);
            if copied_total.saturating_sub(last_reported) >= PROGRESS_BYTES {
                report_export_progress(
                    progress,
                    entry,
                    index + 1,
                    total_files,
                    copied_total,
                    total_bytes,
                );
                last_reported = copied_total;
            }
        }
        if file_bytes != entry.size {
            return Err(format!(
                "Modpack file changed during export: {}",
                entry.source.display()
            ));
        }
        report_export_progress(
            progress,
            entry,
            index + 1,
            total_files,
            copied_total,
            total_bytes,
        );
    }
    Ok(())
}

fn report_export_progress<F: FnMut(InstallProgress)>(
    progress: &mut F,
    entry: &PackFile,
    completed: usize,
    total: usize,
    copied_bytes: u64,
    total_bytes: u64,
) {
    let fraction = if total_bytes == 0 {
        completed as f32 / total.max(1) as f32
    } else {
        (copied_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32
    };
    progress(InstallProgress {
        stage: t("pack.export.stage").to_owned(),
        completed,
        total,
        detail: entry.relative.clone(),
        fraction,
    });
}

fn compression_options_for_path(options: SimpleFileOptions, path: &str) -> SimpleFileOptions {
    let method = compression_for_path(path);
    let options = options.compression_method(method);
    if method == zip::CompressionMethod::Stored {
        options.compression_level(None)
    } else {
        options
    }
}

fn compression_for_path(path: &str) -> zip::CompressionMethod {
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let already_compressed = matches!(
        extension.as_str(),
        "jar"
            | "zip"
            | "mrpack"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "mp3"
            | "ogg"
            | "mp4"
            | "mkv"
            | "gz"
            | "xz"
            | "7z"
            | "rar"
            | "mca"
            | "nbt"
            | "dat"
            | "dll"
            | "exe"
            | "so"
            | "dylib"
            | "bin"
    );
    if already_compressed {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    }
}

fn write_json_entry<W: Write + std::io::Seek>(
    archive: &mut zip::ZipWriter<W>,
    name: &str,
    value: Value,
    options: SimpleFileOptions,
) -> Result<(), String> {
    write_text_entry(
        archive,
        name,
        &serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?,
        options,
    )
}

fn write_text_entry<W: Write + std::io::Seek>(
    archive: &mut zip::ZipWriter<W>,
    name: &str,
    value: &str,
    options: SimpleFileOptions,
) -> Result<(), String> {
    archive
        .start_file(name, options)
        .map_err(|error| format!("Could not add {name} to export: {error}"))?;
    archive
        .write_all(value.as_bytes())
        .map_err(|error| format!("Could not write {name}: {error}"))
}

fn prism_manifest(name: &str, info: &ModpackVersionInfo) -> Value {
    let mut components = vec![json!({
        "cachedName": "Minecraft",
        "cachedVersion": info.game_version,
        "important": true,
        "uid": "net.minecraft",
        "version": info.game_version,
    })];
    let uid = match info.loader.to_ascii_lowercase().as_str() {
        "fabric" => Some(("net.fabricmc.fabric-loader", "Fabric Loader")),
        "forge" => Some(("net.minecraftforge", "Forge")),
        "neoforge" => Some(("net.neoforged", "NeoForge")),
        "quilt" => Some(("org.quiltmc.quilt-loader", "Quilt Loader")),
        _ => None,
    };
    if let Some((uid, cached_name)) = uid {
        components.push(json!({
            "cachedName": cached_name,
            "cachedVersion": info.loader_version,
            "uid": uid,
            "version": info.loader_version,
        }));
    }
    json!({
        "components": components,
        "formatVersion": 1,
        "name": name,
    })
}

fn prism_instance_config(name: &str, minecraft_dir: &Path) -> String {
    let settings = crate::launcher::load_pack_launch_settings(minecraft_dir, name);
    let override_memory = !settings.use_launcher_memory;
    format!(
        "name={name}\nOverrideMemory={override_memory}\nMaxMemAlloc={}\n",
        settings.memory_mb
    )
}

fn mrpack_manifest(name: &str, info: &ModpackVersionInfo) -> Value {
    let mut dependencies = serde_json::Map::new();
    dependencies.insert("minecraft".to_owned(), json!(info.game_version));
    let loader_key = match info.loader.to_ascii_lowercase().as_str() {
        "fabric" => Some("fabric-loader"),
        "forge" => Some("forge"),
        "neoforge" => Some("neoforge"),
        "quilt" => Some("quilt-loader"),
        _ => None,
    };
    if let Some(key) = loader_key {
        dependencies.insert(key.to_owned(), json!(info.loader_version));
    }
    json!({
        "dependencies": dependencies,
        "files": [],
        "formatVersion": 1,
        "game": "minecraft",
        "name": name,
        "versionId": "1.0.0",
    })
}

fn curseforge_manifest(name: &str, info: &ModpackVersionInfo) -> Value {
    let mod_loaders = match info.loader.to_ascii_lowercase().as_str() {
        "fabric" | "forge" | "neoforge" | "quilt" => vec![json!({
            "id": format!("{}-{}", info.loader.to_ascii_lowercase(), info.loader_version),
            "primary": true,
        })],
        _ => Vec::new(),
    };
    json!({
        "author": "PRP Launcher",
        "files": [],
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "minecraft": {
            "modLoaders": mod_loaders,
            "version": info.game_version,
        },
        "name": name,
        "overrides": "overrides",
        "version": "1.0.0",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read, Write};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "prp-export-{}-{label}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn fixture() -> (PathBuf, String) {
        let root = temp_dir("fixture");
        let minecraft = root.join(".minecraft");
        let version_id = "ExportTestPack".to_owned();
        let profile = minecraft.join("versions").join(&version_id);
        fs::create_dir_all(profile.join("mods")).unwrap();
        fs::create_dir_all(profile.join("config")).unwrap();
        fs::create_dir_all(profile.join(".prplauncher")).unwrap();
        fs::write(profile.join("mods/example.jar"), b"mod bytes").unwrap();
        fs::write(profile.join("config/example.json"), b"{}\n").unwrap();
        let loader_library = minecraft.join("libraries/net/fabricmc/fabric-loader/0.15.11");
        fs::create_dir_all(&loader_library).unwrap();
        fs::write(
            loader_library.join("fabric-loader-0.15.11.jar"),
            b"loader bytes",
        )
        .unwrap();
        fs::write(
            profile.join(".prplauncher/modrinth.json"),
            b"private marker",
        )
        .unwrap();
        fs::write(
            profile.join("TLauncherAdditional.json"),
            b"private metadata",
        )
        .unwrap();
        fs::write(
            profile.join(format!("{version_id}.json")),
            serde_json::to_vec(&json!({
                "id": version_id,
                "type": "modified",
                "mainClass": "net.minecraft.client.main.Main",
                "jar": "",
                "libraries": [{
                    "name": "net.fabricmc:fabric-loader:0.15.11",
                    "downloads": {"artifact": {
                        "path": "net/fabricmc/fabric-loader/0.15.11/fabric-loader-0.15.11.jar",
                        "url": "https://example.invalid/fabric-loader.jar",
                        "size": 12
                    }}
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(profile.join(format!("{version_id}.jar")), b"version jar").unwrap();
        fs::write(
            profile.join("TLauncherAdditional.json"),
            serde_json::to_vec(&json!({
                "modpack": {
                    "version": {
                        "gameVersionDTO": {"name": "1.20.1"},
                        "minecraftVersionTypes": [{"id": 2, "name": "fabric"}],
                        "minecraftVersionName": "0.15.11"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        (minecraft, version_id)
    }

    fn archive_entry(path: &Path, name: &str) -> Vec<u8> {
        let mut archive = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut entry = archive.by_name(name).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn avoids_recompressing_already_compressed_files() {
        assert_eq!(
            compression_for_path("mods/example.jar"),
            zip::CompressionMethod::Stored
        );
        assert_eq!(
            compression_for_path("config/settings.json"),
            zip::CompressionMethod::Deflated
        );
    }

    #[test]
    fn stored_files_work_with_fast_deflate_level_configured() {
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(1));
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        archive
            .start_file(
                "mods/example.jar",
                compression_options_for_path(options, "mods/example.jar"),
            )
            .unwrap();
        archive.write_all(b"already compressed jar").unwrap();
        archive.finish().unwrap();
    }

    #[test]
    fn writes_recognizable_prism_and_modrinth_exports_without_launcher_files() {
        let (minecraft, version_id) = fixture();
        let root = minecraft.parent().unwrap();
        let prism = root.join("pack-prism.zip");
        export_modpack(&minecraft, &version_id, &prism, ExportFormat::Prism).unwrap();
        assert!(archive_entry(&prism, "mmc-pack.json").starts_with(b"{"));
        assert_eq!(
            archive_entry(&prism, ".minecraft/mods/example.jar").as_slice(),
            b"mod bytes"
        );
        assert!(ZipArchive::new(File::open(&prism).unwrap())
            .unwrap()
            .by_name(".minecraft/TLauncherAdditional.json")
            .is_err());
        let preview = super::super::inspect_import(&prism).unwrap();
        assert_eq!(preview.format, ImportFormat::MultiMc);
        assert_eq!(preview.loader, "Fabric");

        let mrpack = root.join("pack.mrpack");
        export_modpack(&minecraft, &version_id, &mrpack, ExportFormat::Modrinth).unwrap();
        let preview = super::super::inspect_import(&mrpack).unwrap();
        assert_eq!(preview.format, ImportFormat::Modrinth);
        assert_eq!(preview.game_version, "1.20.1");
        assert_eq!(preview.loader, "Fabric");
        assert!(ZipArchive::new(File::open(&mrpack).unwrap())
            .unwrap()
            .by_name("overrides/.prplauncher/modrinth.json")
            .is_err());
        assert_eq!(
            archive_entry(&mrpack, "overrides/mods/example.jar").as_slice(),
            b"mod bytes"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn curseforge_and_generic_exports_have_expected_structure() {
        let (minecraft, version_id) = fixture();
        let root = minecraft.parent().unwrap();
        let curseforge = root.join("pack-curseforge.zip");
        export_modpack(
            &minecraft,
            &version_id,
            &curseforge,
            ExportFormat::CurseForge,
        )
        .unwrap();
        let preview = super::super::inspect_import(&curseforge).unwrap();
        assert_eq!(preview.format, ImportFormat::CurseForge);
        assert_eq!(preview.loader, "Fabric");
        assert_eq!(
            archive_entry(&curseforge, "overrides/mods/example.jar"),
            b"mod bytes"
        );

        let generic = root.join("pack-generic.zip");
        export_modpack(&minecraft, &version_id, &generic, ExportFormat::GenericZip).unwrap();
        let preview = super::super::inspect_import(&generic).unwrap();
        assert_eq!(preview.format, ImportFormat::GenericZip);
        assert_eq!(preview.game_version, "1.20.1");
        assert_eq!(preview.loader, "Fabric");
        assert_eq!(archive_entry(&generic, "mods/example.jar"), b"mod bytes");
        assert_eq!(
            archive_entry(&generic, "versions/ExportTestPack/ExportTestPack.jar"),
            b"version jar"
        );
        assert!(
            !archive_entry(&generic, "versions/ExportTestPack/TLauncherAdditional.json").is_empty()
        );
        assert_eq!(
            archive_entry(
                &generic,
                "libraries/net/fabricmc/fabric-loader/0.15.11/fabric-loader-0.15.11.jar"
            ),
            b"loader bytes"
        );
        let _ = fs::remove_dir_all(root);
    }
}
