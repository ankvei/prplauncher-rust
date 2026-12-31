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
use sha2::Sha512;
use std::io::Read;

const MAX_MRPACK_OVERRIDE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct MrpackPreview {
    pub name: String,
    pub version_id: String,
    pub game_version: String,
    pub loader: String,
    pub loader_version: String,
    pub file_count: usize,
    pub mod_count: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MrpackIndex {
    format_version: u32,
    game: String,
    name: String,
    version_id: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    slug: Option<String>,
    dependencies: HashMap<String, String>,
    #[serde(default)]
    files: Vec<MrpackFile>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MrpackFile {
    path: String,
    hashes: MrpackHashes,
    downloads: Vec<String>,
    file_size: u64,
    #[serde(default)]
    env: Option<MrpackEnvironment>,
}

#[derive(Clone, Debug, Deserialize)]
struct MrpackHashes {
    sha1: Option<String>,
    sha512: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct MrpackEnvironment {
    client: Option<String>,
}

fn client_file_supported(file: &MrpackFile) -> bool {
    match file.env.as_ref().and_then(|env| env.client.as_deref()) {
        None | Some("required") | Some("optional") => true,
        Some(_) => false,
    }
}

fn loader_dependency(index: &MrpackIndex) -> Result<(&'static str, String), String> {
    let mut found = Vec::new();
    for (key, loader) in [
        ("fabric-loader", "Fabric"),
        ("forge", "Forge"),
        ("neoforge", "NeoForge"),
        ("quilt-loader", "Quilt"),
    ] {
        if let Some(version) = index.dependencies.get(key) {
            found.push((loader, version.clone()));
        }
    }
    match found.as_slice() {
        [] => Ok(("Vanilla", "Vanilla".to_owned())),
        [(loader, version)] => Ok((*loader, version.clone())),
        _ => Err(t("mrpack.error.multiple_loaders").to_owned()),
    }
}

fn parse_index(bytes: &[u8]) -> Result<(MrpackIndex, MrpackPreview), String> {
    if bytes.len() > MAX_JSON_BYTES {
        return Err(t("mrpack.error.index_too_large").to_owned());
    }
    let index: MrpackIndex = serde_json::from_slice(bytes)
        .map_err(|error| tf!("mrpack.error.invalid_index", error = error))?;
    if index.format_version != 1 {
        return Err(tf!(
            "mrpack.error.format_version",
            version = index.format_version
        ));
    }
    if index.game != "minecraft" {
        return Err(tf!("mrpack.error.unsupported_game", game = index.game));
    }
    if index.name.trim().is_empty() || index.version_id.trim().is_empty() {
        return Err(t("mrpack.error.missing_identity").to_owned());
    }
    let game_version = index
        .dependencies
        .get("minecraft")
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .ok_or_else(|| t("mrpack.error.minecraft_dependency").to_owned())?;
    let (loader, loader_version) = loader_dependency(&index)?;
    let mut file_count = 0;
    let mut mod_count = 0;
    for file in &index.files {
        validate_relative_pack_path(&file.path)?;
        if !client_file_supported(file) {
            continue;
        }
        if file.file_size > MAX_DOWNLOAD_BYTES {
            return Err(tf!("mrpack.error.file_too_large", path = file.path));
        }
        validate_hashes(&file.hashes, &file.path)?;
        if file.downloads.is_empty() {
            return Err(tf!("mrpack.error.no_downloads", path = file.path));
        }
        file_count += 1;
        if file
            .path
            .split('/')
            .next()
            .is_some_and(|part| part.eq_ignore_ascii_case("mods"))
        {
            mod_count += 1;
        }
    }
    Ok((
        index.clone(),
        MrpackPreview {
            name: index.name.clone(),
            version_id: index.version_id.clone(),
            game_version,
            loader: loader.to_owned(),
            loader_version,
            file_count,
            mod_count,
        },
    ))
}

fn read_archive_index(
    archive: &mut ZipArchive<File>,
) -> Result<(MrpackIndex, MrpackPreview), String> {
    let entry = archive
        .by_name("modrinth.index.json")
        .map_err(|error| tf!("mrpack.error.index_missing", error = error))?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| tf!("mrpack.error.read_index", error = error))?;
    parse_index(&bytes)
}

pub(in crate::versions) fn inspect_archive(
    archive: &mut ZipArchive<File>,
) -> Result<super::ImportPreview, String> {
    let (_, preview) = read_archive_index(archive)?;
    Ok(super::ImportPreview {
        format: super::ImportFormat::Modrinth,
        name: preview.name,
        version_id: preview.version_id,
        game_version: preview.game_version,
        loader: preview.loader,
        loader_version: preview.loader_version,
        file_count: preview.file_count,
        mod_count: preview.mod_count,
        memory_mb: None,
        profiles: Vec::new(),
        selected_profile_id: None,
    })
}

pub(in crate::versions) fn validate_relative_pack_path(value: &str) -> Result<PathBuf, String> {
    let invalid = || tf!("mrpack.error.unsafe_path", path = value);
    if value.is_empty()
        || value.starts_with('/')
        || value.starts_with('\\')
        || value.contains('\\')
        || value.contains(':')
        || value.chars().any(|character| character.is_control())
    {
        return Err(invalid());
    }
    let mut path = PathBuf::new();
    for segment in value.split('/') {
        let windows_normalized = segment.trim_end_matches([' ', '.']);
        let device_name = segment
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || windows_normalized == "."
            || windows_normalized == ".."
            || windows_normalized != segment
            || segment
                .chars()
                .any(|character| matches!(character, '<' | '>' | '"' | '|' | '?' | '*'))
            || matches!(
                device_name.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        {
            return Err(invalid());
        }
        path.push(segment);
    }
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(invalid());
    }
    Ok(path)
}

fn validate_hashes(hashes: &MrpackHashes, path: &str) -> Result<(), String> {
    let valid_sha1 = hashes
        .sha1
        .as_deref()
        .is_some_and(|hash| hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let valid_sha512 = hashes
        .sha512
        .as_deref()
        .is_some_and(|hash| hash.len() == 128 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if (!valid_sha1 && hashes.sha1.is_some()) || (!valid_sha512 && hashes.sha512.is_some()) {
        return Err(tf!("mrpack.error.invalid_hash", path = path));
    }
    if !valid_sha1 && !valid_sha512 {
        return Err(tf!("mrpack.error.missing_hash", path = path));
    }
    Ok(())
}

fn resolve_create_spec(
    catalog: &Catalog,
    preview: &MrpackPreview,
    name: &str,
    use_launcher_memory: bool,
    memory_mb: u32,
    tl_skin_cape: bool,
) -> Result<CreateSpec, String> {
    validate_pack_name(name)?;
    let loader = if preview.loader == "Vanilla" {
        LoaderType {
            id: 0,
            name: "Vanilla".to_owned(),
        }
    } else {
        catalog
            .loader_types
            .iter()
            .find(|loader| loader.name.eq_ignore_ascii_case(&preview.loader))
            .cloned()
            .ok_or_else(|| tf!("mrpack.error.loader_unavailable", loader = preview.loader))?
    };
    let game_version = if preview.loader == "Vanilla" {
        catalog
            .game_versions
            .values()
            .flatten()
            .find(|game| game.name == preview.game_version)
            .cloned()
    } else {
        catalog
            .game_versions
            .get(&loader.id)
            .and_then(|versions| {
                versions
                    .iter()
                    .find(|game| game.name == preview.game_version)
            })
            .cloned()
    }
    .ok_or_else(|| {
        tf!(
            "mrpack.error.game_unavailable",
            game = preview.game_version,
            loader = preview.loader
        )
    })?;
    let loader_version = if loader.id == 0 || preview.loader == "Vanilla" {
        LoaderVersion {
            id: 0,
            name: "Vanilla".to_owned(),
            maturity: None,
        }
    } else {
        load_loader_versions(&game_version, &loader)?
            .into_iter()
            .find(|version| version.name == preview.loader_version)
            .ok_or_else(|| {
                tf!(
                    "mrpack.error.loader_version_unavailable",
                    loader = preview.loader,
                    version = preview.loader_version,
                    game = preview.game_version
                )
            })?
    };
    Ok(CreateSpec {
        name: name.trim().to_owned(),
        loader_type: loader,
        game_version,
        loader_version,
        use_launcher_memory,
        memory_mb,
        tl_skin_cape,
    })
}

pub fn install_mrpack<F>(
    minecraft_dir: &Path,
    archive_path: &Path,
    name_override: Option<&str>,
    use_launcher_memory: bool,
    memory_mb: u32,
    tl_skin_cape: bool,
    mut progress: F,
) -> Result<String, String>
where
    F: FnMut(InstallProgress),
{
    let file = File::open(archive_path).map_err(|error| {
        tf!(
            "mrpack.error.open_archive",
            path = archive_path.display(),
            error = error
        )
    })?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| tf!("mrpack.error.invalid_archive", error = error))?;
    let (index, preview) = read_archive_index(&mut archive)?;
    let catalog = load_catalog()?;
    let name = name_override.unwrap_or(&index.name);
    let spec = resolve_create_spec(
        &catalog,
        &preview,
        name,
        use_launcher_memory,
        memory_mb,
        tl_skin_cape,
    )?;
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

    let result = (|| {
        create_modpack_inner(minecraft_dir, &stage_dir, &spec, &mut progress)?;
        let client_files = index
            .files
            .iter()
            .filter(|file| client_file_supported(file))
            .collect::<Vec<_>>();
        let file_total = client_files.len();
        for (file_index, pack_file) in client_files.into_iter().enumerate() {
            check_install_cancelled()?;
            let relative = validate_relative_pack_path(&pack_file.path)?;
            let destination = stage_dir.join(relative);
            download_mrpack_file(
                pack_file,
                &destination,
                file_total,
                file_index + 1,
                &mut progress,
            )?;
        }
        extract_overrides(&mut archive, &stage_dir, "overrides/")?;
        extract_overrides(&mut archive, &stage_dir, "client-overrides/")?;
        write_basic_modpack_files(&stage_dir)?;
        let modrinth_marker_dir = stage_dir.join(".prplauncher");
        fs::create_dir_all(&modrinth_marker_dir)
            .map_err(|error| tf!("download.error.create_folder", error = error))?;
        crate::launcher::write_json_atomically(
            &modrinth_marker_dir.join("modrinth.json"),
            &json!({
                "project_id": index.project_id.as_deref().unwrap_or_default(),
                "slug": index.slug.as_deref().unwrap_or_default(),
                "title": index.name,
                "version_label": index.version_id,
                "source_version_id": index.version_id,
            }),
        )?;
        let metadata_path = stage_dir.join(format!("{}.json", spec.name));
        let jar_path = stage_dir.join(format!("{}.jar", spec.name));
        if !metadata_path.is_file() || !jar_path.is_file() || !stage_dir.join("natives").is_dir() {
            return Err(t("install.error.final_validation").to_owned());
        }
        if final_dir.exists() {
            return Err(tf!("install.error.version_exists", name = spec.name));
        }
        check_install_cancelled()?;
        fs::rename(&stage_dir, &final_dir)
            .map_err(|error| tf!("install.error.finalize_pack_folder", error = error))?;
        notify(
            &mut progress,
            t("progress.stage.complete"),
            1,
            1,
            &tf!("progress.detail.installed", name = spec.name),
        );
        Ok(spec.name.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    result
}

fn download_mrpack_file<F>(
    pack_file: &MrpackFile,
    destination: &Path,
    total: usize,
    index: usize,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    validate_hashes(&pack_file.hashes, &pack_file.path)?;
    if pack_file.file_size > MAX_DOWNLOAD_BYTES {
        return Err(tf!("mrpack.error.file_too_large", path = pack_file.path));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| t("download.error.no_parent_folder").to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let mut errors = Vec::new();
    for url in &pack_file.downloads {
        check_install_cancelled()?;
        let url = match validate_mrpack_url(url) {
            Ok(url) => url,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let temporary = destination.with_file_name(format!(
            ".{}.mrpack.{}.{}.part",
            destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            std::process::id(),
            unique_suffix()
        ));
        let attempt = (|| {
            let mut response = http_agent()
                .get(&url)
                .header(
                    "User-Agent",
                    "prplauncher/0.1.0 (Modrinth modpack installer)",
                )
                .call()
                .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
            let advertised_size = response
                .headers()
                .get("content-length")
                .and_then(|header| header.to_str().ok())
                .and_then(|size| size.parse::<u64>().ok());
            if advertised_size.is_some_and(|size| size > MAX_DOWNLOAD_BYTES) {
                return Err(tf!("download.error.too_large", url = url));
            }
            let mut output = File::create(&temporary)
                .map_err(|error| tf!("download.error.create_temp", error = error))?;
            let mut sha1 = Sha1::new();
            let mut sha512 = Sha512::new();
            let mut reader = response.body_mut().as_reader();
            let mut downloaded = 0u64;
            let mut last_reported = 0u64;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                check_install_cancelled()?;
                let count = reader
                    .read(&mut buffer)
                    .map_err(|error| tf!("download.error.interrupted", url = url, error = error))?;
                if count == 0 {
                    break;
                }
                downloaded = downloaded.saturating_add(count as u64);
                if downloaded > pack_file.file_size || downloaded > MAX_DOWNLOAD_BYTES {
                    return Err(tf!("download.error.size_exceeds", url = url));
                }
                output
                    .write_all(&buffer[..count])
                    .map_err(|error| tf!("download.error.write", error = error))?;
                sha1.update(&buffer[..count]);
                sha512.update(&buffer[..count]);
                if downloaded.saturating_sub(last_reported) >= 1024 * 1024 {
                    notify(
                        progress,
                        t("progress.stage.mrpack_files"),
                        index.saturating_sub(1),
                        total,
                        &tf!(
                            "mrpack.progress.bytes",
                            file = pack_file.path,
                            downloaded = downloaded,
                            total = pack_file.file_size
                        ),
                    );
                    last_reported = downloaded;
                }
            }
            output
                .flush()
                .map_err(|error| tf!("download.error.flush", error = error))?;
            drop(output);
            if downloaded != pack_file.file_size {
                return Err(tf!("download.error.size_mismatch", url = url));
            }
            let actual_sha1 = format_sha1(sha1.finalize().as_slice());
            let actual_sha512 = format_sha512(sha512.finalize().as_slice());
            if pack_file
                .hashes
                .sha1
                .as_deref()
                .is_some_and(|expected| !actual_sha1.eq_ignore_ascii_case(expected))
                || pack_file
                    .hashes
                    .sha512
                    .as_deref()
                    .is_some_and(|expected| !actual_sha512.eq_ignore_ascii_case(expected))
            {
                return Err(tf!("mrpack.error.hash_mismatch", path = pack_file.path));
            }
            finalize_download_file(&temporary, destination)
                .map_err(|error| tf!("download.error.finalize", error = error))?;
            Ok(())
        })();
        match attempt {
            Ok(()) => {
                notify(
                    progress,
                    t("progress.stage.mrpack_files"),
                    index,
                    total,
                    &tf!("download.detail.verified", file = pack_file.path),
                );
                return Ok(());
            }
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                errors.push(format!("{url}: {error}"));
            }
        }
    }
    Err(tf!(
        "mrpack.error.all_downloads_failed",
        path = pack_file.path,
        errors = errors.join("\n")
    ))
}

fn validate_mrpack_url(url: &str) -> Result<String, String> {
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(tf!("file.error.https_only", url = url));
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.is_empty()
        || host.contains('@')
        || url.chars().any(char::is_whitespace)
        || url.contains('\\')
    {
        return Err(tf!("mrpack.error.invalid_url", url = url));
    }
    Ok(url.to_owned())
}

fn format_sha512(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn extract_overrides(
    archive: &mut ZipArchive<File>,
    destination: &Path,
    prefix: &str,
) -> Result<(), String> {
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        check_install_cancelled()?;
        let entry = archive
            .by_index(index)
            .map_err(|error| tf!("mrpack.error.read_archive_entry", error = error))?;
        let entry_name = entry.name().to_owned();
        let Some(relative_name) = entry_name.strip_prefix(prefix) else {
            continue;
        };
        let relative_name = relative_name.trim_end_matches('/');
        if relative_name.is_empty() {
            continue;
        }
        let relative = validate_relative_pack_path(relative_name)?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(tf!("mrpack.error.symlink", path = entry_name));
        }
        let output = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output)
                .map_err(|error| tf!("download.error.create_folder", error = error))?;
            continue;
        }
        let remaining = MAX_MRPACK_OVERRIDE_BYTES.saturating_sub(expanded);
        if entry.size() > remaining {
            return Err(tf!("mrpack.error.overrides_too_large", prefix = prefix));
        }
        let expected_size = entry.size();
        let parent = output
            .parent()
            .ok_or_else(|| tf!("mrpack.error.unsafe_path", path = entry_name))?;
        fs::create_dir_all(parent)
            .map_err(|error| tf!("download.error.create_folder", error = error))?;
        let temporary = output.with_file_name(format!(
            ".{}.override.{}.part",
            output.file_name().unwrap_or_default().to_string_lossy(),
            unique_suffix()
        ));
        let result = (|| {
            let mut file = File::create(&temporary)
                .map_err(|error| tf!("download.error.create_temp", error = error))?;
            let copied = copy_with_install_cancellation(
                &mut entry.take(remaining.saturating_add(1)),
                &mut file,
            )
            .map_err(|error| {
                tf!(
                    "mrpack.error.extract_override",
                    path = entry_name,
                    error = error
                )
            })?;
            if copied > remaining {
                return Err(tf!("mrpack.error.overrides_too_large", prefix = prefix));
            }
            if copied != expected_size {
                return Err(tf!(
                    "mrpack.error.extract_override",
                    path = entry_name,
                    error = "size mismatch"
                ));
            }
            expanded = expanded.saturating_add(copied);
            check_install_cancelled()?;
            file.flush()
                .map_err(|error| tf!("download.error.flush", error = error))?;
            finalize_download_file(&temporary, &output)
                .map_err(|error| tf!("download.error.finalize", error = error))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = r#"{
      "formatVersion": 1,
      "game": "minecraft",
      "name": "Example Pack",
      "versionId": "1.0.0",
      "dependencies": {"minecraft": "1.20.1", "fabric-loader": "0.15.0"},
      "files": [
        {"path":"mods/required.jar","hashes":{"sha1":"0000000000000000000000000000000000000000"},"downloads":["https://example.invalid/required.jar"],"fileSize":12,"env":{"client":"required"}},
        {"path":"mods/optional.jar","hashes":{"sha512":"00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"},"downloads":["https://example.invalid/optional.jar"],"fileSize":12,"env":{"client":"optional"}},
        {"path":"mods/unsupported.jar","hashes":{"sha1":"0000000000000000000000000000000000000000"},"downloads":["https://example.invalid/unsupported.jar"],"fileSize":12,"env":{"client":"unsupported"}},
        {"path":"config/example.toml","hashes":{"sha1":"0000000000000000000000000000000000000000"},"downloads":["https://example.invalid/config.toml"],"fileSize":12}
      ]
    }"#;

    #[test]
    fn parses_manifest_and_filters_unsupported_client_files() {
        let (index, preview) = parse_index(INDEX.as_bytes()).unwrap();
        assert_eq!(preview.name, "Example Pack");
        assert_eq!(preview.game_version, "1.20.1");
        assert_eq!(preview.loader, "Fabric");
        assert_eq!(preview.loader_version, "0.15.0");
        assert_eq!(preview.file_count, 3);
        assert_eq!(preview.mod_count, 2);
        assert_eq!(
            index
                .files
                .iter()
                .filter(|file| client_file_supported(file))
                .count(),
            3
        );
    }

    #[test]
    fn maps_all_supported_loader_dependency_keys() {
        for (key, expected) in [
            ("fabric-loader", "Fabric"),
            ("forge", "Forge"),
            ("neoforge", "NeoForge"),
            ("quilt-loader", "Quilt"),
        ] {
            let value = format!(
                r#"{{"formatVersion":1,"game":"minecraft","name":"Pack","versionId":"1","dependencies":{{"minecraft":"1.20.1","{key}":"2.0"}}}}"#
            );
            let (_, preview) = parse_index(value.as_bytes()).unwrap();
            assert_eq!(preview.loader, expected);
        }
        let vanilla = INDEX.replace(", \"fabric-loader\": \"0.15.0\"", "");
        let (_, preview) = parse_index(vanilla.as_bytes()).unwrap();
        assert_eq!(preview.loader, "Vanilla");
    }

    #[test]
    fn rejects_zip_slip_and_absolute_paths() {
        for path in [
            "../outside",
            "mods/../../outside",
            "/absolute",
            "C:/outside",
            "mods\\..\\outside",
            "mods/file:stream",
        ] {
            assert!(
                validate_relative_pack_path(path).is_err(),
                "accepted {path}"
            );
        }
        assert!(validate_relative_pack_path("mods/sodium.jar").is_ok());
    }
}
