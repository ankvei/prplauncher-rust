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

pub(super) fn create_modpack_inner<F>(
    minecraft_dir: &Path,
    stage_dir: &Path,
    spec: &CreateSpec,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    create_modpack_inner_with_reserve(
        minecraft_dir,
        stage_dir,
        spec,
        progress,
        DiskSpaceEstimate::default(),
    )
}

pub(super) fn create_modpack_inner_with_reserve<F>(
    minecraft_dir: &Path,
    stage_dir: &Path,
    spec: &CreateSpec,
    progress: &mut F,
    reserved_estimate: DiskSpaceEstimate,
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
    let client: DownloadInfo = serde_json::from_value(
        loader_metadata
            .get("downloads")
            .and_then(|downloads| downloads.get("client"))
            .cloned()
            .ok_or_else(|| t("install.error.no_client_jar").to_owned())?,
    )
    .map_err(|error| tf!("catalog.error.client_metadata", error = error))?;
    let client_dest = stage_dir.join(format!("{}.jar", spec.name));
    let mut client_job = DownloadJob {
        url: client.url,
        destination: client_dest.clone(),
        sha1: client.sha1,
        size: client.size,
        detail: t("detail.minecraft_client_jar").to_owned(),
        native_excludes: None,
    };

    let mut asset_index: AssetIndexInfo = serde_json::from_value(
        loader_metadata
            .get("assetIndex")
            .cloned()
            .ok_or_else(|| t("install.error.no_asset_index").to_owned())?,
    )
    .map_err(|error| tf!("install.error.asset_index_metadata", error = error))?;
    if asset_index.sha1.is_none() {
        asset_index.sha1 = hash_from_mojang_object_url(&asset_index.url);
    }
    let assets_dir = minecraft_dir.join("assets");
    let asset_index_dest = assets_dir
        .join("indexes")
        .join(format!("{}.json", asset_index.id));
    let index_cached = asset_index
        .sha1
        .as_deref()
        .is_some_and(|sha1| file_matches_download(&asset_index_dest, sha1, asset_index.size));
    let (index, index_bytes): (AssetIndex, Option<Vec<u8>>) = if index_cached {
        let bytes = fs::read(&asset_index_dest).map_err(|error| {
            tf!(
                "file.error.read",
                path = asset_index_dest.display(),
                error = error
            )
        })?;
        let index = serde_json::from_slice(&bytes)
            .map_err(|error| tf!("repair.error.asset_index_invalid_json", error = error))?;
        asset_index.size = Some(bytes.len() as u64);
        (index, None)
    } else {
        let bytes = get_bytes(
            &asset_index.url,
            asset_index.sha1.as_deref(),
            asset_index.size,
            t("progress.stage.asset_index_metadata"),
            &mut |_| {},
        )?;
        if asset_index.sha1.is_none() {
            asset_index.sha1 = Some(format_sha1(&bytes));
        }
        asset_index.size = Some(bytes.len() as u64);
        let index = serde_json::from_slice(&bytes)
            .map_err(|error| tf!("repair.error.asset_index_invalid_json", error = error))?;
        (index, Some(bytes))
    };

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
    let mut asset_jobs: Vec<DownloadJob> = unique_assets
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

    let mut install_spec = spec.clone();
    let mut skin_preflight = if spec.tl_skin_cape {
        match plan_skin_cape_downloads(minecraft_dir, stage_dir, spec, &libraries)? {
            Some(preflight) => Some(preflight),
            None => {
                disable_skin_cape_for_unsupported_loader(&mut install_spec);
                progress(InstallProgress {
                    stage: t("progress.stage.skin_mod_unavailable").to_owned(),
                    completed: 0,
                    total: 1,
                    detail: tf!(
                        "install.warning.skin_mod_skipped",
                        loader = spec.loader_type.name,
                        game = spec.game_version.name
                    ),
                    fraction: 0.0,
                });
                None
            }
        }
    } else {
        None
    };
    let mut preflight_jobs = library_jobs
        .iter()
        .map(clone_download_job)
        .collect::<Vec<_>>();
    preflight_jobs.extend(native_jobs.iter().map(|(_, job)| clone_download_job(job)));
    preflight_jobs.push(clone_download_job(&client_job));
    preflight_jobs.push(DownloadJob {
        url: asset_index.url.clone(),
        destination: asset_index_dest.clone(),
        sha1: asset_index.sha1.clone(),
        size: asset_index.size,
        detail: t("detail.minecraft_asset_index").to_owned(),
        native_excludes: None,
    });
    preflight_jobs.extend(asset_jobs.iter().map(clone_download_job));
    if let Some(skin_preflight) = &skin_preflight {
        preflight_jobs.extend(skin_preflight.jobs.iter().map(clone_download_job));
    }
    let expanded_bytes = MAX_NATIVE_EXPANDED_BYTES
        .checked_mul(native_jobs.len() as u64)
        .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?;
    let install_estimate = estimate_download_space(&mut preflight_jobs, expanded_bytes)?;
    let estimated_sizes = preflight_jobs
        .iter()
        .map(|job| (job.destination.clone(), job.size))
        .collect::<HashMap<_, _>>();
    for job in &mut library_jobs {
        if let Some(size) = estimated_sizes.get(&job.destination) {
            job.size = *size;
        }
    }
    for (destination, job) in &mut native_jobs {
        if let Some(size) = estimated_sizes.get(destination) {
            job.size = *size;
        }
    }
    if let Some(size) = estimated_sizes.get(&client_job.destination) {
        client_job.size = *size;
    }
    for job in &mut asset_jobs {
        if let Some(size) = estimated_sizes.get(&job.destination) {
            job.size = *size;
        }
    }
    if let Some(skin_preflight) = &mut skin_preflight {
        for job in &mut skin_preflight.jobs {
            if let Some(size) = estimated_sizes.get(&job.destination) {
                job.size = *size;
            }
        }
    }
    let combined_estimate = DiskSpaceEstimate {
        known_download_bytes: install_estimate
            .known_download_bytes
            .checked_add(reserved_estimate.known_download_bytes)
            .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
        unknown_size_files: install_estimate
            .unknown_size_files
            .checked_add(reserved_estimate.unknown_size_files)
            .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
        required_space_bytes: install_estimate
            .required_space_bytes
            .checked_add(reserved_estimate.required_space_bytes)
            .ok_or_else(|| t("disk.error.estimate_overflow").to_owned())?,
    };
    check_available_disk_space_for_estimate(minecraft_dir, combined_estimate)?;

    fs::create_dir_all(&libraries_dir)
        .map_err(|error| tf!("install.error.create_libraries_folder", error = error))?;
    fs::create_dir_all(&natives_dir)
        .map_err(|error| tf!("repair.error.create_natives_folder", error = error))?;
    if let Some(skin_preflight) = &skin_preflight {
        download_files_parallel(
            skin_preflight.jobs.iter().map(clone_download_job).collect(),
            t("progress.stage.skin_mod"),
            progress,
        )?;
    }
    let mut all_library_jobs = library_jobs;
    all_library_jobs.extend(native_jobs.iter().map(|(_, job)| clone_download_job(job)));
    download_files_parallel(all_library_jobs, t("progress.stage.libraries"), progress)?;
    for (archive, job) in native_jobs {
        extract_natives(&archive, &natives_dir, job.native_excludes.as_deref())?;
    }

    download_to_file(
        &client_job.url,
        &client_job.destination,
        client_job.sha1.as_deref(),
        client_job.size,
        DownloadProgress {
            stage: t("progress.stage.minecraft_client"),
            index: 0,
            total: 1,
        },
        progress,
    )?;
    if let Some(bytes) = index_bytes {
        notify(
            progress,
            t("progress.stage.asset_index"),
            0,
            1,
            t("detail.minecraft_asset_index"),
        );
        write_bytes_atomically(&asset_index_dest, &bytes)?;
        notify(
            progress,
            t("progress.stage.asset_index"),
            1,
            1,
            t("detail.minecraft_asset_index"),
        );
    }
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
    write_tlauncher_additional(stage_dir, &install_spec, additional_files.as_ref())?;
    write_basic_modpack_files(stage_dir)?;
    if install_spec.tl_skin_cape {
        let metadata = skin_preflight.map(|preflight| preflight.metadata);
        set_tl_skin_cape_in_pack_dir_with_metadata(stage_dir, true, false, metadata)?;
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

fn disable_skin_cape_for_unsupported_loader(spec: &mut CreateSpec) {
    spec.tl_skin_cape = false;
}

pub(super) fn clone_download_job(job: &DownloadJob) -> DownloadJob {
    DownloadJob {
        url: job.url.clone(),
        destination: job.destination.clone(),
        sha1: job.sha1.clone(),
        size: job.size,
        detail: job.detail.clone(),
        native_excludes: job.native_excludes.clone(),
    }
}

pub(super) fn library_rules_allow_windows(library: &Value) -> bool {
    if library
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(crate::launcher::is_unsupported_windows_native_classifier)
    {
        return false;
    }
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

pub(super) fn library_download_items(library: &Value) -> Result<LibraryDownloadItems, String> {
    let name = library
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| t("library.error.no_coordinate").to_owned())?;
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return Err(tf!("library.error.invalid_coordinate", name = name));
    }
    if crate::launcher::is_unsupported_windows_native_classifier(name) {
        return Ok((Vec::new(), None));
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
        let native_classifier = library
            .get("natives")
            .and_then(|natives| natives.get("windows"))
            .and_then(Value::as_str);
        if let Some(artifact) = parse_download_info(artifacts.cloned()) {
            result.push((artifact, false, extract_excludes.clone()));
        } else if native_classifier.is_none() {
            let artifact = fallback_library_download(library, parts.get(3).copied())?;
            result.push((artifact, false, extract_excludes.clone()));
        }

        if let Some(native_classifier) = native_classifier {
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

pub(super) fn parse_download_info(value: Option<Value>) -> Option<DownloadInfo> {
    value.and_then(|value| serde_json::from_value(value).ok())
}

pub(super) fn parse_classifier_download(
    library: &Value,
    classifier: &str,
) -> Result<DownloadInfo, String> {
    let selected = library
        .get("downloads")
        .and_then(|downloads| downloads.get("classifiers"))
        .and_then(|classifiers| classifiers.get(classifier))
        .cloned();
    parse_download_info(selected)
        .ok_or_else(|| t("library.error.no_classifier_download").to_owned())
}

pub(super) fn fallback_library_download(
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

pub(super) fn library_relative_path(
    library: &Value,
    download: &DownloadInfo,
) -> Result<PathBuf, String> {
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

pub(super) fn merge_version_metadata(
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
            if let Some(target) = arguments.get_mut(kind).and_then(Value::as_array_mut) {
                target.extend(additions.into_iter().map(normalize_argument));
            } else {
                arguments[kind] =
                    Value::Array(additions.into_iter().map(normalize_argument).collect());
            }
        }
    }
    if let Some(loader_legacy) = loader.get("minecraftArguments").and_then(Value::as_str) {
        merge_legacy_loader_arguments(&mut arguments, loader_legacy);
    }
    combined["arguments"] = arguments;
    if let Some(object) = combined.as_object_mut() {
        object.remove("minecraftArguments");
    }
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
            "minecraftArguments",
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

pub(super) fn normalize_metadata_arguments(metadata: &mut Value) {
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

pub(super) fn normalize_argument_array(arguments: &mut Value, kind: &str) {
    let values = arguments
        .get(kind)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    arguments[kind] = Value::Array(values.into_iter().map(normalize_argument).collect());
}

pub(super) fn normalize_argument(value: Value) -> Value {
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

pub(super) fn split_legacy_arguments(input: &str) -> Vec<Value> {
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

pub(super) fn argument_values(arguments: &Value, kind: &str) -> Vec<String> {
    arguments
        .get(kind)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|argument| {
            if let Some(value) = argument.as_str() {
                vec![value.to_owned()]
            } else {
                argument
                    .get("values")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            }
        })
        .collect()
}

fn merge_legacy_loader_arguments(arguments: &mut Value, loader_legacy: &str) {
    let loader_tokens = split_legacy_arguments(loader_legacy)
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    if loader_tokens.is_empty() {
        return;
    }
    let base_tokens = argument_values(arguments, "game");
    let additions = crate::launcher::legacy_argument_additions(&base_tokens, &loader_tokens);
    let Some(game_arguments) = arguments.get_mut("game").and_then(Value::as_array_mut) else {
        return;
    };
    game_arguments.extend(additions.into_iter().map(Value::String));
}

pub(super) fn deduplicate_libraries(libraries: &mut Vec<Value>) {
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

pub(super) fn take_tlauncher_additional_files(metadata: &mut Value) -> Option<Value> {
    let object = metadata.as_object_mut()?;
    if object.get("additionalFiles").is_some_and(Value::is_array) {
        object.remove("additionalFiles")
    } else {
        None
    }
}

pub(super) fn tlauncher_additional_value(
    spec: &CreateSpec,
    additional_files: Option<&Value>,
) -> Value {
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

pub(super) fn write_tlauncher_additional(
    stage_dir: &Path,
    spec: &CreateSpec,
    additional_files: Option<&Value>,
) -> Result<(), String> {
    let additional = tlauncher_additional_value(spec, additional_files);
    write_json_atomically(&stage_dir.join("TLauncherAdditional.json"), &additional)
}

pub(super) fn write_basic_modpack_files(stage_dir: &Path) -> Result<(), String> {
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

pub(crate) fn validate_pack_name(name: &str) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_skin_cape_fallback_does_not_enable_skin_fields_in_profile() {
        let mut spec = CreateSpec {
            name: "neoforge-test".to_owned(),
            loader_type: LoaderType {
                id: 8,
                name: "NeoForge".to_owned(),
            },
            game_version: GameVersion {
                id: 1,
                name: "1.20.4".to_owned(),
            },
            loader_version: LoaderVersion {
                id: 2,
                name: "20.4.253".to_owned(),
                maturity: None,
            },
            use_launcher_memory: true,
            memory_mb: 4096,
            tl_skin_cape: true,
        };

        disable_skin_cape_for_unsupported_loader(&mut spec);
        let additional = tlauncher_additional_value(&spec, None);

        assert_eq!(additional["activateSkinCapeForUserVersion"], false);
        assert_eq!(additional["skinVersion"], false);
        assert!(additional["modpack"]["version"]["mods"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}
