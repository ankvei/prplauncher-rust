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

pub fn missing_profile_native_files(
    minecraft_dir: &Path,
    version_id: &str,
) -> Result<usize, String> {
    validate_pack_name(version_id)?;
    let version_dir = minecraft_dir.join("versions").join(version_id);
    let metadata = read_profile_version_metadata(minecraft_dir, version_id)?;
    let libraries = metadata
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or_else(|| t("repair.error.local_no_library_list").to_owned())?;
    let libraries_dir = minecraft_dir.join("libraries");
    let mut extractions = Vec::new();
    let mut seen = HashSet::new();
    for library in libraries {
        if !library_rules_allow_windows(library) {
            continue;
        }
        let name = library
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let explicit_windows_native = name.split(':').nth(3).is_some_and(|classifier| {
            classifier.contains("natives-windows")
                && !classifier.contains("arm64")
                && !classifier.contains("aarch64")
        });
        let has_windows_native_mapping = library
            .get("natives")
            .and_then(|natives| natives.get("windows"))
            .and_then(Value::as_str)
            .is_some();
        if !explicit_windows_native && !has_windows_native_mapping {
            continue;
        }
        let (downloads, inherited_excludes) = library_download_items(library)?;
        for (download, extract_native, excludes) in downloads {
            if !extract_native {
                continue;
            }
            let archive = libraries_dir.join(library_relative_path(library, &download)?);
            if seen.insert(archive.clone()) {
                extractions.push(NativeExtraction {
                    archive,
                    excludes: excludes.or_else(|| inherited_excludes.clone()),
                });
            }
        }
    }
    Ok(count_missing_native_files(
        &extractions,
        &version_dir.join("natives"),
    ))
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
    let local_metadata = read_profile_version_metadata(minecraft_dir, version_id)?;
    let client_file_id = crate::launcher::profile_version_files(minecraft_dir, version_id)
        .map(|files| files.id)
        .or_else(|| {
            local_metadata
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| version_id.to_owned());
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
        unknown_size_files: 0,
        required_space_bytes: 0,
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
        plan_repair_client(
            minecraft_dir,
            version_id,
            &client_file_id,
            &combined,
            &mut plan,
        )?;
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
    let existing_native_archives = plan
        .native_extractions
        .iter()
        .filter(|extraction| extraction.archive.is_file())
        .cloned()
        .collect::<Vec<_>>();
    plan.missing_files = plan
        .missing_files
        .saturating_add(count_missing_native_files(
            &existing_native_archives,
            &plan.natives_dir,
        ));
    let expanded_bytes = MAX_NATIVE_EXPANDED_BYTES
        .checked_mul(plan.native_extractions.len() as u64)
        .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?;
    let estimate = estimate_download_space(&mut plan.files, expanded_bytes)?;
    plan.download_bytes = estimate.known_download_bytes;
    plan.unknown_size_files = estimate.unknown_size_files;
    plan.required_space_bytes = estimate.required_space_bytes;
    if plan.required_space_bytes > 0 {
        check_available_disk_space_for_estimate(
            minecraft_dir,
            DiskSpaceEstimate {
                known_download_bytes: plan.download_bytes,
                unknown_size_files: plan.unknown_size_files,
                required_space_bytes: plan.required_space_bytes,
            },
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

pub(super) fn enrich_local_libraries(local: &[Value], remote: &[Value]) -> Vec<Value> {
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

pub(super) fn plan_repair_additional_files(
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

pub(super) fn repair_spec_from_additional(
    version_id: &str,
    additional: &Value,
) -> Result<CreateSpec, String> {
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

pub(super) fn plan_repair_libraries(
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

pub(super) fn count_missing_native_files(
    extractions: &[NativeExtraction],
    natives_dir: &Path,
) -> usize {
    let mut missing = 0;
    let mut seen = HashSet::new();
    for extraction in extractions {
        let Ok(file) = File::open(&extraction.archive) else {
            missing += 1;
            continue;
        };
        let Ok(mut archive) = ZipArchive::new(file) else {
            missing += 1;
            continue;
        };
        for index in 0..archive.len() {
            let Ok(entry) = archive.by_index(index) else {
                missing += 1;
                break;
            };
            if entry.is_dir() {
                continue;
            }
            let Some(relative) = entry.enclosed_name() else {
                continue;
            };
            let relative_string = relative.to_string_lossy().replace('\\', "/");
            if relative_string.starts_with("META-INF/")
                || extraction
                    .excludes
                    .as_ref()
                    .is_some_and(|items| items.iter().any(|item| relative_string.starts_with(item)))
            {
                continue;
            }
            let destination = natives_dir.join(relative);
            if !seen.insert(destination.clone()) {
                continue;
            }
            let present = std::fs::metadata(&destination)
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == entry.size());
            if !present {
                missing += 1;
            }
        }
    }
    missing
}

pub(super) fn plan_repair_client(
    minecraft_dir: &Path,
    version_id: &str,
    client_file_id: &str,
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
        .join(format!("{client_file_id}.jar"));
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

pub(super) fn plan_repair_assets(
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

pub(super) fn plan_repair_runtime(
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
        let sha1 = download
            .sha1
            .as_deref()
            .ok_or_else(|| tf!("repair.error.runtime_incomplete_integrity", file = relative))?;
        if sha1.len() != 40 || download.size.is_none() {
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
        if !file_matches_download(&destination, sha1, Some(size)) {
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

pub(super) fn existing_file_matches_metadata(
    path: &Path,
    sha1: Option<&str>,
    size: Option<u64>,
) -> bool {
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

pub(super) fn queue_repair_file(job: DownloadJob, plan: &mut ProfileRepairPlan) {
    if file_matches_download(
        &job.destination,
        job.sha1.as_deref().unwrap_or_default(),
        job.size,
    ) {
        return;
    }
    plan.missing_files += 1;
    if let Some(size) = job.size {
        plan.download_bytes = plan.download_bytes.saturating_add(size);
    } else {
        plan.unknown_size_files = plan.unknown_size_files.saturating_add(1);
    }
    plan.files.push(job);
}

pub(super) fn resolve_download_integrity(download: &mut DownloadInfo) -> Result<(), String> {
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

pub(super) fn hash_from_mojang_object_url(url: &str) -> Option<String> {
    let after_package = url.split("/packages/").nth(1)?;
    let hash = after_package.split('/').next()?;
    (hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

pub(super) fn safe_runtime_relative_path(value: &str) -> Result<PathBuf, String> {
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

pub(super) fn validate_runtime_metadata_url(url: &str, host: &str) -> Result<(), String> {
    let prefix = format!("https://{host}/");
    if !url.starts_with(&prefix) {
        return Err(tf!("runtime.error.unexpected_host", url = url));
    }
    Ok(())
}

pub(super) fn file_matches_download(path: &Path, sha1: &str, size: Option<u64>) -> bool {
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

pub(super) fn hash_file_matches(path: &Path, expected: &str) -> bool {
    hash_file(path)
        .map(|actual| actual.eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}
