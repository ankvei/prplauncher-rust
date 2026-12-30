use super::*;
use serde_json::Value;
use std::io::Read;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportFormat {
    Modrinth,
    MultiMc,
    CurseForge,
    GenericZip,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportProfile {
    pub id: String,
    pub game_version: String,
    pub loader: String,
    pub loader_version: String,
}

#[derive(Clone, Debug)]
pub struct ImportPreview {
    pub format: ImportFormat,
    pub name: String,
    pub version_id: String,
    pub game_version: String,
    pub loader: String,
    pub loader_version: String,
    pub file_count: usize,
    pub mod_count: usize,
    pub memory_mb: Option<u32>,
    pub profiles: Vec<ImportProfile>,
    pub selected_profile_id: Option<String>,
}

#[derive(Clone, Debug)]
struct ParsedPack {
    preview: ImportPreview,
    root: String,
    kind: ImportFormat,
}

const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EXTRACT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const CURSEFORGE_API_DEFAULT_BASE: &str = "https://api.curseforge.com";
const GENERIC_DIRS: &[&str] = &["mods", "config", "shaderpacks", "resourcepacks"];
const COPY_DIRS: &[&str] = &[
    "mods",
    "config",
    "resourcepacks",
    "shaderpacks",
    "kubejs",
    "scripts",
    "saves",
];

pub fn curseforge_proxy_configured() -> bool {
    option_env!("PRP_CF_PROXY_URL").is_some_and(|url| !url.trim().is_empty())
}

fn curseforge_api_base() -> &'static str {
    option_env!("PRP_CF_PROXY_URL")
        .filter(|url| !url.trim().is_empty())
        .unwrap_or(CURSEFORGE_API_DEFAULT_BASE)
}

fn curseforge_api_url(base: &str, path: &str) -> String {
    format!("{}/v1/{path}", base.trim_end_matches('/'))
}

fn archive_root(archive: &mut ZipArchive<File>) -> String {
    let mut roots = HashSet::new();
    let mut has_root_file = false;
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let name = entry.name().replace('\\', "/");
        let name = name.trim_start_matches('/');
        if let Some((first, rest)) = name.split_once('/') {
            if !first.is_empty() && !rest.is_empty() {
                roots.insert(first.to_owned());
            }
        } else if !name.is_empty() {
            has_root_file = true;
        }
    }
    if !has_root_file && roots.len() == 1 {
        let root = roots.into_iter().next().unwrap_or_default();
        let is_content_folder = [
            "mods",
            "config",
            "shaderpacks",
            "resourcepacks",
            "saves",
            "overrides",
            "minecraft",
            ".minecraft",
            "versions",
            "libraries",
        ]
        .iter()
        .any(|known| root.eq_ignore_ascii_case(known));
        if is_content_folder {
            String::new()
        } else {
            format!("{root}/")
        }
    } else {
        String::new()
    }
}

fn entry_exists(archive: &mut ZipArchive<File>, path: &str) -> bool {
    archive
        .file_names()
        .any(|name| name == path || name.starts_with(&format!("{path}/")))
}

fn read_archive_json(archive: &mut ZipArchive<File>, path: &str) -> Result<Value, String> {
    let entry = archive
        .by_name(path)
        .map_err(|error| format!("{path}: {error}"))?;
    if entry.size() > MAX_MANIFEST_BYTES {
        return Err(format!("Manifest is too large: {path}"));
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| format!("Invalid {path}: {error}"))
}

fn nonempty_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_multimc(archive: &mut ZipArchive<File>, root: &str) -> Result<ImportPreview, String> {
    let pack_path = format!("{root}mmc-pack.json");
    let manifest = read_archive_json(archive, &pack_path)?;
    let components = manifest
        .get("components")
        .and_then(Value::as_array)
        .ok_or("mmc-pack.json has no components array")?;
    let mut game = None;
    let mut loader = ("Vanilla".to_owned(), "Vanilla".to_owned());
    for component in components {
        let uid = nonempty_string(component, "uid").unwrap_or_default();
        let version = nonempty_string(component, "version").unwrap_or_default();
        match uid.as_str() {
            "net.minecraft" => game = Some(version),
            "net.minecraftforge" => loader = ("Forge".to_owned(), version),
            "net.neoforged" => loader = ("NeoForge".to_owned(), version),
            "net.fabricmc.fabric-loader" => loader = ("Fabric".to_owned(), version),
            "org.quiltmc.quilt-loader" => loader = ("Quilt".to_owned(), version),
            _ => {}
        }
    }
    let game_version = game
        .filter(|v| !v.is_empty())
        .ok_or("mmc-pack.json does not specify net.minecraft")?;
    let cfg_path = format!("{root}instance.cfg");
    let (mut name, memory_mb) = if let Ok(entry) = archive.by_name(&cfg_path) {
        let mut content = String::new();
        entry
            .take(1024 * 1024)
            .read_to_string(&mut content)
            .map_err(|e| e.to_string())?;
        parse_instance_cfg(&content)
    } else {
        (String::new(), None)
    };
    if name.is_empty() {
        name = "Imported MultiMC pack".to_owned();
    }
    let game_folder = [format!("{root}.minecraft"), format!("{root}minecraft")]
        .into_iter()
        .find(|folder| entry_exists(archive, folder))
        .unwrap_or_default();
    let count = archive
        .file_names()
        .filter(|n| n.starts_with(&game_folder) && !n.ends_with('/'))
        .count();
    Ok(ImportPreview {
        format: ImportFormat::MultiMc,
        version_id: name.clone(),
        name,
        game_version,
        loader: loader.0,
        loader_version: loader.1,
        file_count: count,
        mod_count: 0,
        memory_mb,
        profiles: Vec::new(),
        selected_profile_id: None,
    })
}

fn parse_instance_cfg(text: &str) -> (String, Option<u32>) {
    let mut values = HashMap::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
    {
        if let Some((key, value)) = line.split_once('=') {
            values.insert(key.trim(), value.trim());
        }
    }
    let name = values.get("name").copied().unwrap_or_default().to_owned();
    let memory = (values.get("OverrideMemory") == Some(&"true"))
        .then(|| {
            values
                .get("MaxMemAlloc")
                .and_then(|v| v.parse::<u32>().ok())
        })
        .flatten()
        .filter(|v| (512..=16247).contains(v));
    (name, memory)
}

fn parse_curseforge(archive: &mut ZipArchive<File>, root: &str) -> Result<ImportPreview, String> {
    let path = format!("{root}manifest.json");
    let manifest = read_archive_json(archive, &path)?;
    if manifest.get("manifestType").and_then(Value::as_str) != Some("minecraftModpack") {
        return Err("manifest.json is not a CurseForge Minecraft modpack manifest".to_owned());
    }
    let mc = manifest
        .get("minecraft")
        .ok_or("CurseForge manifest has no minecraft section")?;
    let game_version =
        nonempty_string(mc, "version").ok_or("CurseForge manifest has no Minecraft version")?;
    let loader = mc
        .get("modLoaders")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .filter(|item| item.get("primary").and_then(Value::as_bool) == Some(true))
                .chain(
                    list.iter()
                        .filter(|item| item.get("primary").and_then(Value::as_bool) != Some(true)),
                )
                .find_map(|item| {
                    let id = nonempty_string(item, "id")?;
                    let (kind, version) = id.split_once('-')?;
                    let label = match kind.to_ascii_lowercase().as_str() {
                        "forge" => "Forge",
                        "neoforge" => "NeoForge",
                        "fabric" => "Fabric",
                        "quilt" => "Quilt",
                        _ => return None,
                    };
                    Some((label.to_owned(), version.to_owned()))
                })
        })
        .unwrap_or_else(|| ("Vanilla".to_owned(), "Vanilla".to_owned()));
    let files = manifest
        .get("files")
        .and_then(Value::as_array)
        .ok_or("CurseForge manifest has no files list")?;
    let name =
        nonempty_string(&manifest, "name").unwrap_or_else(|| "Imported CurseForge pack".to_owned());
    Ok(ImportPreview {
        format: ImportFormat::CurseForge,
        name: name.clone(),
        version_id: name,
        game_version,
        loader: loader.0,
        loader_version: loader.1,
        file_count: files.len(),
        mod_count: files.len(),
        memory_mb: None,
        profiles: Vec::new(),
        selected_profile_id: None,
    })
}

fn profile_strings(value: &Value, output: &mut Vec<String>) {
    match value {
        Value::String(value) => output.push(value.clone()),
        Value::Array(values) => values
            .iter()
            .for_each(|value| profile_strings(value, output)),
        Value::Object(values) => values
            .values()
            .for_each(|value| profile_strings(value, output)),
        _ => {}
    }
}

fn parse_profile_json(value: &Value, id_hint: &str) -> Option<ImportProfile> {
    let id = nonempty_string(value, "id")?;
    if id != id_hint {
        return None;
    }
    let libraries = value.get("libraries").and_then(Value::as_array);
    let mut game_version = nonempty_string(value, "inheritsFrom");
    let mut loader = ("Vanilla".to_owned(), "Vanilla".to_owned());
    if let Some(libraries) = libraries {
        for library in libraries
            .iter()
            .filter_map(|library| library.get("name").and_then(Value::as_str))
        {
            let (name, version) =
                if let Some(version) = library.strip_prefix("net.minecraftforge:forge:") {
                    ("Forge", version)
                } else if let Some(version) = library.strip_prefix("net.neoforged:neoforge:") {
                    ("NeoForge", version)
                } else if let Some(version) = library.strip_prefix("net.fabricmc:fabric-loader:") {
                    ("Fabric", version)
                } else if let Some(version) = library.strip_prefix("org.quiltmc:quilt-loader:") {
                    ("Quilt", version)
                } else {
                    continue;
                };
            let version = game_version
                .as_deref()
                .and_then(|game| version.strip_prefix(&format!("{game}-")))
                .unwrap_or(version);
            loader = (name.to_owned(), version.to_owned());
            break;
        }
    }
    let mut arguments = Vec::new();
    if let Some(arguments_value) = value.get("arguments") {
        profile_strings(arguments_value, &mut arguments);
    }
    for pair in arguments.windows(2) {
        if pair[0] == "--fml.mcVersion" && game_version.is_none() {
            game_version = Some(pair[1].clone());
        }
        if pair[0] == "--fml.forgeVersion" && loader.0 == "Vanilla" {
            loader = ("Forge".to_owned(), pair[1].clone());
        }
    }
    if game_version.is_none() {
        let inferred = ["-forge-", "-neoforge-", "-fabric-", "-quilt-"]
            .iter()
            .find_map(|marker| id.find(marker).map(|offset| id[..offset].to_owned()))
            .unwrap_or_else(|| id.clone());
        game_version = Some(inferred);
    }
    let game_version = game_version.filter(|game| !game.trim().is_empty())?;
    Some(ImportProfile {
        id,
        game_version,
        loader: loader.0,
        loader_version: loader.1,
    })
}

fn candidate_id_for_path(relative: &str) -> Option<String> {
    let path = safe_member_path(relative).ok()?;
    let components = path
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>();
    if components.first().copied() != Some("versions") || !relative.ends_with(".json") {
        return None;
    }
    match components.as_slice() {
        ["versions", directory, file] => {
            let file_id = file.strip_suffix(".json")?;
            (directory == &file_id).then(|| file_id.to_owned())
        }
        ["versions", file] => file.strip_suffix(".json").map(str::to_owned),
        _ => None,
    }
}

fn parse_generic(archive: &mut ZipArchive<File>, root: &str) -> Result<ImportPreview, String> {
    let names = archive.file_names().map(str::to_owned).collect::<Vec<_>>();
    let mut profiles = Vec::new();
    let mut count = 0;
    for name in names {
        let Some(relative) = name.strip_prefix(root) else {
            continue;
        };
        if relative.is_empty() || relative.ends_with('/') {
            continue;
        }
        let first = relative.split('/').next().unwrap_or_default();
        if COPY_DIRS.iter().any(|dir| first.eq_ignore_ascii_case(dir))
            || relative.eq_ignore_ascii_case("options.txt")
        {
            count += 1;
        }
        let id_hint = if !relative.contains('/') && relative.ends_with(".json") {
            relative.strip_suffix(".json").map(str::to_owned)
        } else {
            candidate_id_for_path(relative)
        };
        let Some(id_hint) = id_hint else { continue };
        if let Ok(value) = read_archive_json(archive, &name) {
            if let Some(profile) = parse_profile_json(&value, &id_hint) {
                profiles.push(profile);
            }
        }
    }
    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    profiles.dedup_by(|a, b| a.id == b.id);
    let has_game_dirs = GENERIC_DIRS
        .iter()
        .any(|dir| entry_exists(archive, &format!("{root}{dir}")))
        || count > 0;
    if !has_game_dirs && profiles.is_empty() {
        return Err("Archive is not a Minecraft modpack: no modpack manifest, game folders, or version profiles were found".to_owned());
    }
    let preferred = profiles
        .iter()
        .position(|profile| profile.loader != "Vanilla")
        .or_else(|| (!profiles.is_empty()).then_some(0));
    let selected_profile_id = preferred.map(|index| profiles[index].id.clone());
    let selected = preferred.and_then(|index| profiles.get(index));
    let game_version = selected
        .map(|profile| profile.game_version.clone())
        .unwrap_or_default();
    let loader = selected
        .map(|profile| profile.loader.clone())
        .unwrap_or_else(|| "Vanilla".to_owned());
    let loader_version = selected
        .map(|profile| profile.loader_version.clone())
        .unwrap_or_else(|| "Vanilla".to_owned());
    let name = selected
        .map(|profile| profile.id.clone())
        .unwrap_or_else(|| "Imported ZIP modpack".to_owned());
    Ok(ImportPreview {
        format: ImportFormat::GenericZip,
        name: name.clone(),
        version_id: name,
        game_version,
        loader,
        loader_version,
        file_count: count,
        mod_count: 0,
        memory_mb: None,
        profiles,
        selected_profile_id,
    })
}

fn detect_archive(archive: &mut ZipArchive<File>) -> Result<ParsedPack, String> {
    let root = archive_root(archive);
    if archive
        .file_names()
        .any(|name| name == "modrinth.index.json")
    {
        let preview = super::modrinth::inspect_archive(archive)?;
        return Ok(ParsedPack {
            preview,
            root: String::new(),
            kind: ImportFormat::Modrinth,
        });
    }
    if entry_exists(archive, &format!("{root}mmc-pack.json")) {
        let preview = parse_multimc(archive, &root)?;
        return Ok(ParsedPack {
            preview,
            root,
            kind: ImportFormat::MultiMc,
        });
    }
    if entry_exists(archive, &format!("{root}manifest.json")) {
        if let Ok(preview) = parse_curseforge(archive, &root) {
            return Ok(ParsedPack {
                preview,
                root,
                kind: ImportFormat::CurseForge,
            });
        }
    }
    let preview = parse_generic(archive, &root)?;
    Ok(ParsedPack {
        preview,
        root,
        kind: ImportFormat::GenericZip,
    })
}

pub fn inspect_import(path: &Path) -> Result<ImportPreview, String> {
    let file =
        File::open(path).map_err(|e| format!("Could not open archive {}: {e}", path.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
    detect_archive(&mut archive).map(|p| p.preview)
}

pub fn install_import<F>(
    minecraft_dir: &Path,
    archive_path: &Path,
    name_override: Option<&str>,
    use_launcher_memory: bool,
    memory_mb: u32,
    tl_skin_cape: bool,
    include_saves: bool,
    include_options: bool,
    game_override: Option<&str>,
    loader_override: Option<(&str, &str)>,
    selected_profile_id: Option<&str>,
    curseforge_api_key: Option<&str>,
    cancellation: InstallCancellation,
    mut progress: F,
) -> Result<String, String>
where
    F: FnMut(InstallProgress),
{
    with_install_cancellation(cancellation, || {
        let file = File::open(archive_path).map_err(|e| format!("Could not open archive: {e}"))?;
        let mut archive = ZipArchive::new(file).map_err(|e| format!("Invalid ZIP archive: {e}"))?;
        let parsed = detect_archive(&mut archive)?;
        if parsed.kind == ImportFormat::Modrinth {
            return super::modrinth::install_mrpack(
                minecraft_dir,
                archive_path,
                name_override,
                use_launcher_memory,
                memory_mb,
                tl_skin_cape,
                progress,
            );
        }
        let mut preview = parsed.preview;
        let profile_id = selected_profile_id.or(preview.selected_profile_id.as_deref());
        if let Some(profile_id) = profile_id {
            let profile = preview
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .ok_or_else(|| {
                    format!("Selected version profile was not found in the archive: {profile_id}")
                })?;
            preview.game_version = profile.game_version.clone();
            preview.loader = profile.loader.clone();
            preview.loader_version = profile.loader_version.clone();
        }
        if let Some((loader, version)) = loader_override {
            preview.loader = loader.to_owned();
            preview.loader_version = version.to_owned();
        }
        if let Some(game) = game_override {
            preview.game_version = game.to_owned();
        }
        if let Some(name) = name_override {
            preview.name = name.to_owned();
        }
        let spec = resolve_import_spec(
            &preview,
            use_launcher_memory,
            preview.memory_mb.unwrap_or(memory_mb),
            tl_skin_cape,
        )?;
        validate_pack_name(&spec.name)?;
        let versions_dir = minecraft_dir.join("versions");
        let final_dir = versions_dir.join(&spec.name);
        if final_dir.exists() {
            return Err(tf!("install.error.version_exists", name = spec.name));
        }
        fs::create_dir_all(&versions_dir)
            .map_err(|e| tf!("install.error.open_versions_folder", error = e))?;
        let stage = versions_dir.join(format!(".{}.installing-{}", spec.name, unique_suffix()));
        fs::create_dir(&stage).map_err(|e| tf!("install.error.create_stage_folder", error = e))?;
        let result = (|| {
            create_modpack_inner(minecraft_dir, &stage, &spec, &mut progress)?;
            match parsed.kind {
                ImportFormat::MultiMc => extract_multimc(
                    &mut archive,
                    &parsed.root,
                    &stage,
                    include_saves,
                    include_options,
                )?,
                ImportFormat::CurseForge => install_curseforge(
                    &mut archive,
                    &parsed.root,
                    &stage,
                    curseforge_api_key,
                    &mut progress,
                )?,
                ImportFormat::GenericZip => extract_generic(&mut archive, &parsed.root, &stage)?,
                ImportFormat::Modrinth => unreachable!(),
            }
            write_basic_modpack_files(&stage)?;
            let metadata_path = stage.join(format!("{}.json", spec.name));
            let jar_path = stage.join(format!("{}.jar", spec.name));
            if !metadata_path.is_file() || !jar_path.is_file() || !stage.join("natives").is_dir() {
                return Err(t("install.error.final_validation").to_owned());
            }
            check_install_cancelled()?;
            fs::rename(&stage, &final_dir)
                .map_err(|e| tf!("install.error.finalize_pack_folder", error = e))?;
            Ok(spec.name.clone())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&stage);
        }
        result
    })
}

fn resolve_import_spec(
    preview: &ImportPreview,
    use_launcher_memory: bool,
    memory_mb: u32,
    tl_skin_cape: bool,
) -> Result<CreateSpec, String> {
    let catalog = load_catalog()?;
    let loader = catalog
        .loader_types
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(&preview.loader))
        .cloned()
        .or_else(|| {
            (preview.loader.eq_ignore_ascii_case("vanilla")).then(|| LoaderType {
                id: 0,
                name: "Vanilla".into(),
            })
        })
        .ok_or_else(|| {
            format!(
                "Loader {} is not available in launcher catalog",
                preview.loader
            )
        })?;
    let game = if loader.id == 0 {
        catalog
            .game_versions
            .values()
            .flatten()
            .find(|g| g.name == preview.game_version)
    } else {
        catalog
            .game_versions
            .get(&loader.id)
            .and_then(|list| list.iter().find(|g| g.name == preview.game_version))
    }
    .cloned()
    .ok_or_else(|| {
        format!(
            "Minecraft {} is not available for {}",
            preview.game_version, preview.loader
        )
    })?;
    let loader_version = if loader.id == 0 {
        LoaderVersion {
            id: 0,
            name: "Vanilla".into(),
            maturity: None,
        }
    } else {
        let available = load_loader_versions(&game, &loader)?;
        if preview.loader_version.is_empty() {
            available.into_iter().next()
        } else {
            available
                .into_iter()
                .find(|v| v.name == preview.loader_version)
        }
        .ok_or_else(|| {
            format!(
                "{} has no matching version for Minecraft {}",
                preview.loader, preview.game_version
            )
        })?
    };
    Ok(CreateSpec {
        name: preview.name.trim().to_owned(),
        loader_type: loader,
        game_version: game,
        loader_version,
        use_launcher_memory,
        memory_mb,
        tl_skin_cape,
    })
}

fn safe_member_path(raw: &str) -> Result<PathBuf, String> {
    super::modrinth::validate_relative_pack_path(raw)
}

fn extract_selected(
    archive: &mut ZipArchive<File>,
    prefix: &str,
    destination: &Path,
    allowed_dirs: &[&str],
    include_options: bool,
    exclude_system: bool,
) -> Result<(), String> {
    let mut expanded = 0u64;
    for i in 0..archive.len() {
        check_install_cancelled()?;
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let entry_name = entry.name().replace('\\', "/");
        let Some(relative) = entry_name.strip_prefix(prefix) else {
            continue;
        };
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() {
            continue;
        }
        let safe = safe_member_path(relative)?;
        let first = relative.split('/').next().unwrap_or_default();
        if exclude_system
            && ["natives", "libraries", "versions"]
                .iter()
                .any(|v| first.eq_ignore_ascii_case(v))
        {
            continue;
        }
        let keep = allowed_dirs
            .iter()
            .any(|d| *d == "*" || first.eq_ignore_ascii_case(d))
            || (include_options && relative.eq_ignore_ascii_case("options.txt"));
        if !keep {
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(format!("Symbolic links are not allowed: {entry_name}"));
        }
        let output = destination.join(safe);
        if entry.is_dir() {
            fs::create_dir_all(output).map_err(|e| e.to_string())?;
            continue;
        }
        expanded = expanded
            .checked_add(entry.size())
            .ok_or("Archive expanded size overflow")?;
        if expanded > MAX_EXTRACT_BYTES {
            return Err("Archive contents exceed safe extraction limit".to_owned());
        }
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let expected_size = entry.size();
        let mut out = File::create(&output).map_err(|e| e.to_string())?;
        let copied = copy_with_install_cancellation(&mut entry, &mut out)?;
        if copied != expected_size {
            return Err(format!(
                "Archive entry size changed while extracting: {entry_name}"
            ));
        }
    }
    Ok(())
}

fn extract_multimc(
    archive: &mut ZipArchive<File>,
    root: &str,
    stage: &Path,
    include_saves: bool,
    include_options: bool,
) -> Result<(), String> {
    let prefix = [format!("{root}.minecraft/"), format!("{root}minecraft/")]
        .into_iter()
        .find(|p| entry_exists(archive, p.trim_end_matches('/')))
        .ok_or("MultiMC archive has no .minecraft/ or minecraft/ folder")?;
    let mut dirs = COPY_DIRS.to_vec();
    if !include_saves {
        dirs.retain(|d| *d != "saves");
    }
    extract_selected(archive, &prefix, stage, &dirs, include_options, true)
}
fn extract_generic(archive: &mut ZipArchive<File>, root: &str, stage: &Path) -> Result<(), String> {
    extract_selected(archive, root, stage, COPY_DIRS, true, false)
}

fn is_curseforge_page_url(url: &str) -> bool {
    let Some(host) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
    else {
        return false;
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "curseforge.com" | "www.curseforge.com"
    )
}

fn install_curseforge<F>(
    archive: &mut ZipArchive<File>,
    root: &str,
    stage: &Path,
    api_key: Option<&str>,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let key = api_key.map(str::trim).filter(|v| !v.is_empty());
    if key.is_none() && !curseforge_proxy_configured() {
        return Err("CurseForge API key is required to resolve mod files. Configure it in launcher settings.".to_owned());
    }
    let manifest = read_archive_json(archive, &format!("{root}manifest.json"))?;
    let files = manifest
        .get("files")
        .and_then(Value::as_array)
        .ok_or("CurseForge manifest has no files list")?;
    let ids = files
        .iter()
        .filter_map(|v| v.get("fileID").and_then(Value::as_u64))
        .collect::<Vec<_>>();
    let file_meta = cf_post("mods/files", "fileIds", &ids, key)?;
    let requested_file_ids = ids.iter().copied().collect::<HashSet<_>>();
    let resolved_file_ids = file_meta
        .iter()
        .filter_map(|file| file.get("id").and_then(Value::as_u64))
        .collect::<HashSet<_>>();
    if requested_file_ids != resolved_file_ids {
        return Err(
            "CurseForge API did not return metadata for every requested file ID".to_owned(),
        );
    }
    let mut mod_ids = files
        .iter()
        .filter_map(|v| v.get("projectID").and_then(Value::as_u64))
        .collect::<Vec<_>>();
    mod_ids.sort_unstable();
    mod_ids.dedup();
    let mods_meta = if mod_ids.is_empty() {
        Vec::new()
    } else {
        cf_post("mods", "modIds", &mod_ids, key)?
    };
    let by_id: HashMap<u64, &Value> = mods_meta
        .iter()
        .filter_map(|v| Some((v.get("id")?.as_u64()?, v)))
        .collect();
    let total = file_meta.len();
    for (index, metadata) in file_meta.iter().enumerate() {
        check_install_cancelled()?;
        let id = metadata
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("CurseForge API returned a file without ID")?;
        let mod_id = metadata
            .get("modId")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let filename = nonempty_string(metadata, "fileName")
            .ok_or("CurseForge API file is missing fileName")?;
        let url = nonempty_string(metadata, "downloadUrl");
        let class_id = by_id
            .get(&mod_id)
            .and_then(|v| v.get("classId"))
            .and_then(Value::as_u64)
            .unwrap_or(6);
        let folder = match class_id {
            12 => "resourcepacks",
            6552 => "shaderpacks",
            _ => "mods",
        };
        let path = safe_member_path(&filename)?;
        let dest = stage
            .join(folder)
            .join(path.file_name().unwrap_or_default());
        let expected_len = metadata
            .get("fileLength")
            .and_then(Value::as_u64)
            .filter(|n| *n <= MAX_DOWNLOAD_BYTES)
            .ok_or("CurseForge file has invalid fileLength")?;
        let sha1 = metadata
            .get("hashes")
            .and_then(Value::as_array)
            .and_then(|a| {
                a.iter()
                    .find(|h| h.get("algo").and_then(Value::as_u64) == Some(1))
            })
            .and_then(|h| h.get("value"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let md5 = metadata
            .get("hashes")
            .and_then(Value::as_array)
            .and_then(|a| {
                a.iter()
                    .find(|h| h.get("algo").and_then(Value::as_u64) == Some(2))
            })
            .and_then(|h| h.get("value"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        validate_cf_integrity(expected_len, sha1.as_deref(), md5.as_deref())?;
        if let Some(url) = url {
            download_cf_file(&url, &dest, expected_len, sha1.as_deref(), md5.as_deref())?;
        } else {
            let website = by_id
                .get(&mod_id)
                .and_then(|project| project.get("links"))
                .and_then(|links| links.get("websiteUrl"))
                .and_then(Value::as_str)
                .filter(|url| is_curseforge_page_url(url))
                .map(|url| format!("{}/files/{id}", url.trim_end_matches('/')))
                .unwrap_or_else(|| {
                    format!("https://www.curseforge.com/minecraft/mc-mods/{mod_id}/files/{id}")
                });
            wait_for_manual_cf_file(
                &filename,
                &website,
                &dest,
                expected_len,
                sha1.as_deref(),
                md5.as_deref(),
                progress,
            )?;
        }
        progress(InstallProgress {
            stage: "CurseForge files".into(),
            completed: index + 1,
            total,
            detail: filename,
            fraction: (index + 1) as f32 / total.max(1) as f32,
        });
    }
    let overrides = nonempty_string(&manifest, "overrides")
        .unwrap_or_else(|| "overrides".to_owned())
        .trim_matches('/')
        .to_owned();
    safe_member_path(&overrides)?;
    extract_selected(
        archive,
        &format!("{root}{overrides}/"),
        stage,
        &["*"],
        true,
        false,
    )?;
    Ok(())
}

fn wait_for_manual_cf_file<F>(
    filename: &str,
    page_url: &str,
    destination: &Path,
    expected_size: u64,
    sha1_expected: Option<&str>,
    md5_expected: Option<&str>,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    let downloads = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|home| home.join("Downloads"))
        .filter(|path| path.is_dir())
        .ok_or("Could not locate the user's Downloads folder for manual CurseForge files")?;
    let started = Instant::now();
    let timeout = Duration::from_secs(10 * 60);
    loop {
        check_install_cancelled()?;
        progress(InstallProgress {
            stage: t("progress.stage.cf_manual_download").to_owned(),
            completed: 0,
            total: 1,
            detail: format!("{page_url}|{filename}"),
            fraction: 0.0,
        });
        let source = downloads.join(filename);
        if source.is_file() && verify_cf_file(&source, expected_size, sha1_expected, md5_expected)?
        {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut input = File::open(&source).map_err(|e| e.to_string())?;
            let mut output = File::create(destination).map_err(|e| e.to_string())?;
            let copied = copy_with_install_cancellation(&mut input, &mut output)?;
            if copied != expected_size {
                return Err("Downloaded CurseForge file changed while being copied".to_owned());
            }
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "Timed out waiting for {filename} in Downloads; verified file was not imported"
            ));
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn verify_cf_file(
    path: &Path,
    expected_size: u64,
    sha1_expected: Option<&str>,
    md5_expected: Option<&str>,
) -> Result<bool, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() != expected_size {
        return Ok(false);
    }
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut sha1 = Sha1::new();
    let mut md5 = md5::Md5::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_install_cancelled()?;
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        sha1.update(&buffer[..count]);
        md5.update(&buffer[..count]);
    }
    let sha1_matches = sha1_expected.is_none_or(|expected| {
        format_sha1(sha1.finalize().as_slice()).eq_ignore_ascii_case(expected)
    });
    let md5_matches = md5_expected.is_none_or(|expected| {
        format_md5(md5.finalize().as_slice()).eq_ignore_ascii_case(expected)
    });
    Ok(sha1_matches && md5_matches)
}

fn cf_post(
    path: &str,
    key_name: &str,
    ids: &[u64],
    api_key: Option<&str>,
) -> Result<Vec<Value>, String> {
    let url = curseforge_api_url(curseforge_api_base(), path);
    if !url.starts_with("https://") {
        return Err("CurseForge API endpoint must use HTTPS".to_owned());
    }
    let mut result = Vec::new();
    for batch in ids.chunks(50) {
        let mut object = serde_json::Map::new();
        object.insert(
            key_name.to_owned(),
            serde_json::to_value(batch).map_err(|e| e.to_string())?,
        );
        let body = Value::Object(object);
        let request = http_agent()
            .post(&url)
            .header("Content-Type", "application/json");
        let request = if let Some(api_key) = api_key {
            request.header("x-api-key", api_key)
        } else {
            request
        };
        let mut response = request
            .send(body.to_string())
            .map_err(|e| format!("CurseForge API request failed: {e}"))?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_JSON_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_JSON_BYTES {
            return Err("CurseForge API response is too large".to_owned());
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Invalid CurseForge API response: {e}"))?;
        let data = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| "CurseForge API response has no data array".to_owned())?;
        result.extend(data.iter().cloned());
    }
    Ok(result)
}

fn validate_cf_integrity(size: u64, sha1: Option<&str>, md5: Option<&str>) -> Result<(), String> {
    if size > MAX_DOWNLOAD_BYTES || sha1.is_none() && md5.is_none() {
        return Err("CurseForge metadata lacks safe fileLength and SHA-1/MD5 values".to_owned());
    }
    if sha1.is_some_and(|hash| hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
        || md5.is_some_and(|hash| hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("CurseForge returned an invalid SHA-1/MD5 value".to_owned());
    }
    Ok(())
}

fn download_cf_file(
    url: &str,
    destination: &Path,
    expected_size: u64,
    sha1_expected: Option<&str>,
    md5_expected: Option<&str>,
) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("CurseForge download URL must use HTTPS".to_owned());
    }
    if expected_size > MAX_DOWNLOAD_BYTES || sha1_expected.is_none() && md5_expected.is_none() {
        return Err(format!(
            "CurseForge metadata lacks safe size/hash values for {}",
            destination.display()
        ));
    }
    if sha1_expected
        .is_some_and(|hash| hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
        || md5_expected
            .is_some_and(|hash| hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(format!(
            "CurseForge returned an invalid file hash for {}",
            destination.display()
        ));
    }
    let mut response = http_agent()
        .get(url)
        .call()
        .map_err(|e| format!("CurseForge file download failed: {e}"))?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let temporary = destination.with_file_name(format!(
        ".{}.cf.{}.part",
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        unique_suffix()
    ));
    let attempt = (|| {
        let mut output = File::create(&temporary).map_err(|e| e.to_string())?;
        let mut sha1 = Sha1::new();
        let mut md5 = md5::Md5::new();
        let mut downloaded = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        let mut reader = response.body_mut().as_reader();
        loop {
            check_install_cancelled()?;
            let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            downloaded = downloaded
                .checked_add(count as u64)
                .ok_or("CurseForge download size overflow")?;
            if downloaded > expected_size || downloaded > MAX_DOWNLOAD_BYTES {
                return Err("CurseForge download exceeded declared fileLength".to_owned());
            }
            output
                .write_all(&buffer[..count])
                .map_err(|e| e.to_string())?;
            sha1.update(&buffer[..count]);
            md5.update(&buffer[..count]);
        }
        output.flush().map_err(|e| e.to_string())?;
        drop(output);
        if downloaded != expected_size {
            return Err(format!(
                "CurseForge file size mismatch for {}",
                destination.display()
            ));
        }
        if sha1_expected.is_some_and(|expected| {
            !format_sha1(sha1.finalize().as_slice()).eq_ignore_ascii_case(expected)
        }) {
            return Err(format!(
                "CurseForge SHA-1 mismatch for {}",
                destination.display()
            ));
        }
        if md5_expected.is_some_and(|expected| {
            !format_md5(md5.finalize().as_slice()).eq_ignore_ascii_case(expected)
        }) {
            return Err(format!(
                "CurseForge MD5 mismatch for {}",
                destination.display()
            ));
        }
        finalize_download_file(&temporary, destination).map_err(|e| e.to_string())
    })();
    if attempt.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    attempt
}

fn format_md5(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn curseforge_api_urls_use_core_api_host_and_keep_proxy_base() {
        assert_eq!(
            curseforge_api_url(CURSEFORGE_API_DEFAULT_BASE, "mods/files"),
            "https://api.curseforge.com/v1/mods/files"
        );
        assert_eq!(
            curseforge_api_url("https://proxy.example/", "mods"),
            "https://proxy.example/v1/mods"
        );
    }

    fn temp_zip(name: &str, entries: &[(&str, &str)]) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!(
            "prp-import-{}-{stamp}-{name}.zip",
            std::process::id()
        ));
        let file = File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (entry, content) in entries {
            writer
                .start_file(*entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    #[test]
    fn parses_multimc_components_memory_and_name() {
        let path = temp_zip(
            "multimc",
            &[
                (
                    "pack/mmc-pack.json",
                    r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.2.0"}]}"#,
                ),
                (
                    "pack/instance.cfg",
                    "name=Pack\nOverrideMemory=true\nMaxMemAlloc=8192\n",
                ),
                ("pack/.minecraft/mods/a.jar", "jar"),
            ],
        );
        let mut archive = ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let root = archive_root(&mut archive);
        let preview = parse_multimc(&mut archive, &root).unwrap();
        assert_eq!(preview.game_version, "1.20.1");
        assert_eq!(preview.loader, "Forge");
        assert_eq!(preview.loader_version, "47.2.0");
        assert_eq!(preview.name, "Pack");
        assert_eq!(preview.memory_mb, Some(8192));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn parses_curseforge_manifest_loader_version() {
        let path = temp_zip(
            "curseforge",
            &[(
                "manifest.json",
                r#"{"manifestType":"minecraftModpack","name":"Pack","minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.2.0"}]},"files":[]}"#,
            )],
        );
        let mut archive = ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let preview = parse_curseforge(&mut archive, "").unwrap();
        assert_eq!(preview.format, ImportFormat::CurseForge);
        assert_eq!(preview.game_version, "1.20.1");
        assert_eq!(preview.loader, "Forge");
        assert_eq!(preview.loader_version, "47.2.0");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn detects_nested_version_profiles_and_prefers_modded_profile() {
        let path = temp_zip(
            "nested-profiles",
            &[
                (
                    "versions/1.20.1/1.20.1.json",
                    r#"{"id":"1.20.1","type":"release"}"#,
                ),
                ("versions/1.20.1/1.20.1.jar", "vanilla jar"),
                (
                    "versions/1.20.1-forge-47.4.0/1.20.1-forge-47.4.0.json",
                    r#"{"id":"1.20.1-forge-47.4.0","inheritsFrom":"1.20.1","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher","libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.4.0"}]}"#,
                ),
                (
                    "versions/1.20.1-forge-47.4.0/1.20.1-forge-47.4.0.jar",
                    "forge jar",
                ),
                ("mods/example.jar", "mod"),
            ],
        );
        let mut archive = ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let pack = detect_archive(&mut archive).unwrap();
        assert_eq!(pack.kind, ImportFormat::GenericZip);
        assert_eq!(pack.preview.profiles.len(), 2);
        assert_eq!(
            pack.preview.selected_profile_id.as_deref(),
            Some("1.20.1-forge-47.4.0")
        );
        let forge = pack
            .preview
            .profiles
            .iter()
            .find(|profile| profile.id == "1.20.1-forge-47.4.0")
            .unwrap();
        assert_eq!(forge.game_version, "1.20.1");
        assert_eq!(forge.loader, "Forge");
        assert_eq!(forge.loader_version, "47.4.0");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn detects_modrinth_multimc_curseforge_generic_and_rejects_other_zip() {
        let cases: &[(&str, &[(&str, &str)], Option<ImportFormat>)] = &[
            (
                "mrpack",
                &[(
                    "modrinth.index.json",
                    r#"{"formatVersion":1,"game":"minecraft","name":"Pack","versionId":"1","dependencies":{"minecraft":"1.20.1"}}"#,
                )],
                Some(ImportFormat::Modrinth),
            ),
            (
                "mmc",
                &[
                    (
                        "Root/mmc-pack.json",
                        r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"}]}"#,
                    ),
                    ("Root/.minecraft/mods/a.jar", "x"),
                ],
                Some(ImportFormat::MultiMc),
            ),
            (
                "cf",
                &[(
                    "manifest.json",
                    r#"{"manifestType":"minecraftModpack","minecraft":{"version":"1.20.1","modLoaders":[]},"files":[]}"#,
                )],
                Some(ImportFormat::CurseForge),
            ),
            (
                "generic",
                &[("mods/a.jar", "x"), ("config/a.toml", "x")],
                Some(ImportFormat::GenericZip),
            ),
            ("other", &[("readme.txt", "not a pack")], None),
        ];
        for (name, entries, expected) in cases {
            let path = temp_zip(name, entries);
            let file = File::open(&path).unwrap();
            let mut archive = ZipArchive::new(file).unwrap();
            let detected = detect_archive(&mut archive).map(|p| p.kind);
            match expected {
                Some(format) => assert_eq!(detected.unwrap(), *format),
                None => assert!(detected.is_err()),
            }
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn validates_generic_archive_member_paths() {
        for path in [
            "../outside",
            "mods/../../outside",
            "/absolute",
            "C:/outside",
            "mods\\..\\outside",
        ] {
            assert!(safe_member_path(path).is_err(), "accepted {path}");
        }
        assert!(safe_member_path("mods/example.jar").is_ok());
    }
}
