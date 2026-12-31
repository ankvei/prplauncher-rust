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

pub fn load_catalog() -> Result<Catalog, String> {
    let loader_types: Vec<LoaderType> = get_json(&format!(
        "{MPS_API}minecraftversiontypes?lv={TLAUNCHER_VERSION}"
    ))?;
    if loader_types.is_empty() {
        return Err(t("catalog.error.no_loader_types").to_owned());
    }
    let worker_count = loader_types.len().min(8);
    let next = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel();
    let mut responses = Vec::with_capacity(loader_types.len());
    thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let loaders = &loader_types;
            let next = &next;
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(loader) = loaders.get(index) else {
                    break;
                };
                let url = format!(
                    "{MPS_API}gameversions?minecraftVersionType={}&lv={TLAUNCHER_VERSION}",
                    loader.id
                );
                let result = get_json::<Vec<GameVersion>>(&url);
                if sender.send((loader.id, result)).is_err() {
                    break;
                }
            });
        }
        drop(sender);
        responses.extend(receiver);
    });
    let mut game_versions = HashMap::with_capacity(responses.len());
    for (loader_id, versions) in responses {
        game_versions.insert(loader_id, versions?);
    }
    Ok(Catalog {
        loader_types,
        game_versions,
    })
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

pub(super) fn fetch_optifine_html(url: &str) -> Result<String, String> {
    let url = require_https_url(url)?;
    let mut response = http_agent()
        .get(&url)
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .header("Accept-Language", "en-US,en;q=0.5")
        .header("X-Requested-With", "XMLHttpRequest")
        .call()
        .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
    let mut html = String::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_string(&mut html)
        .map_err(|error| tf!("download.error.read_response", url = url, error = error))?;
    if html.len() > MAX_JSON_BYTES {
        return Err(tf!("download.error.metadata_response_too_large", url = url));
    }
    Ok(html)
}

pub(super) fn parse_optifine_versions(html: &str, game_version: &str) -> Vec<LoaderVersion> {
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

pub(super) fn normalize_optifine_game_version(version: &str) -> String {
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
