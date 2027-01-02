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
use crate::ely::{self, ElyAccount, ElyLoginResult};
use crate::lang::{self, t, tf};
use crate::launcher::{self, LauncherSettings, ModpackInfo, PackLaunchSettings, StorageWarning};
use crate::versions::{
    self, Catalog, CreateSpec, GameVersion, InstallProgress, LoaderType, LoaderVersion,
};
use eframe::egui::{self, Align, Align2, Color32, Layout, RichText, Stroke, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod components;
mod modrinth;
mod windows;
use components::*;

const BG: Color32 = Color32::from_rgba_unmultiplied_const(16, 18, 24, 178);
const PANEL: Color32 = Color32::from_rgba_unmultiplied_const(27, 31, 41, 184);
const PANEL_LIGHT: Color32 = Color32::from_rgba_unmultiplied_const(43, 49, 63, 214);
const PINK: Color32 = Color32::from_rgba_unmultiplied_const(177, 67, 111, 230);
const PINK_LIGHT: Color32 = Color32::from_rgba_unmultiplied_const(224, 111, 151, 242);
const TEXT: Color32 = Color32::from_rgb(238, 246, 249);
const MUTED: Color32 = Color32::from_rgb(174, 190, 204);
const LIGHT: Color32 = Color32::from_rgba_unmultiplied_const(25, 29, 38, 218);
const PACK_LIST_TEXT: Color32 = Color32::from_rgb(190, 190, 190);
const CONSOLE: Color32 = Color32::from_rgba_unmultiplied_const(9, 12, 18, 220);
const RED: Color32 = Color32::from_rgb(255, 133, 145);
const GREEN: Color32 = Color32::from_rgb(145, 220, 173);
const MAX_CONSOLE_LINES: usize = 900;
const MAX_APP_EVENTS_PER_FRAME: usize = 128;

fn open_debug_log(settings: &LauncherSettings) -> Option<File> {
    if !cfg!(debug_assertions) || std::env::var_os("PRP_DEBUG_LOG").is_none() {
        return None;
    }
    let directory = settings.minecraft_dir.join(".prplauncher").join("logs");
    if let Err(error) = fs::create_dir_all(&directory) {
        eprintln!(
            "Could not create debug log folder {}: {error}",
            directory.display()
        );
        return None;
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = directory.join(format!("launcher-debug-{timestamp}.log"));
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            let _ = writeln!(file, "PRP Launcher debug session started ({timestamp})");
            Some(file)
        }
        Err(error) => {
            eprintln!("Could not open debug log {}: {error}", path.display());
            None
        }
    }
}
const MAX_CREATE_WINDOWS: usize = 5;

#[derive(Clone)]
struct ConsoleLine {
    text: String,
    is_error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchDiagnosticKind {
    TlauncherBytecode,
    ElySkinOverlap,
    JavaVersion,
    OutOfMemory,
    ModCompatibility,
}

impl LaunchDiagnosticKind {
    fn title_key(self) -> &'static str {
        match self {
            Self::TlauncherBytecode => "launch.diagnostic.tlauncher_bytecode.title",
            Self::ElySkinOverlap => "launch.diagnostic.ely_skin_overlap.title",
            Self::JavaVersion => "launch.diagnostic.java_version.title",
            Self::OutOfMemory => "launch.diagnostic.out_of_memory.title",
            Self::ModCompatibility => "launch.diagnostic.mod_compatibility.title",
        }
    }

    fn body_key(self) -> &'static str {
        match self {
            Self::TlauncherBytecode => "launch.diagnostic.tlauncher_bytecode.body",
            Self::ElySkinOverlap => "launch.diagnostic.ely_skin_overlap.body",
            Self::JavaVersion => "launch.diagnostic.java_version.body",
            Self::OutOfMemory => "launch.diagnostic.out_of_memory.body",
            Self::ModCompatibility => "launch.diagnostic.mod_compatibility.body",
        }
    }
}

fn detect_launch_diagnostic(lines: &VecDeque<String>) -> Option<LaunchDiagnosticKind> {
    let log = lines
        .iter()
        .map(|line| line.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    if log.contains("java.lang.outofmemoryerror") {
        Some(LaunchDiagnosticKind::OutOfMemory)
    } else if log.contains("unsupportedclassversionerror") {
        Some(LaunchDiagnosticKind::JavaVersion)
    } else if log.contains("unsupported class file major version 65")
        && (log.contains("org.tlauncher.injection")
            || log.contains("org.tlauncher.tweaker")
            || log.contains("tlskincape"))
    {
        Some(LaunchDiagnosticKind::TlauncherBytecode)
    } else if log.contains("mixinapplyerror")
        || log.contains("mixin apply failed")
        || log.contains("modloadingexception")
        || log.contains("failed to load mod")
    {
        Some(LaunchDiagnosticKind::ModCompatibility)
    } else {
        None
    }
}

enum AppEvent {
    Log(String, bool),
    GameStarted {
        version: String,
        preparation: Duration,
        asset_validation: Duration,
        spawn: Duration,
    },
    GameExited(u8),
    GameFailed(String),
    GameCancelled,
    CatalogLoaded(Result<Catalog, String>),
    LoaderVersionsLoaded {
        window_id: u64,
        loader_id: u64,
        game_id: u64,
        result: Result<Vec<LoaderVersion>, String>,
    },
    InstallProgress(InstallProgress),
    CreateInstallProgress {
        window_id: u64,
        progress: InstallProgress,
    },
    CreateInstallFinished {
        window_id: u64,
        result: Result<String, String>,
    },
    MrpackPreviewLoaded {
        window_id: u64,
        path: PathBuf,
        result: Result<versions::ImportPreview, String>,
    },
    RepairAvailable {
        plan: versions::ProfileRepairPlan,
        launch_error: String,
        settings: LauncherSettings,
    },
    RepairProgress(InstallProgress),
    RepairFinished {
        result: Result<(), String>,
        settings: LauncherSettings,
    },
    PackDeleteFinished {
        version_id: String,
        result: Result<(), String>,
    },
    PackSettingsFinished {
        previous_id: String,
        result: Result<String, String>,
    },
    PackCopyFinished {
        source_id: String,
        result: Result<String, String>,
    },
    PackExportProgress {
        version_id: String,
        progress: InstallProgress,
    },
    PackExportFinished {
        version_id: String,
        result: Result<PathBuf, String>,
    },
    PackModrinthUpdateLoaded {
        version_id: String,
        result: Result<Option<String>, String>,
    },
    PackLoaderVersionsLoaded {
        version_id: String,
        result: Result<Vec<LoaderVersion>, String>,
    },
    ElyAuthFinished(Result<ElyLoginResult, String>),
    ElyRefreshFinished {
        account_id: String,
        result: Result<ElyAccount, String>,
    },
    ElySkinLoaded {
        account_id: String,
        result: Result<Option<Vec<u8>>, String>,
    },
    ModrinthTagsLoaded(Result<versions::ModrinthTags, String>),
    ModrinthSearchLoaded {
        generation: u64,
        append: bool,
        result: Result<versions::ModrinthSearchPage, String>,
    },
    ModrinthProjectLoaded {
        project_id: String,
        generation: u64,
        result: Result<versions::ModrinthProject, String>,
    },
    ModrinthVersionsLoaded {
        project_id: String,
        generation: u64,
        result: Result<Vec<versions::ModrinthVersion>, String>,
    },
    ModrinthIconLoaded {
        url: String,
        result: Result<Vec<u8>, String>,
    },
    ModrinthManagerLoaded {
        profile_id: String,
        result: Result<Vec<versions::ModrinthManagedMod>, String>,
    },
    ModrinthModActionFinished {
        profile_id: String,
        result: Result<String, String>,
    },
    ModrinthContentActionFinished {
        profile_id: String,
        result: Result<String, String>,
    },
}

fn load_app_icon() -> egui::IconData {
    let icon_image = decode_embedded_image(include_bytes!("icons/icon.png"), "launcher icon");
    egui::IconData {
        width: icon_image.width(),
        height: icon_image.height(),
        rgba: icon_image.into_raw(),
    }
}

fn settings_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-settings")
}

fn create_viewport_id(window_id: u64) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("prplauncher-create", window_id))
}

fn ely_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-ely")
}

fn modrinth_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-modrinth")
}

fn restore_viewport(ctx: &egui::Context, viewport_id: egui::ViewportId) {
    ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::Focus);
}

fn show_centered_viewport(ctx: &egui::Context, viewport_id: egui::ViewportId, inner_size: Vec2) {
    if let Some(parent_rect) = ctx.input(|input| input.viewport().outer_rect) {
        let outer_size = inner_size + Vec2::new(16.0, 40.0);
        let position = parent_rect.center() - outer_size * 0.5;
        ctx.send_viewport_cmd_to(viewport_id, egui::ViewportCommand::OuterPosition(position));
    }
    restore_viewport(ctx, viewport_id);
}

fn suggested_pack_copy_name(source: &str) -> String {
    let suffix = t("pack.copy.name_suffix");
    let max_prefix_bytes = 48usize.saturating_sub(suffix.len());
    let mut prefix = String::new();
    for character in source.trim().chars() {
        if prefix.len() + character.len_utf8() > max_prefix_bytes {
            break;
        }
        prefix.push(character);
    }
    format!("{}{suffix}", prefix.trim_end())
}

fn draw_modal_backdrop(ctx: &egui::Context, active: bool) {
    let opacity = ctx.animate_bool_with_time(
        egui::Id::unique("prplauncher-modal-backdrop-opacity"),
        active,
        0.22,
    );
    if opacity <= 0.001 {
        return;
    }
    let rect = ctx.content_rect();
    egui::Area::new(egui::Id::unique("prplauncher-modal-backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(true)
        .sense(egui::Sense::click_and_drag())
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::ZERO,
                Color32::from_black_alpha((opacity * 132.0).round() as u8),
            );
        });
}

fn light_modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(LIGHT)
        .stroke(Stroke::new(1.0, Color32::from_rgb(47, 76, 91)))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
}

fn loader_versions_result_matches(
    current_key: Option<(u64, u64)>,
    result_loader_id: u64,
    result_game_id: u64,
) -> bool {
    current_key == Some((result_loader_id, result_game_id))
}

#[derive(Default)]
struct ElyWindowActions {
    select_id: Option<String>,
    refresh_id: Option<String>,
    open_skin_page: bool,
    confirm_remove_id: Option<String>,
    cancel_remove: bool,
    remove_id: Option<String>,
    play_without: bool,
    start_add: bool,
    submit_login: bool,
    cancel_add: bool,
    close_window: bool,
}

#[derive(Clone)]
struct IconTextures {
    folder: egui::TextureHandle,
    reload: egui::TextureHandle,
    settings: egui::TextureHandle,
    modrinth: egui::TextureHandle,
    modrinth_hover: egui::TextureHandle,
    modpack: egui::TextureHandle,
    tlskincape: egui::TextureHandle,
    microsoft: egui::TextureHandle,
    ely: egui::TextureHandle,
    info: egui::TextureHandle,
}

pub fn run(
    settings: LauncherSettings,
    startup_warnings: Vec<StorageWarning>,
) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PRP Launcher · by ankvei")
            .with_icon(load_app_icon())
            .with_transparent(true)
            .with_inner_size([980.0, 700.0])
            .with_min_inner_size([900.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "PRP Launcher",
        options,
        Box::new(move |cc| {
            if let Err(error) = window_vibrancy::apply_acrylic(cc, Some((16, 18, 24, 150))) {
                eprintln!("could not enable the Windows Acrylic effect: {error}");
            }
            Ok(Box::new(LauncherApp::new(cc, settings, startup_warnings)))
        }),
    )
}

#[derive(Clone, Debug)]
struct InstalledModrinthInfo {
    project_id: String,
    slug: String,
    title: String,
    version_label: String,
    source_version_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PackSettingsCloseAction {
    Close,
    Copy,
    Delete,
}

#[derive(Clone)]
struct PackSettingsDraft {
    version_id: String,
    initial_name: String,
    initial_launch: PackLaunchSettings,
    initial_export_format: versions::ExportFormat,
    name: String,
    tlauncher_native_profile: bool,
    version_info: versions::ModpackVersionInfo,
    loader_versions: Vec<LoaderVersion>,
    selected_loader_version: usize,
    loader_versions_loading: bool,
    loader_versions_checked: bool,
    update_loader: bool,
    loader_versions_error: Option<String>,
    error: Option<String>,
    is_modpack: bool,
    modrinth: Option<InstalledModrinthInfo>,
    modrinth_update_loading: bool,
    modrinth_update: Option<Option<String>>,
    export_format: versions::ExportFormat,
    export_busy: bool,
    export_progress: Option<InstallProgress>,
    launch: PackLaunchSettings,
}

impl PackSettingsDraft {
    fn has_unsaved_changes(&self) -> bool {
        self.name != self.initial_name
            || self.launch != self.initial_launch
            || self.export_format != self.initial_export_format
            || self.update_loader
    }
}

#[derive(Clone)]
struct CreateFormState {
    name: String,
    selected_loader: usize,
    selected_game_version: usize,
    selected_loader_version: usize,
    loader_versions: Vec<LoaderVersion>,
    loader_versions_loading: bool,
    loader_versions_key: Option<(u64, u64)>,
    loader_versions_error: Option<String>,
    launch_settings: launcher::PackLaunchSettings,
    include_saves: bool,
    include_options: bool,
    import_path: Option<PathBuf>,
    import_preview: Option<versions::ImportPreview>,
    import_preview_loading: bool,
    import_preview_error: Option<String>,
    modrinth_source: Option<versions::ModrinthInstallSource>,
}

impl Default for CreateFormState {
    fn default() -> Self {
        Self {
            name: String::new(),
            selected_loader: 0,
            selected_game_version: 0,
            selected_loader_version: 0,
            loader_versions: Vec::new(),
            loader_versions_loading: false,
            loader_versions_key: None,
            loader_versions_error: None,
            launch_settings: launcher::PackLaunchSettings::default(),
            include_saves: true,
            include_options: true,
            import_path: None,
            import_preview: None,
            import_preview_loading: false,
            import_preview_error: None,
            modrinth_source: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ModrinthTab {
    #[default]
    Modpacks,
    Mods,
    Resourcepacks,
    Shaderpacks,
    Datapacks,
    Manager,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ModrinthDetailTab {
    #[default]
    Description,
    Gallery,
    Changelog,
    Versions,
}

struct ModrinthWindowState {
    tab: ModrinthTab,
    search_query: String,
    game_version: Option<String>,
    loader: Option<String>,
    filter_profile_id: Option<String>,
    category: Option<String>,
    sort: versions::ModrinthSort,
    tags_loading: bool,
    tags_loaded: bool,
    tags_error: Option<String>,
    game_versions: Vec<String>,
    categories: Vec<String>,
    mod_categories: Vec<String>,
    resourcepack_categories: Vec<String>,
    shader_categories: Vec<String>,
    search_results: Vec<versions::ModrinthSearchHit>,
    total_hits: usize,
    search_loading: bool,
    search_append_loading: bool,
    search_error: Option<String>,
    search_generation: u64,
    selected_project_id: Option<String>,
    selected_hit: Option<versions::ModrinthSearchHit>,
    project: Option<versions::ModrinthProject>,
    project_body: Option<modrinth::ProjectBody>,
    body_expanded: bool,
    detail_tab: ModrinthDetailTab,
    selected_datapack_world: Option<String>,
    project_loading: bool,
    project_error: Option<String>,
    project_generation: u64,
    versions: Vec<versions::ModrinthVersion>,
    version_cards: Vec<modrinth::VersionCard>,
    visible_version_count: usize,
    versions_loading: bool,
    versions_error: Option<String>,
    versions_generation: u64,
    selected_version_id: Option<String>,
    action_error: Option<String>,
    icon_textures: HashMap<String, egui::TextureHandle>,
    icon_loading: HashSet<String>,
    icon_errors: HashSet<String>,
    manager_mods: Vec<versions::ModrinthManagedMod>,
    manager_profile_id: Option<String>,
    manager_loading: bool,
    manager_error: Option<String>,
    mod_action_busy: bool,
}

impl Default for ModrinthWindowState {
    fn default() -> Self {
        Self {
            tab: ModrinthTab::Modpacks,
            search_query: String::new(),
            game_version: None,
            loader: None,
            filter_profile_id: None,
            category: None,
            sort: versions::ModrinthSort::Relevance,
            tags_loading: false,
            tags_loaded: false,
            tags_error: None,
            game_versions: Vec::new(),
            categories: Vec::new(),
            mod_categories: Vec::new(),
            resourcepack_categories: Vec::new(),
            shader_categories: Vec::new(),
            search_results: Vec::new(),
            total_hits: 0,
            search_loading: false,
            search_append_loading: false,
            search_error: None,
            search_generation: 0,
            selected_project_id: None,
            selected_hit: None,
            project: None,
            project_body: None,
            body_expanded: false,
            detail_tab: ModrinthDetailTab::Description,
            selected_datapack_world: None,
            project_loading: false,
            project_error: None,
            project_generation: 0,
            versions: Vec::new(),
            version_cards: Vec::new(),
            visible_version_count: 0,
            versions_loading: false,
            versions_error: None,
            versions_generation: 0,
            selected_version_id: None,
            action_error: None,
            icon_textures: HashMap::new(),
            icon_loading: HashSet::new(),
            icon_errors: HashSet::new(),
            manager_mods: Vec::new(),
            manager_profile_id: None,
            manager_loading: false,
            manager_error: None,
            mod_action_busy: false,
        }
    }
}

#[derive(Clone, Default)]
struct CreateWindowState {
    form: CreateFormState,
    discard_confirmation_open: bool,
    install_busy: bool,
    install_progress: Option<InstallProgress>,
    install_cancellation: Option<versions::InstallCancellation>,
    install_error: Option<String>,
    manual_download_path: Arc<std::sync::Mutex<Option<PathBuf>>>,
    minimized: bool,
}

fn create_window_to_reuse(
    windows: &HashMap<u64, CreateWindowState>,
    limit: usize,
) -> Option<(u64, bool)> {
    windows
        .iter()
        .filter(|(_, window)| window.minimized)
        .map(|(id, _)| *id)
        .max()
        .map(|id| (id, true))
        .or_else(|| {
            (windows.len() >= limit)
                .then(|| windows.keys().copied().max())
                .flatten()
                .map(|id| (id, false))
        })
}

struct LauncherApp {
    settings: LauncherSettings,
    icon: Arc<egui::IconData>,
    packs: Vec<ModpackInfo>,
    nickname: String,
    console: VecDeque<ConsoleLine>,
    debug_log: Option<File>,
    icons: IconTextures,
    sender: Sender<AppEvent>,
    receiver: Receiver<AppEvent>,
    launch_in_progress: bool,
    game_started: bool,
    launch_cancellation: Option<versions::InstallCancellation>,
    launch_clock: Option<Instant>,
    launch_log_tail: VecDeque<String>,
    launch_diagnostic: Option<LaunchDiagnosticKind>,
    minecraft_boot_marker_seen: bool,
    first_window_seen: bool,
    loading_screen_marker_seen: bool,
    menu_marker_seen: bool,
    world_marker_seen: bool,
    status: Option<(String, bool)>,
    clipboard_notice: Option<(String, Instant)>,
    settings_open: bool,
    about_open: bool,
    microsoft_sign_in_notice_open: bool,
    settings_draft: Option<LauncherSettings>,
    settings_error: Option<String>,
    settings_discard_confirmation_open: bool,
    pack_settings_open: bool,
    pack_settings_discard_action: Option<PackSettingsCloseAction>,
    app_exit_confirmation_open: bool,
    close_after_discard: bool,
    pack_copy_initial_name: Option<String>,
    pack_copy_discard_confirmation_open: bool,
    pack_settings_draft: Option<PackSettingsDraft>,
    pack_settings_busy: bool,
    pack_copy_open: bool,
    pack_copy_source: Option<String>,
    pack_copy_name: String,
    pack_copy_busy: bool,
    pack_copy_error: Option<String>,
    directory_edit: String,
    create_windows: HashMap<u64, CreateWindowState>,
    active_create_window: Option<u64>,
    next_create_window_id: u64,
    create_name: String,
    catalog: Option<Catalog>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    selected_loader: usize,
    selected_game_version: usize,
    selected_loader_version: usize,
    loader_versions: Vec<LoaderVersion>,
    loader_versions_loading: bool,
    loader_versions_key: Option<(u64, u64)>,
    loader_versions_error: Option<String>,
    create_launch_settings: launcher::PackLaunchSettings,
    import_include_saves: bool,
    import_include_options: bool,
    mrpack_path: Option<PathBuf>,
    mrpack_preview: Option<versions::ImportPreview>,
    mrpack_preview_loading: bool,
    mrpack_preview_error: Option<String>,
    modrinth_source: Option<versions::ModrinthInstallSource>,
    modrinth_window_open: bool,
    modrinth_fonts_loaded: bool,
    modrinth: ModrinthWindowState,
    install_busy: bool,
    install_progress: Option<InstallProgress>,
    install_cancellation: Option<versions::InstallCancellation>,
    create_install_error: Option<String>,
    repair_pending: Option<(versions::ProfileRepairPlan, String, LauncherSettings)>,
    repair_busy: bool,
    delete_pack_pending: Option<String>,
    pack_delete_busy: bool,
    ely_accounts: Vec<ElyAccount>,
    ely_window_open: bool,
    ely_add_open: bool,
    ely_login: String,
    ely_password: String,
    ely_totp: String,
    ely_awaiting_totp: bool,
    ely_totp_needs_focus: bool,
    ely_auth_busy: bool,
    ely_refresh_busy: Option<String>,
    ely_discard_confirmation_open: bool,
    ely_error: Option<String>,
    ely_message: Option<String>,
    ely_remove_pending: Option<String>,
    ely_client_token: String,
    skin_textures: HashMap<String, egui::TextureHandle>,
    skin_loading: HashSet<String>,
    skin_errors: HashMap<String, String>,
    fallback_skin: egui::TextureHandle,
}

impl LauncherApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        settings: LauncherSettings,
        startup_warnings: Vec<StorageWarning>,
    ) -> Self {
        set_style(&cc.egui_ctx);
        let workspace_status = launcher::initialize_workspace(&settings);
        let packs = launcher::discover_modpacks(&settings.minecraft_dir);
        let nickname = launcher::load_free_profile(&settings.minecraft_dir)
            .map(|profile| profile.username)
            .unwrap_or_default();
        let (ely_accounts, ely_load_error) = match ely::load_accounts() {
            Ok(accounts) => (accounts, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let mut settings = settings;
        if ely_load_error.is_none() {
            if let Some(active_id) = settings.active_ely_account.clone() {
                if !ely_accounts.iter().any(|account| account.id == active_id) {
                    settings.active_ely_account = None;
                    let _ = launcher::save_settings(&settings);
                }
            }
        }
        let fallback_pixels = ely::fallback_skin_preview();
        let fallback_skin = cc.egui_ctx.load_texture(
            "ely-skin-fallback",
            egui::ColorImage::from_rgba_unmultiplied(
                [ely::SKIN_PREVIEW_WIDTH, ely::SKIN_PREVIEW_HEIGHT],
                &fallback_pixels,
            ),
            egui::TextureOptions::NEAREST,
        );
        let mut startup_messages = Vec::new();
        if let Some(error) = workspace_status.as_ref().err() {
            startup_messages.push(error.clone());
        }
        if let Some(error) = ely_load_error.as_ref() {
            startup_messages.push(error.clone());
        }
        startup_messages.extend(startup_warnings.iter().map(StorageWarning::render));
        let (sender, receiver) = mpsc::channel();
        let (modrinth_icon, modrinth_hover_icon) =
            load_modrinth_icon_variants(&cc.egui_ctx, include_bytes!("icons/modrinth.png"));
        let debug_log = open_debug_log(&settings);
        let mut app = Self {
            directory_edit: settings.minecraft_dir.display().to_string(),
            settings,
            icon: Arc::new(load_app_icon()),
            packs,
            nickname,
            console: VecDeque::new(),
            debug_log,
            icons: IconTextures {
                folder: load_tinted_icon(
                    &cc.egui_ctx,
                    "folder",
                    include_bytes!("icons/folder.png"),
                ),
                reload: load_tinted_icon(
                    &cc.egui_ctx,
                    "reload",
                    include_bytes!("icons/reload.png"),
                ),
                settings: load_tinted_icon(
                    &cc.egui_ctx,
                    "settings",
                    include_bytes!("icons/settings.png"),
                ),
                modrinth: modrinth_icon,
                modrinth_hover: modrinth_hover_icon,
                modpack: load_tinted_icon(
                    &cc.egui_ctx,
                    "modpack",
                    include_bytes!("icons/modpack.png"),
                ),
                tlskincape: load_icon(
                    &cc.egui_ctx,
                    "tlskincape",
                    include_bytes!("icons/tlskincape.png"),
                ),
                ely: load_icon(&cc.egui_ctx, "ely", include_bytes!("icons/ely.png")),
                microsoft: load_icon(
                    &cc.egui_ctx,
                    "microsoft-logo",
                    include_bytes!("icons/mslogo.png"),
                ),
                info: load_tinted_icon(&cc.egui_ctx, "info", include_bytes!("icons/info.png")),
            },
            sender,
            receiver,
            launch_in_progress: false,
            game_started: false,
            launch_cancellation: None,
            launch_clock: None,
            launch_log_tail: VecDeque::new(),
            launch_diagnostic: None,
            minecraft_boot_marker_seen: false,
            first_window_seen: false,
            loading_screen_marker_seen: false,
            menu_marker_seen: false,
            world_marker_seen: false,
            status: (!startup_messages.is_empty()).then(|| (startup_messages.join("\n"), true)),
            clipboard_notice: None,
            settings_open: false,
            about_open: false,
            microsoft_sign_in_notice_open: false,
            settings_draft: None,
            settings_error: None,
            settings_discard_confirmation_open: false,
            pack_settings_open: false,
            pack_settings_discard_action: None,
            app_exit_confirmation_open: false,
            close_after_discard: false,
            pack_copy_initial_name: None,
            pack_copy_discard_confirmation_open: false,
            pack_settings_draft: None,
            pack_settings_busy: false,
            pack_copy_open: false,
            pack_copy_source: None,
            pack_copy_name: String::new(),
            pack_copy_busy: false,
            pack_copy_error: None,
            create_windows: HashMap::new(),
            active_create_window: None,
            next_create_window_id: 1,
            create_name: String::new(),
            catalog: None,
            catalog_loading: false,
            catalog_error: None,
            selected_loader: 0,
            selected_game_version: 0,
            selected_loader_version: 0,
            loader_versions: Vec::new(),
            loader_versions_loading: false,
            loader_versions_key: None,
            loader_versions_error: None,
            create_launch_settings: launcher::PackLaunchSettings::default(),
            import_include_saves: true,
            import_include_options: true,
            mrpack_path: None,
            mrpack_preview: None,
            mrpack_preview_loading: false,
            mrpack_preview_error: None,
            modrinth_source: None,
            modrinth_window_open: false,
            modrinth_fonts_loaded: false,
            modrinth: ModrinthWindowState::default(),
            install_busy: false,
            install_progress: None,
            install_cancellation: None,
            create_install_error: None,
            repair_pending: None,
            repair_busy: false,
            delete_pack_pending: None,
            pack_delete_busy: false,
            ely_accounts,
            ely_window_open: false,
            ely_add_open: false,
            ely_login: String::new(),
            ely_password: String::new(),
            ely_totp: String::new(),
            ely_awaiting_totp: false,
            ely_totp_needs_focus: false,
            ely_auth_busy: false,
            ely_refresh_busy: None,
            ely_discard_confirmation_open: false,
            ely_error: None,
            ely_message: None,
            ely_remove_pending: None,
            ely_client_token: ely::generate_client_token(),
            skin_textures: HashMap::new(),
            skin_loading: HashSet::new(),
            skin_errors: HashMap::new(),
            fallback_skin,
        };
        app.push_console(t("app.ready"), false);
        match workspace_status {
            Ok(true) => app.push_console(t("console.workspace_created"), false),
            Ok(false) => {}
            Err(error) => app.push_console(tf!("console.workspace_failed", error = error), true),
        }
        if let Some(error) = ely_load_error {
            app.push_console(error, true);
        }
        app
    }

    fn push_console(&mut self, text: impl Into<String>, is_error: bool) {
        let text = text.into();
        if let Some(log) = self.debug_log.as_mut() {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let level = if is_error { "ERROR" } else { "INFO" };
            let _ = writeln!(log, "[{timestamp}] [{level}] {text}");
            let _ = log.flush();
        }
        self.console.push_back(ConsoleLine { text, is_error });
        while self.console.len() > MAX_CONSOLE_LINES {
            self.console.pop_front();
        }
    }

    fn active_ely_account(&self) -> Option<&ElyAccount> {
        let active_id = self.settings.active_ely_account.as_deref()?;
        self.ely_accounts
            .iter()
            .find(|account| account.id == active_id)
    }

    fn commit_nickname(&mut self, report_error: bool) -> bool {
        if self.active_ely_account().is_some() {
            return true;
        }
        match launcher::save_free_nickname(&self.settings.minecraft_dir, &self.nickname) {
            Ok(profile) => {
                self.nickname = profile.username;
                true
            }
            Err(error) => {
                if report_error {
                    self.status = Some((error.clone(), true));
                    self.push_console(error, true);
                }
                false
            }
        }
    }

    fn reset_ely_add_form(&mut self) {
        self.ely_add_open = false;
        self.ely_login.clear();
        self.ely_password.clear();
        self.ely_totp.clear();
        self.ely_awaiting_totp = false;
        self.ely_totp_needs_focus = false;
        self.ely_client_token = ely::generate_client_token();
    }

    fn open_ely_window(&mut self, ctx: &egui::Context) {
        if !self.ely_window_open {
            self.ely_error = None;
            self.ely_message = None;
            self.ely_remove_pending = None;
        }
        self.ely_window_open = true;
        self.ensure_ely_skins(ctx);
        show_centered_viewport(ctx, ely_viewport_id(), Vec2::new(660.0, 540.0));
    }

    fn open_settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.settings_draft = Some(self.settings.clone());
            self.directory_edit = self.settings.minecraft_dir.display().to_string();
            self.settings_error = None;
            self.settings_discard_confirmation_open = false;
            self.settings_open = true;
        }
        show_centered_viewport(ctx, settings_viewport_id(), Vec2::new(620.0, 600.0));
    }

    fn ensure_ely_skins(&mut self, ctx: &egui::Context) {
        let accounts: Vec<(String, String)> = self
            .ely_accounts
            .iter()
            .map(|account| (account.id.clone(), account.username.clone()))
            .collect();
        for (account_id, username) in accounts {
            self.request_skin(ctx, &account_id, &username);
        }
    }

    fn request_skin(&mut self, ctx: &egui::Context, account_id: &str, username: &str) {
        if self.skin_textures.contains_key(account_id) || self.skin_loading.contains(account_id) {
            return;
        }
        if let Some(bytes) = ely::load_cached_skin(account_id) {
            if let Ok(preview) = ely::compose_skin_preview(&bytes) {
                self.set_skin_texture(ctx, account_id, &preview);
                self.skin_errors.remove(account_id);
            }
        }
        self.skin_loading.insert(account_id.to_owned());
        self.skin_errors.remove(account_id);
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        let account_id = account_id.to_owned();
        let username = username.to_owned();
        thread::spawn(move || {
            let result = ely::fetch_skin_bytes(&username);
            let _ = sender.send(AppEvent::ElySkinLoaded { account_id, result });
            ctx.request_repaint();
        });
    }

    fn set_skin_texture(&mut self, ctx: &egui::Context, account_id: &str, preview: &[u8]) {
        if preview.len() != ely::SKIN_PREVIEW_WIDTH * ely::SKIN_PREVIEW_HEIGHT * 4 {
            return;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [ely::SKIN_PREVIEW_WIDTH, ely::SKIN_PREVIEW_HEIGHT],
            preview,
        );
        let texture = ctx.load_texture(
            format!("ely-skin-{account_id}"),
            image,
            egui::TextureOptions::NEAREST,
        );
        self.skin_textures.insert(account_id.to_owned(), texture);
    }

    fn set_active_ely_account(&mut self, account_id: Option<String>, message: Option<String>) {
        self.settings.active_ely_account = account_id;
        match launcher::save_settings(&self.settings) {
            Ok(()) => {
                if let Some(message) = message {
                    self.ely_message = Some(message);
                    self.ely_error = None;
                }
            }
            Err(error) => {
                self.ely_message = None;
                self.ely_error = Some(error.user_message().render());
            }
        }
    }

    fn select_ely_account(&mut self, account: &ElyAccount) {
        self.set_active_ely_account(
            Some(account.id.clone()),
            Some(tf!("ely.selected_message", name = account.username)),
        );
        self.push_console(tf!("console.ely_selected", name = account.username), false);
    }

    fn remove_ely_account(&mut self, account: &ElyAccount) {
        self.ely_accounts
            .retain(|existing| existing.id != account.id);
        let mut error = ely::save_accounts(&self.ely_accounts).err();
        let was_active = self.settings.active_ely_account.as_deref() == Some(account.id.as_str());
        if was_active {
            self.settings.active_ely_account = None;
            if error.is_none() {
                error = launcher::save_settings(&self.settings)
                    .err()
                    .map(|error| error.user_message().render());
            }
        }
        self.ely_remove_pending = None;
        self.skin_textures.remove(&account.id);
        self.skin_errors.remove(&account.id);
        self.skin_loading.remove(&account.id);
        ely::remove_cached_skin(&account.id);
        self.push_console(tf!("console.ely_removed", name = account.username), false);
        if let Some(error) = error {
            self.ely_message = None;
            self.ely_error = Some(error);
        } else {
            self.ely_error = None;
            self.ely_message = Some(if was_active {
                t("ely.playing_offline_message").to_owned()
            } else {
                tf!("ely.removed_message", name = account.username)
            });
        }
        let account = account.clone();
        thread::spawn(move || {
            let _ = ely::invalidate_account(&account);
        });
    }

    fn start_ely_refresh(&mut self, ctx: &egui::Context, account: &ElyAccount) {
        if self.ely_refresh_busy.is_some() {
            return;
        }
        self.ely_refresh_busy = Some(account.id.clone());
        self.ely_error = None;
        self.ely_message = None;
        let account = account.clone();
        let account_id = account.id.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = ely::refresh_account(&account);
            let _ = sender.send(AppEvent::ElyRefreshFinished { account_id, result });
            ctx.request_repaint();
        });
    }

    fn submit_ely_login(&mut self, ctx: &egui::Context) {
        if self.ely_auth_busy {
            return;
        }
        let login = self.ely_login.trim().to_owned();
        let password = self.ely_password.clone();
        if login.is_empty() || password.is_empty() {
            self.ely_error = Some(t("ely.error.credentials_required").to_owned());
            return;
        }
        let totp = if self.ely_awaiting_totp {
            let code = self.ely_totp.trim().to_owned();
            if code.is_empty() {
                self.ely_error = Some(t("ely.error.totp_required").to_owned());
                return;
            }
            Some(code)
        } else {
            None
        };
        self.ely_auth_busy = true;
        self.ely_error = None;
        self.ely_message = None;
        let client_token = self.ely_client_token.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = ely::authenticate(&login, &password, totp.as_deref(), &client_token);
            let _ = sender.send(AppEvent::ElyAuthFinished(result));
            ctx.request_repaint();
        });
    }

    fn set_child_viewports_visible(&self, ctx: &egui::Context, visible: bool) {
        if self.settings_open {
            ctx.send_viewport_cmd_to(
                settings_viewport_id(),
                egui::ViewportCommand::Visible(visible),
            );
        }
        for window_id in self.create_windows.keys().copied() {
            ctx.send_viewport_cmd_to(
                create_viewport_id(window_id),
                egui::ViewportCommand::Visible(visible),
            );
        }
        if self.ely_window_open {
            ctx.send_viewport_cmd_to(ely_viewport_id(), egui::ViewportCommand::Visible(visible));
        }
        if self.modrinth_window_open {
            ctx.send_viewport_cmd_to(
                modrinth_viewport_id(),
                egui::ViewportCommand::Visible(visible),
            );
        }
    }

    fn refresh_packs(&mut self) {
        self.packs = launcher::discover_modpacks(&self.settings.minecraft_dir);
        if !self
            .packs
            .iter()
            .any(|pack| pack.id == self.settings.selected_modpack)
        {
            self.settings.selected_modpack = self
                .packs
                .last()
                .map(|pack| pack.id.clone())
                .unwrap_or_default();
        }
        let _ = launcher::save_settings(&self.settings);
    }

    fn set_selected_pack(&mut self, pack_id: String) {
        if self.settings.selected_modpack == pack_id {
            return;
        }
        self.settings.selected_modpack = pack_id;
        if let Err(error) = launcher::save_settings(&self.settings) {
            let message = error.user_message().render();
            self.status = Some((message.clone(), true));
            self.push_console(message, true);
        }
    }

    fn open_pack_settings(&mut self, version_id: String) {
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            let error = t("status.cannot_edit_pack_busy").to_owned();
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        let version_info =
            versions::inspect_modpack_version(&self.settings.minecraft_dir, &version_id)
                .unwrap_or_default();
        let tlauncher_native_profile =
            launcher::is_external_tlauncher_profile(&self.settings.minecraft_dir, &version_id);
        let is_modpack = launcher::profile_kind(&self.settings.minecraft_dir, &version_id)
            == launcher::ProfileKind::Modpack;
        let mut launch =
            launcher::load_pack_launch_settings(&self.settings.minecraft_dir, &version_id);
        let modrinth = std::fs::read(
            self.settings
                .minecraft_dir
                .join("versions")
                .join(&version_id)
                .join(".prplauncher")
                .join("modrinth.json"),
        )
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| {
            Some(InstalledModrinthInfo {
                project_id: value
                    .get("project_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                slug: value
                    .get("slug")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                title: value.get("title")?.as_str()?.to_owned(),
                version_label: value.get("version_label")?.as_str()?.to_owned(),
                source_version_id: value
                    .get("source_version_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        });
        let uses_common_settings =
            launch.use_launcher_memory && launch.use_launcher_java && launch.use_launcher_arguments;
        if !uses_common_settings {
            if launch.use_launcher_memory {
                launch.memory_mb = self.settings.memory_mb;
            }
            if launch.use_launcher_java {
                launch.java_path = self.settings.java_path.clone();
            }
            if launch.use_launcher_arguments {
                launch.minecraft_arguments = self.settings.minecraft_arguments.clone();
            }
            launch.use_launcher_memory = false;
            launch.use_launcher_java = false;
            launch.use_launcher_arguments = false;
        }
        let initial_launch = launch.clone();
        let initial_name = version_id.clone();
        self.pack_settings_draft = Some(PackSettingsDraft {
            initial_name,
            initial_launch,
            initial_export_format: versions::ExportFormat::Prism,
            name: version_id.clone(),
            tlauncher_native_profile,
            is_modpack,
            version_info,
            loader_versions: Vec::new(),
            selected_loader_version: 0,
            loader_versions_loading: false,
            loader_versions_checked: false,
            update_loader: false,
            loader_versions_error: None,
            error: None,
            modrinth,
            modrinth_update_loading: false,
            modrinth_update: None,
            export_format: versions::ExportFormat::Prism,
            export_busy: false,
            export_progress: None,
            launch,
            version_id,
        });
        self.pack_settings_open = true;
    }

    fn open_pack_copy_dialog(&mut self, source_id: String) {
        if self.launch_in_progress || self.repair_busy || self.pack_copy_busy {
            return;
        }
        self.pack_copy_name = suggested_pack_copy_name(&source_id);
        self.pack_copy_initial_name = Some(self.pack_copy_name.clone());
        self.pack_copy_discard_confirmation_open = false;
        self.pack_copy_source = Some(source_id);
        self.pack_copy_error = None;
        self.pack_copy_open = true;
        self.pack_settings_open = false;
        self.pack_settings_draft = None;
    }

    fn start_pack_copy(&mut self, ctx: &egui::Context) {
        if self.pack_copy_busy || self.launch_in_progress || self.repair_busy {
            return;
        }
        let Some(source_id) = self.pack_copy_source.clone() else {
            return;
        };
        let new_id = self.pack_copy_name.trim().to_owned();
        if let Err(error) = versions::validate_pack_name(&new_id) {
            self.pack_copy_error = Some(error.clone());
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        if new_id == source_id {
            let error = t("launcher.error.invalid_pack_name").to_owned();
            self.pack_copy_error = Some(error.clone());
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        self.pack_copy_busy = true;
        self.pack_copy_error = None;
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result =
                launcher::copy_modpack(&minecraft_dir, &source_id, &new_id).map(|()| new_id);
            let _ = sender.send(AppEvent::PackCopyFinished { source_id, result });
            ctx.request_repaint();
        });
    }

    fn check_pack_loader_versions(&mut self, ctx: &egui::Context) {
        let Some(draft) = self.pack_settings_draft.as_mut() else {
            return;
        };
        if draft.loader_versions_loading
            || (draft.loader_versions_checked && draft.loader_versions_error.is_none())
        {
            return;
        }
        draft.loader_versions_checked = false;
        let version_id = draft.version_id.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        draft.loader_versions_loading = true;
        draft.loader_versions_error = None;
        thread::spawn(move || {
            let result = versions::load_pack_loader_versions(&minecraft_dir, &version_id);
            let _ = sender.send(AppEvent::PackLoaderVersionsLoaded { version_id, result });
            ctx.request_repaint();
        });
    }

    fn save_pack_settings(&mut self, ctx: &egui::Context) {
        if self.pack_settings_busy {
            return;
        }
        if self.launch_in_progress || self.repair_busy || self.install_busy || self.pack_delete_busy
        {
            let error = t("status.cannot_edit_pack_busy").to_owned();
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        }
        let Some(draft) = self.pack_settings_draft.clone() else {
            return;
        };
        if !draft.launch.use_launcher_java
            && draft
                .launch
                .java_path
                .as_ref()
                .is_some_and(|path| !path.is_file())
        {
            if let Some(current) = self.pack_settings_draft.as_mut() {
                current.error = Some(t("status.java_not_found").to_owned());
            }
            return;
        }
        if let Some(current) = self.pack_settings_draft.as_mut() {
            current.error = None;
        }
        let previous_id = draft.version_id.clone();
        let new_id = if draft.is_modpack {
            draft.name.trim().to_owned()
        } else {
            previous_id.clone()
        };
        let requested_settings = draft.launch;
        let update_loader_id = (draft.is_modpack && draft.update_loader)
            .then(|| draft.loader_versions.get(draft.selected_loader_version))
            .flatten()
            .filter(|candidate| candidate.name != draft.version_info.loader_version)
            .map(|candidate| candidate.id);
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        self.pack_settings_busy = true;
        self.install_progress = None;
        self.status = Some((t("status.saving_pack_settings").to_owned(), false));
        thread::spawn(move || {
            let result = (|| {
                if let Some(loader_version_id) = update_loader_id {
                    versions::update_modpack_loader(
                        &minecraft_dir,
                        &previous_id,
                        loader_version_id,
                        &requested_settings,
                        |progress| {
                            let _ = sender.send(AppEvent::InstallProgress(progress));
                            ctx.request_repaint();
                        },
                    )?;
                } else {
                    let current = launcher::load_pack_launch_settings(&minecraft_dir, &previous_id);
                    let vanilla_needs_setup = requested_settings.tl_skin_cape
                        && versions::vanilla_tl_skin_cape_needs_setup(&minecraft_dir, &previous_id);
                    let vanilla_needs_cleanup = !requested_settings.tl_skin_cape
                        && versions::vanilla_tl_skin_cape_needs_cleanup(
                            &minecraft_dir,
                            &previous_id,
                        );
                    if current.tl_skin_cape != requested_settings.tl_skin_cape
                        || vanilla_needs_setup
                        || vanilla_needs_cleanup
                    {
                        versions::set_tl_skin_cape(
                            &minecraft_dir,
                            &previous_id,
                            requested_settings.tl_skin_cape,
                        )?;
                    }
                }
                launcher::save_pack_launch_settings(
                    &minecraft_dir,
                    &previous_id,
                    &requested_settings,
                )?;
                if new_id != previous_id {
                    launcher::rename_modpack(&minecraft_dir, &previous_id, &new_id)?;
                }
                Ok(new_id)
            })();
            let _ = sender.send(AppEvent::PackSettingsFinished {
                previous_id,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn cancel_launch(&mut self) {
        let Some(cancellation) = self.launch_cancellation.as_ref() else {
            return;
        };
        cancellation.cancel();
        let had_pending_repair = self.repair_pending.take().is_some() && !self.repair_busy;
        self.status = Some((t("status.cancelling_launch").to_owned(), false));
        if had_pending_repair {
            self.launch_in_progress = false;
            self.game_started = false;
            self.launch_clock = None;
            self.launch_cancellation = None;
            let message = t("status.launch_cancelled").to_owned();
            self.status = Some((message.clone(), false));
            self.push_console(message, false);
        }
    }

    fn start_game(&mut self, ctx: &egui::Context) {
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            return;
        }
        let selected_pack_exists = !self.settings.selected_modpack.trim().is_empty()
            && self
                .packs
                .iter()
                .any(|pack| pack.id == self.settings.selected_modpack);
        if !selected_pack_exists {
            let message = t("status.create_pack_required").to_owned();
            self.status = Some((message.clone(), true));
            self.push_console(message, true);
            return;
        }
        self.launch_log_tail.clear();
        self.launch_diagnostic = None;
        let pack_skin_settings = launcher::load_pack_launch_settings(
            &self.settings.minecraft_dir,
            &self.settings.selected_modpack,
        );
        if pack_skin_settings.tl_skin_cape && self.active_ely_account().is_some() {
            self.launch_diagnostic = Some(LaunchDiagnosticKind::ElySkinOverlap);
            self.push_console(t("skin.warning.ely_overlap"), false);
        }
        self.launch_clock = Some(Instant::now());
        if self.active_ely_account().is_none() {
            match launcher::save_free_nickname(&self.settings.minecraft_dir, &self.nickname) {
                Ok(profile) => self.nickname = profile.username,
                Err(error) => {
                    self.launch_clock = None;
                    self.status = Some((error.clone(), true));
                    self.push_console(error, true);
                    return;
                }
            }
        }
        self.launch_in_progress = true;
        self.game_started = false;
        let cancellation = versions::InstallCancellation::new();
        self.launch_cancellation = Some(cancellation.clone());
        self.minecraft_boot_marker_seen = false;
        self.first_window_seen = false;
        self.loading_screen_marker_seen = false;
        self.menu_marker_seen = false;
        self.world_marker_seen = false;
        self.status = Some((t("status.preparing_launch").to_owned(), false));
        self.push_console(
            tf!(
                "console.preparing_profile",
                version = self.settings.selected_modpack
            ),
            false,
        );
        let settings = self.settings.clone();
        spawn_or_offer_repair(settings, self.sender.clone(), ctx.clone(), cancellation);
    }

    fn confirm_profile_repair(&mut self, ctx: &egui::Context) {
        let Some((plan, _, settings)) = self.repair_pending.take() else {
            return;
        };
        self.repair_busy = true;
        let cancellation = self.launch_cancellation.clone().unwrap_or_default();
        self.install_progress = None;
        self.status = Some((t("status.restoring_files").to_owned(), false));
        self.push_console(
            tf!("console.restoring_profile", version = plan.version_id()),
            false,
        );
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result =
                versions::execute_profile_repair_cancellable(plan, cancellation, |progress| {
                    let _ = sender.send(AppEvent::RepairProgress(progress));
                    ctx.request_repaint();
                });
            let _ = sender.send(AppEvent::RepairFinished { result, settings });
            ctx.request_repaint();
        });
    }

    fn confirm_pack_delete(&mut self) {
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            return;
        }
        let Some(version_id) = self.delete_pack_pending.clone() else {
            return;
        };
        self.pack_delete_busy = true;
        self.status = Some((
            tf!("status.moving_to_recycle_bin", version = version_id),
            false,
        ));
        let sender = self.sender.clone();
        let minecraft_dir = self.settings.minecraft_dir.clone();
        thread::spawn(move || {
            let result = launcher::move_modpack_to_recycle_bin(&minecraft_dir, &version_id);
            let _ = sender.send(AppEvent::PackDeleteFinished { version_id, result });
        });
    }

    fn focus_create_window(&mut self, ctx: &egui::Context, window_id: u64) {
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.minimized = false;
        }
        show_centered_viewport(ctx, create_viewport_id(window_id), Vec2::new(650.0, 590.0));
    }

    fn set_create_window_error(&mut self, window_id: u64, error: String) {
        if self.active_create_window == Some(window_id) {
            self.create_install_error = Some(error.clone());
        }
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.install_error = Some(error);
        }
    }

    fn validate_create_java(&mut self, window_id: u64, ctx: &egui::Context) -> bool {
        let settings = &self.create_launch_settings;
        if !settings.use_launcher_java
            && settings
                .java_path
                .as_ref()
                .is_some_and(|path| !path.is_file())
        {
            let error = t("status.java_not_found").to_owned();
            self.set_create_window_error(window_id, error.clone());
            self.focus_create_window(ctx, window_id);
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return false;
        }
        true
    }

    fn open_create_window(&mut self, ctx: &egui::Context) {
        if let Some((window_id, was_minimized)) =
            create_window_to_reuse(&self.create_windows, MAX_CREATE_WINDOWS)
        {
            self.focus_create_window(ctx, window_id);
            if !was_minimized {
                let message = t("status.create_window_limit").to_owned();
                self.status = Some((message.clone(), false));
                self.push_console(message, false);
            }
            return;
        }

        let window_id = self.next_create_window_id;
        self.next_create_window_id = self.next_create_window_id.wrapping_add(1).max(1);
        self.create_windows
            .insert(window_id, CreateWindowState::default());
        self.ensure_catalog();
        self.focus_create_window(ctx, window_id);
    }

    fn load_create_window_state(&mut self, window_id: u64) {
        let Some(window) = self.create_windows.get(&window_id).cloned() else {
            return;
        };
        let form = window.form;
        self.create_name = form.name;
        self.selected_loader = form.selected_loader;
        self.selected_game_version = form.selected_game_version;
        self.selected_loader_version = form.selected_loader_version;
        self.loader_versions = form.loader_versions;
        self.loader_versions_loading = form.loader_versions_loading;
        self.loader_versions_key = form.loader_versions_key;
        self.loader_versions_error = form.loader_versions_error;
        self.create_launch_settings = form.launch_settings;
        self.import_include_saves = form.include_saves;
        self.import_include_options = form.include_options;
        self.mrpack_path = form.import_path;
        self.mrpack_preview = form.import_preview;
        self.mrpack_preview_loading = form.import_preview_loading;
        self.mrpack_preview_error = form.import_preview_error;
        self.modrinth_source = form.modrinth_source;
        self.install_busy = window.install_busy;
        self.install_progress = window.install_progress;
        self.install_cancellation = window.install_cancellation;
        self.create_install_error = window.install_error;
        self.active_create_window = Some(window_id);
    }

    fn save_create_window_state(&mut self, window_id: u64) {
        let form = CreateFormState {
            name: self.create_name.clone(),
            selected_loader: self.selected_loader,
            selected_game_version: self.selected_game_version,
            selected_loader_version: self.selected_loader_version,
            loader_versions: self.loader_versions.clone(),
            loader_versions_loading: self.loader_versions_loading,
            loader_versions_key: self.loader_versions_key,
            loader_versions_error: self.loader_versions_error.clone(),
            launch_settings: self.create_launch_settings.clone(),
            include_saves: self.import_include_saves,
            include_options: self.import_include_options,
            import_path: self.mrpack_path.clone(),
            import_preview: self.mrpack_preview.clone(),
            import_preview_loading: self.mrpack_preview_loading,
            import_preview_error: self.mrpack_preview_error.clone(),
            modrinth_source: self.modrinth_source.clone(),
        };
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.form = form;
            window.install_busy = self.install_busy;
            window.install_progress = self.install_progress.clone();
            window.install_cancellation = self.install_cancellation.clone();
            window.install_error = self.create_install_error.clone();
        }
        self.active_create_window = None;
    }

    fn ensure_catalog(&mut self) {
        if self.catalog.is_some() || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_error = None;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = versions::load_catalog()
                .map(|catalog| with_optifine_installer_entry(with_vanilla_entry(catalog)));
            let _ = sender.send(AppEvent::CatalogLoaded(result));
        });
    }

    fn current_selection(&self) -> Option<(LoaderType, GameVersion)> {
        let catalog = self.catalog.as_ref()?;
        let loader = catalog.loader_types.get(self.selected_loader)?.clone();
        let game = catalog
            .game_versions
            .get(&loader.id)?
            .get(self.selected_game_version)?
            .clone();
        Some((loader, game))
    }

    fn request_loader_versions(&mut self) {
        let Some(window_id) = self.active_create_window else {
            return;
        };
        let Some((loader, game)) = self.current_selection() else {
            return;
        };
        let key = (loader.id, game.id);
        if self.loader_versions_key == Some(key) || self.loader_versions_loading {
            return;
        }
        self.loader_versions_loading = true;
        self.loader_versions.clear();
        self.loader_versions_error = None;
        self.loader_versions_key = Some(key);
        if loader.id == versions::OPTIFINE_INSTALLER_LOADER_ID {
            let sender = self.sender.clone();
            thread::spawn(move || {
                let result = versions::load_optifine_versions(&game);
                let _ = sender.send(AppEvent::LoaderVersionsLoaded {
                    window_id,
                    loader_id: loader.id,
                    game_id: game.id,
                    result,
                });
            });
            return;
        }
        if loader.id == 0 {
            self.loader_versions = vec![LoaderVersion {
                id: 0,
                name: "Vanilla".to_owned(),
                maturity: None,
            }];
            self.loader_versions_loading = false;
            return;
        }
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = versions::load_loader_versions(&game, &loader);
            let _ = sender.send(AppEvent::LoaderVersionsLoaded {
                window_id,
                loader_id: loader.id,
                game_id: game.id,
                result,
            });
        });
    }

    fn cancel_import_selection(&mut self) {
        self.mrpack_path = None;
        self.mrpack_preview = None;
        self.mrpack_preview_loading = false;
        self.mrpack_preview_error = None;
        self.modrinth_source = None;
    }

    fn cancel_current_install(&mut self) {
        if let Some(cancellation) = &self.install_cancellation {
            cancellation.cancel();
            let message = t("status.cancelling_install").to_owned();
            self.status = Some((message.clone(), false));
            self.push_console(message, false);
        }
    }

    fn choose_mrpack(&mut self, window_id: u64, ctx: &egui::Context) {
        if self.install_busy {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Minecraft modpacks", &["mrpack", "zip"])
            .pick_file()
        else {
            return;
        };
        self.mrpack_path = Some(path.clone());
        self.mrpack_preview = None;
        self.mrpack_preview_error = None;
        self.mrpack_preview_loading = true;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::inspect_import(&path);
            let _ = sender.send(AppEvent::MrpackPreviewLoaded {
                window_id,
                path,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn start_mrpack_install(&mut self, window_id: u64, ctx: &egui::Context) {
        if self.install_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            return;
        }
        let Some(path) = self.mrpack_path.clone() else {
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
        let mut game_override = None;
        let mut loader_override = None;
        if self.mrpack_preview.as_ref().is_some_and(|preview| {
            preview.format == versions::ImportFormat::GenericZip && preview.profiles.is_empty()
        }) {
            if let Some((loader, game)) = self.current_selection() {
                game_override = Some(game.name);
                let loader_version = if loader.id == 0 {
                    "Vanilla".to_owned()
                } else {
                    self.loader_versions
                        .get(self.selected_loader_version)
                        .map(|version| version.name.clone())
                        .unwrap_or_default()
                };
                loader_override = Some((loader.name, loader_version));
            }
        }
        self.install_busy = true;
        self.install_progress = None;
        self.create_install_error = None;
        let cancellation = versions::InstallCancellation::new();
        self.install_cancellation = Some(cancellation.clone());
        let manual_download_path = Arc::new(std::sync::Mutex::new(None));
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.manual_download_path = manual_download_path.clone();
        }
        self.push_console(tf!("console.importing_pack", name = name), false);
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let launch_settings = self.create_launch_settings.clone();
        let include_saves = self.import_include_saves;
        let include_options = self.import_include_options;
        let curseforge_api_key = self.settings.curseforge_api_key.clone();
        let curseforge_download_directory = self.settings.curseforge_download_directory.clone();
        let selected_import_profile = self
            .mrpack_preview
            .as_ref()
            .and_then(|preview| preview.selected_profile_id.clone());
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let installed = versions::install_import(
                &minecraft_dir,
                &path,
                versions::ImportInstallOptions {
                    name_override: Some(&name),
                    use_launcher_memory: launch_settings.use_launcher_memory,
                    memory_mb: launch_settings.memory_mb,
                    tl_skin_cape: launch_settings.tl_skin_cape,
                    include_saves,
                    include_options,
                    game_override: game_override.as_deref(),
                    loader_override: loader_override
                        .as_ref()
                        .map(|(loader, version)| (loader.as_str(), version.as_str())),
                    selected_profile_id: selected_import_profile.as_deref(),
                    curseforge_api_key: curseforge_api_key.as_deref(),
                    manual_download_directory: curseforge_download_directory,
                    manual_download_path: manual_download_path.clone(),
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
                Ok(name)
            });
            let _ = sender.send(AppEvent::CreateInstallFinished { window_id, result });
            ctx.request_repaint();
        });
    }

    fn start_install(&mut self, window_id: u64, ctx: &egui::Context) {
        if self.install_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
        {
            return;
        }
        if !self.validate_create_java(window_id, ctx) {
            return;
        }
        let Some((loader_type, game_version)) = self.current_selection() else {
            let error = t("status.select_loader_and_version").to_owned();
            self.set_create_window_error(window_id, error.clone());
            self.focus_create_window(ctx, window_id);
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        };
        let Some(loader_version) = self
            .loader_versions
            .get(self.selected_loader_version)
            .cloned()
        else {
            let error = t("status.no_loader_version").to_owned();
            self.set_create_window_error(window_id, error.clone());
            self.focus_create_window(ctx, window_id);
            self.status = Some((error.clone(), true));
            self.push_console(error, true);
            return;
        };
        let name = self.create_name.trim().to_owned();
        let optifine_file = if loader_type.id == versions::OPTIFINE_INSTALLER_LOADER_ID {
            let Some(file_name) = loader_version.maturity.clone() else {
                let error = t("create.optifine_versions_missing").to_owned();
                self.set_create_window_error(window_id, error.clone());
                self.focus_create_window(ctx, window_id);
                self.status = Some((error.clone(), true));
                self.push_console(error, true);
                return;
            };
            Some(file_name)
        } else {
            None
        };
        let pack_loader_type = if optifine_file.is_some() {
            LoaderType {
                id: 0,
                name: "Vanilla".to_owned(),
            }
        } else {
            loader_type
        };
        let pack_loader_version = if optifine_file.is_some() {
            LoaderVersion {
                id: 0,
                name: "Vanilla".to_owned(),
                maturity: None,
            }
        } else {
            loader_version
        };
        let launch_settings = self.create_launch_settings.clone();
        let spec = CreateSpec {
            name: name.clone(),
            loader_type: pack_loader_type,
            game_version,
            loader_version: pack_loader_version,
            use_launcher_memory: launch_settings.use_launcher_memory,
            memory_mb: launch_settings.memory_mb,
            tl_skin_cape: launch_settings.tl_skin_cape,
        };
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        self.install_busy = true;
        self.install_progress = None;
        self.create_install_error = None;
        let cancellation = versions::InstallCancellation::new();
        self.install_cancellation = Some(cancellation.clone());
        self.push_console(tf!("console.creating_pack", name = name), false);
        thread::spawn(move || {
            let mut progress = |progress| {
                let _ = sender.send(AppEvent::CreateInstallProgress {
                    window_id,
                    progress,
                });
                ctx.request_repaint();
            };
            let created = if let Some(optifine_file) = optifine_file.as_deref() {
                versions::create_optifine_installation_cancellable(
                    &minecraft_dir,
                    &spec,
                    optifine_file,
                    cancellation.clone(),
                    &mut progress,
                )
            } else {
                versions::create_modpack_cancellable(
                    &minecraft_dir,
                    &spec,
                    cancellation,
                    &mut progress,
                )
            };
            let result = created
                .and_then(|()| {
                    launcher::save_pack_launch_settings(&minecraft_dir, &name, &launch_settings)
                })
                .map(|()| name);
            let _ = sender.send(AppEvent::CreateInstallFinished { window_id, result });
            ctx.request_repaint();
        });
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        let mut processed = 0;
        for _ in 0..MAX_APP_EVENTS_PER_FRAME {
            let Ok(event) = self.receiver.try_recv() else {
                break;
            };
            processed += 1;
            match event {
                AppEvent::Log(text, is_error) => {
                    self.record_launch_marker(&text);
                    self.observe_launch_diagnostic(&text);
                    self.push_console(text, is_error);
                }
                AppEvent::GameStarted {
                    version,
                    preparation,
                    asset_validation,
                    spawn,
                } => {
                    self.game_started = true;
                    self.status = Some((tf!("status.game_started", version = version), false));
                    let click_to_spawn = self
                        .launch_clock
                        .map(|started| started.elapsed())
                        .unwrap_or_default();
                    self.push_console(
                        tf!(
                            "console.launch_timing",
                            preparation = format!("{:.0}", preparation.as_secs_f64() * 1000.0),
                            assets = format!("{:.0}", asset_validation.as_secs_f64() * 1000.0),
                            spawn = format!("{:.0}", spawn.as_secs_f64() * 1000.0),
                            total = format!("{:.0}", click_to_spawn.as_secs_f64() * 1000.0)
                        ),
                        false,
                    );
                    if self.settings.hide_launcher_during_game {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        self.set_child_viewports_visible(ctx, false);
                    }
                }
                AppEvent::GameExited(code) => {
                    self.launch_in_progress = false;
                    self.game_started = false;
                    self.launch_cancellation = None;
                    self.launch_clock = None;
                    self.status = Some((tf!("status.game_exited", code = code), code != 0));
                    self.push_console(tf!("console.game_exited", code = code), code != 0);
                    if code != 0 && !self.settings.hide_launcher_during_game {
                        restore_viewport(ctx, egui::ViewportId::ROOT);
                    }
                    if self.settings.hide_launcher_during_game {
                        self.set_child_viewports_visible(ctx, true);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                AppEvent::GameFailed(error) => {
                    if self
                        .launch_cancellation
                        .as_ref()
                        .is_some_and(versions::InstallCancellation::is_cancelled)
                    {
                        self.launch_in_progress = false;
                        self.game_started = false;
                        self.launch_cancellation = None;
                        self.launch_clock = None;
                        let message = t("status.launch_cancelled").to_owned();
                        self.status = Some((message.clone(), false));
                        self.push_console(message, false);
                        if self.settings.hide_launcher_during_game {
                            self.set_child_viewports_visible(ctx, true);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        }
                        continue;
                    }
                    self.launch_in_progress = false;
                    self.game_started = false;
                    self.launch_cancellation = None;
                    self.launch_clock = None;
                    self.status = Some((error.clone(), true));
                    self.push_console(error, true);
                    if self.settings.hide_launcher_during_game {
                        self.set_child_viewports_visible(ctx, true);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    } else {
                        restore_viewport(ctx, egui::ViewportId::ROOT);
                    }
                }
                AppEvent::GameCancelled => {
                    self.launch_in_progress = false;
                    self.game_started = false;
                    self.launch_cancellation = None;
                    self.launch_clock = None;
                    self.repair_busy = false;
                    self.repair_pending = None;
                    self.install_progress = None;
                    let message = t("status.launch_cancelled").to_owned();
                    self.status = Some((message.clone(), false));
                    self.push_console(message, false);
                    if self.settings.hide_launcher_during_game {
                        self.set_child_viewports_visible(ctx, true);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                AppEvent::MrpackPreviewLoaded {
                    window_id,
                    path,
                    result,
                } => {
                    let mut error_to_log = None;
                    let mut preview_loaded = false;
                    if let Some(form) = self
                        .create_windows
                        .get_mut(&window_id)
                        .map(|window| &mut window.form)
                    {
                        if form.import_path.as_ref() == Some(&path) {
                            form.import_preview_loading = false;
                            match result {
                                Ok(preview) => {
                                    preview_loaded = true;
                                    form.name = preview.name.clone();
                                    if let Some(memory) = preview.memory_mb {
                                        form.launch_settings.memory_mb = memory;
                                        form.launch_settings.use_launcher_memory = false;
                                        form.launch_settings.use_launcher_java = false;
                                        form.launch_settings.java_path =
                                            self.settings.java_path.clone();
                                        form.launch_settings.use_launcher_arguments = false;
                                        form.launch_settings.minecraft_arguments =
                                            self.settings.minecraft_arguments.clone();
                                    }
                                    form.import_preview = Some(preview);
                                    form.import_preview_error = None;
                                }
                                Err(error) => {
                                    form.import_preview = None;
                                    form.import_preview_error = Some(error.clone());
                                    error_to_log = Some(error);
                                }
                            }
                        }
                    }
                    if preview_loaded {
                        ctx.send_viewport_cmd_to(
                            create_viewport_id(window_id),
                            egui::ViewportCommand::InnerSize(Vec2::new(650.0, 500.0)),
                        );
                    }
                    if let Some(error) = error_to_log {
                        self.push_console(error, true);
                        self.focus_create_window(ctx, window_id);
                    }
                }
                AppEvent::RepairAvailable {
                    plan,
                    launch_error,
                    settings,
                } => {
                    if self
                        .launch_cancellation
                        .as_ref()
                        .is_some_and(versions::InstallCancellation::is_cancelled)
                    {
                        self.launch_in_progress = false;
                        self.game_started = false;
                        self.launch_cancellation = None;
                        self.launch_clock = None;
                        let message = t("status.launch_cancelled").to_owned();
                        self.status = Some((message.clone(), false));
                        self.push_console(message, false);
                    } else if plan.missing_files() == 0 {
                        self.launch_in_progress = false;
                        self.launch_clock = None;
                        self.status = Some((launch_error.clone(), true));
                        self.push_console(launch_error, true);
                        restore_viewport(ctx, egui::ViewportId::ROOT);
                    } else {
                        self.status = Some((
                            tf!("status.repair_required", version = plan.version_id()),
                            false,
                        ));
                        self.repair_pending = Some((plan, launch_error, settings));
                        restore_viewport(ctx, egui::ViewportId::ROOT);
                    }
                }
                AppEvent::RepairProgress(progress) => {
                    self.install_progress = Some(progress);
                }
                AppEvent::RepairFinished { result, settings } => {
                    self.repair_busy = false;
                    self.install_progress = None;
                    if self
                        .launch_cancellation
                        .as_ref()
                        .is_some_and(versions::InstallCancellation::is_cancelled)
                    {
                        self.launch_in_progress = false;
                        self.game_started = false;
                        self.launch_clock = None;
                        self.launch_cancellation = None;
                        let message = t("status.launch_cancelled").to_owned();
                        self.status = Some((message.clone(), false));
                        self.push_console(message, false);
                    } else {
                        match result {
                            Ok(()) => {
                                self.push_console(t("console.repair_complete"), false);
                                let cancellation =
                                    self.launch_cancellation.clone().unwrap_or_default();
                                spawn_game_process(
                                    settings,
                                    self.sender.clone(),
                                    ctx.clone(),
                                    cancellation,
                                );
                            }
                            Err(error) => {
                                self.launch_in_progress = false;
                                self.game_started = false;
                                self.launch_clock = None;
                                self.launch_cancellation = None;
                                self.status = Some((error.clone(), true));
                                self.push_console(error, true);
                                restore_viewport(ctx, egui::ViewportId::ROOT);
                            }
                        }
                    }
                }
                AppEvent::PackDeleteFinished { version_id, result } => {
                    self.pack_delete_busy = false;
                    self.delete_pack_pending = None;
                    match result {
                        Ok(()) => {
                            self.refresh_packs();
                            self.status =
                                Some((tf!("status.pack_deleted", version = version_id), false));
                            self.push_console(
                                tf!("console.pack_deleted", version = version_id),
                                false,
                            );
                        }
                        Err(error) => {
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                            restore_viewport(ctx, egui::ViewportId::ROOT);
                        }
                    }
                }
                AppEvent::PackSettingsFinished {
                    previous_id,
                    result,
                } => {
                    self.pack_settings_busy = false;
                    self.install_progress = None;
                    match result {
                        Ok(version_id) => {
                            if self.settings.selected_modpack == previous_id {
                                self.settings.selected_modpack = version_id.clone();
                            }
                            self.refresh_packs();
                            self.pack_settings_open = false;
                            self.pack_settings_draft = None;
                            self.status = Some((t("status.settings_saved").to_owned(), false));
                        }
                        Err(error) => {
                            if let Some(draft) = self.pack_settings_draft.as_mut() {
                                draft.error = Some(error.clone());
                            }
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
                AppEvent::PackCopyFinished { source_id, result } => {
                    if self.pack_copy_source.as_deref() != Some(source_id.as_str()) {
                        continue;
                    }
                    self.pack_copy_busy = false;
                    match result {
                        Ok(new_id) => {
                            self.packs = launcher::discover_modpacks(&self.settings.minecraft_dir);
                            self.pack_copy_open = false;
                            self.pack_copy_source = None;
                            self.pack_copy_error = None;
                            self.pack_copy_initial_name = None;
                            self.pack_copy_discard_confirmation_open = false;
                            if self.packs.iter().any(|pack| pack.id == new_id) {
                                self.settings.selected_modpack = new_id.clone();
                            }
                            match launcher::save_settings(&self.settings) {
                                Ok(()) => {
                                    let message = tf!("pack.copy.completed", name = new_id);
                                    self.status = Some((message.clone(), false));
                                    self.push_console(message, false);
                                }
                                Err(error) => {
                                    let message = error.user_message().render();
                                    self.status = Some((message.clone(), true));
                                    self.push_console(message, true);
                                }
                            }
                        }
                        Err(error) => {
                            self.pack_copy_error = Some(error.clone());
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
                AppEvent::PackExportProgress {
                    version_id,
                    progress,
                } => {
                    if let Some(draft) = self
                        .pack_settings_draft
                        .as_mut()
                        .filter(|draft| draft.version_id == version_id)
                    {
                        draft.export_progress = Some(progress);
                    }
                }
                AppEvent::PackExportFinished { version_id, result } => match result {
                    Ok(path) => {
                        if let Some(draft) = self
                            .pack_settings_draft
                            .as_mut()
                            .filter(|draft| draft.version_id == version_id)
                        {
                            draft.export_busy = false;
                            draft.export_progress = None;
                        }
                        let message = tf!("pack.export.completed", path = path.display());
                        self.status = Some((message.clone(), false));
                        self.push_console(message, false);
                    }
                    Err(error) => {
                        if let Some(draft) = self
                            .pack_settings_draft
                            .as_mut()
                            .filter(|draft| draft.version_id == version_id)
                        {
                            draft.export_busy = false;
                            draft.export_progress = None;
                            draft.error = Some(error.clone());
                        }
                        self.status = Some((error.clone(), true));
                        self.push_console(error, true);
                    }
                },
                AppEvent::PackModrinthUpdateLoaded { version_id, result } => {
                    let mut error_to_log = None;
                    if let Some(draft) = self
                        .pack_settings_draft
                        .as_mut()
                        .filter(|draft| draft.version_id == version_id)
                    {
                        draft.modrinth_update_loading = false;
                        match result {
                            Ok(update) => {
                                draft.modrinth_update = Some(update);
                                draft.error = None;
                            }
                            Err(error) => {
                                draft.error = Some(error.clone());
                                error_to_log = Some(error);
                            }
                        }
                    }
                    if let Some(error) = error_to_log {
                        self.status = Some((error.clone(), true));
                        self.push_console(error, true);
                    }
                }
                AppEvent::PackLoaderVersionsLoaded { version_id, result } => {
                    if let Some(draft) = self
                        .pack_settings_draft
                        .as_mut()
                        .filter(|draft| draft.version_id == version_id)
                    {
                        draft.loader_versions_loading = false;
                        draft.loader_versions_checked = true;
                        match result {
                            Ok(loader_versions) => {
                                draft.selected_loader_version = 0;
                                draft.loader_versions = loader_versions;
                            }
                            Err(error) => {
                                draft.loader_versions_error = Some(error);
                                restore_viewport(ctx, egui::ViewportId::ROOT);
                            }
                        }
                    }
                }
                AppEvent::CatalogLoaded(result) => {
                    self.catalog_loading = false;
                    match result {
                        Ok(catalog) => self.catalog = Some(catalog),
                        Err(error) => {
                            self.catalog_error = Some(error);
                            if let Some(window_id) = self.create_windows.keys().copied().max() {
                                self.focus_create_window(ctx, window_id);
                            } else {
                                restore_viewport(ctx, egui::ViewportId::ROOT);
                            }
                        }
                    }
                }
                AppEvent::LoaderVersionsLoaded {
                    window_id,
                    loader_id,
                    game_id,
                    result,
                } => {
                    let mut should_focus = false;
                    if let Some(form) = self
                        .create_windows
                        .get_mut(&window_id)
                        .map(|window| &mut window.form)
                    {
                        if loader_versions_result_matches(
                            form.loader_versions_key,
                            loader_id,
                            game_id,
                        ) {
                            form.loader_versions_loading = false;
                            match result {
                                Ok(versions) => {
                                    form.loader_versions = versions;
                                    form.selected_loader_version = 0;
                                    form.loader_versions_error = None;
                                }
                                Err(error) => {
                                    form.loader_versions_error = Some(error);
                                    should_focus = true;
                                }
                            }
                        }
                    }
                    if should_focus {
                        self.focus_create_window(ctx, window_id);
                    }
                }
                AppEvent::CreateInstallProgress {
                    window_id,
                    progress,
                } => {
                    let mut console_detail = None;
                    let mut manual_download_started = None;
                    if let Some(window) = self.create_windows.get_mut(&window_id) {
                        let completed_mrpack_file = progress.stage
                            == t("progress.stage.mrpack_files")
                            && window.install_progress.as_ref().is_none_or(|previous| {
                                previous.stage != progress.stage
                                    || previous.completed < progress.completed
                            });
                        let entered_manual_download = progress.stage
                            == t("progress.stage.cf_manual_download")
                            && window
                                .install_progress
                                .as_ref()
                                .is_none_or(|previous| previous.stage != progress.stage);
                        if progress.stage == t("progress.stage.skin_mod_unavailable")
                            || completed_mrpack_file
                        {
                            console_detail = Some(progress.detail.clone());
                        }
                        if entered_manual_download {
                            manual_download_started = Some(progress.detail.clone());
                        }
                        window.install_progress = Some(progress);
                    }
                    if let Some(detail) = console_detail {
                        self.push_console(detail, false);
                    }
                    if let Some(detail) = manual_download_started {
                        self.focus_create_window(ctx, window_id);
                        let page_url = detail.split('|').next().unwrap_or_default();
                        if let Err(error) = ely::open_url(page_url) {
                            let message = tf!("import.error.open_cf_page", error = error);
                            self.set_create_window_error(window_id, message.clone());
                            self.status = Some((message.clone(), true));
                            self.push_console(message, true);
                        }
                    }
                }
                AppEvent::CreateInstallFinished { window_id, result } => {
                    let was_cancelled = self
                        .create_windows
                        .get(&window_id)
                        .and_then(|window| window.install_cancellation.as_ref())
                        .is_some_and(versions::InstallCancellation::is_cancelled);
                    if let Some(window) = self.create_windows.get_mut(&window_id) {
                        window.install_busy = false;
                        window.install_progress = None;
                        window.install_cancellation = None;
                    }
                    match result {
                        Ok(name) => {
                            self.create_windows.remove(&window_id);
                            ctx.send_viewport_cmd_to(
                                create_viewport_id(window_id),
                                egui::ViewportCommand::Close,
                            );
                            self.refresh_packs();
                            self.set_selected_pack(name.clone());
                            self.status = Some((tf!("status.pack_created", name = name), false));
                            self.push_console(tf!("console.pack_created", name = name), false);
                        }
                        Err(error) if was_cancelled || error == t("install.error.cancelled") => {
                            let message = t("status.install_cancelled").to_owned();
                            self.status = Some((message.clone(), false));
                            self.push_console(message, false);
                        }
                        Err(error) => {
                            self.set_create_window_error(window_id, error.clone());
                            self.focus_create_window(ctx, window_id);
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
                AppEvent::InstallProgress(progress) => {
                    let is_mrpack_file_progress =
                        progress.stage == t("progress.stage.mrpack_files");
                    let completed_mrpack_file = is_mrpack_file_progress
                        && self.install_progress.as_ref().is_none_or(|previous| {
                            previous.stage != progress.stage
                                || previous.completed < progress.completed
                        });
                    if progress.stage == t("progress.stage.skin_mod_unavailable")
                        || completed_mrpack_file
                    {
                        self.push_console(progress.detail.clone(), false);
                    }
                    self.install_progress = Some(progress);
                }
                AppEvent::ElyAuthFinished(result) => {
                    self.ely_auth_busy = false;
                    if self.ely_window_open {
                        restore_viewport(ctx, ely_viewport_id());
                    }
                    match result {
                        Ok(ElyLoginResult::Success(account)) => {
                            match self
                                .ely_accounts
                                .iter_mut()
                                .find(|existing| existing.id == account.id)
                            {
                                Some(existing) => *existing = account.clone(),
                                None => self.ely_accounts.push(account.clone()),
                            }
                            let mut save_error = ely::save_accounts(&self.ely_accounts).err();
                            self.reset_ely_add_form();
                            self.skin_textures.remove(&account.id);
                            self.skin_errors.remove(&account.id);
                            self.skin_loading.remove(&account.id);
                            self.request_skin(ctx, &account.id, &account.username);
                            self.settings.active_ely_account = Some(account.id.clone());
                            if save_error.is_none() {
                                save_error = launcher::save_settings(&self.settings)
                                    .err()
                                    .map(|error| error.user_message().render());
                            }
                            self.push_console(
                                tf!("console.ely_added", name = account.username),
                                false,
                            );
                            if let Some(error) = save_error {
                                self.ely_message = None;
                                self.ely_error = Some(error);
                            } else {
                                self.ely_error = None;
                                self.ely_message =
                                    Some(tf!("ely.added_message", name = account.username));
                            }
                        }
                        Ok(ElyLoginResult::TwoFactorRequired) => {
                            self.ely_awaiting_totp = true;
                            self.ely_totp_needs_focus = true;
                            self.ely_totp.clear();
                            self.ely_error = None;
                            self.ely_message = None;
                        }
                        Err(error) => {
                            self.ely_message = None;
                            self.ely_error = Some(error);
                            if self.ely_awaiting_totp && self.ely_add_open {
                                self.ely_totp_needs_focus = true;
                            }
                        }
                    }
                }
                AppEvent::ElyRefreshFinished { account_id, result } => {
                    if self.ely_window_open {
                        restore_viewport(ctx, ely_viewport_id());
                    }
                    if self.ely_refresh_busy.as_deref() == Some(account_id.as_str()) {
                        self.ely_refresh_busy = None;
                    }
                    match result {
                        Ok(updated) => {
                            let Some(existing) =
                                self.ely_accounts.iter_mut().find(|a| a.id == account_id)
                            else {
                                continue;
                            };
                            *existing = updated.clone();
                            let save_error = ely::save_accounts(&self.ely_accounts).err();
                            self.skin_textures.remove(&account_id);
                            self.skin_errors.remove(&account_id);
                            self.skin_loading.remove(&account_id);
                            self.request_skin(ctx, &updated.id, &updated.username);
                            if let Some(error) = save_error {
                                self.ely_message = None;
                                self.ely_error = Some(error);
                            } else {
                                self.ely_error = None;
                                self.ely_message =
                                    Some(tf!("ely.refreshed_message", name = updated.username));
                                self.push_console(
                                    tf!("console.ely_refreshed", name = updated.username),
                                    false,
                                );
                            }
                        }
                        Err(error) => {
                            self.ely_message = None;
                            self.ely_error = Some(error);
                        }
                    }
                }
                AppEvent::ElySkinLoaded { account_id, result } => {
                    self.skin_loading.remove(&account_id);
                    if !self
                        .ely_accounts
                        .iter()
                        .any(|account| account.id == account_id)
                    {
                        continue;
                    }
                    match result {
                        Ok(Some(bytes)) => match ely::compose_skin_preview(&bytes) {
                            Ok(preview) => {
                                self.skin_errors.remove(&account_id);
                                self.set_skin_texture(ctx, &account_id, &preview);
                                let _ = ely::cache_skin(&account_id, &bytes);
                            }
                            Err(error) => {
                                self.skin_errors.insert(account_id, error);
                            }
                        },
                        Ok(None) => {
                            self.skin_errors.remove(&account_id);
                            self.skin_textures.remove(&account_id);
                            ely::remove_cached_skin(&account_id);
                        }
                        Err(error) => {
                            self.skin_errors.insert(account_id, error);
                            if self.ely_window_open {
                                restore_viewport(ctx, ely_viewport_id());
                            }
                        }
                    }
                }
                AppEvent::ModrinthTagsLoaded(result) => self.on_modrinth_tags_loaded(result),
                AppEvent::ModrinthSearchLoaded {
                    generation,
                    append,
                    result,
                } => self.on_modrinth_search_loaded(generation, append, result),
                AppEvent::ModrinthProjectLoaded {
                    project_id,
                    generation,
                    result,
                } => self.on_modrinth_project_loaded(project_id, generation, result),
                AppEvent::ModrinthVersionsLoaded {
                    project_id,
                    generation,
                    result,
                } => self.on_modrinth_versions_loaded(project_id, generation, result),
                AppEvent::ModrinthIconLoaded { url, result } => {
                    self.on_modrinth_icon_loaded(ctx, url, result)
                }
                AppEvent::ModrinthManagerLoaded { profile_id, result } => {
                    if profile_id == self.settings.selected_modpack {
                        self.modrinth.manager_loading = false;
                        match result {
                            Ok(mods) => {
                                self.modrinth.manager_mods = mods;
                                self.modrinth.manager_error = None;
                            }
                            Err(error) => {
                                self.modrinth.manager_error = Some(error);
                            }
                        }
                    }
                }
                AppEvent::ModrinthModActionFinished { profile_id, result } => {
                    self.modrinth.mod_action_busy = false;
                    if profile_id == self.settings.selected_modpack {
                        match result {
                            Ok(file_name) => {
                                let message = tf!("modrinth.manager.mod_saved", file = file_name);
                                self.status = Some((message.clone(), false));
                                self.push_console(message, false);
                                self.start_modrinth_manager_check(ctx);
                            }
                            Err(error) => {
                                self.modrinth.manager_error = Some(error.clone());
                                self.modrinth.action_error = Some(error.clone());
                                self.status = Some((error.clone(), true));
                                self.push_console(error, true);
                            }
                        }
                    }
                }
                AppEvent::ModrinthContentActionFinished { profile_id, result } => {
                    self.modrinth.mod_action_busy = false;
                    if profile_id == self.settings.selected_modpack {
                        match result {
                            Ok(file_name) => {
                                let message = tf!("modrinth.content.saved", file = file_name);
                                self.status = Some((message.clone(), false));
                                self.push_console(message, false);
                            }
                            Err(error) => {
                                self.modrinth.action_error = Some(error.clone());
                                self.status = Some((error.clone(), true));
                                self.push_console(error, true);
                            }
                        }
                    }
                }
            }
        }
        if processed == MAX_APP_EVENTS_PER_FRAME {
            ctx.request_repaint_after(Duration::from_millis(5));
        }
    }

    fn observe_launch_diagnostic(&mut self, line: &str) {
        if self.launch_clock.is_none() {
            return;
        }
        self.launch_log_tail.push_back(line.to_owned());
        while self.launch_log_tail.len() > 160 {
            self.launch_log_tail.pop_front();
        }
        if let Some(kind) = detect_launch_diagnostic(&self.launch_log_tail) {
            self.launch_diagnostic = Some(kind);
        }
    }

    fn record_launch_marker(&mut self, line: &str) {
        let Some(started) = self.launch_clock else {
            return;
        };
        let lower = line.to_ascii_lowercase();
        let elapsed = started.elapsed().as_secs_f64();
        if !self.minecraft_boot_marker_seen && lower.contains("loading minecraft") {
            self.minecraft_boot_marker_seen = true;
            self.push_console(
                tf!(
                    "console.measure_minecraft_loader",
                    seconds = format!("{elapsed:.2}")
                ),
                false,
            );
        }
        if !self.first_window_seen
            && (lower.contains("created:")
                || lower.contains("created window")
                || lower.contains("window created"))
        {
            self.first_window_seen = true;
            self.push_console(
                tf!(
                    "console.measure_window_created",
                    seconds = format!("{elapsed:.2}")
                ),
                false,
            );
        }
        if !self.loading_screen_marker_seen
            && (lower.contains("reloading resourcemanager")
                || lower.contains("reloading resource manager")
                || lower.contains("loading mojang"))
        {
            self.loading_screen_marker_seen = true;
            self.push_console(
                tf!(
                    "console.measure_loading_screen",
                    seconds = format!("{elapsed:.2}")
                ),
                false,
            );
        }
        if !self.menu_marker_seen
            && (lower.contains("sound engine started")
                || lower.contains("reload complete")
                || lower.contains("resource reload complete"))
        {
            self.menu_marker_seen = true;
            self.push_console(
                tf!(
                    "console.measure_resources_ready",
                    seconds = format!("{elapsed:.2}")
                ),
                false,
            );
        }
        if !self.world_marker_seen
            && (lower.contains("preparing spawn area")
                || lower.contains("preparing start region")
                || lower.contains("integrated server started")
                || lower.contains("joining world"))
        {
            self.world_marker_seen = true;
            self.push_console(
                tf!(
                    "console.measure_world_loading",
                    seconds = format!("{elapsed:.2}")
                ),
                false,
            );
        }
    }

    fn draw_launch_diagnostic(&mut self, ctx: &egui::Context) {
        let Some(kind) = self.launch_diagnostic else {
            return;
        };
        let show_pack_settings = matches!(
            kind,
            LaunchDiagnosticKind::TlauncherBytecode
                | LaunchDiagnosticKind::ElySkinOverlap
                | LaunchDiagnosticKind::JavaVersion
                | LaunchDiagnosticKind::OutOfMemory
                | LaunchDiagnosticKind::ModCompatibility
        );
        let show_launcher_settings = kind == LaunchDiagnosticKind::JavaVersion;
        let show_ely_accounts = kind == LaunchDiagnosticKind::ElySkinOverlap;
        let mut dismiss = false;
        let mut open_pack_settings = false;
        let mut open_launcher_settings = false;
        let mut open_ely_accounts = false;
        let mut copy_log = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-launch-diagnostic"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_width(430.0);
                set_light_controls(ui);
                ui.heading(t(kind.title_key()));
                ui.separator();
                ui.label(RichText::new(t(kind.body_key())).size(13.0));
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if show_pack_settings
                        && ui
                            .add_enabled(
                                !self.launch_in_progress,
                                egui::Button::new(t("launch.diagnostic.open_pack_settings")),
                            )
                            .clicked()
                    {
                        open_pack_settings = true;
                    }
                    if show_launcher_settings
                        && ui
                            .add_enabled(
                                !self.launch_in_progress,
                                egui::Button::new(t("launch.diagnostic.open_settings")),
                            )
                            .clicked()
                    {
                        open_launcher_settings = true;
                    }
                    if show_ely_accounts && ui.button(t("launch.diagnostic.open_ely")).clicked() {
                        open_ely_accounts = true;
                    }
                    if !self.launch_log_tail.is_empty()
                        && ui.button(t("launch.diagnostic.copy_log")).clicked()
                    {
                        copy_log = true;
                    }
                    if ui.button(t("about.close")).clicked() {
                        dismiss = true;
                    }
                });
            });
        if dismiss || modal.should_close() {
            self.launch_diagnostic = None;
        }
        if open_pack_settings {
            self.open_pack_settings(self.settings.selected_modpack.clone());
            self.launch_diagnostic = None;
        }
        if open_launcher_settings {
            self.open_settings_window(ctx);
            self.launch_diagnostic = None;
        }
        if open_ely_accounts {
            self.open_ely_window(ctx);
            self.launch_diagnostic = None;
        }
        if copy_log {
            ctx.copy_text(
                self.launch_log_tail
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }

    fn draw_microsoft_sign_in_notice(&mut self, ctx: &egui::Context) {
        if !self.microsoft_sign_in_notice_open {
            return;
        }
        let mut close_clicked = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-microsoft-sign-in-notice"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_size(Vec2::new(420.0, 130.0));
                ui.set_max_size(Vec2::new(420.0, 130.0));
                set_light_controls(ui);
                ui.heading(t("main.microsoft_sign_in_notice.title"));
                ui.separator();
                ui.label(t("main.microsoft_sign_in_notice.body"));
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close_clicked = ui.button(t("about.close")).clicked();
                });
            });
        self.microsoft_sign_in_notice_open = !modal.should_close() && !close_clicked;
    }

    fn draw_about(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }

        let mut close_clicked = false;
        let mut open_url: Option<&'static str> = None;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-about-modal"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_size(Vec2::new(370.0, 260.0));
                ui.set_max_size(Vec2::new(370.0, 260.0));
                set_light_controls(ui);
                ui.heading(t("about.title"));
                ui.separator();
                ui.vertical_centered(|ui| {
                    ui.heading("PRP Launcher");
                    ui.label(tf!(
                        "about.version",
                        version = format!("v{}", env!("CARGO_PKG_VERSION"))
                    ));
                });
                ui.add_space(8.0);
                ui.label(t("about.copyright"));
                ui.add(egui::Label::new(t("about.license_notice")).wrap());
                for (label, url) in [
                    (
                        t("about.license_link"),
                        "https://github.com/ankvei/prplauncher-rust/blob/main/LICENSE",
                    ),
                    (
                        t("about.repository_link"),
                        "https://github.com/ankvei/prplauncher-rust",
                    ),
                ] {
                    let response = ui
                        .add(
                            egui::Label::new(RichText::new(label).underline().color(PINK_LIGHT))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        open_url = Some(url);
                    }
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close_clicked = ui.button(t("about.close")).clicked();
                });
            });
        self.about_open = !modal.should_close() && !close_clicked;
        if let Some(url) = open_url {
            if let Err(error) = ely::open_url(url) {
                let message = tf!("about.open_link_failed", error = error);
                self.status = Some((message.clone(), true));
                self.push_console(message, true);
            }
        }
    }

    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(235, 242, 255, 42),
            ))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(24, 15))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("PRP Launcher")
                                    .size(23.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            if draw_info_button(ui, &self.icons.info, t("header.about_tooltip")) {
                                self.about_open = true;
                            }
                        });
                        ui.label(RichText::new("by ankvei").size(12.0).color(MUTED));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if draw_icon_action(
                            ui,
                            &self.icons.reload,
                            t("header.refresh"),
                            PANEL_LIGHT,
                        ) {
                            self.refresh_packs();
                            self.push_console(t("console.packs_refreshed"), false);
                        }
                        if draw_icon_action(ui, &self.icons.folder, t("header.folder"), PANEL_LIGHT)
                        {
                            match launcher::open_profile_game_folder(&self.settings) {
                                Ok(()) => {}
                                Err(error) => {
                                    self.status = Some((error.clone(), true));
                                    self.push_console(error, true);
                                }
                            }
                        }
                        if draw_icon_action(
                            ui,
                            &self.icons.settings,
                            t("header.settings"),
                            PANEL_LIGHT,
                        ) {
                            self.open_settings_window(ctx);
                        }
                        if draw_modrinth_button(
                            ui,
                            &self.icons.modrinth,
                            &self.icons.modrinth_hover,
                            t("header.modrinth"),
                        ) {
                            self.open_modrinth_window(ctx);
                        }
                    });
                });
            });
        ui.add_space(2.0);
        let active_ely = self.active_ely_account().cloned();
        let ely_tooltip = match &active_ely {
            Some(account) => tf!("main.ely_account_active", account = account.username),
            None => t("main.ely_account").to_owned(),
        };
        let mut nickname_commit = false;
        let mut ely_clicked = false;
        let mut microsoft_clicked = false;
        const NICKNAME_CONTROLS_WIDTH: f32 = 341.0;
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(NICKNAME_CONTROLS_WIDTH, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().button_padding.y = 4.0;
                        ui.spacing_mut().interact_size.y = 36.0;
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let width = 205.0;
                        if let Some(account) = &active_ely {
                            let mut display = account.username.clone();
                            ui.add_sized(
                                [width, 36.0],
                                egui::TextEdit::singleline(&mut display)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .interactive(false)
                                    .text_color(MUTED),
                            )
                            .on_hover_text(t("main.nickname_ely_locked"));
                        } else {
                            let response = ui.add_sized(
                                [width, 36.0],
                                egui::TextEdit::singleline(&mut self.nickname)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .text_color(Color32::WHITE)
                                    .hint_text(
                                        RichText::new(t("main.nickname_hint"))
                                            .color(Color32::from_rgb(175, 190, 198)),
                                    ),
                            );
                            if response.lost_focus()
                                || (response.has_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                nickname_commit = true;
                            }
                        }
                        if draw_microsoft_sign_in_button(
                            ui,
                            &self.icons.microsoft,
                            t("main.microsoft_sign_in"),
                            t("main.microsoft_sign_in_tooltip"),
                        ) {
                            microsoft_clicked = true;
                        }
                        if draw_ely_button(ui, &ely_tooltip, &self.icons.ely) {
                            ely_clicked = true;
                        }
                    },
                );
                let mut selected_pack = self.settings.selected_modpack.clone();
                let settings_requested = draw_pack_combo(
                    ui,
                    &self.settings.minecraft_dir,
                    &mut selected_pack,
                    &self.packs,
                    &self.icons.modpack,
                    &self.icons.tlskincape,
                );
                if selected_pack != self.settings.selected_modpack {
                    self.set_selected_pack(selected_pack);
                }
                if let Some(version_id) = settings_requested {
                    self.open_pack_settings(version_id);
                }
                if draw_create_button(ui)
                    && !self.launch_in_progress
                    && !self.repair_busy
                    && !self.pack_delete_busy
                    && !self.pack_settings_busy
                    && !self.pack_copy_busy
                {
                    self.open_create_window(ctx);
                }
                let launch_button_label = if self.launch_in_progress {
                    if self.game_started {
                        t("main.finish_game")
                    } else {
                        t("main.cancel_launch")
                    }
                } else {
                    t("main.launch")
                };
                let launch_button_color = if self.launch_in_progress {
                    Color32::from_rgb(125, 25, 35)
                } else {
                    Color32::from_rgb(30, 123, 148)
                };
                if ui
                    .add_enabled(
                        self.launch_in_progress
                            || (!self.repair_busy
                                && !self.install_busy
                                && !self.pack_delete_busy
                                && !self.pack_settings_busy
                                && !self.pack_copy_busy),
                        egui::Button::new(
                            RichText::new(launch_button_label)
                                .size(15.0)
                                .strong()
                                .color(TEXT),
                        )
                        .min_size(Vec2::new(150.0, 36.0))
                        .fill(launch_button_color),
                    )
                    .clicked()
                {
                    if self.launch_in_progress {
                        self.cancel_launch();
                    } else {
                        self.start_game(ctx);
                    }
                }
            });
        });
        if nickname_commit {
            self.commit_nickname(true);
        }
        if microsoft_clicked {
            self.microsoft_sign_in_notice_open = true;
        }
        if ely_clicked {
            self.open_ely_window(ctx);
        }
    }

    fn draw_repair_confirmation(&mut self, ctx: &egui::Context) {
        let Some((plan, launch_error, _)) = self.repair_pending.as_ref() else {
            return;
        };
        let version_id = plan.version_id().to_owned();
        let missing_files = plan.missing_files();
        let download_bytes = plan.download_bytes();
        let unknown_size_files = plan.unknown_size_files();
        let required_space_bytes = plan.required_space_bytes();
        let launch_error = launch_error.clone();
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-repair-confirmation"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_width(510.0);
                set_light_controls(ui);
                ui.heading(t("repair.window_title"));
                ui.separator();
                ui.label(tf!(
                    "repair.missing_files",
                    version = version_id,
                    count = missing_files
                ));
                if unknown_size_files == 0 {
                    ui.label(tf!(
                        "repair.download_estimate",
                        size = format_bytes(download_bytes)
                    ));
                } else {
                    ui.label(tf!(
                        "repair.download_estimate_unknown",
                        known = format_bytes(download_bytes),
                        reserved = format_bytes(required_space_bytes),
                        count = unknown_size_files
                    ));
                }
                ui.add_space(6.0);
                ui.label(t("repair.description"));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tf!("repair.reason", error = launch_error))
                        .size(11.0)
                        .color(MUTED),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if dialog_button(ui, t("repair.confirm"), PINK) {
                        confirm = true;
                    }
                    if dialog_button(ui, t("common.cancel"), Color32::from_rgb(34, 103, 126)) {
                        cancel = true;
                    }
                });
            });
        if confirm {
            self.confirm_profile_repair(ctx);
        } else if cancel || modal.should_close() {
            self.repair_pending = None;
            self.launch_in_progress = false;
            self.game_started = false;
            self.launch_cancellation = None;
            self.launch_clock = None;
            self.status = Some((t("status.repair_cancelled").to_owned(), false));
        }
    }

    fn draw_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(version_id) = self.delete_pack_pending.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-delete-confirmation"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_width(390.0);
                set_light_controls(ui);
                ui.heading(t("delete.window_title"));
                ui.separator();
                if self.pack_delete_busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("delete.moving"));
                    });
                } else {
                    ui.label(tf!("delete.question", version = version_id));
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(t("delete.description"))
                            .size(11.0)
                            .color(MUTED),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if dialog_button(ui, t("delete.confirm"), Color32::from_rgb(177, 52, 70)) {
                            confirm = true;
                        }
                        if dialog_button(ui, t("common.cancel"), Color32::from_rgb(34, 103, 126)) {
                            cancel = true;
                        }
                    });
                }
            });
        if confirm {
            self.confirm_pack_delete();
        } else if (cancel || modal.should_close()) && !self.pack_delete_busy {
            self.delete_pack_pending = None;
        }
    }

    fn draw_console(&mut self, ui: &mut egui::Ui) {
        let mut copy_all = false;
        egui::Frame::new()
            .fill(CONSOLE)
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(235, 242, 255, 54),
            ))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("console.title"))
                            .size(10.0)
                            .strong()
                            .color(MUTED),
                    );
                    ui.add_space(8.0);
                    if self.launch_in_progress {
                        ui.spinner();
                        let activity = if self.repair_busy {
                            t("console.activity_repairing")
                        } else if self.repair_pending.is_some() {
                            t("console.activity_awaiting_repair")
                        } else {
                            t("console.activity_running")
                        };
                        ui.label(RichText::new(activity).size(10.0).color(PINK_LIGHT));
                    }
                    let console_button_size = Vec2::new(140.0, 24.0);
                    if ui
                        .add(egui::Button::new(t("console.copy_all")).min_size(console_button_size))
                        .clicked()
                    {
                        copy_all = true;
                    }
                    if ui
                        .add(egui::Button::new(t("console.clear")).min_size(console_button_size))
                        .clicked()
                    {
                        self.console.clear();
                    }
                });
                if self.repair_busy {
                    if let Some(progress) = &self.install_progress {
                        ui.label(format!(
                            "{} · {}/{} · {}",
                            progress.stage, progress.completed, progress.total, progress.detail
                        ));
                        ui.add(
                            egui::ProgressBar::new(progress.fraction.clamp(0.0, 1.0))
                                .show_percentage(),
                        );
                    }
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height(ui.available_height().max(90.0))
                    .show(ui, |ui| {
                        for line in &self.console {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&line.text).monospace().size(11.5).color(
                                        if line.is_error {
                                            RED
                                        } else {
                                            Color32::from_rgb(190, 211, 220)
                                        },
                                    ),
                                )
                                .selectable(true),
                            );
                        }
                    });
            });
        if copy_all {
            let text = self
                .console
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            ui.ctx().copy_text(text);
            self.clipboard_notice = Some((t("console.copied").to_owned(), Instant::now()));
        }
        if self
            .clipboard_notice
            .as_ref()
            .is_some_and(|(_, started)| started.elapsed() > Duration::from_secs(3))
        {
            self.clipboard_notice = None;
        }
        if let Some((notice, _)) = &self.clipboard_notice {
            ui.label(RichText::new(notice).size(11.0).color(GREEN));
        }
    }
}

fn create_form_has_unsaved_changes(form: &CreateFormState) -> bool {
    !form.name.trim().is_empty()
        || form.selected_loader != 0
        || form.selected_game_version != 0
        || form.selected_loader_version != 0
        || form.launch_settings != launcher::PackLaunchSettings::default()
        || !form.include_saves
        || !form.include_options
        || form.import_path.is_some()
        || form.modrinth_source.is_some()
}

impl LauncherApp {
    fn has_unsaved_changes(&self) -> bool {
        self.settings_draft
            .as_ref()
            .is_some_and(|draft| draft != &self.settings)
            || self
                .pack_settings_draft
                .as_ref()
                .is_some_and(PackSettingsDraft::has_unsaved_changes)
            || self.create_windows.values().any(|window| {
                create_form_has_unsaved_changes(&window.form) || window.discard_confirmation_open
            })
            || self.pack_copy_open
                && self
                    .pack_copy_initial_name
                    .as_deref()
                    .is_some_and(|initial| initial != self.pack_copy_name)
            || self.ely_window_open
                && (!self.ely_login.is_empty()
                    || !self.ely_password.is_empty()
                    || !self.ely_totp.is_empty())
    }
}

impl eframe::App for LauncherApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.poll_events(&ctx);
        let root_close_requested = ctx.input(|input| input.viewport().close_requested());
        if root_close_requested && !self.close_after_discard && self.has_unsaved_changes() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.app_exit_confirmation_open = true;
        }
        egui::Frame::new()
            .fill(BG)
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(235, 242, 255, 40),
            ))
            .corner_radius(egui::CornerRadius::same(14))
            .inner_margin(egui::Margin::symmetric(24, 10))
            .show(root, |ui| {
                ui.set_min_size(ui.available_size());
                ui.vertical(|ui| {
                    self.draw_header(ui, &ctx);
                    ui.add_space(2.0);
                    self.draw_console(ui);
                });
            });
        let modal_active = self.about_open
            || self.microsoft_sign_in_notice_open
            || self.launch_diagnostic.is_some()
            || self.pack_settings_open
            || self.pack_copy_open
            || self.repair_pending.is_some()
            || self.delete_pack_pending.is_some();
        draw_modal_backdrop(&ctx, modal_active);
        self.draw_settings(&ctx);
        self.draw_about(&ctx);
        self.draw_microsoft_sign_in_notice(&ctx);
        self.draw_launch_diagnostic(&ctx);
        self.draw_pack_settings(&ctx);
        self.draw_pack_copy_dialog(&ctx);
        self.draw_create(&ctx);
        self.draw_repair_confirmation(&ctx);
        self.draw_delete_confirmation(&ctx);
        self.draw_ely_window(&ctx);
        self.draw_modrinth_window(&ctx);
        if self.app_exit_confirmation_open {
            if let Some(discard) = windows::unsaved_changes_confirmation(
                &ctx,
                egui::Id::unique("app-exit-unsaved-confirmation"),
            ) {
                self.app_exit_confirmation_open = false;
                if discard {
                    self.close_after_discard = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.pack_copy_busy
            || self.catalog_loading
            || self.loader_versions_loading
            || self.install_busy
            || self.ely_auth_busy
            || self.ely_refresh_busy.is_some()
            || !self.skin_loading.is_empty()
            || self.modrinth.tags_loading
            || self.modrinth.search_loading
            || self.modrinth.search_append_loading
            || self.modrinth.project_loading
            || self.modrinth.versions_loading
            || !self.modrinth.icon_loading.is_empty()
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.active_ely_account().is_none() {
            let _ = self.commit_nickname(false);
        }
    }
}

fn spawn_or_offer_repair(
    settings: LauncherSettings,
    sender: Sender<AppEvent>,
    ctx: egui::Context,
    cancellation: versions::InstallCancellation,
) {
    thread::spawn(move || {
        if cancellation.is_cancelled() {
            let _ = sender.send(AppEvent::GameCancelled);
            ctx.request_repaint();
            return;
        }
        let pack_skin = launcher::load_pack_launch_settings(
            &settings.minecraft_dir,
            &settings.selected_modpack,
        );
        if pack_skin.tl_skin_cape
            && versions::vanilla_tl_skin_cape_needs_setup(
                &settings.minecraft_dir,
                &settings.selected_modpack,
            )
        {
            if let Err(error) = versions::set_tl_skin_cape(
                &settings.minecraft_dir,
                &settings.selected_modpack,
                true,
            ) {
                let _ = sender.send(AppEvent::GameFailed(error));
                ctx.request_repaint();
                return;
            }
        }
        if cancellation.is_cancelled() {
            let _ = sender.send(AppEvent::GameCancelled);
            ctx.request_repaint();
            return;
        }
        match launcher::spawn_game_timed(&settings) {
            Ok((child, timing)) => {
                wait_for_game(child, settings, timing, sender, ctx, cancellation)
            }
            Err(_launch_error) if cancellation.is_cancelled() => {
                let _ = sender.send(AppEvent::GameCancelled);
                ctx.request_repaint();
            }
            Err(launch_error) => {
                match versions::inspect_profile_repair(
                    &settings.minecraft_dir,
                    &settings.selected_modpack,
                    settings.java_path.as_deref(),
                ) {
                    Ok(plan) if plan.missing_files() > 0 => {
                        let _ = sender.send(AppEvent::RepairAvailable {
                            plan,
                            launch_error,
                            settings,
                        });
                    }
                    Ok(_) => {
                        let _ = sender.send(AppEvent::GameFailed(launch_error));
                    }
                    Err(repair_error) => {
                        let _ = sender.send(AppEvent::GameFailed(tf!(
                            "repair.preflight_failed",
                            launch_error = launch_error,
                            repair_error = repair_error
                        )));
                    }
                }
                ctx.request_repaint();
            }
        }
    });
}

fn spawn_game_process(
    settings: LauncherSettings,
    sender: Sender<AppEvent>,
    ctx: egui::Context,
    cancellation: versions::InstallCancellation,
) {
    thread::spawn(move || match launcher::spawn_game_timed(&settings) {
        Ok((child, timing)) => wait_for_game(child, settings, timing, sender, ctx, cancellation),
        Err(error) => {
            let _ = sender.send(AppEvent::GameFailed(error));
            ctx.request_repaint();
        }
    });
}

fn wait_for_game(
    mut child: Child,
    settings: LauncherSettings,
    timing: launcher::LaunchTimings,
    sender: Sender<AppEvent>,
    ctx: egui::Context,
    cancellation: versions::InstallCancellation,
) {
    if cancellation.is_cancelled() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = sender.send(AppEvent::GameCancelled);
        ctx.request_repaint();
        return;
    }
    if timing.used_cached_ely_skin {
        let _ = sender.send(AppEvent::Log(t("ely.offline_skin_mode").to_owned(), false));
    }
    let _ = sender.send(AppEvent::GameStarted {
        version: settings.selected_modpack,
        preparation: timing.preparation,
        asset_validation: timing.asset_validation,
        spawn: timing.spawn,
    });
    let stdout = child
        .stdout
        .take()
        .map(|stream| spawn_reader(stream, sender.clone(), false));
    let stderr = child
        .stderr
        .take()
        .map(|stream| spawn_reader(stream, sender.clone(), true));
    let (exit_code, was_cancelled) = loop {
        if cancellation.is_cancelled() {
            let _ = child.kill();
            let status = match child.wait() {
                Ok(status) => status,
                Err(error) => {
                    let _ = sender.send(AppEvent::GameFailed(tf!(
                        "launch.error.wait_game",
                        error = error
                    )));
                    ctx.request_repaint();
                    return;
                }
            };
            break (status.code().unwrap_or(1) as u8, true);
        }
        match child.try_wait() {
            Ok(Some(status)) => break (status.code().unwrap_or(1) as u8, false),
            Ok(None) => thread::sleep(Duration::from_millis(150)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = sender.send(AppEvent::GameFailed(tf!(
                    "launch.error.wait_game",
                    error = error
                )));
                ctx.request_repaint();
                return;
            }
        }
    };
    if let Some(reader) = stdout {
        let _ = reader.join();
    }
    if let Some(reader) = stderr {
        let _ = reader.join();
    }
    if was_cancelled {
        let _ = sender.send(AppEvent::GameCancelled);
    } else {
        let _ = sender.send(AppEvent::GameExited(exit_code));
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::{
        create_form_has_unsaved_changes, create_window_to_reuse, detect_launch_diagnostic,
        loader_versions_result_matches, CreateFormState, CreateWindowState, InstalledModrinthInfo,
        LaunchDiagnosticKind, PackSettingsDraft,
    };
    use crate::launcher::PackLaunchSettings;
    use crate::versions::{ExportFormat, ModpackVersionInfo};
    use std::collections::{HashMap, VecDeque};

    #[test]
    fn create_form_unsaved_changes_detect_default_and_edited_state() {
        let mut form = CreateFormState::default();
        assert!(!create_form_has_unsaved_changes(&form));
        form.name = "new-pack".to_owned();
        assert!(create_form_has_unsaved_changes(&form));
    }

    #[test]
    fn pack_settings_dirty_check_covers_name_launch_options_and_loader_update() {
        let initial_launch = PackLaunchSettings::default();
        let mut draft = PackSettingsDraft {
            version_id: "pack".to_owned(),
            initial_name: "pack".to_owned(),
            initial_launch: initial_launch.clone(),
            initial_export_format: ExportFormat::Prism,
            name: "pack".to_owned(),
            tlauncher_native_profile: false,
            version_info: ModpackVersionInfo::default(),
            loader_versions: Vec::new(),
            selected_loader_version: 0,
            loader_versions_loading: false,
            loader_versions_checked: false,
            update_loader: false,
            loader_versions_error: None,
            error: None,
            is_modpack: true,
            modrinth: None::<InstalledModrinthInfo>,
            modrinth_update_loading: false,
            modrinth_update: None,
            export_format: ExportFormat::Prism,
            export_busy: false,
            export_progress: None,
            launch: initial_launch,
        };
        assert!(!draft.has_unsaved_changes());
        draft.name.push_str(" edited");
        assert!(draft.has_unsaved_changes());
        draft.name = draft.initial_name.clone();
        draft.launch.memory_mb += 512;
        assert!(draft.has_unsaved_changes());
        draft.launch = draft.initial_launch.clone();
        draft.update_loader = true;
        assert!(draft.has_unsaved_changes());
    }

    #[test]
    fn create_button_reuses_minimized_windows_newest_first() {
        let mut windows = HashMap::new();
        windows.insert(
            2,
            CreateWindowState {
                minimized: true,
                ..Default::default()
            },
        );
        windows.insert(5, CreateWindowState::default());
        windows.insert(
            8,
            CreateWindowState {
                minimized: true,
                ..Default::default()
            },
        );

        assert_eq!(create_window_to_reuse(&windows, 5), Some((8, true)));
        windows.get_mut(&8).unwrap().minimized = false;
        assert_eq!(create_window_to_reuse(&windows, 5), Some((2, true)));
    }

    #[test]
    fn create_window_limit_prevents_new_windows_and_focuses_latest() {
        let mut windows = HashMap::new();
        for id in 1..=5 {
            windows.insert(id, CreateWindowState::default());
        }

        assert_eq!(create_window_to_reuse(&windows, 5), Some((5, false)));
        assert_eq!(create_window_to_reuse(&windows, 6), None);
    }

    #[test]
    fn loader_version_results_from_old_selections_are_ignored() {
        let selected = Some((1, 1192));

        assert!(loader_versions_result_matches(selected, 1, 1192));
        assert!(!loader_versions_result_matches(selected, 1, 1201));
        assert!(!loader_versions_result_matches(selected, 2, 1192));
        assert!(!loader_versions_result_matches(None, 1, 1192));
    }

    #[test]
    fn launch_diagnostic_detects_tlauncher_asm_java_21_error() {
        let log = VecDeque::from([
            "at org.tlauncher.injection.InjectionHelper.init(InjectionHelper.java:41)".to_owned(),
            "Caused by: java.lang.IllegalArgumentException: Unsupported class file major version 65".to_owned(),
        ]);
        assert_eq!(
            detect_launch_diagnostic(&log),
            Some(LaunchDiagnosticKind::TlauncherBytecode)
        );
    }

    #[test]
    fn launch_diagnostic_detects_common_runtime_and_mod_failures() {
        assert_eq!(
            detect_launch_diagnostic(&VecDeque::from([
                "java.lang.UnsupportedClassVersionError: class file version mismatch".to_owned()
            ])),
            Some(LaunchDiagnosticKind::JavaVersion)
        );
        assert_eq!(
            detect_launch_diagnostic(&VecDeque::from([
                "java.lang.OutOfMemoryError: Java heap space".to_owned()
            ])),
            Some(LaunchDiagnosticKind::OutOfMemory)
        );
        assert_eq!(
            detect_launch_diagnostic(&VecDeque::from([
                "org.spongepowered.asm.mixin.transformer.throwables.MixinApplyError".to_owned()
            ])),
            Some(LaunchDiagnosticKind::ModCompatibility)
        );
    }
}
