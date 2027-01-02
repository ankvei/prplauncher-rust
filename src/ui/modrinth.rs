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

const MODRINTH_PAGE_SIZE: usize = 20;
const MAX_ICON_REQUESTS_PER_FRAME: usize = 8;
const VERSIONS_PAGE_SIZE: usize = 20;
const BODY_PREVIEW_MAX_LINES: usize = 10;
const BODY_PREVIEW_MAX_CHARS: usize = 1000;
const DETAILS_SCROLLBAR_GUTTER: f32 = 16.0;

#[derive(Default)]
struct ModrinthWindowActions {
    retry_tags: bool,
    filters_changed: bool,
    search: bool,
    search_append: bool,
    select_project: Option<versions::ModrinthSearchHit>,
    install_version: Option<String>,
    open_url: Option<String>,
    icon_requests: Vec<String>,
    select_tab: Option<ModrinthTab>,
    select_detail_tab: Option<ModrinthDetailTab>,
    check_manager: bool,
    update_mod: Option<String>,
    apply_datapack: Option<(String, String)>,
}

pub(super) struct VersionCard {
    id: String,
    label: String,
    version_type: String,
    game_versions: String,
    loaders: String,
    file_line: Option<String>,
    date: String,
}

pub(super) struct ProjectBody {
    full: String,
    preview: String,
    truncated: bool,
    image_urls: Vec<String>,
}

fn build_body_preview(full: &str) -> (String, bool) {
    let mut preview = String::new();
    let mut used_chars = 0usize;
    let mut truncated = false;
    for (line_index, line) in full.split('\n').enumerate() {
        if line_index >= BODY_PREVIEW_MAX_LINES {
            truncated = true;
            break;
        }
        if line_index > 0 {
            preview.push('\n');
            used_chars += 1;
        }
        let mut line_chars = 0usize;
        for ch in line.chars() {
            if used_chars >= BODY_PREVIEW_MAX_CHARS {
                truncated = true;
                break;
            }
            preview.push(ch);
            used_chars += 1;
            line_chars += 1;
        }
        if line_chars < line.chars().count() {
            truncated = true;
            break;
        }
    }
    if truncated && !preview.is_empty() {
        preview.push('…');
    }
    (preview, truncated)
}

fn markdown_image_urls(markdown: &str) -> Vec<String> {
    let mut images = Vec::new();
    let mut rest = markdown;
    while images.len() < 12 {
        let Some(image_start) = rest.find("![") else {
            break;
        };
        let after_alt = &rest[image_start + 2..];
        let Some(alt_end) = after_alt.find("](") else {
            rest = after_alt;
            continue;
        };
        let after_url = &after_alt[alt_end + 2..];
        let Some(url_end) = after_url.find(')') else {
            break;
        };
        let url = after_url[..url_end]
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(['<', '>']);
        if !url.is_empty() && !images.iter().any(|existing| existing == url) {
            images.push(url.to_owned());
        }
        rest = &after_url[url_end + 1..];
    }
    images
}

fn build_project_body(markdown: &str) -> Option<ProjectBody> {
    let image_urls = markdown_image_urls(markdown);
    let full = versions::clean_markdown_text(markdown);
    if full.is_empty() {
        return None;
    }
    let (preview, truncated) = build_body_preview(&full);
    Some(ProjectBody {
        full,
        preview,
        truncated,
        image_urls,
    })
}

fn sort_label(sort: versions::ModrinthSort) -> &'static str {
    match sort {
        versions::ModrinthSort::Relevance => t("modrinth.sort.relevance"),
        versions::ModrinthSort::Downloads => t("modrinth.sort.downloads"),
        versions::ModrinthSort::Follows => t("modrinth.sort.follows"),
        versions::ModrinthSort::Newest => t("modrinth.sort.newest"),
        versions::ModrinthSort::Updated => t("modrinth.sort.updated"),
    }
}

fn loader_choices() -> [(&'static str, &'static str); 4] {
    [
        ("fabric", t("modrinth.loader.fabric")),
        ("forge", t("modrinth.loader.forge")),
        ("neoforge", t("modrinth.loader.neoforge")),
        ("quilt", t("modrinth.loader.quilt")),
    ]
}

fn loader_label(loader: Option<&str>) -> String {
    match loader {
        None => t("modrinth.filter.any_loader").to_owned(),
        Some(value) => loader_choices()
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(value))
            .map(|(_, label)| (*label).to_owned())
            .unwrap_or_else(|| value.to_owned()),
    }
}

fn display_category(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn truncate_card_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

impl LauncherApp {
    pub(super) fn open_modrinth_window(&mut self, ctx: &egui::Context) {
        let mod_filters_changed = self.modrinth.tab != ModrinthTab::Modpacks
            && self.modrinth.tab != ModrinthTab::Manager
            && self.sync_modrinth_mod_filters();
        self.modrinth_window_open = true;
        if !self.modrinth_fonts_loaded {
            self.modrinth_fonts_loaded = true;
            load_modrinth_font_fallbacks(ctx);
        }
        if !self.modrinth.tags_loaded && !self.modrinth.tags_loading {
            self.start_modrinth_tags_request(ctx);
        }
        if self.modrinth.tab == ModrinthTab::Manager {
            self.start_modrinth_manager_check(ctx);
        } else if self.modrinth.search_generation == 0 || mod_filters_changed {
            self.start_modrinth_search(ctx, false);
        }
        show_centered_viewport(ctx, modrinth_viewport_id(), Vec2::new(980.0, 680.0));
    }

    fn start_modrinth_tags_request(&mut self, ctx: &egui::Context) {
        if self.modrinth.tags_loading {
            return;
        }
        self.modrinth.tags_loading = true;
        self.modrinth.tags_error = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::load_modrinth_tags();
            let _ = sender.send(AppEvent::ModrinthTagsLoaded(result));
            ctx.request_repaint();
        });
    }

    fn start_modrinth_search(&mut self, ctx: &egui::Context, append: bool) {
        let state = &mut self.modrinth;
        if append {
            if state.search_loading
                || state.search_append_loading
                || state.search_results.is_empty()
                || state.search_results.len() >= state.total_hits
            {
                return;
            }
            state.search_append_loading = true;
            state.search_error = None;
        } else {
            state.search_generation = state.search_generation.wrapping_add(1);
            state.search_loading = true;
            state.search_append_loading = false;
            state.search_error = None;
        }
        let generation = state.search_generation;
        let offset = if append {
            state.search_results.len()
        } else {
            0
        };
        let query = state.search_query.trim().to_owned();
        let project_type = state.tab;
        let game_version = state.game_version.clone();
        let loader = state.loader.clone();
        let category = state.category.clone();
        let sort = state.sort;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = match project_type {
                ModrinthTab::Modpacks => versions::search_modpacks(
                    &query,
                    game_version.as_deref(),
                    loader.as_deref(),
                    category.as_deref(),
                    sort,
                    offset,
                    MODRINTH_PAGE_SIZE,
                ),
                ModrinthTab::Mods => versions::search_mods(
                    &query,
                    game_version.as_deref(),
                    loader.as_deref(),
                    category.as_deref(),
                    sort,
                    offset,
                    MODRINTH_PAGE_SIZE,
                ),
                ModrinthTab::Resourcepacks | ModrinthTab::Shaderpacks | ModrinthTab::Datapacks => {
                    let project_type = match project_type {
                        ModrinthTab::Resourcepacks => versions::ModrinthProjectType::Resourcepack,
                        ModrinthTab::Shaderpacks => versions::ModrinthProjectType::Shader,
                        ModrinthTab::Datapacks => versions::ModrinthProjectType::Datapack,
                        _ => unreachable!(),
                    };
                    versions::search_projects(&versions::ModrinthSearchOptions {
                        project_type,
                        query: &query,
                        game_version: game_version.as_deref(),
                        loader: None,
                        category: category.as_deref(),
                        sort,
                        offset,
                        limit: MODRINTH_PAGE_SIZE,
                    })
                }
                ModrinthTab::Manager => return,
            };
            let _ = sender.send(AppEvent::ModrinthSearchLoaded {
                generation,
                append,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn select_modrinth_project(&mut self, ctx: &egui::Context, hit: versions::ModrinthSearchHit) {
        let project_id = hit.project_id.clone();
        let state = &mut self.modrinth;
        state.selected_project_id = Some(project_id.clone());
        state.selected_hit = Some(hit);
        state.project = None;
        state.project_body = None;
        state.body_expanded = false;
        state.detail_tab = ModrinthDetailTab::Description;
        state.selected_datapack_world = None;
        state.project_loading = true;
        state.project_error = None;
        state.project_generation = state.project_generation.wrapping_add(1);
        state.versions.clear();
        state.version_cards.clear();
        state.visible_version_count = 0;
        state.versions_loading = true;
        state.versions_error = None;
        state.versions_generation = state.versions_generation.wrapping_add(1);
        state.selected_version_id = None;
        state.action_error = None;
        self.start_modrinth_project_request(ctx, project_id.clone());
        self.start_modrinth_versions_request(ctx, project_id);
    }

    fn start_modrinth_project_request(&mut self, ctx: &egui::Context, project_id: String) {
        let generation = self.modrinth.project_generation;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::get_modrinth_project(&project_id);
            let _ = sender.send(AppEvent::ModrinthProjectLoaded {
                project_id,
                generation,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn start_modrinth_versions_request(&mut self, ctx: &egui::Context, project_id: String) {
        let state = &mut self.modrinth;
        state.versions_generation = state.versions_generation.wrapping_add(1);
        let generation = state.versions_generation;
        state.versions_loading = true;
        state.versions_error = None;
        let game_version = state.game_version.clone();
        let loader = (state.tab == ModrinthTab::Mods)
            .then(|| state.loader.clone())
            .flatten();
        let allow_other_loaders = matches!(
            state.tab,
            ModrinthTab::Resourcepacks | ModrinthTab::Shaderpacks | ModrinthTab::Datapacks
        );
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::get_modrinth_versions_for_type(
                &project_id,
                game_version.as_deref(),
                loader.as_deref(),
                allow_other_loaders,
            );
            let _ = sender.send(AppEvent::ModrinthVersionsLoaded {
                project_id,
                generation,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn request_modrinth_icon(&mut self, ctx: &egui::Context, url: String) {
        let state = &mut self.modrinth;
        if state.icon_textures.contains_key(&url)
            || state.icon_errors.contains(&url)
            || state.icon_loading.contains(&url)
        {
            return;
        }
        state.icon_loading.insert(url.clone());
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::fetch_modrinth_icon(&url);
            let _ = sender.send(AppEvent::ModrinthIconLoaded { url, result });
            ctx.request_repaint();
        });
    }

    fn install_selected_modrinth_version(&mut self, ctx: &egui::Context, version_id: String) {
        if self.modrinth.tab == ModrinthTab::Mods {
            self.install_modrinth_mod_version(version_id, None, ctx);
            return;
        }
        if matches!(
            self.modrinth.tab,
            ModrinthTab::Resourcepacks | ModrinthTab::Shaderpacks | ModrinthTab::Datapacks
        ) {
            self.install_modrinth_content_version(version_id, ctx);
            return;
        }
        let Some(version) = self
            .modrinth
            .versions
            .iter()
            .find(|version| version.id == version_id)
            .cloned()
        else {
            return;
        };
        let project_title = self
            .modrinth
            .project
            .as_ref()
            .map(|project| project.title.clone())
            .filter(|title| !title.trim().is_empty())
            .or_else(|| {
                self.modrinth
                    .selected_hit
                    .as_ref()
                    .map(|hit| hit.title.clone())
            })
            .unwrap_or_else(|| "Modrinth Pack".to_owned());
        let source = match versions::modrinth_version_install_source(&project_title, &version) {
            Ok(source) => source,
            Err(error) => {
                self.modrinth.action_error = Some(error);
                return;
            }
        };
        if let Err(error) = self.open_modrinth_create_window(ctx, source) {
            self.modrinth.action_error = Some(error.clone());
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
        }
    }

    fn open_modrinth_create_window(
        &mut self,
        ctx: &egui::Context,
        source: versions::ModrinthInstallSource,
    ) -> Result<(), String> {
        if self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
        {
            return Err(t("status.cannot_edit_pack_busy").to_owned());
        }
        let minimized_id = self
            .create_windows
            .iter()
            .filter(|(_, window)| window.minimized && !window.install_busy)
            .map(|(id, _)| *id)
            .max();
        self.ensure_catalog();
        let window_id = if let Some(id) = minimized_id {
            id
        } else if self.create_windows.len() < MAX_CREATE_WINDOWS {
            let id = self.next_create_window_id;
            self.next_create_window_id = self.next_create_window_id.wrapping_add(1).max(1);
            id
        } else if let Some(id) = self
            .create_windows
            .iter()
            .filter(|(_, window)| !window.install_busy)
            .map(|(id, _)| *id)
            .max()
        {
            id
        } else {
            return Err(t("status.create_window_limit").to_owned());
        };
        let mut window = CreateWindowState::default();
        window.form.name = versions::sanitize_modrinth_pack_name(&source.project_title);
        window.form.modrinth_source = Some(source);
        self.create_windows.insert(window_id, window);
        self.focus_create_window(ctx, window_id);
        ctx.send_viewport_cmd_to(
            create_viewport_id(window_id),
            egui::ViewportCommand::InnerSize(Vec2::new(650.0, 590.0)),
        );
        Ok(())
    }

    pub(super) fn start_modrinth_install(&mut self, window_id: u64, ctx: &egui::Context) {
        if self.install_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            return;
        }
        let Some(source) = self.modrinth_source.clone() else {
            return;
        };
        if !self.validate_create_java(window_id, ctx) {
            return;
        }
        let name = self.create_name.trim().to_owned();
        if let Err(error) = versions::validate_pack_name(&name) {
            self.set_create_window_error(window_id, error.clone());
            self.focus_create_window(ctx, window_id);
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        if self
            .settings
            .minecraft_dir
            .join("versions")
            .join(&name)
            .exists()
        {
            let error = tf!("install.error.version_exists", name = name);
            self.set_create_window_error(window_id, error.clone());
            self.focus_create_window(ctx, window_id);
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        self.install_busy = true;
        self.install_progress = None;
        self.create_install_error = None;
        let cancellation = versions::InstallCancellation::new();
        self.install_cancellation = Some(cancellation.clone());
        self.push_console(tf!("console.modrinth_installing", name = name), false);
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let launch_settings = self.create_launch_settings.clone();
        let project_id = self
            .modrinth
            .selected_project_id
            .clone()
            .unwrap_or_default();
        let project_slug = self
            .modrinth
            .selected_hit
            .as_ref()
            .map(|hit| hit.slug.clone())
            .unwrap_or_default();
        let project_title = source.project_title.clone();
        let version_label = source.version_label.clone();
        let source_version_id = self
            .modrinth
            .selected_version_id
            .clone()
            .unwrap_or_default();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let installed = versions::install_modrinth_source(
                &minecraft_dir,
                &source,
                &versions::ModrinthInstallOptions {
                    name: &name,
                    use_launcher_memory: launch_settings.use_launcher_memory,
                    memory_mb: launch_settings.memory_mb,
                    tl_skin_cape: launch_settings.tl_skin_cape,
                },
                cancellation,
                |progress| {
                    let _ = sender.send(AppEvent::CreateInstallProgress {
                        window_id,
                        progress,
                    });
                    ctx.request_repaint();
                },
            );
            let result = installed.and_then(|name| {
                launcher::save_pack_launch_settings(&minecraft_dir, &name, &launch_settings)?;
                let marker_dir = minecraft_dir
                    .join("versions")
                    .join(&name)
                    .join(".prplauncher");
                std::fs::create_dir_all(&marker_dir).map_err(|error| {
                    tf!(
                        "launcher.error.create_folder",
                        path = marker_dir.display(),
                        error = error
                    )
                })?;
                launcher::write_json_atomically(
                    &marker_dir.join("modrinth.json"),
                    &serde_json::json!({
                        "project_id": project_id,
                        "slug": project_slug,
                        "title": project_title,
                        "version_label": version_label,
                        "source_version_id": source_version_id,
                    }),
                )?;
                Ok(name)
            });
            let _ = sender.send(AppEvent::CreateInstallFinished { window_id, result });
            ctx.request_repaint();
        });
    }

    fn install_modrinth_content_version(&mut self, version_id: String, ctx: &egui::Context) {
        if self.modrinth.mod_action_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            self.modrinth.action_error = Some(t("status.cannot_edit_pack_busy").to_owned());
            return;
        }
        let Some(version) = self
            .modrinth
            .versions
            .iter()
            .find(|version| version.id == version_id)
            .cloned()
        else {
            return;
        };
        let kind = match self.modrinth.tab {
            ModrinthTab::Resourcepacks => versions::ModrinthContentKind::Resourcepack,
            ModrinthTab::Shaderpacks => versions::ModrinthContentKind::Shaderpack,
            ModrinthTab::Datapacks => versions::ModrinthContentKind::Datapack,
            _ => return,
        };
        let profile_id = self.settings.selected_modpack.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        self.modrinth.mod_action_busy = true;
        self.modrinth.action_error = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result =
                versions::install_modrinth_content(&minecraft_dir, &profile_id, &version, kind);
            let _ = sender.send(AppEvent::ModrinthContentActionFinished { profile_id, result });
            ctx.request_repaint();
        });
    }

    fn apply_modrinth_datapack_to_world(
        &mut self,
        file_name: String,
        world_name: String,
        ctx: &egui::Context,
    ) {
        if self.modrinth.mod_action_busy || self.launch_in_progress || self.install_busy {
            self.modrinth.action_error = Some(t("status.cannot_edit_pack_busy").to_owned());
            return;
        }
        let profile_id = self.settings.selected_modpack.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        self.modrinth.mod_action_busy = true;
        self.modrinth.action_error = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::copy_modrinth_datapack_to_world(
                &minecraft_dir,
                &profile_id,
                &file_name,
                &world_name,
            );
            let _ = sender.send(AppEvent::ModrinthContentActionFinished { profile_id, result });
            ctx.request_repaint();
        });
    }

    fn sync_modrinth_mod_filters(&mut self) -> bool {
        let profile_id = self.settings.selected_modpack.clone();
        if self.modrinth.filter_profile_id.as_deref() == Some(profile_id.as_str()) {
            return false;
        }
        self.modrinth.filter_profile_id = Some(profile_id.clone());
        self.modrinth.selected_datapack_world = None;
        self.modrinth.category = None;
        match versions::inspect_modpack_version(&self.settings.minecraft_dir, &profile_id) {
            Ok(info) => {
                self.modrinth.game_version =
                    (!info.game_version.trim().is_empty()).then_some(info.game_version);
                self.modrinth.loader = versions::MODRINTH_SUPPORTED_LOADERS
                    .iter()
                    .find(|loader| loader.eq_ignore_ascii_case(&info.loader))
                    .map(|loader| (*loader).to_owned());
            }
            Err(_) => {
                self.modrinth.game_version = None;
                self.modrinth.loader = None;
            }
        }
        true
    }

    fn select_modrinth_tab(&mut self, tab: ModrinthTab, ctx: &egui::Context) {
        if self.modrinth.tab == tab {
            return;
        }
        self.modrinth.tab = tab;
        self.modrinth.search_results.clear();
        self.modrinth.total_hits = 0;
        self.modrinth.search_error = None;
        self.modrinth.search_append_loading = false;
        self.modrinth.category = None;
        if tab == ModrinthTab::Modpacks {
            self.modrinth.game_version = None;
            self.modrinth.loader = None;
            self.modrinth.filter_profile_id = None;
        }
        self.modrinth.selected_project_id = None;
        self.modrinth.selected_hit = None;
        self.modrinth.project = None;
        self.modrinth.project_body = None;
        self.modrinth.versions.clear();
        self.modrinth.version_cards.clear();
        self.modrinth.selected_version_id = None;
        self.modrinth.action_error = None;
        if tab != ModrinthTab::Modpacks && tab != ModrinthTab::Manager {
            self.sync_modrinth_mod_filters();
        }
        self.modrinth.detail_tab = ModrinthDetailTab::Description;
        if tab == ModrinthTab::Manager {
            self.start_modrinth_manager_check(ctx);
        } else {
            self.start_modrinth_search(ctx, false);
        }
    }

    pub(super) fn start_modrinth_manager_check(&mut self, ctx: &egui::Context) {
        let profile_id = self.settings.selected_modpack.clone();
        if self.modrinth.mod_action_busy {
            return;
        }
        if self.modrinth.manager_loading
            && self.modrinth.manager_profile_id.as_deref() == Some(profile_id.as_str())
        {
            return;
        }
        self.modrinth.manager_loading = false;
        let info =
            match versions::inspect_modpack_version(&self.settings.minecraft_dir, &profile_id) {
                Ok(info) => info,
                Err(error) => {
                    self.modrinth.manager_error = Some(error);
                    return;
                }
            };
        if info.game_version.trim().is_empty() {
            self.modrinth.manager_error = Some(t("modrinth.manager.profile_unknown").to_owned());
            return;
        }
        let loader = versions::MODRINTH_SUPPORTED_LOADERS
            .iter()
            .find(|loader| loader.eq_ignore_ascii_case(&info.loader))
            .map(|loader| (*loader).to_owned())
            .or_else(|| {
                (info.loader.eq_ignore_ascii_case("vanilla")
                    || info.loader.eq_ignore_ascii_case("vanilla + optifine"))
                .then(|| "minecraft".to_owned())
            });
        self.modrinth.manager_loading = true;
        self.modrinth.manager_profile_id = Some(profile_id.clone());
        self.modrinth.manager_error = None;
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let game_version = info.game_version;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::check_modrinth_mod_updates(
                &minecraft_dir,
                &profile_id,
                &game_version,
                loader.as_deref().unwrap_or(""),
            );
            let _ = sender.send(AppEvent::ModrinthManagerLoaded { profile_id, result });
            ctx.request_repaint();
        });
    }

    fn install_modrinth_mod_version(
        &mut self,
        version_id: String,
        replace_file_name: Option<String>,
        ctx: &egui::Context,
    ) {
        if self.modrinth.mod_action_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            self.modrinth.action_error = Some(t("status.cannot_edit_pack_busy").to_owned());
            return;
        }
        let Some(version) = self
            .modrinth
            .versions
            .iter()
            .find(|version| version.id == version_id)
            .cloned()
        else {
            return;
        };
        let project_title = self
            .modrinth
            .project
            .as_ref()
            .map(|project| project.title.clone())
            .or_else(|| {
                self.modrinth
                    .selected_hit
                    .as_ref()
                    .map(|hit| hit.title.clone())
            })
            .unwrap_or_else(|| t("modrinth.manager.unknown_mod").to_owned());
        let profile_id = self.settings.selected_modpack.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        self.modrinth.mod_action_busy = true;
        self.modrinth.action_error = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::install_modrinth_mod(
                &minecraft_dir,
                &profile_id,
                &project_title,
                &version,
                replace_file_name.as_deref(),
            );
            let _ = sender.send(AppEvent::ModrinthModActionFinished { profile_id, result });
            ctx.request_repaint();
        });
    }

    fn update_managed_mod(&mut self, file_name: &str, ctx: &egui::Context) {
        if self.modrinth.mod_action_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            self.modrinth.manager_error = Some(t("status.cannot_edit_pack_busy").to_owned());
            return;
        }
        let Some(managed) = self
            .modrinth
            .manager_mods
            .iter()
            .find(|item| item.file_name == file_name)
            .cloned()
        else {
            return;
        };
        let Some(version_id) = managed.latest_version_id else {
            return;
        };
        let profile_id = self.settings.selected_modpack.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        self.modrinth.mod_action_busy = true;
        self.modrinth.manager_error = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::get_modrinth_version(&version_id).and_then(|version| {
                versions::install_modrinth_mod(
                    &minecraft_dir,
                    &profile_id,
                    &managed.title,
                    &version,
                    Some(&managed.file_name),
                )
            });
            let _ = sender.send(AppEvent::ModrinthModActionFinished { profile_id, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn on_modrinth_tags_loaded(
        &mut self,
        result: Result<versions::ModrinthTags, String>,
    ) {
        self.modrinth.tags_loading = false;
        match result {
            Ok(tags) => {
                self.modrinth.tags_loaded = true;
                self.modrinth.tags_error = None;
                self.modrinth.game_versions = tags.game_versions;
                self.modrinth.categories = tags.categories;
                self.modrinth.mod_categories = tags.mod_categories;
                self.modrinth.resourcepack_categories = tags.resourcepack_categories;
                self.modrinth.shader_categories = tags.shader_categories;
            }
            Err(error) => {
                self.modrinth.tags_error = Some(error);
            }
        }
    }

    pub(super) fn on_modrinth_search_loaded(
        &mut self,
        generation: u64,
        append: bool,
        result: Result<versions::ModrinthSearchPage, String>,
    ) {
        if generation != self.modrinth.search_generation {
            return;
        }
        self.modrinth.search_loading = false;
        self.modrinth.search_append_loading = false;
        match result {
            Ok(page) => {
                if append {
                    self.modrinth.search_results.extend(page.hits);
                } else {
                    self.modrinth.search_results = page.hits;
                }
                self.modrinth.total_hits = page.total_hits;
                self.modrinth.search_error = None;
            }
            Err(error) => {
                if !append {
                    self.modrinth.search_results.clear();
                    self.modrinth.total_hits = 0;
                }
                self.modrinth.search_error = Some(error);
            }
        }
    }

    pub(super) fn on_modrinth_project_loaded(
        &mut self,
        project_id: String,
        generation: u64,
        result: Result<versions::ModrinthProject, String>,
    ) {
        if generation != self.modrinth.project_generation
            || self.modrinth.selected_project_id.as_deref() != Some(project_id.as_str())
        {
            return;
        }
        self.modrinth.project_loading = false;
        match result {
            Ok(project) => {
                self.modrinth.project_body = build_project_body(&project.body);
                self.modrinth.body_expanded = false;
                self.modrinth.project = Some(project);
                self.modrinth.project_error = None;
            }
            Err(error) => {
                self.modrinth.project = None;
                self.modrinth.project_body = None;
                self.modrinth.body_expanded = false;
                self.modrinth.project_error = Some(error);
            }
        }
    }

    pub(super) fn on_modrinth_versions_loaded(
        &mut self,
        project_id: String,
        generation: u64,
        result: Result<Vec<versions::ModrinthVersion>, String>,
    ) {
        if generation != self.modrinth.versions_generation
            || self.modrinth.selected_project_id.as_deref() != Some(project_id.as_str())
        {
            return;
        }
        self.modrinth.versions_loading = false;
        match result {
            Ok(versions) => {
                let content_tab = matches!(
                    self.modrinth.tab,
                    ModrinthTab::Resourcepacks | ModrinthTab::Shaderpacks | ModrinthTab::Datapacks
                );
                let versions: Vec<versions::ModrinthVersion> = versions
                    .into_iter()
                    .filter(|version| versions::modrinth_version_supported(version) || content_tab)
                    .collect();
                let selection_valid = self
                    .modrinth
                    .selected_version_id
                    .as_deref()
                    .is_some_and(|id| versions.iter().any(|version| version.id == id));
                if !selection_valid {
                    self.modrinth.selected_version_id =
                        versions.first().map(|version| version.id.clone());
                }
                let cards = build_version_cards(&versions);
                self.modrinth.visible_version_count = cards.len().min(VERSIONS_PAGE_SIZE);
                self.modrinth.version_cards = cards;
                self.modrinth.versions = versions;
                self.modrinth.versions_error = None;
                self.modrinth.action_error = None;
            }
            Err(error) => {
                self.modrinth.versions.clear();
                self.modrinth.version_cards.clear();
                self.modrinth.visible_version_count = 0;
                self.modrinth.selected_version_id = None;
                self.modrinth.versions_error = Some(error);
            }
        }
    }

    pub(super) fn on_modrinth_icon_loaded(
        &mut self,
        ctx: &egui::Context,
        url: String,
        result: Result<Vec<u8>, String>,
    ) {
        self.modrinth.icon_loading.remove(&url);
        match result {
            Ok(bytes) => match decode_modrinth_image(&bytes) {
                Ok(decoded) => {
                    let rgba = decoded.to_rgba8();
                    let width = rgba.width() as usize;
                    let height = rgba.height() as usize;
                    let color_image =
                        egui::ColorImage::from_rgba_unmultiplied([width, height], rgba.as_raw());
                    let texture = ctx.load_texture(
                        format!("modrinth-icon-{url}"),
                        color_image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.modrinth.icon_textures.insert(url.clone(), texture);
                    self.modrinth.icon_errors.remove(&url);
                }
                Err(_) => {
                    self.modrinth.icon_errors.insert(url);
                }
            },
            Err(_) => {
                self.modrinth.icon_errors.insert(url);
            }
        }
    }

    pub(super) fn draw_modrinth_window(&mut self, ctx: &egui::Context) {
        if !self.modrinth_window_open {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(t("modrinth.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([740.0, 480.0])
            .with_resizable(true)
            .with_transparent(true)
            .with_app_id("prplauncher-modrinth");
        let (close_requested, mut actions) =
            ctx.show_viewport_immediate(modrinth_viewport_id(), builder, |ui, _class| {
                let mut actions = ModrinthWindowActions::default();
                egui::Frame::new()
                    .fill(LIGHT)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        set_light_controls(ui);
                        self.draw_modrinth_ui(ui, &mut actions);
                    });
                (ui.input(|i| i.viewport().close_requested()), actions)
            });
        if close_requested {
            self.modrinth_window_open = false;
        }
        if actions.retry_tags {
            self.start_modrinth_tags_request(ctx);
        }
        if let Some(tab) = actions.select_tab {
            self.select_modrinth_tab(tab, ctx);
        }
        if let Some(tab) = actions.select_detail_tab {
            self.modrinth.detail_tab = tab;
        }
        if let Some((file_name, world_name)) = actions.apply_datapack.take() {
            self.apply_modrinth_datapack_to_world(file_name, world_name, ctx);
        }
        if actions.check_manager {
            self.start_modrinth_manager_check(ctx);
        }
        if let Some(file_name) = actions.update_mod.take() {
            self.update_managed_mod(&file_name, ctx);
        }
        if actions.filters_changed {
            self.start_modrinth_search(ctx, false);
            if let Some(project_id) = self.modrinth.selected_project_id.clone() {
                self.start_modrinth_versions_request(ctx, project_id);
            }
        } else if actions.search {
            self.start_modrinth_search(ctx, false);
        }
        if actions.search_append {
            self.start_modrinth_search(ctx, true);
        }
        if let Some(hit) = actions.select_project.take() {
            self.select_modrinth_project(ctx, hit);
        }
        if let Some(version_id) = actions.install_version.take() {
            self.install_selected_modrinth_version(ctx, version_id);
        }
        if let Some(url) = actions.open_url.take() {
            if let Err(error) = ely::open_url(&url) {
                self.modrinth.action_error =
                    Some(tf!("modrinth.error.open_project", error = error));
            }
        }
        for url in actions.icon_requests {
            self.request_modrinth_icon(ctx, url);
        }
    }

    fn draw_modrinth_ui(&mut self, ui: &mut egui::Ui, actions: &mut ModrinthWindowActions) {
        if self.modrinth.tab != ModrinthTab::Modpacks
            && self.modrinth.tab != ModrinthTab::Manager
            && self.sync_modrinth_mod_filters()
        {
            actions.filters_changed = true;
        }
        ui.horizontal_wrapped(|ui| {
            for (tab, key) in [
                (ModrinthTab::Modpacks, "modrinth.tab.modpacks"),
                (ModrinthTab::Mods, "modrinth.tab.mods"),
                (ModrinthTab::Resourcepacks, "modrinth.tab.resourcepacks"),
                (ModrinthTab::Shaderpacks, "modrinth.tab.shaderpacks"),
                (ModrinthTab::Datapacks, "modrinth.tab.datapacks"),
                (ModrinthTab::Manager, "modrinth.tab.manager"),
            ] {
                let selected = self.modrinth.tab == tab;
                if ui
                    .add(
                        egui::Button::new(RichText::new(t(key)).strong().color(TEXT))
                            .fill(if selected { PINK } else { PANEL_LIGHT }),
                    )
                    .clicked()
                    && !selected
                {
                    actions.select_tab = Some(tab);
                }
            }
        });
        ui.separator();
        if self.modrinth.tab == ModrinthTab::Manager {
            self.draw_modrinth_manager(ui, actions);
            return;
        }
        let (
            heading_key,
            intro_key,
            search_hint_key,
            no_results_key,
            select_hint_key,
            loading_project_key,
        ) = match self.modrinth.tab {
            ModrinthTab::Modpacks => (
                "modrinth.heading",
                "modrinth.intro",
                "modrinth.search_hint",
                "modrinth.no_results",
                "modrinth.select_hint",
                "modrinth.loading_project",
            ),
            ModrinthTab::Mods => (
                "modrinth.mods.heading",
                "modrinth.mods.intro",
                "modrinth.mods.search_hint",
                "modrinth.mods.no_results",
                "modrinth.mods.select_hint",
                "modrinth.mods.loading_project",
            ),
            ModrinthTab::Resourcepacks => (
                "modrinth.resourcepacks.heading",
                "modrinth.resourcepacks.intro",
                "modrinth.resourcepacks.search_hint",
                "modrinth.resourcepacks.no_results",
                "modrinth.resourcepacks.select_hint",
                "modrinth.resourcepacks.loading_project",
            ),
            ModrinthTab::Shaderpacks => (
                "modrinth.shaderpacks.heading",
                "modrinth.shaderpacks.intro",
                "modrinth.shaderpacks.search_hint",
                "modrinth.shaderpacks.no_results",
                "modrinth.shaderpacks.select_hint",
                "modrinth.shaderpacks.loading_project",
            ),
            ModrinthTab::Datapacks => (
                "modrinth.datapacks.heading",
                "modrinth.datapacks.intro",
                "modrinth.datapacks.search_hint",
                "modrinth.datapacks.no_results",
                "modrinth.datapacks.select_hint",
                "modrinth.datapacks.loading_project",
            ),
            ModrinthTab::Manager => unreachable!(),
        };
        ui.heading(t(heading_key));
        ui.label(RichText::new(t(intro_key)).size(11.0).color(MUTED));
        if self.modrinth.tab == ModrinthTab::Mods {
            ui.label(
                RichText::new(tf!(
                    "modrinth.mods.target_pack",
                    pack = self.settings.selected_modpack,
                    game = self
                        .modrinth
                        .game_version
                        .as_deref()
                        .unwrap_or(t("common.unknown")),
                    loader = self
                        .modrinth
                        .loader
                        .as_deref()
                        .unwrap_or(t("modrinth.filter.any_loader")),
                ))
                .size(11.0)
                .color(PINK_LIGHT),
            );
        } else if self.modrinth.tab != ModrinthTab::Modpacks {
            ui.label(
                RichText::new(tf!(
                    "modrinth.content.target_pack",
                    pack = self.settings.selected_modpack,
                    game = self
                        .modrinth
                        .game_version
                        .as_deref()
                        .unwrap_or(t("common.unknown")),
                ))
                .size(11.0)
                .color(PINK_LIGHT),
            );
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let search_width = (ui.available_width() - 110.0).max(160.0);
            let response = ui.add_sized(
                [search_width, 34.0],
                egui::TextEdit::singleline(&mut self.modrinth.search_query)
                    .hint_text(t(search_hint_key)),
            );
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                actions.search = true;
            }
            if ui
                .add_sized(
                    [100.0, 34.0],
                    egui::Button::new(RichText::new(t("modrinth.search")).strong().color(TEXT))
                        .fill(PINK),
                )
                .clicked()
            {
                actions.search = true;
            }
        });
        if self.modrinth.tags_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(t("modrinth.loading_tags"))
                        .size(11.0)
                        .color(MUTED),
                );
            });
        } else if let Some(error) = self.modrinth.tags_error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(Color32::DARK_RED, error);
                if ui.button(t("modrinth.retry")).clicked() {
                    actions.retry_tags = true;
                }
            });
        }
        let game_versions = self.modrinth.game_versions.clone();
        let categories = match self.modrinth.tab {
            ModrinthTab::Mods => self.modrinth.mod_categories.clone(),
            ModrinthTab::Resourcepacks => self.modrinth.resourcepack_categories.clone(),
            ModrinthTab::Shaderpacks => self.modrinth.shader_categories.clone(),
            ModrinthTab::Datapacks => Vec::new(),
            ModrinthTab::Modpacks => self.modrinth.categories.clone(),
            ModrinthTab::Manager => Vec::new(),
        };
        let mut filters_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t("modrinth.filters.version"))
                    .size(11.0)
                    .color(MUTED),
            );
            with_white_input(ui, |ui| {
                let selected_label = self
                    .modrinth
                    .game_version
                    .clone()
                    .unwrap_or_else(|| t("modrinth.filter.any_version").to_owned());
                egui::ComboBox::from_id_salt("modrinth-filter-version")
                    .selected_text(selected_label)
                    .width(110.0)
                    .height(260.0)
                    .show_ui(ui, |ui| {
                        set_light_controls(ui);
                        if ui
                            .selectable_value(
                                &mut self.modrinth.game_version,
                                None,
                                t("modrinth.filter.any_version"),
                            )
                            .changed()
                        {
                            filters_changed = true;
                        }
                        for version in &game_versions {
                            if ui
                                .selectable_value(
                                    &mut self.modrinth.game_version,
                                    Some(version.clone()),
                                    version,
                                )
                                .changed()
                            {
                                filters_changed = true;
                            }
                        }
                    });
            });
            if matches!(self.modrinth.tab, ModrinthTab::Modpacks | ModrinthTab::Mods) {
                ui.label(
                    RichText::new(t("modrinth.filters.loader"))
                        .size(11.0)
                        .color(MUTED),
                );
                with_white_input(ui, |ui| {
                    egui::ComboBox::from_id_salt("modrinth-filter-loader")
                        .selected_text(loader_label(self.modrinth.loader.as_deref()))
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            set_light_controls(ui);
                            if ui
                                .selectable_value(
                                    &mut self.modrinth.loader,
                                    None,
                                    t("modrinth.filter.any_loader"),
                                )
                                .changed()
                            {
                                filters_changed = true;
                            }
                            for (value, label) in loader_choices() {
                                if ui
                                    .selectable_value(
                                        &mut self.modrinth.loader,
                                        Some(value.to_owned()),
                                        label,
                                    )
                                    .changed()
                                {
                                    filters_changed = true;
                                }
                            }
                        });
                });
            }
            ui.label(
                RichText::new(t("modrinth.filters.category"))
                    .size(11.0)
                    .color(MUTED),
            );
            with_white_input(ui, |ui| {
                let selected_label = self
                    .modrinth
                    .category
                    .as_deref()
                    .map(display_category)
                    .unwrap_or_else(|| t("modrinth.filter.any_category").to_owned());
                egui::ComboBox::from_id_salt("modrinth-filter-category")
                    .selected_text(selected_label)
                    .width(120.0)
                    .height(260.0)
                    .show_ui(ui, |ui| {
                        set_light_controls(ui);
                        if ui
                            .selectable_value(
                                &mut self.modrinth.category,
                                None,
                                t("modrinth.filter.any_category"),
                            )
                            .changed()
                        {
                            filters_changed = true;
                        }
                        for category in &categories {
                            if ui
                                .selectable_value(
                                    &mut self.modrinth.category,
                                    Some(category.clone()),
                                    display_category(category),
                                )
                                .changed()
                            {
                                filters_changed = true;
                            }
                        }
                    });
            });
            ui.label(
                RichText::new(t("modrinth.filters.sort"))
                    .size(11.0)
                    .color(MUTED),
            );
            with_white_input(ui, |ui| {
                let current_sort = self.modrinth.sort;
                egui::ComboBox::from_id_salt("modrinth-filter-sort")
                    .selected_text(sort_label(current_sort))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        set_light_controls(ui);
                        for sort in versions::ModrinthSort::ALL {
                            if ui
                                .selectable_value(&mut self.modrinth.sort, sort, sort_label(sort))
                                .changed()
                            {
                                filters_changed = true;
                            }
                        }
                    });
            });
        });
        if filters_changed {
            actions.filters_changed = true;
        }
        ui.add_space(4.0);
        ui.separator();
        let available = ui.available_size();
        ui.horizontal_top(|ui| {
            let left_width = (available.x * 0.54).clamp(280.0, 560.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_width, available.y),
                Layout::top_down(Align::LEFT),
                |ui| {
                    draw_results_pane(ui, &self.modrinth, actions, no_results_key);
                },
            );
            ui.separator();
            let right_width = (ui.available_width() - DETAILS_SCROLLBAR_GUTTER).max(220.0);
            ui.allocate_ui_with_layout(
                Vec2::new(right_width, available.y),
                Layout::top_down(Align::LEFT),
                |ui| {
                    draw_details_pane(
                        ui,
                        &mut self.modrinth,
                        actions,
                        select_hint_key,
                        loading_project_key,
                        &self.settings.minecraft_dir,
                        &self.settings.selected_modpack,
                    );
                },
            );
        });
    }

    fn draw_modrinth_manager(&mut self, ui: &mut egui::Ui, actions: &mut ModrinthWindowActions) {
        ui.heading(t("modrinth.manager.heading"));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tf!(
                    "modrinth.manager.target_pack",
                    pack = self.settings.selected_modpack,
                ))
                .strong()
                .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.modrinth.manager_loading && !self.modrinth.mod_action_busy,
                        egui::Button::new(t("modrinth.manager.check")),
                    )
                    .clicked()
                {
                    actions.check_manager = true;
                }
            });
        });
        ui.label(
            RichText::new(t("modrinth.manager.intro"))
                .size(11.0)
                .color(MUTED),
        );
        ui.add_space(5.0);
        if self.modrinth.mod_action_busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("modrinth.manager.installing"));
            });
        }
        if self.modrinth.manager_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("modrinth.manager.checking"));
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("modrinth-managed-mods")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                show_scroll_message(
                    ui,
                    "modrinth-manager-error",
                    self.modrinth.manager_error.as_deref(),
                    Color32::DARK_RED,
                    true,
                );
                if self.modrinth.manager_mods.is_empty()
                    && !self.modrinth.manager_loading
                    && self.modrinth.manager_error.is_none()
                {
                    ui.label(RichText::new(t("modrinth.manager.empty")).color(MUTED));
                }
                for managed in &self.modrinth.manager_mods {
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(225, 235, 250, 30),
                        ))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&managed.title).strong().color(TEXT));
                                    ui.label(
                                        RichText::new(&managed.file_name).size(10.5).color(MUTED),
                                    );
                                    if let Some(installed) = &managed.installed_version_label {
                                        ui.label(
                                            RichText::new(tf!(
                                                "modrinth.manager.installed",
                                                version = installed
                                            ))
                                            .size(10.5)
                                            .color(MUTED),
                                        );
                                    } else if managed.project_id.is_none() {
                                        ui.label(
                                            RichText::new(t("modrinth.manager.untracked"))
                                                .size(10.5)
                                                .color(MUTED),
                                        );
                                    }
                                    if let Some(latest) = &managed.latest_version_label {
                                        ui.colored_label(
                                            Color32::from_rgb(156, 100, 34),
                                            tf!(
                                                "modrinth.manager.update_available",
                                                version = latest
                                            ),
                                        );
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if managed.latest_version_id.is_some() {
                                        if ui
                                            .add_enabled(
                                                !self.modrinth.mod_action_busy,
                                                egui::Button::new(t("modrinth.manager.update"))
                                                    .fill(PINK),
                                            )
                                            .clicked()
                                        {
                                            actions.update_mod = Some(managed.file_name.clone());
                                        }
                                    } else if managed.project_id.is_some()
                                        && managed.installed_version_id.is_some()
                                    {
                                        ui.label(
                                            RichText::new(t("modrinth.manager.up_to_date"))
                                                .size(10.5)
                                                .color(GREEN),
                                        );
                                    }
                                });
                            });
                        });
                    ui.add_space(5.0);
                }
            });
    }
}

fn draw_modrinth_icon(
    ui: &mut egui::Ui,
    state: &ModrinthWindowState,
    icon_url: Option<&str>,
    size: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    if let Some(texture) = icon_url.and_then(|url| state.icon_textures.get(url.trim())) {
        painter.image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.rect_filled(rect, egui::CornerRadius::same(8), PANEL_LIGHT);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "M",
            egui::FontId::proportional(size * 0.45),
            MUTED,
        );
    }
}

fn draw_modrinth_banner(ui: &mut egui::Ui, state: &ModrinthWindowState, url: &str, height: f32) {
    let width = ui.available_width().max(100.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(7), PANEL);
    if let Some(texture) = state.icon_textures.get(url.trim()) {
        let image_size = texture.resolution_vec2();
        if image_size.x > 0.0 && image_size.y > 0.0 {
            let scale = (rect.width() / image_size.x).min(rect.height() / image_size.y);
            let size = image_size * scale;
            let image_rect = egui::Rect::from_center_size(rect.center(), size);
            ui.painter().image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            t("modrinth.gallery.loading_image"),
            egui::FontId::proportional(11.0),
            MUTED,
        );
    }
}

fn decode_modrinth_image(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader.decode()
}

fn request_icon_for(
    state: &ModrinthWindowState,
    actions: &mut ModrinthWindowActions,
    icon_url: Option<&str>,
) {
    let Some(url) = icon_url.map(str::trim).filter(|url| !url.is_empty()) else {
        return;
    };
    if state.icon_textures.contains_key(url)
        || state.icon_loading.contains(url)
        || state.icon_errors.contains(url)
        || actions.icon_requests.len() >= MAX_ICON_REQUESTS_PER_FRAME
        || actions.icon_requests.iter().any(|existing| existing == url)
    {
        return;
    }
    actions.icon_requests.push(url.to_owned());
}

fn draw_results_pane(
    ui: &mut egui::Ui,
    state: &ModrinthWindowState,
    actions: &mut ModrinthWindowActions,
    no_results_key: &'static str,
) {
    if state.search_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t("modrinth.searching"));
        });
    } else if !state.search_results.is_empty() {
        ui.label(
            RichText::new(tf!("modrinth.results_count", count = state.total_hits))
                .size(11.0)
                .color(MUTED),
        );
    }
    egui::ScrollArea::vertical()
        .id_salt("modrinth-results-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            show_scroll_message(
                ui,
                "modrinth-search-error",
                state.search_error.as_deref(),
                Color32::DARK_RED,
                true,
            );
            if state.search_results.is_empty()
                && !state.search_loading
                && state.search_error.is_none()
            {
                ui.label(RichText::new(t(no_results_key)).color(MUTED));
            }
            for hit in &state.search_results {
                let icon_url = hit
                    .icon_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| !url.is_empty());
                request_icon_for(state, actions, icon_url);
                let selected =
                    state.selected_project_id.as_deref() == Some(hit.project_id.as_str());
                let frame = egui::Frame::new()
                    .fill(if selected {
                        Color32::from_rgba_unmultiplied(177, 67, 111, 84)
                    } else {
                        PANEL
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if selected {
                            PINK_LIGHT
                        } else {
                            Color32::from_rgba_unmultiplied(225, 235, 250, 36)
                        },
                    ))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            draw_modrinth_icon(ui, state, icon_url, 46.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&hit.title).strong().size(14.0).color(TEXT));
                                if !hit.author.trim().is_empty() {
                                    ui.label(
                                        RichText::new(tf!(
                                            "modrinth.by_author",
                                            author = hit.author
                                        ))
                                        .size(10.5)
                                        .color(MUTED),
                                    );
                                }
                                let description = truncate_card_text(hit.description.trim(), 180);
                                if !description.is_empty() {
                                    ui.label(RichText::new(description).size(11.0).color(MUTED));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(tf!(
                                            "modrinth.downloads",
                                            count = hit.downloads
                                        ))
                                        .size(10.0)
                                        .color(MUTED),
                                    );
                                    ui.label(
                                        RichText::new(tf!("modrinth.follows", count = hit.follows))
                                            .size(10.0)
                                            .color(MUTED),
                                    );
                                    for loader in hit
                                        .categories
                                        .iter()
                                        .filter(|category| {
                                            versions::MODRINTH_SUPPORTED_LOADERS
                                                .contains(&category.as_str())
                                        })
                                        .take(3)
                                    {
                                        ui.label(
                                            RichText::new(format!("#{loader}"))
                                                .size(10.0)
                                                .color(PINK_LIGHT),
                                        );
                                    }
                                });
                            });
                        });
                    });
                let response = ui
                    .interact(
                        frame.response.rect,
                        ui.scope_id().with(("modrinth-hit", &hit.project_id)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    actions.select_project = Some(hit.clone());
                }
                ui.add_space(6.0);
            }
            if !state.search_results.is_empty() && state.search_results.len() < state.total_hits {
                ui.vertical_centered(|ui| {
                    if state.search_append_loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t("modrinth.loading_more"));
                        });
                    } else if ui.button(t("modrinth.load_more")).clicked() {
                        actions.search_append = true;
                    }
                });
            }
        });
}

fn build_version_cards(versions_list: &[versions::ModrinthVersion]) -> Vec<VersionCard> {
    versions_list
        .iter()
        .map(|version| {
            let file_line = version
                .files
                .iter()
                .find(|file| file.primary)
                .or_else(|| version.files.first())
                .map(|file| {
                    tf!(
                        "modrinth.version_file",
                        file = file.filename,
                        size = format_bytes(file.size)
                    )
                });
            VersionCard {
                id: version.id.clone(),
                label: versions::modrinth_version_label(version),
                version_type: version.version_type.clone(),
                game_versions: version.game_versions.join(", "),
                loaders: version.loaders.join(", "),
                file_line,
                date: version
                    .date_published
                    .split('T')
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
            }
        })
        .collect()
}

fn draw_datapack_library_controls(
    ui: &mut egui::Ui,
    state: &mut ModrinthWindowState,
    actions: &mut ModrinthWindowActions,
    minecraft_dir: &std::path::Path,
    profile_id: &str,
) {
    ui.label(RichText::new(t("modrinth.datapacks.library")).strong());
    let worlds = versions::list_profile_worlds(minecraft_dir, profile_id);
    let world_label = state
        .selected_datapack_world
        .as_deref()
        .unwrap_or(t("modrinth.datapacks.choose_world"));
    egui::ComboBox::from_id_salt("modrinth-datapack-world")
        .selected_text(world_label)
        .width(ui.available_width().min(260.0))
        .show_ui(ui, |ui| {
            for world in &worlds {
                ui.selectable_value(
                    &mut state.selected_datapack_world,
                    Some(world.clone()),
                    world,
                );
            }
        });
    let datapacks = versions::list_modrinth_datapacks(minecraft_dir);
    if datapacks.is_empty() {
        ui.label(RichText::new(t("modrinth.datapacks.library_empty")).color(MUTED));
    }
    for file_name in datapacks {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&file_name).size(10.5).color(MUTED));
            let can_apply = state.selected_datapack_world.is_some() && !state.mod_action_busy;
            if ui
                .add_enabled(
                    can_apply,
                    egui::Button::new(t("modrinth.datapacks.add_to_world")),
                )
                .clicked()
            {
                if let Some(world) = state.selected_datapack_world.clone() {
                    actions.apply_datapack = Some((file_name.clone(), world));
                }
            }
        });
    }
}

fn draw_details_pane(
    ui: &mut egui::Ui,
    state: &mut ModrinthWindowState,
    actions: &mut ModrinthWindowActions,
    select_hint_key: &'static str,
    loading_project_key: &'static str,
    minecraft_dir: &std::path::Path,
    profile_id: &str,
) {
    egui::ScrollArea::vertical()
        .id_salt("modrinth-details-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let content_width = (ui.available_width() - DETAILS_SCROLLBAR_GUTTER).max(160.0);
            ui.set_min_width(content_width);
            ui.set_max_width(content_width);
            let Some(project_id) = state.selected_project_id.clone() else {
                if state.tab == ModrinthTab::Datapacks {
                    draw_datapack_library_controls(ui, state, actions, minecraft_dir, profile_id);
                } else {
                    ui.label(RichText::new(t(select_hint_key)).color(MUTED));
                }
                return;
            };
            if state.tab == ModrinthTab::Datapacks {
                draw_datapack_library_controls(ui, state, actions, minecraft_dir, profile_id);
            }
            {
                let project = state.project.as_ref();
                let hit = state.selected_hit.as_ref();
                show_scroll_message(
                    ui,
                    ("modrinth-project-error", &project_id),
                    state.project_error.as_deref(),
                    Color32::DARK_RED,
                    true,
                );
                if state.project_loading && project.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t(loading_project_key));
                    });
                }
                let title = project
                    .map(|project| project.title.trim())
                    .filter(|title| !title.is_empty())
                    .or_else(|| {
                        hit.map(|hit| hit.title.trim())
                            .filter(|title| !title.is_empty())
                    })
                    .unwrap_or(project_id.as_str())
                    .to_owned();
                let icon_url = project
                    .and_then(|project| project.icon_url.as_deref())
                    .or_else(|| hit.and_then(|hit| hit.icon_url.as_deref()))
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned);
                request_icon_for(state, actions, icon_url.as_deref());
                ui.horizontal(|ui| {
                    draw_modrinth_icon(ui, state, icon_url.as_deref(), 64.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&title).size(18.0).strong().color(TEXT));
                        if let Some(hit) = hit {
                            if !hit.author.trim().is_empty() {
                                ui.label(
                                    RichText::new(tf!("modrinth.by_author", author = hit.author))
                                        .size(11.0)
                                        .color(MUTED),
                                );
                            }
                        }
                        if let Some(project) = project {
                            ui.label(
                                RichText::new(tf!("modrinth.downloads", count = project.downloads))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                            ui.label(
                                RichText::new(tf!("modrinth.follows", count = project.followers))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        }
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    for (tab, key) in [
                        (
                            ModrinthDetailTab::Description,
                            "modrinth.detail.description",
                        ),
                        (ModrinthDetailTab::Gallery, "modrinth.detail.gallery"),
                        (ModrinthDetailTab::Changelog, "modrinth.detail.changelog"),
                        (ModrinthDetailTab::Versions, "modrinth.detail.versions"),
                    ] {
                        let selected = state.detail_tab == tab;
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t(key)).strong().color(TEXT))
                                    .fill(if selected { PINK } else { PANEL_LIGHT }),
                            )
                            .clicked()
                            && !selected
                        {
                            actions.select_detail_tab = Some(tab);
                        }
                    }
                });
                let slug = project
                    .map(|project| project.slug.trim())
                    .filter(|slug| !slug.is_empty())
                    .or_else(|| {
                        hit.map(|hit| hit.slug.trim())
                            .filter(|slug| !slug.is_empty())
                    })
                    .unwrap_or(project_id.as_str());
                let selected_version_available = !state.versions_loading
                    && state
                        .selected_version_id
                        .as_deref()
                        .is_some_and(|id| state.versions.iter().any(|version| version.id == id));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("modrinth.open_project")).clicked() {
                        let project_type = match state.tab {
                            ModrinthTab::Mods | ModrinthTab::Datapacks => "mod",
                            ModrinthTab::Resourcepacks => "resourcepack",
                            ModrinthTab::Shaderpacks => "shader",
                            _ => "modpack",
                        };
                        actions.open_url =
                            Some(format!("https://modrinth.com/{project_type}/{slug}"));
                    }
                    let install_label = match state.tab {
                        ModrinthTab::Mods => t("modrinth.mods.install_selected"),
                        ModrinthTab::Resourcepacks => t("modrinth.resourcepacks.install_selected"),
                        ModrinthTab::Shaderpacks => t("modrinth.shaderpacks.install_selected"),
                        ModrinthTab::Datapacks => t("modrinth.datapacks.install_selected"),
                        _ => t("modrinth.install_selected"),
                    };
                    if ui
                        .add_enabled(
                            selected_version_available && !state.mod_action_busy,
                            egui::Button::new(install_label).fill(PINK),
                        )
                        .clicked()
                    {
                        actions.install_version = state.selected_version_id.clone();
                    }
                });
                if state.detail_tab == ModrinthDetailTab::Description {
                    let featured = project.and_then(|project| {
                        project
                            .gallery
                            .iter()
                            .find(|image| image.featured)
                            .or_else(|| project.gallery.first())
                    });
                    if let Some(image) = featured {
                        let url = image.url.trim();
                        if !url.is_empty() {
                            request_icon_for(state, actions, Some(url));
                            draw_modrinth_banner(ui, state, url, 150.0);
                        }
                    }
                    let description = project
                        .map(|project| project.description.trim())
                        .filter(|description| !description.is_empty())
                        .or_else(|| {
                            hit.map(|hit| hit.description.trim())
                                .filter(|description| !description.is_empty())
                        });
                    if let Some(description) = description {
                        ui.label(RichText::new(description).size(12.0).color(TEXT));
                    }
                    if let Some(body) = state.project_body.as_ref() {
                        for url in
                            body.image_urls
                                .iter()
                                .take(if state.body_expanded { 12 } else { 3 })
                        {
                            request_icon_for(state, actions, Some(url));
                            draw_modrinth_banner(ui, state, url, 150.0);
                        }
                    }
                    let expanded = state.body_expanded;
                    let mut toggle_body = false;
                    if let Some(body) = state.project_body.as_ref() {
                        ui.add_space(4.0);
                        egui::Frame::new()
                            .fill(PANEL)
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                let text = if expanded {
                                    body.full.as_str()
                                } else {
                                    body.preview.as_str()
                                };
                                ui.label(RichText::new(text).size(11.5).color(MUTED));
                                if body.truncated {
                                    ui.add_space(4.0);
                                    let label = if expanded {
                                        t("modrinth.show_less")
                                    } else {
                                        t("modrinth.show_more")
                                    };
                                    if ui.button(label).clicked() {
                                        toggle_body = true;
                                    }
                                }
                            });
                    }
                    if toggle_body {
                        state.body_expanded = !expanded;
                    }
                } else if state.detail_tab == ModrinthDetailTab::Gallery {
                    let images = project
                        .map(|project| &project.gallery)
                        .cloned()
                        .unwrap_or_default();
                    if images.is_empty() {
                        ui.label(RichText::new(t("modrinth.gallery.empty")).color(MUTED));
                    }
                    for image in images {
                        let url = image.url.trim();
                        if url.is_empty() {
                            continue;
                        }
                        request_icon_for(state, actions, Some(url));
                        draw_modrinth_banner(ui, state, url, 190.0);
                        if let Some(title) = image
                            .title
                            .as_deref()
                            .filter(|title| !title.trim().is_empty())
                        {
                            ui.label(RichText::new(title).strong().color(TEXT));
                        }
                        if let Some(description) = image
                            .description
                            .as_deref()
                            .filter(|description| !description.trim().is_empty())
                        {
                            ui.label(RichText::new(description).size(11.0).color(MUTED));
                        }
                    }
                } else if state.detail_tab == ModrinthDetailTab::Changelog {
                    let changes = state
                        .versions
                        .iter()
                        .filter(|version| !version.changelog.trim().is_empty())
                        .take(8)
                        .collect::<Vec<_>>();
                    if changes.is_empty() {
                        ui.label(RichText::new(t("modrinth.changelog.empty")).color(MUTED));
                    }
                    for version in changes {
                        ui.label(
                            RichText::new(versions::modrinth_version_label(version))
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(versions::clean_markdown_text(&version.changelog))
                                .size(11.0)
                                .color(MUTED),
                        );
                        ui.separator();
                    }
                }
                show_scroll_message(
                    ui,
                    ("modrinth-action-error", &project_id),
                    state.action_error.as_deref(),
                    Color32::DARK_RED,
                    true,
                );
                if state.detail_tab == ModrinthDetailTab::Versions {
                    ui.separator();
                    ui.label(RichText::new(t("modrinth.versions_heading")).strong());
                    if state.versions_loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t("modrinth.loading_versions"));
                        });
                    } else if let Some(error) = &state.versions_error {
                        show_scroll_message(
                            ui,
                            ("modrinth-versions-error", &project_id),
                            Some(error),
                            Color32::DARK_RED,
                            true,
                        );
                    } else if state.versions.is_empty() && !state.project_loading {
                        ui.label(
                            RichText::new(t("modrinth.no_versions"))
                                .size(11.0)
                                .color(MUTED),
                        );
                    }
                }
            }
            if state.detail_tab != ModrinthDetailTab::Versions {
                return;
            }
            if state.versions_loading || state.versions_error.is_some() {
                return;
            }
            let cards_len = state.version_cards.len();
            let visible_versions = state.visible_version_count.min(cards_len);
            let mut clicked_version: Option<String> = None;
            for card in &state.version_cards[..visible_versions] {
                let selected = state.selected_version_id.as_deref() == Some(card.id.as_str());
                let frame = egui::Frame::new()
                    .fill(if selected {
                        Color32::from_rgba_unmultiplied(177, 67, 111, 64)
                    } else {
                        PANEL
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if selected {
                            PINK_LIGHT
                        } else {
                            Color32::from_rgba_unmultiplied(225, 235, 250, 30)
                        },
                    ))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&card.label).strong().size(12.5).color(TEXT));
                            let (type_key, color) = match card.version_type.as_str() {
                                "release" => ("modrinth.version_type.release", GREEN),
                                "beta" => (
                                    "modrinth.version_type.beta",
                                    Color32::from_rgb(230, 190, 110),
                                ),
                                "alpha" => ("modrinth.version_type.alpha", RED),
                                _ => ("", MUTED),
                            };
                            if !type_key.is_empty() {
                                ui.label(RichText::new(t(type_key)).size(10.0).color(color));
                            }
                        });
                        if !card.game_versions.is_empty() {
                            ui.label(
                                RichText::new(tf!(
                                    "modrinth.version_game",
                                    versions = card.game_versions
                                ))
                                .size(10.5)
                                .color(MUTED),
                            );
                        }
                        if !card.loaders.is_empty() {
                            ui.label(
                                RichText::new(tf!(
                                    "modrinth.version_loaders",
                                    loaders = card.loaders
                                ))
                                .size(10.5)
                                .color(MUTED),
                            );
                        }
                        if let Some(file_line) = &card.file_line {
                            ui.label(RichText::new(file_line).size(10.5).color(MUTED));
                        }
                        if !card.date.is_empty() {
                            ui.label(
                                RichText::new(tf!("modrinth.version_date", date = card.date))
                                    .size(10.5)
                                    .color(MUTED),
                            );
                        }
                    });
                let response = ui
                    .interact(
                        frame.response.rect,
                        ui.scope_id().with(("modrinth-version", &card.id)),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    clicked_version = Some(card.id.clone());
                }
                ui.add_space(4.0);
            }
            if let Some(version_id) = clicked_version {
                state.selected_version_id = Some(version_id);
                state.action_error = None;
            }
            let mut show_more_versions = false;
            if cards_len > 0 && visible_versions < cards_len {
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    if ui
                        .button(tf!(
                            "modrinth.versions_show_more",
                            shown = visible_versions,
                            total = cards_len
                        ))
                        .clicked()
                    {
                        show_more_versions = true;
                    }
                });
            }
            if show_more_versions {
                state.visible_version_count =
                    (visible_versions + VERSIONS_PAGE_SIZE).min(cards_len);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_body_image_urls_are_extracted_and_deduplicated() {
        let urls = markdown_image_urls(
            "![banner](https://cdn.modrinth.com/banner.png)\n![same](https://cdn.modrinth.com/banner.png)\n![shot](<https://cdn.modrinth.com/shot.png>)",
        );
        assert_eq!(
            urls,
            vec![
                "https://cdn.modrinth.com/banner.png".to_owned(),
                "https://cdn.modrinth.com/shot.png".to_owned(),
            ]
        );
    }

    #[test]
    fn body_preview_limits_lines_and_characters() {
        let body = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\nline 10\nline 11";
        let (preview, truncated) = build_body_preview(body);
        assert!(truncated);
        assert_eq!(preview.lines().count(), BODY_PREVIEW_MAX_LINES);
        assert!(preview.ends_with('…'));

        let short = "line 1\nline 2";
        let (preview, truncated) = build_body_preview(short);
        assert!(!truncated);
        assert_eq!(preview, short);

        let long_line = "a".repeat(BODY_PREVIEW_MAX_CHARS + 50);
        let (preview, truncated) = build_body_preview(&long_line);
        assert!(truncated);
        assert_eq!(
            preview.trim_end_matches('…').chars().count(),
            BODY_PREVIEW_MAX_CHARS
        );
    }
}
