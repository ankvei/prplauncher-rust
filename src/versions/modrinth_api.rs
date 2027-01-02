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

pub(crate) const MODRINTH_API_BASE: &str = "https://api.modrinth.com/v2";
pub(crate) const MODRINTH_USER_AGENT: &str = concat!(
    "ankvei/prplauncher/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/ankvei/prplauncher-rust)"
);
const MODRINTH_CDN_HOST: &str = "cdn.modrinth.com";
const MODRINTH_RAW_CDN_HOST: &str = "cdn-raw.modrinth.com";
const MAX_API_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;
const PROGRESS_REPORT_STEP_BYTES: u64 = 256 * 1024;

pub const MODRINTH_SUPPORTED_LOADERS: &[&str] = &["fabric", "forge", "neoforge", "quilt"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModrinthSort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl ModrinthSort {
    pub const ALL: [ModrinthSort; 5] = [
        ModrinthSort::Relevance,
        ModrinthSort::Downloads,
        ModrinthSort::Follows,
        ModrinthSort::Newest,
        ModrinthSort::Updated,
    ];

    pub fn index(self) -> &'static str {
        match self {
            ModrinthSort::Relevance => "relevance",
            ModrinthSort::Downloads => "downloads",
            ModrinthSort::Follows => "follows",
            ModrinthSort::Newest => "newest",
            ModrinthSort::Updated => "updated",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthSearchHit {
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub follows: u64,
    #[serde(default)]
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthSearchPage {
    #[serde(default)]
    pub hits: Vec<ModrinthSearchHit>,
    #[serde(default)]
    pub total_hits: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthProject {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub followers: u64,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub gallery: Vec<ModrinthGalleryImage>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthGalleryImage {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthHashes {
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub sha512: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthVersionFile {
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hashes: ModrinthHashes,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModrinthVersion {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub version_type: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub date_published: String,
    #[serde(default)]
    pub changelog: String,
    #[serde(default)]
    pub files: Vec<ModrinthVersionFile>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ModrinthGameVersionTag {
    #[serde(default)]
    version: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    date: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ModrinthCategoryTag {
    #[serde(default)]
    name: String,
    #[serde(default)]
    project_type: String,
}

#[derive(Clone, Debug, Default)]
pub struct ModrinthTags {
    pub game_versions: Vec<String>,
    pub categories: Vec<String>,
    pub mod_categories: Vec<String>,
    pub resourcepack_categories: Vec<String>,
    pub shader_categories: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModrinthProjectType {
    #[default]
    Modpack,
    Mod,
    Resourcepack,
    Shader,
    /// Datapacks are exposed by Modrinth as `mod` projects in the `datapack` category.
    Datapack,
}

impl ModrinthProjectType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Modpack => "modpack",
            Self::Mod | Self::Datapack => "mod",
            Self::Resourcepack => "resourcepack",
            Self::Shader => "shader",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModrinthManagedMod {
    pub file_name: String,
    pub title: String,
    pub project_id: Option<String>,
    pub installed_version_id: Option<String>,
    pub installed_version_label: Option<String>,
    pub latest_version_id: Option<String>,
    pub latest_version_label: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ModrinthSearchOptions<'a> {
    pub project_type: ModrinthProjectType,
    pub query: &'a str,
    pub game_version: Option<&'a str>,
    pub loader: Option<&'a str>,
    pub category: Option<&'a str>,
    pub sort: ModrinthSort,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug)]
pub struct ModrinthInstallSource {
    pub project_title: String,
    pub version_label: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub file: ModrinthVersionFile,
}

#[derive(Clone, Debug)]
pub struct ModrinthInstallOptions<'a> {
    pub name: &'a str,
    pub use_launcher_memory: bool,
    pub memory_mb: u32,
    pub tl_skin_cape: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModrinthContentKind {
    Resourcepack,
    Shaderpack,
    Datapack,
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn encode_path_segment(value: &str) -> String {
    encode_query_component(value)
}

pub fn build_search_url(
    query: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    category: Option<&str>,
    sort: ModrinthSort,
    offset: usize,
    limit: usize,
) -> String {
    build_project_search_url(&ModrinthSearchOptions {
        project_type: ModrinthProjectType::Modpack,
        query,
        game_version,
        loader,
        category,
        sort,
        offset,
        limit,
    })
}

pub fn build_project_search_url(options: &ModrinthSearchOptions<'_>) -> String {
    let mut facets = vec![vec![format!(
        "project_type:{}",
        options.project_type.as_str()
    )]];
    if let Some(version) = options
        .game_version
        .filter(|value| !value.trim().is_empty())
    {
        facets.push(vec![format!("versions:{}", version.trim())]);
    }
    if let Some(loader) = options.loader.filter(|value| !value.trim().is_empty()) {
        facets.push(vec![format!("categories:{}", loader.trim())]);
    }
    if options.project_type == ModrinthProjectType::Datapack {
        facets.push(vec!["categories:datapack".to_owned()]);
    } else if let Some(category) = options.category.filter(|value| !value.trim().is_empty()) {
        facets.push(vec![format!("categories:{}", category.trim())]);
    }
    let facets_json = serde_json::to_string(&facets).unwrap_or_else(|_| "[[]]".to_owned());
    format!(
        "{MODRINTH_API_BASE}/search?query={}&facets={}&index={}&offset={}&limit={}",
        encode_query_component(options.query.trim()),
        encode_query_component(&facets_json),
        options.sort.index(),
        options.offset,
        options.limit.clamp(1, 100)
    )
}

fn modrinth_http_agent() -> &'static ureq::Agent {
    crate::net::default_http_client().agent()
}

fn map_modrinth_request_error(url: &str, error: ureq::Error) -> String {
    match &error {
        ureq::Error::StatusCode(404) => t("modrinth.error.not_found").to_owned(),
        ureq::Error::StatusCode(429) => t("modrinth.error.rate_limited").to_owned(),
        _ => tf!("modrinth.error.request_failed", url = url, error = error),
    }
}

fn map_modrinth_client_error(url: &str, error: crate::net::HttpClientError) -> String {
    match error {
        crate::net::HttpClientError::Request(error) => map_modrinth_request_error(url, error),
        crate::net::HttpClientError::Cancelled => t("install.error.cancelled").to_owned(),
        crate::net::HttpClientError::InvalidProxy(error) => {
            tf!("modrinth.error.request_failed", url = url, error = error)
        }
    }
}

fn api_get_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T, String> {
    let mut response = crate::net::default_http_client()
        .execute(|agent| {
            agent
                .get(url)
                .header("User-Agent", MODRINTH_USER_AGENT)
                .header("Accept", "application/json")
                .call()
        })
        .map_err(|error| map_modrinth_client_error(url, error))?;
    let mut body = String::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_API_RESPONSE_BYTES as u64 + 1)
        .read_to_string(&mut body)
        .map_err(|error| tf!("modrinth.error.read_response", error = error))?;
    if body.len() > MAX_API_RESPONSE_BYTES {
        return Err(t("modrinth.error.response_too_large").to_owned());
    }
    serde_json::from_str(&body)
        .map_err(|error| tf!("modrinth.error.invalid_response", error = error))
}

pub fn search_modpacks(
    query: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    category: Option<&str>,
    sort: ModrinthSort,
    offset: usize,
    limit: usize,
) -> Result<ModrinthSearchPage, String> {
    let url = build_search_url(query, game_version, loader, category, sort, offset, limit);
    api_get_json(&url)
}

pub fn search_mods(
    query: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    category: Option<&str>,
    sort: ModrinthSort,
    offset: usize,
    limit: usize,
) -> Result<ModrinthSearchPage, String> {
    search_projects(&ModrinthSearchOptions {
        project_type: ModrinthProjectType::Mod,
        query,
        game_version,
        loader,
        category,
        sort,
        offset,
        limit,
    })
}

pub fn search_projects(options: &ModrinthSearchOptions<'_>) -> Result<ModrinthSearchPage, String> {
    let url = build_project_search_url(options);
    api_get_json(&url)
}

pub fn load_modrinth_tags() -> Result<ModrinthTags, String> {
    let version_tags: Vec<ModrinthGameVersionTag> =
        api_get_json(&format!("{MODRINTH_API_BASE}/tag/game_version"))?;
    let category_tags: Vec<ModrinthCategoryTag> =
        api_get_json(&format!("{MODRINTH_API_BASE}/tag/category"))?;
    let mut releases: Vec<(String, String)> = version_tags
        .into_iter()
        .filter(|tag| {
            tag.version_type == "release"
                && !tag.version.trim().is_empty()
                && !tag.version.chars().any(char::is_control)
        })
        .map(|tag| (tag.date, tag.version))
        .collect();
    releases.sort_by(|left, right| right.0.cmp(&left.0));
    let mut game_versions = Vec::new();
    let mut seen = HashSet::new();
    for (_, version) in releases {
        if seen.insert(version.clone()) {
            game_versions.push(version);
        }
    }
    let mut categories: Vec<String> = Vec::new();
    let mut mod_categories: Vec<String> = Vec::new();
    let mut resourcepack_categories: Vec<String> = Vec::new();
    let mut shader_categories: Vec<String> = Vec::new();
    for tag in category_tags {
        if tag.name.trim().is_empty() {
            continue;
        }
        let destination = match tag.project_type.as_str() {
            "modpack" => &mut categories,
            "mod" => &mut mod_categories,
            "resourcepack" => &mut resourcepack_categories,
            "shader" => &mut shader_categories,
            _ => continue,
        };
        if !destination.iter().any(|existing| existing == &tag.name) {
            destination.push(tag.name);
        }
    }
    categories.sort();
    mod_categories.sort();
    resourcepack_categories.sort();
    shader_categories.sort();
    Ok(ModrinthTags {
        game_versions,
        categories,
        mod_categories,
        resourcepack_categories,
        shader_categories,
    })
}

pub fn get_modrinth_project(id_or_slug: &str) -> Result<ModrinthProject, String> {
    let url = format!(
        "{MODRINTH_API_BASE}/project/{}",
        encode_path_segment(id_or_slug.trim())
    );
    api_get_json(&url)
}

pub fn get_modrinth_version(version_id: &str) -> Result<ModrinthVersion, String> {
    let url = format!(
        "{MODRINTH_API_BASE}/version/{}",
        encode_path_segment(version_id.trim())
    );
    api_get_json(&url)
}

pub fn get_modrinth_versions(
    id_or_slug: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
) -> Result<Vec<ModrinthVersion>, String> {
    get_modrinth_versions_for_type(id_or_slug, game_version, loader, false)
}

pub fn get_modrinth_versions_for_type(
    id_or_slug: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    allow_other_loaders: bool,
) -> Result<Vec<ModrinthVersion>, String> {
    let mut url = format!(
        "{MODRINTH_API_BASE}/project/{}/version",
        encode_path_segment(id_or_slug.trim())
    );
    let mut params = Vec::new();
    if let Some(game_version) = game_version.filter(|value| !value.trim().is_empty()) {
        if let Ok(json) = serde_json::to_string(&[game_version.trim()]) {
            params.push(format!("game_versions={}", encode_query_component(&json)));
        }
    }
    if let Some(loader) = loader.filter(|value| !value.trim().is_empty()) {
        if let Ok(json) = serde_json::to_string(&[loader.trim()]) {
            params.push(format!("loaders={}", encode_query_component(&json)));
        }
    }
    if !params.is_empty() {
        url.push('?');
        url.push_str(&params.join("&"));
    }
    let versions: Vec<ModrinthVersion> = api_get_json(&url)?;
    Ok(versions
        .into_iter()
        .filter(|version| modrinth_version_supported(version) || allow_other_loaders)
        .collect())
}

pub fn validate_modrinth_cdn_url(url: &str) -> Result<String, String> {
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(tf!("modrinth.error.invalid_url", url = url));
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if (host != MODRINTH_CDN_HOST && host != MODRINTH_RAW_CDN_HOST)
        || url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        || url.contains('\\')
        || url.contains('@')
    {
        return Err(tf!("modrinth.error.invalid_url", url = url));
    }
    Ok(url.to_owned())
}

pub fn fetch_modrinth_icon(url: &str) -> Result<Vec<u8>, String> {
    let url = validate_modrinth_cdn_url(url)?;
    let mut response = modrinth_http_agent()
        .get(&url)
        .header("User-Agent", MODRINTH_USER_AGENT)
        .call()
        .map_err(|error| map_modrinth_request_error(&url, error))?;
    let advertised_size = response
        .headers()
        .get("content-length")
        .and_then(|header| header.to_str().ok())
        .and_then(|size| size.parse::<u64>().ok());
    if advertised_size.is_some_and(|size| size > MAX_ICON_BYTES as u64) {
        return Err(t("modrinth.error.icon_too_large").to_owned());
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_ICON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| tf!("modrinth.error.read_response", error = error))?;
    if bytes.len() > MAX_ICON_BYTES {
        return Err(t("modrinth.error.icon_too_large").to_owned());
    }
    Ok(bytes)
}

pub fn modrinth_version_supported(version: &ModrinthVersion) -> bool {
    version.loaders.is_empty()
        || version.loaders.iter().any(|loader| {
            let loader = loader.trim().to_ascii_lowercase();
            MODRINTH_SUPPORTED_LOADERS.contains(&loader.as_str())
                || loader == "minecraft"
                || loader == "vanilla"
        })
}

pub fn modrinth_version_label(version: &ModrinthVersion) -> String {
    let number = version.version_number.trim();
    let name = version.name.trim();
    if number.is_empty() {
        return if name.is_empty() {
            version.id.clone()
        } else {
            name.to_owned()
        };
    }
    if name.is_empty() || name == number || name.contains(number) {
        number.to_owned()
    } else {
        format!("{number} — {name}")
    }
}

fn valid_hex_hash(value: Option<&str>, length: usize) -> bool {
    value.is_some_and(|hash| {
        hash.len() == length && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn validate_modrinth_file_metadata(file: &ModrinthVersionFile) -> Result<(), String> {
    let label = if file.filename.trim().is_empty() {
        "modpack.mrpack"
    } else {
        file.filename.as_str()
    };
    if valid_hex_hash(file.hashes.sha1.as_deref(), 40)
        || valid_hex_hash(file.hashes.sha512.as_deref(), 128)
    {
    } else if file.hashes.sha1.is_some() || file.hashes.sha512.is_some() {
        return Err(tf!("mrpack.error.invalid_hash", path = label));
    } else {
        return Err(tf!("mrpack.error.missing_hash", path = label));
    }
    if file
        .hashes
        .sha1
        .as_deref()
        .is_some_and(|hash| !valid_hex_hash(Some(hash), 40))
        || file
            .hashes
            .sha512
            .as_deref()
            .is_some_and(|hash| !valid_hex_hash(Some(hash), 128))
    {
        return Err(tf!("mrpack.error.invalid_hash", path = label));
    }
    if file.size == 0 {
        return Err(t("modrinth.error.invalid_file").to_owned());
    }
    if file.size > MAX_DOWNLOAD_BYTES {
        return Err(tf!("modrinth.error.file_too_large", file = label));
    }
    validate_modrinth_cdn_url(&file.url)?;
    Ok(())
}

pub fn modrinth_version_install_source(
    project_title: &str,
    version: &ModrinthVersion,
) -> Result<ModrinthInstallSource, String> {
    if !modrinth_version_supported(version) {
        return Err(tf!(
            "modrinth.error.unsupported_loader",
            loaders = version.loaders.join(", ")
        ));
    }
    let file = version
        .files
        .iter()
        .find(|file| file.primary)
        .or_else(|| version.files.first())
        .cloned()
        .ok_or_else(|| t("modrinth.error.invalid_file").to_owned())?;
    validate_modrinth_file_metadata(&file)?;
    let title = project_title.trim();
    Ok(ModrinthInstallSource {
        project_title: if title.is_empty() {
            "Modrinth Pack".to_owned()
        } else {
            title.to_owned()
        },
        version_label: modrinth_version_label(version),
        game_versions: version.game_versions.clone(),
        loaders: version.loaders.clone(),
        file,
    })
}

pub fn sanitize_modrinth_pack_name(title: &str) -> String {
    let mut cleaned = String::new();
    for character in title.chars() {
        let mapped = if character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            ) {
            ' '
        } else {
            character
        };
        if mapped.is_whitespace() {
            if !cleaned.is_empty() && !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
        } else {
            cleaned.push(mapped);
        }
    }
    let mut cleaned = cleaned.trim().trim_start_matches('.').trim().to_owned();
    while cleaned.len() > 48 {
        cleaned.pop();
    }
    let cleaned = cleaned.trim().trim_matches('.').trim().to_owned();
    if cleaned.is_empty() {
        "Modrinth Pack".to_owned()
    } else {
        cleaned
    }
}

fn matching_delimiter(
    chars: &[char],
    open: usize,
    open_char: char,
    close_char: char,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == open_char {
            depth += 1;
        } else if ch == close_char {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

fn starts_with_image_markdown(chars: &[char]) -> bool {
    let mut index = 0;
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    chars.get(index) == Some(&'!') && chars.get(index + 1) == Some(&'[')
}

fn strip_embedded_urls(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut output = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '(' {
            let rest: String = chars[index + 1..].iter().take(8).collect();
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                if let Some(end) = matching_delimiter(&chars, index, '(', ')') {
                    index = end + 1;
                    continue;
                }
            }
        }
        output.push(chars[index]);
        index += 1;
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_link_destination(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('<') {
        if let Some(end) = rest.find('>') {
            return rest[..end].trim().to_owned();
        }
    }
    raw.split_whitespace().next().unwrap_or_default().to_owned()
}

fn normalized_reference_key(input: &str) -> String {
    input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn parse_reference_definition(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find("]:")?;
    let key = normalized_reference_key(&rest[..close]);
    if key.is_empty() {
        return None;
    }
    let destination = parse_link_destination(&rest[close + 2..]);
    if destination.is_empty() {
        return None;
    }
    Some((key, destination))
}

fn collect_reference_definitions(input: &str) -> HashMap<String, String> {
    let mut references = HashMap::new();
    let mut in_code_block = false;
    for raw_line in input.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            continue;
        }
        if let Some((key, destination)) = parse_reference_definition(trimmed) {
            references.entry(key).or_insert(destination);
        }
    }
    references
}

fn emit_parsed_link(
    label_chars: &[char],
    destination: Option<&str>,
    is_image: bool,
    references: &HashMap<String, String>,
    output: &mut String,
) {
    let label_has_image = !is_image && starts_with_image_markdown(label_chars);
    let mut label = String::new();
    parse_inline_markdown(label_chars, references, &mut label);
    let label = if is_image || label_has_image {
        strip_embedded_urls(label.trim())
    } else {
        label.trim().to_owned()
    };
    output.push_str(&label);
    if is_image || label_has_image {
        return;
    }
    let Some(destination) = destination else {
        return;
    };
    let destination = parse_link_destination(destination);
    let is_web = destination.starts_with("https://") || destination.starts_with("http://");
    if is_web && !destination.is_empty() && destination != label && !label.contains(&destination) {
        if label.is_empty() {
            output.push_str(&destination);
        } else {
            output.push_str(" (");
            output.push_str(&destination);
            output.push(')');
        }
    }
}

fn parse_inline_markdown(
    chars: &[char],
    references: &HashMap<String, String>,
    output: &mut String,
) {
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' {
            if let Some(&next) = chars.get(index + 1) {
                output.push(next);
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        let is_image = ch == '!' && chars.get(index + 1) == Some(&'[');
        if ch == '[' || is_image {
            let bracket_open = if is_image { index + 1 } else { index };
            if let Some(close) = matching_delimiter(chars, bracket_open, '[', ']') {
                let label_chars = &chars[bracket_open + 1..close];
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = matching_delimiter(chars, close + 1, '(', ')') {
                        let raw_destination: String = chars[close + 2..end].iter().collect();
                        emit_parsed_link(
                            label_chars,
                            Some(&raw_destination),
                            is_image,
                            references,
                            output,
                        );
                        index = end + 1;
                        continue;
                    }
                }
                if chars.get(close + 1) == Some(&'[') {
                    if let Some(reference_close) = matching_delimiter(chars, close + 1, '[', ']') {
                        let reference_chars = &chars[close + 2..reference_close];
                        let key_source = if reference_chars.is_empty() {
                            label_chars
                        } else {
                            reference_chars
                        };
                        let key = normalized_reference_key(&key_source.iter().collect::<String>());
                        let destination = references.get(&key).map(String::as_str);
                        emit_parsed_link(label_chars, destination, is_image, references, output);
                        index = reference_close + 1;
                        continue;
                    }
                }
                let key = normalized_reference_key(&label_chars.iter().collect::<String>());
                if let Some(destination) = references.get(&key) {
                    emit_parsed_link(label_chars, Some(destination), is_image, references, output);
                    index = close + 1;
                    continue;
                }
            }
        }
        output.push(ch);
        index += 1;
    }
}

fn replace_html_tags(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '<' {
            if let Some(relative_end) = chars[index + 1..].iter().position(|&ch| ch == '>') {
                let end = index + 1 + relative_end;
                let inner: String = chars[index + 1..end].iter().collect();
                let trimmed = inner.trim();
                let lower = trimmed.to_ascii_lowercase();
                let tag_name = lower
                    .trim_start_matches('/')
                    .split(|ch: char| ch.is_whitespace() || ch == '/')
                    .next()
                    .unwrap_or_default();
                if tag_name == "br" {
                    output.push('\n');
                    index = end + 1;
                    continue;
                }
                let is_autolink = !trimmed.is_empty()
                    && !trimmed.chars().any(char::is_whitespace)
                    && (trimmed.contains("://") || lower.starts_with("mailto:"));
                if is_autolink {
                    output.push_str(trimmed);
                    index = end + 1;
                    continue;
                }
                let starts_like_tag = trimmed.chars().next().is_some_and(|ch| {
                    ch.is_ascii_alphabetic() || ch == '/' || ch == '!' || ch == '?'
                });
                if starts_like_tag {
                    index = end + 1;
                    continue;
                }
            }
        }
        output.push(chars[index]);
        index += 1;
    }
    output
}

fn decode_html_entities(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        output.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            output.push_str(&rest[amp..]);
            return output;
        };
        if semi == 0 || semi > 12 {
            output.push('&');
            rest = after;
            continue;
        }
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "copy" => Some('©'),
            "reg" => Some('®'),
            "trade" => Some('™'),
            "laquo" => Some('«'),
            "raquo" => Some('»'),
            "middot" => Some('·'),
            "times" => Some('×'),
            "rarr" => Some('→'),
            "larr" => Some('←'),
            "check" => Some('✓'),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .filter(|ch| !ch.is_control())
            }
            _ if entity.starts_with('#') => entity[1..]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .filter(|ch| !ch.is_control()),
            _ => None,
        };
        if let Some(decoded) = decoded {
            output.push(decoded);
            rest = &after[semi + 1..];
        } else {
            output.push('&');
            rest = after;
        }
    }
    output.push_str(rest);
    output
}

fn normalize_display_text(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\n' | '\t' => output.push(ch),
            '\u{00A0}' => output.push(' '),
            '\u{000B}' | '\u{000C}' | '\u{2028}' | '\u{2029}' => output.push('\n'),
            '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{FFFD}' => {}
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {}
            ch if ch.is_control() => {}
            ch => output.push(ch),
        }
    }
    output
}

pub fn clean_markdown_text(markdown: &str) -> String {
    let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let normalized = replace_html_tags(&normalized);
    let references = collect_reference_definitions(&normalized);
    let mut output_lines: Vec<String> = Vec::new();
    let mut in_code_block = false;
    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            output_lines.push(raw_line.trim_end().to_owned());
            continue;
        }
        if parse_reference_definition(trimmed).is_some() {
            continue;
        }
        let mut line = trimmed.to_owned();
        loop {
            if let Some(rest) = line.strip_prefix('#') {
                line = rest.trim_start().to_owned();
            } else if let Some(rest) = line.strip_prefix('>') {
                line = rest.trim_start().to_owned();
            } else {
                break;
            }
        }
        let compact: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compact.len() >= 3
            && (compact.chars().all(|ch| ch == '-')
                || compact.chars().all(|ch| ch == '*')
                || compact.chars().all(|ch| ch == '_'))
        {
            output_lines.push(String::new());
            continue;
        }
        for marker in ["- ", "* ", "+ "] {
            if let Some(rest) = line.strip_prefix(marker) {
                line = format!("• {}", rest.trim());
                break;
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let mut inline = String::new();
        parse_inline_markdown(&chars, &references, &mut inline);
        let line = decode_html_entities(&inline);
        let line = line
            .replace("**", "")
            .replace("__", "")
            .replace("~~", "")
            .replace(['`', '*'], "");
        output_lines.push(line.trim_end().to_owned());
    }
    let joined = normalize_display_text(&output_lines.join("\n"));
    let mut result = String::new();
    let mut blank_run = 0;
    for line in joined.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run > 2 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(line);
    }
    result.trim().to_owned()
}

fn sanitize_temp_filename(filename: &str) -> String {
    let mut cleaned = String::new();
    for character in filename.chars() {
        let mapped = if character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            ) {
            '_'
        } else {
            character
        };
        if cleaned.len() >= 80 {
            break;
        }
        cleaned.push(mapped);
    }
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "modpack.mrpack".to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn format_sha512_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn modrinth_download_cancelled(cancellation: &InstallCancellation) -> Result<(), String> {
    if cancellation.is_cancelled() {
        Err(t("install.error.cancelled").to_owned())
    } else {
        Ok(())
    }
}

fn download_modrinth_file<F>(
    url: &str,
    destination: &Path,
    source: &ModrinthInstallSource,
    cancellation: &InstallCancellation,
    progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(InstallProgress),
{
    modrinth_download_cancelled(cancellation)?;
    let mut response = http_agent()
        .get(url)
        .header("User-Agent", MODRINTH_USER_AGENT)
        .call()
        .map_err(|error| tf!("download.error.request_failed", url = url, error = error))?;
    let advertised_size = response
        .headers()
        .get("content-length")
        .and_then(|header| header.to_str().ok())
        .and_then(|size| size.parse::<u64>().ok());
    if advertised_size.is_some_and(|size| size > source.file.size) {
        return Err(tf!("download.error.size_mismatch", url = url));
    }
    let mut output = File::create(destination)
        .map_err(|error| tf!("download.error.create_temp", error = error))?;
    let mut sha1 = Sha1::new();
    let mut sha512 = Sha512::new();
    let mut reader = response.body_mut().as_reader();
    let mut downloaded = 0u64;
    let mut last_reported = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        modrinth_download_cancelled(cancellation)?;
        let count = reader
            .read(&mut buffer)
            .map_err(|error| tf!("download.error.interrupted", url = url, error = error))?;
        if count == 0 {
            break;
        }
        downloaded = downloaded
            .checked_add(count as u64)
            .ok_or_else(|| tf!("download.error.too_large", url = url))?;
        if downloaded > source.file.size {
            return Err(tf!("download.error.size_exceeds", url = url));
        }
        if downloaded > MAX_DOWNLOAD_BYTES {
            return Err(tf!("download.error.too_large", url = url));
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| tf!("download.error.write", error = error))?;
        sha1.update(&buffer[..count]);
        sha512.update(&buffer[..count]);
        if downloaded.saturating_sub(last_reported) >= PROGRESS_REPORT_STEP_BYTES {
            last_reported = downloaded;
            progress(InstallProgress {
                stage: t("progress.stage.modrinth_download").to_owned(),
                completed: 0,
                total: 1,
                detail: tf!(
                    "mrpack.progress.bytes",
                    file = source.file.filename,
                    downloaded = downloaded,
                    total = source.file.size
                ),
                fraction: (downloaded as f32 / source.file.size as f32).clamp(0.0, 1.0),
            });
        }
    }
    output
        .flush()
        .map_err(|error| tf!("download.error.flush", error = error))?;
    drop(output);
    if downloaded != source.file.size {
        return Err(tf!("download.error.size_mismatch", url = url));
    }
    let actual_sha1 = format_sha1(sha1.finalize().as_slice());
    let actual_sha512 = format_sha512_hex(sha512.finalize().as_slice());
    if source
        .file
        .hashes
        .sha1
        .as_deref()
        .is_some_and(|expected| !actual_sha1.eq_ignore_ascii_case(expected))
        || source
            .file
            .hashes
            .sha512
            .as_deref()
            .is_some_and(|expected| !actual_sha512.eq_ignore_ascii_case(expected))
    {
        return Err(tf!(
            "mrpack.error.hash_mismatch",
            path = if source.file.filename.trim().is_empty() {
                "modpack.mrpack"
            } else {
                source.file.filename.as_str()
            }
        ));
    }
    Ok(())
}

pub fn install_modrinth_source<F>(
    minecraft_dir: &Path,
    source: &ModrinthInstallSource,
    options: &ModrinthInstallOptions<'_>,
    cancellation: InstallCancellation,
    mut progress: F,
) -> Result<String, String>
where
    F: FnMut(InstallProgress),
{
    modrinth_download_cancelled(&cancellation)?;
    let url = validate_modrinth_cdn_url(&source.file.url)?;
    validate_modrinth_file_metadata(&source.file)?;
    let cache_dir = minecraft_dir.join(".prplauncher").join("modrinth-cache");
    fs::create_dir_all(&cache_dir)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let safe_name = sanitize_temp_filename(&source.file.filename);
    let unique = format!(
        "{}.{}.{}",
        std::process::id(),
        unique_suffix(),
        DOWNLOAD_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let part_path = cache_dir.join(format!(".{safe_name}.{unique}.part"));
    let archive_path = cache_dir.join(format!("{safe_name}.{unique}.mrpack"));
    let download_result =
        download_modrinth_file(&url, &part_path, source, &cancellation, &mut progress);
    if let Err(error) = download_result {
        let _ = fs::remove_file(&part_path);
        return Err(error);
    }
    if let Err(error) = fs::rename(&part_path, &archive_path) {
        let _ = fs::remove_file(&part_path);
        return Err(tf!("download.error.finalize", error = error));
    }
    progress(InstallProgress {
        stage: t("progress.stage.modrinth_download").to_owned(),
        completed: 1,
        total: 1,
        detail: tf!(
            "download.detail.verified",
            file = if source.file.filename.trim().is_empty() {
                "modpack.mrpack"
            } else {
                source.file.filename.as_str()
            }
        ),
        fraction: 1.0,
    });
    let manual_download_path = Arc::new(std::sync::Mutex::new(None));
    let import_options = ImportInstallOptions {
        name_override: Some(options.name),
        use_launcher_memory: options.use_launcher_memory,
        memory_mb: options.memory_mb,
        tl_skin_cape: options.tl_skin_cape,
        include_saves: false,
        include_options: false,
        game_override: None,
        loader_override: None,
        selected_profile_id: None,
        curseforge_api_key: None,
        manual_download_directory: None,
        manual_download_path,
    };
    let result = install_import(
        minecraft_dir,
        &archive_path,
        import_options,
        cancellation,
        progress,
    );
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&archive_path);
    if result.is_ok() {
        let _ = fs::remove_dir(&cache_dir);
    }
    result
}

fn managed_mods_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join(".prplauncher").join("modrinth-mods.json")
}

fn read_managed_mods(profile_dir: &Path) -> Result<Vec<ModrinthManagedMod>, String> {
    let path = managed_mods_path(profile_dir);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(&path)
        .map_err(|error| tf!("file.error.read", path = path.display(), error = error))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        tf!(
            "file.error.invalid_json",
            path = path.display(),
            error = error
        )
    })
}

pub fn check_modrinth_mod_updates(
    minecraft_dir: &Path,
    profile_id: &str,
    game_version: &str,
    loader: &str,
) -> Result<Vec<ModrinthManagedMod>, String> {
    validate_pack_name(profile_id)?;
    let profile_dir = minecraft_dir.join("versions").join(profile_id);
    if !profile_dir.is_dir() {
        return Err(tf!(
            "launcher.error.pack_folder_not_found",
            path = profile_dir.display()
        ));
    }
    let mods_dir = profile_dir.join("mods");
    let mut managed = read_managed_mods(&profile_dir)?;
    let mut seen = HashSet::new();
    if mods_dir.is_dir() {
        for entry in fs::read_dir(&mods_dir)
            .map_err(|error| tf!("file.error.read", path = mods_dir.display(), error = error))?
        {
            let entry = entry.map_err(|error| {
                tf!("file.error.read", path = mods_dir.display(), error = error)
            })?;
            let file_type = entry.file_type().map_err(|error| {
                tf!(
                    "file.error.read",
                    path = entry.path().display(),
                    error = error
                )
            })?;
            if !file_type.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if !file_name.to_ascii_lowercase().ends_with(".jar") {
                continue;
            }
            seen.insert(file_name.clone());
            if !managed
                .iter()
                .any(|mod_info| mod_info.file_name == file_name)
            {
                managed.push(ModrinthManagedMod {
                    title: file_name.clone(),
                    file_name,
                    ..Default::default()
                });
            }
        }
    }
    managed.retain(|mod_info| seen.contains(&mod_info.file_name));
    for mod_info in &mut managed {
        mod_info.latest_version_id = None;
        mod_info.latest_version_label = None;
        let Some(project_id) = mod_info.project_id.as_deref() else {
            continue;
        };
        if loader.trim().is_empty() {
            continue;
        }
        let available = get_modrinth_versions(project_id, Some(game_version), Some(loader))?;
        let has_downloadable_jar = |version: &ModrinthVersion| {
            version.files.iter().any(|file| {
                file.filename.to_ascii_lowercase().ends_with(".jar")
                    && validate_modrinth_file_metadata(file).is_ok()
                    && safe_mod_filename(&file.filename).is_ok()
            })
        };
        let latest = available
            .iter()
            .find(|version| {
                version.version_type.eq_ignore_ascii_case("release")
                    && !version.id.trim().is_empty()
                    && has_downloadable_jar(version)
            })
            .or_else(|| {
                available
                    .iter()
                    .find(|version| has_downloadable_jar(version))
            });
        if let Some(latest) = latest {
            if mod_info.installed_version_id.as_deref() != Some(latest.id.as_str()) {
                mod_info.latest_version_id = Some(latest.id.clone());
                mod_info.latest_version_label = Some(modrinth_version_label(latest));
            }
        }
    }
    managed.sort_by(|left, right| {
        left.file_name
            .to_lowercase()
            .cmp(&right.file_name.to_lowercase())
    });
    Ok(managed)
}

fn safe_mod_filename(value: &str) -> Result<String, String> {
    let name = Path::new(value)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if name.is_empty()
        || name != value
        || !name.to_ascii_lowercase().ends_with(".jar")
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        || name == "."
        || name == ".."
    {
        return Err(tf!("modrinth.error.invalid_mod_file", file = value));
    }
    Ok(name.to_owned())
}

pub fn install_modrinth_mod(
    minecraft_dir: &Path,
    profile_id: &str,
    project_title: &str,
    version: &ModrinthVersion,
    replace_file_name: Option<&str>,
) -> Result<String, String> {
    validate_pack_name(profile_id)?;
    if version.project_id.trim().is_empty() || version.id.trim().is_empty() {
        return Err(t("modrinth.error.invalid_mod_version").to_owned());
    }
    if !modrinth_version_supported(version) {
        return Err(tf!(
            "modrinth.error.unsupported_loader",
            loaders = version.loaders.join(", ")
        ));
    }
    let pack_info = super::inspect_modpack_version(minecraft_dir, profile_id)?;
    if pack_info.game_version.trim().is_empty() {
        return Err(t("modrinth.manager.profile_unknown").to_owned());
    }
    if !version
        .game_versions
        .iter()
        .any(|game| game == &pack_info.game_version)
    {
        return Err(tf!(
            "modrinth.mods.incompatible_game",
            game = &pack_info.game_version
        ));
    }
    let expected_loaders: Vec<&str> = if pack_info.loader.eq_ignore_ascii_case("vanilla")
        || pack_info.loader.eq_ignore_ascii_case("vanilla + optifine")
    {
        vec!["minecraft", "vanilla"]
    } else if let Some(loader) = MODRINTH_SUPPORTED_LOADERS
        .iter()
        .copied()
        .find(|loader| loader.eq_ignore_ascii_case(&pack_info.loader))
    {
        vec![loader]
    } else {
        return Err(t("modrinth.mods.loader_unknown").to_owned());
    };
    if !expected_loaders.is_empty()
        && !version.loaders.iter().any(|candidate| {
            expected_loaders
                .iter()
                .any(|loader| candidate.eq_ignore_ascii_case(loader))
        })
    {
        return Err(tf!(
            "modrinth.mods.incompatible_loader",
            loader = &pack_info.loader
        ));
    }
    let file = version
        .files
        .iter()
        .find(|file| file.primary && file.filename.to_ascii_lowercase().ends_with(".jar"))
        .or_else(|| {
            version
                .files
                .iter()
                .find(|file| file.filename.to_ascii_lowercase().ends_with(".jar"))
        })
        .cloned()
        .ok_or_else(|| t("modrinth.error.invalid_mod_file").to_owned())?;
    validate_modrinth_file_metadata(&file)?;
    let file_name = safe_mod_filename(&file.filename)?;
    let profile_dir = minecraft_dir.join("versions").join(profile_id);
    if !profile_dir.is_dir() {
        return Err(tf!(
            "launcher.error.pack_folder_not_found",
            path = profile_dir.display()
        ));
    }
    let mods_dir = profile_dir.join("mods");
    fs::create_dir_all(&mods_dir)
        .map_err(|error| tf!("download.error.create_folder", error = error))?;
    let destination = mods_dir.join(&file_name);
    let mut entries = read_managed_mods(&profile_dir)?;
    let previous_name = replace_file_name
        .map(safe_mod_filename)
        .transpose()?
        .or_else(|| {
            entries
                .iter()
                .find(|entry| entry.project_id.as_deref() == Some(version.project_id.as_str()))
                .map(|entry| entry.file_name.clone())
        })
        .map(|name| safe_mod_filename(&name))
        .transpose()?;
    if destination.exists() && previous_name.as_deref() != Some(file_name.as_str()) {
        return Err(tf!("modrinth.error.mod_file_exists", file = file_name));
    }
    let temporary = mods_dir.join(format!(".{file_name}.{}.part", unique_suffix()));
    let backup = previous_name
        .as_ref()
        .map(|name| mods_dir.join(format!(".{name}.{}.backup", unique_suffix())));
    let metadata_path = managed_mods_path(&profile_dir);
    if let Some(parent) = metadata_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| tf!("download.error.create_folder", error = error))?;
    }
    let result = (|| {
        let url = validate_modrinth_cdn_url(&file.url)?;
        let mut response = modrinth_http_agent()
            .get(&url)
            .header("User-Agent", MODRINTH_USER_AGENT)
            .call()
            .map_err(|error| map_modrinth_request_error(&url, error))?;
        let mut output = File::create(&temporary)
            .map_err(|error| tf!("download.error.create_temp", error = error))?;
        let mut sha1 = Sha1::new();
        let mut sha512 = Sha512::new();
        let mut downloaded = 0u64;
        let mut reader = response.body_mut().as_reader();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = reader
                .read(&mut buffer)
                .map_err(|error| tf!("download.error.interrupted", url = url, error = error))?;
            if count == 0 {
                break;
            }
            downloaded = downloaded
                .checked_add(count as u64)
                .ok_or_else(|| tf!("download.error.too_large", url = url))?;
            if downloaded > file.size || downloaded > MAX_DOWNLOAD_BYTES {
                return Err(tf!("download.error.size_exceeds", url = url));
            }
            output
                .write_all(&buffer[..count])
                .map_err(|error| tf!("download.error.write", error = error))?;
            sha1.update(&buffer[..count]);
            sha512.update(&buffer[..count]);
        }
        output
            .flush()
            .map_err(|error| tf!("download.error.flush", error = error))?;
        drop(output);
        if downloaded != file.size {
            return Err(tf!("download.error.size_mismatch", url = url));
        }
        let actual_sha1 = format_sha1(sha1.finalize().as_slice());
        let actual_sha512 = format_sha512_hex(sha512.finalize().as_slice());
        if file
            .hashes
            .sha1
            .as_deref()
            .is_some_and(|expected| !actual_sha1.eq_ignore_ascii_case(expected))
            || file
                .hashes
                .sha512
                .as_deref()
                .is_some_and(|expected| !actual_sha512.eq_ignore_ascii_case(expected))
        {
            return Err(tf!("mrpack.error.hash_mismatch", path = file_name));
        }
        if let (Some(old_name), Some(backup_path)) = (previous_name.as_deref(), backup.as_ref()) {
            let old_path = mods_dir.join(old_name);
            if old_path.is_file() {
                fs::rename(&old_path, backup_path).map_err(|error| {
                    tf!(
                        "file.error.finalize",
                        path = old_path.display(),
                        error = error
                    )
                })?;
            }
        }
        if let Err(error) = fs::rename(&temporary, &destination) {
            if let (Some(old_name), Some(backup_path)) = (previous_name.as_deref(), backup.as_ref())
            {
                let _ = fs::rename(backup_path, mods_dir.join(old_name));
            }
            return Err(tf!(
                "file.error.finalize",
                path = destination.display(),
                error = error
            ));
        }
        entries.retain(|entry| {
            entry.file_name != file_name
                && previous_name.as_deref() != Some(entry.file_name.as_str())
        });
        entries.push(ModrinthManagedMod {
            file_name: file_name.clone(),
            title: if project_title.trim().is_empty() {
                file_name.clone()
            } else {
                project_title.trim().to_owned()
            },
            project_id: Some(version.project_id.clone()),
            installed_version_id: Some(version.id.clone()),
            installed_version_label: Some(modrinth_version_label(version)),
            latest_version_id: None,
            latest_version_label: None,
        });
        if let Err(error) =
            crate::launcher::write_json_atomically(&metadata_path, &serde_json::json!(entries))
        {
            let _ = fs::remove_file(&destination);
            if let (Some(old_name), Some(backup_path)) = (previous_name.as_deref(), backup.as_ref())
            {
                let _ = fs::rename(backup_path, mods_dir.join(old_name));
            }
            return Err(error);
        }
        if let Some(backup_path) = backup {
            let _ = fs::remove_file(backup_path);
        }
        Ok(file_name)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn ensure_content_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(tf!(
            "file.error.read",
            path = path.display(),
            error = "not a regular directory"
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::create_dir_all(path)
            .map_err(|error| tf!("download.error.create_folder", error = error)),
        Err(error) => Err(tf!("file.error.read", path = path.display(), error = error)),
    }
}

fn safe_zip_filename(value: &str) -> Result<String, String> {
    let name = value.trim();
    if name.is_empty()
        || name.len() > 240
        || name == "."
        || name == ".."
        || !name.to_ascii_lowercase().ends_with(".zip")
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
    {
        return Err(tf!("modrinth.error.invalid_content_filename", file = value));
    }
    Ok(name.to_owned())
}

pub fn install_modrinth_content(
    minecraft_dir: &Path,
    profile_id: &str,
    version: &ModrinthVersion,
    kind: ModrinthContentKind,
) -> Result<String, String> {
    validate_pack_name(profile_id)?;
    if version.project_id.trim().is_empty() || version.id.trim().is_empty() {
        return Err(t("modrinth.error.invalid_mod_version").to_owned());
    }
    let game_version = super::inspect_modpack_version(minecraft_dir, profile_id)?.game_version;
    if game_version.trim().is_empty() {
        return Err(t("modrinth.manager.profile_unknown").to_owned());
    }
    if !version.game_versions.is_empty()
        && !version
            .game_versions
            .iter()
            .any(|version| version == &game_version)
    {
        return Err(tf!("modrinth.mods.incompatible_game", game = game_version));
    }
    let file = version
        .files
        .iter()
        .find(|file| file.primary && file.filename.to_ascii_lowercase().ends_with(".zip"))
        .or_else(|| {
            version
                .files
                .iter()
                .find(|file| file.filename.to_ascii_lowercase().ends_with(".zip"))
        })
        .ok_or_else(|| t("modrinth.error.invalid_content_file").to_owned())?;
    validate_modrinth_file_metadata(file)?;
    let file_name = safe_zip_filename(&file.filename)?;
    let profile_dir = minecraft_dir.join("versions").join(profile_id);
    let destination_dir = match kind {
        ModrinthContentKind::Resourcepack => profile_dir.join("resourcepacks"),
        ModrinthContentKind::Shaderpack => profile_dir.join("shaderpacks"),
        ModrinthContentKind::Datapack => minecraft_dir.join(".prplauncher").join("datapacks"),
    };
    ensure_content_directory(&destination_dir)?;
    let destination = destination_dir.join(&file_name);
    if destination.exists() {
        return Err(tf!("modrinth.error.content_file_exists", file = file_name));
    }
    let temporary = destination_dir.join(format!(".{file_name}.{}.part", unique_suffix()));
    let result = (|| {
        let url = validate_modrinth_cdn_url(&file.url)?;
        let mut response = modrinth_http_agent()
            .get(&url)
            .header("User-Agent", MODRINTH_USER_AGENT)
            .call()
            .map_err(|error| map_modrinth_request_error(&url, error))?;
        let mut output = File::create(&temporary)
            .map_err(|error| tf!("download.error.create_temp", error = error))?;
        let mut sha1 = Sha1::new();
        let mut sha512 = Sha512::new();
        let mut downloaded = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        let mut reader = response.body_mut().as_reader();
        loop {
            let count = reader
                .read(&mut buffer)
                .map_err(|error| tf!("download.error.interrupted", url = url, error = error))?;
            if count == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(count as u64);
            if downloaded > file.size || downloaded > MAX_DOWNLOAD_BYTES {
                return Err(tf!("download.error.size_exceeds", url = url));
            }
            output
                .write_all(&buffer[..count])
                .map_err(|error| tf!("download.error.write", error = error))?;
            sha1.update(&buffer[..count]);
            sha512.update(&buffer[..count]);
        }
        output
            .flush()
            .map_err(|error| tf!("download.error.flush", error = error))?;
        drop(output);
        if downloaded != file.size {
            return Err(tf!("download.error.size_mismatch", url = url));
        }
        let actual_sha1 = format_sha1(sha1.finalize().as_slice());
        let actual_sha512 = format_sha512_hex(sha512.finalize().as_slice());
        if file
            .hashes
            .sha1
            .as_deref()
            .is_some_and(|expected| !actual_sha1.eq_ignore_ascii_case(expected))
            || file
                .hashes
                .sha512
                .as_deref()
                .is_some_and(|expected| !actual_sha512.eq_ignore_ascii_case(expected))
        {
            return Err(tf!("mrpack.error.hash_mismatch", path = file_name));
        }
        fs::rename(&temporary, &destination).map_err(|error| {
            tf!(
                "file.error.finalize",
                path = destination.display(),
                error = error
            )
        })?;
        Ok(file_name.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub fn list_modrinth_datapacks(minecraft_dir: &Path) -> Vec<String> {
    let directory = minecraft_dir.join(".prplauncher").join("datapacks");
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            (metadata.is_file()
                && !metadata.is_symlink()
                && name.to_ascii_lowercase().ends_with(".zip"))
            .then_some(name)
        })
        .collect::<Vec<_>>();
    files.sort_by_key(|name| name.to_ascii_lowercase());
    files
}

pub fn copy_modrinth_datapack_to_world(
    minecraft_dir: &Path,
    profile_id: &str,
    file_name: &str,
    world_name: &str,
) -> Result<String, String> {
    validate_pack_name(profile_id)?;
    let file_name = safe_zip_filename(file_name)?;
    let world_name = world_name.trim();
    if world_name.is_empty()
        || world_name == "."
        || world_name == ".."
        || world_name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return Err(t("modrinth.error.invalid_world").to_owned());
    }
    let library_dir = minecraft_dir.join(".prplauncher").join("datapacks");
    let source = library_dir.join(&file_name);
    let source_meta = fs::symlink_metadata(&source)
        .map_err(|error| tf!("file.error.read", path = source.display(), error = error))?;
    if !source_meta.is_file() || source_meta.file_type().is_symlink() {
        return Err(tf!(
            "file.error.read",
            path = source.display(),
            error = "not a regular file"
        ));
    }
    let game_dir = crate::launcher::profile_game_directory(minecraft_dir, profile_id);
    let saves_dir = game_dir.join("saves");
    let saves_meta = fs::symlink_metadata(&saves_dir).map_err(|error| {
        tf!(
            "modrinth.error.world_not_found",
            world = world_name,
            error = error
        )
    })?;
    if !saves_meta.is_dir() || saves_meta.file_type().is_symlink() {
        return Err(t("modrinth.error.invalid_world").to_owned());
    }
    let save_dir = saves_dir.join(world_name);
    let save_meta = fs::symlink_metadata(&save_dir).map_err(|error| {
        tf!(
            "modrinth.error.world_not_found",
            world = world_name,
            error = error
        )
    })?;
    if !save_meta.is_dir() || save_meta.file_type().is_symlink() {
        return Err(t("modrinth.error.invalid_world").to_owned());
    }
    let target_dir = save_dir.join("datapacks");
    ensure_content_directory(&target_dir)?;
    let target = target_dir.join(&file_name);
    if target.exists() {
        return Err(tf!(
            "modrinth.error.datapack_exists_in_world",
            file = file_name,
            world = world_name
        ));
    }
    let temporary = target_dir.join(format!(".{file_name}.{}.part", unique_suffix()));
    fs::copy(&source, &temporary).map_err(|error| {
        tf!(
            "file.error.write",
            path = temporary.display(),
            error = error
        )
    })?;
    fs::rename(&temporary, &target).map_err(|error| {
        tf!(
            "file.error.finalize",
            path = target.display(),
            error = error
        )
    })?;
    Ok(file_name)
}

pub fn list_profile_worlds(minecraft_dir: &Path, profile_id: &str) -> Vec<String> {
    if validate_pack_name(profile_id).is_err() {
        return Vec::new();
    }
    let saves = crate::launcher::profile_game_directory(minecraft_dir, profile_id).join("saves");
    let Ok(entries) = fs::read_dir(saves) else {
        return Vec::new();
    };
    let mut worlds = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            (metadata.is_dir() && !metadata.is_symlink()).then_some(name)
        })
        .collect::<Vec<_>>();
    worlds.sort_by_key(|name| name.to_lowercase());
    worlds
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA1: &str = "0000000000000000000000000000000000000000";
    const SHA512: &str = "00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn search_url_encodes_query_facets_and_pagination() {
        let url = build_search_url(
            "seasons & optimizations",
            Some("1.20.1"),
            Some("fabric"),
            Some("technology"),
            ModrinthSort::Downloads,
            20,
            10,
        );
        assert!(url.starts_with("https://api.modrinth.com/v2/search?"));
        assert!(url.contains("query=seasons%20%26%20optimizations"));
        assert!(url.contains("index=downloads"));
        assert!(url.contains("offset=20"));
        assert!(url.contains("limit=10"));
        let facets = url
            .split("facets=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .unwrap();
        let decoded = percent_decode(facets);
        let value: Value = serde_json::from_str(&decoded).unwrap();
        assert_eq!(
            value,
            serde_json::json!([
                ["project_type:modpack"],
                ["versions:1.20.1"],
                ["categories:fabric"],
                ["categories:technology"]
            ])
        );
    }

    fn percent_decode(value: &str) -> String {
        let bytes = value.as_bytes();
        let mut output = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' && index + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
                output.push(u8::from_str_radix(hex, 16).unwrap());
                index += 3;
            } else {
                output.push(bytes[index]);
                index += 1;
            }
        }
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn mod_search_url_uses_mod_project_type_and_pack_compatibility_facets() {
        let url = build_project_search_url(&ModrinthSearchOptions {
            project_type: ModrinthProjectType::Mod,
            query: "sodium",
            game_version: Some("1.21.1"),
            loader: Some("fabric"),
            category: Some("technology"),
            sort: ModrinthSort::Downloads,
            offset: 0,
            limit: 20,
        });
        let facets = url
            .split("facets=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .unwrap();
        let decoded = percent_decode(facets);
        let value: Value = serde_json::from_str(&decoded).unwrap();
        assert_eq!(
            value,
            serde_json::json!([
                ["project_type:mod"],
                ["versions:1.21.1"],
                ["categories:fabric"],
                ["categories:technology"]
            ])
        );
    }

    #[test]
    fn specialized_catalog_search_uses_correct_project_facets() {
        for (project_type, expected) in [
            (ModrinthProjectType::Resourcepack, "resourcepack"),
            (ModrinthProjectType::Shader, "shader"),
        ] {
            let url = build_project_search_url(&ModrinthSearchOptions {
                project_type,
                query: "test",
                game_version: None,
                loader: None,
                category: None,
                sort: ModrinthSort::Relevance,
                offset: 0,
                limit: 20,
            });
            let facets = url
                .split("facets=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap();
            let value: Value = serde_json::from_str(&percent_decode(facets)).unwrap();
            assert_eq!(
                value,
                serde_json::json!([[format!("project_type:{expected}")]])
            );
        }
        let url = build_project_search_url(&ModrinthSearchOptions {
            project_type: ModrinthProjectType::Datapack,
            query: "test",
            game_version: Some("1.21.1"),
            loader: None,
            category: None,
            sort: ModrinthSort::Relevance,
            offset: 0,
            limit: 20,
        });
        let facets = url
            .split("facets=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        let value: Value = serde_json::from_str(&percent_decode(facets)).unwrap();
        assert_eq!(
            value,
            serde_json::json!([
                ["project_type:mod"],
                ["versions:1.21.1"],
                ["categories:datapack"]
            ])
        );
    }

    #[test]
    fn specialized_project_gallery_is_deserialized() {
        let project: ModrinthProject = serde_json::from_str(
            r#"{"title":"Pack","gallery":[{"url":"https://cdn.modrinth.com/data/x/gallery/banner.png","featured":true,"title":"Banner","description":"Preview"}]}"#,
        ).unwrap();
        assert_eq!(project.gallery.len(), 1);
        assert!(project.gallery[0].featured);
        assert_eq!(project.gallery[0].title.as_deref(), Some("Banner"));
    }

    #[test]
    fn content_zip_names_reject_paths_and_non_zip_files() {
        assert_eq!(safe_zip_filename("pack.zip").unwrap(), "pack.zip");
        for invalid in [
            "../pack.zip",
            "folder\\pack.zip",
            "notes.txt",
            "",
            "bad?.zip",
        ] {
            assert!(safe_zip_filename(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn datapack_library_copy_installs_into_the_selected_world() {
        let root = std::env::temp_dir().join(format!(
            "prplauncher-datapack-test-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let library = root.join(".prplauncher/datapacks");
        let world = root.join("saves/test-world");
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(&world).unwrap();
        fs::write(library.join("pack.zip"), b"datapack archive").unwrap();
        copy_modrinth_datapack_to_world(&root, "test-profile", "pack.zip", "test-world").unwrap();
        assert_eq!(
            fs::read(world.join("datapacks/pack.zip")).unwrap(),
            b"datapack archive"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn search_url_handles_cyrillic_and_limits() {
        let url = build_search_url("сборка", None, None, None, ModrinthSort::Relevance, 0, 500);
        assert!(url.contains("query=%D1%81%D0%B1%D0%BE%D1%80%D0%BA%D0%B0"));
        assert!(url.ends_with("limit=100"));
        assert!(!url.contains("versions:"));
    }

    #[test]
    fn parses_search_project_versions_and_tags() {
        let page: ModrinthSearchPage = serde_json::from_str(
            r#"{"hits":[{"project_id":"abc","slug":"pack","title":"Pack","description":"Desc","author":"user","categories":["fabric"],"versions":["1.20.1"],"downloads":42,"follows":7,"icon_url":"https://cdn.modrinth.com/icon.png"}],"offset":0,"limit":20,"total_hits":1}"#,
        )
        .unwrap();
        assert_eq!(page.total_hits, 1);
        assert_eq!(page.hits[0].title, "Pack");
        assert_eq!(page.hits[0].downloads, 42);

        let project: ModrinthProject = serde_json::from_str(
            r#"{"id":"abc","slug":"pack","title":"Pack","body":"Hello","game_versions":["1.20.1"],"loaders":["fabric"],"downloads":10,"followers":2,"icon_url":null}"#,
        )
        .unwrap();
        assert_eq!(project.slug, "pack");
        assert_eq!(project.followers, 2);
        assert!(project.icon_url.is_none());

        let versions: Vec<ModrinthVersion> = serde_json::from_str(
            r#"[{"id":"v1","project_id":"abc","name":"1.0","version_number":"1.0","version_type":"release","game_versions":["1.20.1"],"loaders":["fabric"],"date_published":"2026-01-01T00:00:00Z","downloads":5,"files":[{"filename":"pack.mrpack","url":"https://cdn.modrinth.com/data/abc/pack.mrpack","primary":true,"size":123,"hashes":{"sha1":"0000000000000000000000000000000000000000","sha512":null}}]}]"#,
        )
        .unwrap();
        assert_eq!(versions[0].version_number, "1.0");
        assert_eq!(versions[0].files[0].filename, "pack.mrpack");
        assert_eq!(versions[0].files[0].hashes.sha1.as_deref(), Some(SHA1));
        assert!(versions[0].files[0].hashes.sha512.is_none());
    }

    #[test]
    fn primary_file_is_preferred_and_metadata_is_validated() {
        let version: ModrinthVersion = serde_json::from_str(&format!(
            r#"{{"id":"v1","version_number":"2.0","name":"Version 2.0","version_type":"release","game_versions":["1.20.1"],"loaders":["fabric"],"files":[{{"filename":"other.mrpack","url":"https://cdn.modrinth.com/data/a/other.mrpack","primary":false,"size":10,"hashes":{{"sha1":"{SHA1}"}}}},{{"filename":"pack.mrpack","url":"https://cdn.modrinth.com/data/a/pack.mrpack","primary":true,"size":123,"hashes":{{"sha1":"{SHA1}","sha512":"{SHA512}"}}}}]}}"#
        ))
        .unwrap();
        let source = modrinth_version_install_source("Pack", &version).unwrap();
        assert_eq!(source.file.filename, "pack.mrpack");
        assert_eq!(source.project_title, "Pack");
        assert_eq!(source.version_label, "2.0");
        assert!(modrinth_version_supported(&version));

        let mut unsupported = version.clone();
        unsupported.loaders = vec!["datapack".to_owned()];
        assert!(!modrinth_version_supported(&unsupported));
        assert!(modrinth_version_install_source("Pack", &unsupported).is_err());

        let mut bad_hash = version.clone();
        bad_hash.files[1].hashes.sha1 = Some("xyz".to_owned());
        assert!(modrinth_version_install_source("Pack", &bad_hash).is_err());

        let mut bad_url = version;
        bad_url.files[1].url = "https://evil.example/pack.mrpack".to_owned();
        assert!(modrinth_version_install_source("Pack", &bad_url).is_err());
    }

    #[test]
    fn mod_filenames_are_restricted_to_safe_jar_leaf_names() {
        assert_eq!(
            safe_mod_filename("sodium-fabric.jar").unwrap(),
            "sodium-fabric.jar"
        );
        for invalid in [
            "../escape.jar",
            "mods\\escape.jar",
            "C:escape.jar",
            "notes.txt",
            "",
            "bad?.jar",
        ] {
            assert!(safe_mod_filename(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn cdn_urls_require_https_and_modrinth_hosts() {
        assert!(validate_modrinth_cdn_url("https://cdn.modrinth.com/data/a/b.mrpack").is_ok());
        assert!(validate_modrinth_cdn_url("https://cdn-raw.modrinth.com/data/a/icon.png").is_ok());
        for invalid in [
            "http://cdn.modrinth.com/data/a/b.mrpack",
            "https://api.modrinth.com/v2/project/a",
            "https://cdn.modrinth.com.evil.example/a",
            "https://user@cdn.modrinth.com/a",
            "https://cdn.modrinth.com/a b",
            "https://cdn.modrinth.com/a\\b",
        ] {
            assert!(validate_modrinth_cdn_url(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn pack_name_sanitization_produces_valid_names() {
        for title in [
            "Fabulously Optimized",
            "Pack: <Best> / Test? * \"quoted\" | name",
            "....",
            "Очень длинное название сборки модов для Minecraft которая не помещается в лимит",
            "   .hidden   pack...   ",
        ] {
            let name = sanitize_modrinth_pack_name(title);
            assert!(!name.is_empty());
            assert!(name.len() <= 48, "{name}");
            validate_pack_name(&name)
                .unwrap_or_else(|error| panic!("{title:?} -> {name:?}: {error}"));
        }
        assert_eq!(sanitize_modrinth_pack_name("...."), "Modrinth Pack");
        assert_eq!(sanitize_modrinth_pack_name(" Pack: Test "), "Pack Test");
    }

    #[test]
    fn markdown_is_converted_to_readable_plain_text() {
        let text = clean_markdown_text(
            "# Heading\n\n**Bold** and [a link](https://example.com) plus `code`\n\n- item one\n> quote\n\n```\ncode line\n```\n<div>html</div>",
        );
        assert!(text.contains("Heading"));
        assert!(text.contains("Bold and a link (https://example.com) plus code"));
        assert!(text.contains("• item one"));
        assert!(text.contains("quote"));
        assert!(text.contains("code line"));
        assert!(text.contains("html"));
        assert!(!text.contains("```"));
        assert!(!text.contains("**"));
        assert!(!text.contains("<div>"));
    }

    #[test]
    fn markdown_images_and_linked_badges_are_cleaned() {
        let text = clean_markdown_text(
            "[![How to install](https://i.ibb.co/r2rpnjc/howtomr.png)](https://download.fo/install)\n\
             [![Get help on Discord](https://i.ibb.co/qJLSFXs/discord-mr.png)](https://download.fo/discord)\n\
             ![Rate the modpack (https://i.ibb.co/8xXhMvz/rate-mr.png)](https://download.fo/rate)",
        );
        assert_eq!(
            text,
            "How to install\nGet help on Discord\nRate the modpack"
        );
        assert!(!text.contains("!["));
        assert!(!text.contains("]("));
        assert!(!text.contains("http"));
    }

    #[test]
    fn markdown_links_support_nested_parentheses_and_html_entities() {
        let text = clean_markdown_text(
            "[Wiki](https://en.wikipedia.org/wiki/Foo_(bar)) and [**bold**](https://example.com/?a=1&amp;b=2)\n\
             First<br/>Second&nbsp;&mdash; third\n\
             <a href=\"https://example.com\">HTML link</a><br>\n\
             ---\n\
             - [x] done",
        );
        assert!(text.contains("Wiki (https://en.wikipedia.org/wiki/Foo_(bar))"));
        assert!(text.contains("bold (https://example.com/?a=1&b=2)"));
        assert!(text.contains("First\nSecond — third"));
        assert!(text.contains("HTML link"));
        assert!(text.contains("• [x] done"));
        assert!(!text.contains("<br"));
        assert!(!text.contains("&nbsp;"));
        assert!(!text.contains("href="));
    }

    #[test]
    fn markdown_reference_links_are_resolved_and_definitions_removed() {
        let text = clean_markdown_text(
            "*By using this modpack, [you agree to the disclaimers][16].*\n\
             [![Host](https://example.com/host.png) Need a host?][15]\n\
             See [the wiki][].\n\n\
             [16]: https://example.com/terms\n\
             [15]: https://example.com/host\n\
             [the wiki]: https://example.com/wiki",
        );
        assert!(text.contains(
            "By using this modpack, you agree to the disclaimers (https://example.com/terms)."
        ));
        assert!(text.contains("Host Need a host?"));
        assert!(text.contains("See the wiki (https://example.com/wiki)."));
        assert!(!text.contains("[16]"));
        assert!(!text.contains("]["));
        assert!(!text.contains("example.com/host.png"));
        assert!(!text.contains("[15]:"));
    }
}
