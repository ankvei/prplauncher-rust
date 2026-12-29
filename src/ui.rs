use crate::lang::{self, t, tf};
use crate::launcher::{self, LauncherSettings, ModpackInfo, PackLaunchSettings};
use crate::versions::{
    self, Catalog, CreateSpec, GameVersion, InstallProgress, LoaderType, LoaderVersion,
};
use eframe::egui::{self, Align, Align2, Color32, Layout, RichText, Stroke, Vec2};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(14, 39, 57);
const PANEL: Color32 = Color32::from_rgb(21, 57, 78);
const PANEL_LIGHT: Color32 = Color32::from_rgb(30, 75, 96);
const PINK: Color32 = Color32::from_rgb(177, 67, 111);
const PINK_LIGHT: Color32 = Color32::from_rgb(224, 111, 151);
const TEXT: Color32 = Color32::from_rgb(238, 246, 249);
const MUTED: Color32 = Color32::from_rgb(165, 190, 201);
const DARK_TEXT: Color32 = Color32::from_rgb(22, 42, 52);
const LIGHT: Color32 = Color32::from_rgb(230, 239, 243);
const INPUT_HINT: Color32 = Color32::from_rgb(155, 155, 155);
const PACK_LIST_TEXT: Color32 = Color32::from_rgb(190, 190, 190);
const SLIDER_RAIL: Color32 = Color32::from_rgb(125, 139, 149);
const CONSOLE: Color32 = Color32::from_rgb(8, 24, 36);
const RED: Color32 = Color32::from_rgb(255, 133, 145);
const GREEN: Color32 = Color32::from_rgb(145, 220, 173);
const MAX_CONSOLE_LINES: usize = 900;

#[derive(Clone)]
struct ConsoleLine {
    text: String,
    is_error: bool,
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
    CatalogLoaded(Result<Catalog, String>),
    LoaderVersionsLoaded {
        loader_id: u64,
        game_id: u64,
        result: Result<Vec<LoaderVersion>, String>,
    },
    InstallProgress(InstallProgress),
    InstallFinished(Result<String, String>),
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
}

#[derive(Clone)]
struct IconTextures {
    folder: egui::TextureHandle,
    reload: egui::TextureHandle,
    settings: egui::TextureHandle,
}

pub fn run(settings: LauncherSettings) -> eframe::Result<()> {
    let icon_image = image::load_from_memory(include_bytes!("icons/icon.png"))
        .expect("embedded launcher icon must be a valid PNG")
        .into_rgba8();
    let icon = egui::IconData {
        width: icon_image.width(),
        height: icon_image.height(),
        rgba: icon_image.into_raw(),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PRP Launcher · by ankvei")
            .with_icon(icon)
            .with_inner_size([980.0, 700.0])
            .with_min_inner_size([700.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "PRP Launcher",
        options,
        Box::new(move |cc| Ok(Box::new(LauncherApp::new(cc, settings)))),
    )
}

struct LauncherApp {
    settings: LauncherSettings,
    packs: Vec<ModpackInfo>,
    nickname: String,
    console: VecDeque<ConsoleLine>,
    icons: IconTextures,
    sender: Sender<AppEvent>,
    receiver: Receiver<AppEvent>,
    launch_in_progress: bool,
    launch_clock: Option<Instant>,
    minecraft_boot_marker_seen: bool,
    first_window_seen: bool,
    loading_screen_marker_seen: bool,
    menu_marker_seen: bool,
    world_marker_seen: bool,
    status: Option<(String, bool)>,
    clipboard_notice: Option<(String, Instant)>,
    settings_open: bool,
    settings_draft: Option<LauncherSettings>,
    pack_launch_settings: PackLaunchSettings,
    directory_edit: String,
    create_open: bool,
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
    create_use_launcher_memory: bool,
    create_memory_mb: u32,
    install_busy: bool,
    install_progress: Option<InstallProgress>,
    repair_pending: Option<(versions::ProfileRepairPlan, String, LauncherSettings)>,
    repair_busy: bool,
    delete_pack_pending: Option<String>,
    pack_delete_busy: bool,
}

impl LauncherApp {
    fn new(cc: &eframe::CreationContext<'_>, settings: LauncherSettings) -> Self {
        set_style(&cc.egui_ctx);
        let workspace_status = launcher::initialize_workspace(&settings);
        let packs = launcher::discover_modpacks(&settings.minecraft_dir);
        let nickname = launcher::load_free_profile(&settings.minecraft_dir)
            .map(|profile| profile.username)
            .unwrap_or_default();
        let pack_launch_settings = launcher::load_pack_launch_settings(
            &settings.minecraft_dir,
            &settings.selected_modpack,
        );
        let (sender, receiver) = mpsc::channel();
        let mut app = Self {
            directory_edit: settings.minecraft_dir.display().to_string(),
            settings,
            packs,
            nickname,
            console: VecDeque::new(),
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
            },
            sender,
            receiver,
            launch_in_progress: false,
            launch_clock: None,
            minecraft_boot_marker_seen: false,
            first_window_seen: false,
            loading_screen_marker_seen: false,
            menu_marker_seen: false,
            world_marker_seen: false,
            status: workspace_status
                .as_ref()
                .err()
                .map(|error| (error.clone(), true)),
            clipboard_notice: None,
            settings_open: false,
            settings_draft: None,
            pack_launch_settings,
            create_open: false,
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
            create_use_launcher_memory: true,
            create_memory_mb: 4096,
            install_busy: false,
            install_progress: None,
            repair_pending: None,
            repair_busy: false,
            delete_pack_pending: None,
            pack_delete_busy: false,
        };
        app.push_console(t("app.ready"), false);
        match workspace_status {
            Ok(true) => app.push_console(t("console.workspace_created"), false),
            Ok(false) => {}
            Err(error) => app.push_console(tf!("console.workspace_failed", error = error), true),
        }
        app
    }

    fn push_console(&mut self, text: impl Into<String>, is_error: bool) {
        self.console.push_back(ConsoleLine {
            text: text.into(),
            is_error,
        });
        while self.console.len() > MAX_CONSOLE_LINES {
            self.console.pop_front();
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
        self.pack_launch_settings = launcher::load_pack_launch_settings(
            &self.settings.minecraft_dir,
            &self.settings.selected_modpack,
        );
        let _ = launcher::save_settings(&self.settings);
    }

    fn set_selected_pack(&mut self, pack_id: String) {
        if self.settings.selected_modpack == pack_id {
            return;
        }
        self.settings.selected_modpack = pack_id;
        self.pack_launch_settings = launcher::load_pack_launch_settings(
            &self.settings.minecraft_dir,
            &self.settings.selected_modpack,
        );
        if let Err(error) = launcher::save_settings(&self.settings) {
            self.status = Some((error, true));
        }
    }

    fn start_game(&mut self, ctx: &egui::Context) {
        if self.launch_in_progress || self.repair_busy || self.install_busy || self.pack_delete_busy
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
        self.launch_clock = Some(Instant::now());
        match launcher::save_free_nickname(&self.settings.minecraft_dir, &self.nickname) {
            Ok(profile) => self.nickname = profile.username,
            Err(error) => {
                self.launch_clock = None;
                self.status = Some((error.clone(), true));
                self.push_console(error, true);
                return;
            }
        }
        self.launch_in_progress = true;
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
        spawn_or_offer_repair(settings, self.sender.clone(), ctx.clone());
    }

    fn confirm_profile_repair(&mut self, ctx: &egui::Context) {
        let Some((plan, _, settings)) = self.repair_pending.take() else {
            return;
        };
        self.repair_busy = true;
        self.install_progress = None;
        self.status = Some((t("status.restoring_files").to_owned(), false));
        self.push_console(
            tf!("console.restoring_profile", version = plan.version_id()),
            false,
        );
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::execute_profile_repair(plan, |progress| {
                let _ = sender.send(AppEvent::RepairProgress(progress));
                let _ = ctx.request_repaint();
            });
            let _ = sender.send(AppEvent::RepairFinished { result, settings });
            let _ = ctx.request_repaint();
        });
    }

    fn confirm_pack_delete(&mut self) {
        if self.launch_in_progress || self.repair_busy || self.install_busy || self.pack_delete_busy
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

    fn ensure_catalog(&mut self) {
        if self.catalog.is_some() || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_error = None;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = versions::load_catalog().map(with_vanilla_entry);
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
        let Some((loader, game)) = self.current_selection() else {
            return;
        };
        let key = (loader.id, game.id);
        if self.loader_versions_key == Some(key) || self.loader_versions_loading {
            return;
        }
        self.loader_versions_loading = true;
        self.loader_versions.clear();
        self.loader_versions_key = Some(key);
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
                loader_id: loader.id,
                game_id: game.id,
                result,
            });
        });
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        if self.install_busy || self.launch_in_progress || self.repair_busy || self.pack_delete_busy
        {
            return;
        }
        let Some((loader_type, game_version)) = self.current_selection() else {
            self.status = Some((t("status.select_loader_and_version").to_owned(), true));
            return;
        };
        let Some(loader_version) = self
            .loader_versions
            .get(self.selected_loader_version)
            .cloned()
        else {
            self.status = Some((t("status.no_loader_version").to_owned(), true));
            return;
        };
        let name = self.create_name.trim().to_owned();
        let spec = CreateSpec {
            name: name.clone(),
            loader_type,
            game_version,
            loader_version,
            use_launcher_memory: self.create_use_launcher_memory,
            memory_mb: self.create_memory_mb,
        };
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        self.install_busy = true;
        self.install_progress = None;
        self.push_console(tf!("console.creating_pack", name = name), false);
        thread::spawn(move || {
            let result = versions::create_modpack(&minecraft_dir, &spec, |progress| {
                let _ = sender.send(AppEvent::InstallProgress(progress));
                let _ = ctx.request_repaint();
            })
            .map(|()| name);
            let _ = sender.send(AppEvent::InstallFinished(result));
            let _ = ctx.request_repaint();
        });
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                AppEvent::Log(text, is_error) => {
                    self.record_launch_marker(&text);
                    self.push_console(text, is_error);
                }
                AppEvent::GameStarted {
                    version,
                    preparation,
                    asset_validation,
                    spawn,
                } => {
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
                    }
                }
                AppEvent::GameExited(code) => {
                    self.launch_in_progress = false;
                    self.launch_clock = None;
                    self.status = Some((tf!("status.game_exited", code = code), code != 0));
                    self.push_console(tf!("console.game_exited", code = code), code != 0);
                    if self.settings.hide_launcher_during_game {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                AppEvent::GameFailed(error) => {
                    self.launch_in_progress = false;
                    self.launch_clock = None;
                    self.status = Some((error.clone(), true));
                    self.push_console(error, true);
                    if self.settings.hide_launcher_during_game {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                AppEvent::RepairAvailable {
                    plan,
                    launch_error,
                    settings,
                } => {
                    if plan.missing_files() == 0 {
                        self.launch_in_progress = false;
                        self.launch_clock = None;
                        self.status = Some((launch_error.clone(), true));
                        self.push_console(launch_error, true);
                    } else {
                        self.status = Some((
                            tf!(
                                "status.repair_required",
                                version = plan.version_id()
                            ),
                            false,
                        ));
                        self.repair_pending = Some((plan, launch_error, settings));
                    }
                }
                AppEvent::RepairProgress(progress) => {
                    self.install_progress = Some(progress);
                }
                AppEvent::RepairFinished { result, settings } => {
                    self.repair_busy = false;
                    self.install_progress = None;
                    match result {
                        Ok(()) => {
                            self.push_console(t("console.repair_complete"), false);
                            spawn_game_process(settings, self.sender.clone(), ctx.clone());
                        }
                        Err(error) => {
                            self.launch_in_progress = false;
                            self.launch_clock = None;
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
                AppEvent::PackDeleteFinished { version_id, result } => {
                    self.pack_delete_busy = false;
                    self.delete_pack_pending = None;
                    match result {
                        Ok(()) => {
                            self.refresh_packs();
                            self.status = Some((
                                tf!("status.pack_deleted", version = version_id),
                                false,
                            ));
                            self.push_console(
                                tf!("console.pack_deleted", version = version_id),
                                false,
                            );
                        }
                        Err(error) => {
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
                AppEvent::CatalogLoaded(result) => {
                    self.catalog_loading = false;
                    match result {
                        Ok(catalog) => {
                            self.catalog = Some(catalog);
                            self.selected_loader = 0;
                            self.selected_game_version = 0;
                            self.loader_versions_key = None;
                            self.request_loader_versions();
                        }
                        Err(error) => self.catalog_error = Some(error),
                    }
                }
                AppEvent::LoaderVersionsLoaded {
                    loader_id,
                    game_id,
                    result,
                } => {
                    self.loader_versions_loading = false;
                    let is_current = self
                        .current_selection()
                        .is_some_and(|(loader, game)| loader.id == loader_id && game.id == game_id);
                    if is_current {
                        match result {
                            Ok(versions) => {
                                self.loader_versions = versions;
                                self.selected_loader_version = 0;
                            }
                            Err(error) => self.catalog_error = Some(error),
                        }
                    }
                }
                AppEvent::InstallProgress(progress) => self.install_progress = Some(progress),
                AppEvent::InstallFinished(result) => {
                    self.install_busy = false;
                    match result {
                        Ok(name) => {
                            self.create_open = false;
                            self.refresh_packs();
                            self.set_selected_pack(name.clone());
                            self.status = Some((tf!("status.pack_created", name = name), false));
                            self.push_console(tf!("console.pack_created", name = name), false);
                        }
                        Err(error) => {
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
                    }
                }
            }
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

    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(24, 15))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("PRP Launcher")
                                .size(23.0)
                                .strong()
                                .color(TEXT),
                        );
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
                            match launcher::open_modpack_folder(&self.settings) {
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
                            self.settings_draft = Some(self.settings.clone());
                            self.directory_edit = self.settings.minecraft_dir.display().to_string();
                            self.pack_launch_settings = launcher::load_pack_launch_settings(
                                &self.settings.minecraft_dir,
                                &self.settings.selected_modpack,
                            );
                            self.settings_open = true;
                        }
                    });
                });
            });
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t("main.nickname"))
                    .size(10.0)
                    .strong()
                    .color(MUTED),
            );
            ui.scope(|ui| {
                ui.spacing_mut().button_padding.y = 0.0;
                ui.spacing_mut().interact_size.y = 18.0;
                ui.add_sized(
                    [ui.available_width().min(205.0), 18.0],
                    egui::TextEdit::singleline(&mut self.nickname)
                        .text_color(Color32::WHITE)
                        .hint_text(
                            RichText::new(t("main.nickname_hint"))
                                .color(Color32::from_rgb(175, 190, 198)),
                        ),
                );
            });
            ui.add_space(14.0);
            ui.label(
                RichText::new(t("main.pack"))
                    .size(10.0)
                    .strong()
                    .color(MUTED),
            );
            let mut selected_pack = self.settings.selected_modpack.clone();
            let remove_requested = draw_pack_combo(ui, &mut selected_pack, &self.packs);
            if selected_pack != self.settings.selected_modpack {
                self.set_selected_pack(selected_pack);
            }
            if let Some(version_id) = remove_requested {
                if self.launch_in_progress
                    || self.repair_busy
                    || self.install_busy
                    || self.pack_delete_busy
                {
                    self.status = Some((t("status.cannot_remove_pack_busy").to_owned(), true));
                } else {
                    self.delete_pack_pending = Some(version_id);
                }
            }
            let create_clicked = draw_create_button(ui);
            if create_clicked
                && !self.launch_in_progress
                && !self.repair_busy
                && !self.install_busy
                && !self.pack_delete_busy
            {
                self.create_open = true;
                self.ensure_catalog();
            }
            if ui
                .add_enabled(
                    !self.launch_in_progress
                        && !self.repair_busy
                        && !self.install_busy
                        && !self.pack_delete_busy,
                    egui::Button::new(
                        RichText::new(t("main.launch"))
                            .size(15.0)
                            .strong()
                            .color(TEXT),
                    )
                    .min_size(Vec2::new(150.0, 36.0))
                    .fill(Color32::from_rgb(30, 123, 148)),
                )
                .clicked()
            {
                self.start_game(ctx);
            }
        });
    }

    fn draw_repair_confirmation(&mut self, ctx: &egui::Context) {
        let Some((plan, launch_error, _)) = self.repair_pending.as_ref() else {
            return;
        };
        let version_id = plan.version_id().to_owned();
        let missing_files = plan.missing_files();
        let download_bytes = plan.download_bytes();
        let launch_error = launch_error.clone();
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(t("repair.window_title"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(510.0)
            .show(ctx, |ui| {
                set_light_controls(ui);
                ui.label(tf!(
                    "repair.missing_files",
                    version = version_id,
                    count = missing_files
                ));
                ui.label(tf!(
                    "repair.download_estimate",
                    size = format_bytes(download_bytes)
                ));
                ui.add_space(6.0);
                ui.label(t("repair.description"));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tf!(
                        "repair.reason",
                        error = launch_error
                    ))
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
        } else if cancel || !open {
            self.repair_pending = None;
            self.launch_in_progress = false;
            self.launch_clock = None;
            self.status = Some((t("status.repair_cancelled").to_owned(), false));
        }
    }

    fn draw_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(version_id) = self.delete_pack_pending.clone() else {
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(t("delete.window_title"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(390.0)
            .show(ctx, |ui| {
                set_light_controls(ui);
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
        } else if (cancel || !open) && !self.pack_delete_busy {
            self.delete_pack_pending = None;
        }
    }

    fn draw_console(&mut self, ui: &mut egui::Ui) {
        let mut copy_all = false;
        egui::Frame::new()
            .fill(CONSOLE)
            .stroke(Stroke::new(1.0, Color32::from_rgb(47, 76, 91)))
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
                        .add(
                            egui::Button::new(t("console.copy_all"))
                                .min_size(console_button_size),
                        )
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

    fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut close = false;
        let mut window_open = true;
        let mut save = false;
        let mut browse_directory = false;
        let mut browse_java = false;
        egui::Window::new(t("settings.window_title"))
            .open(&mut window_open)
            .collapsible(false)
            .resizable(true)
            .default_size([620.0, 600.0])
            .show(ctx, |ui| {
                set_light_controls(ui);
                let Some(draft) = self.settings_draft.as_mut() else {
                    return;
                };
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading(t("settings.section.game_folder"));
                    ui.horizontal_wrapped(|ui| {
                        let response = ui.add_sized(
                            [ui.available_width().min(430.0), 32.0],
                            egui::TextEdit::singleline(&mut self.directory_edit)
                                .text_color(Color32::WHITE),
                        );
                        if response.changed() {
                            draft.minecraft_dir = PathBuf::from(&self.directory_edit);
                        }
                        if dialog_button(ui, t("common.browse"), Color32::from_rgb(34, 103, 126)) {
                            browse_directory = true;
                        }
                    });
                    ui.separator();
                    ui.heading(t("settings.section.window_language"));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(t("settings.resolution"));
                        with_white_input(ui, |ui| {
                            ui.add(egui::DragValue::new(&mut draft.width).range(320..=7680));
                        });
                        ui.label("×");
                        with_white_input(ui, |ui| {
                            ui.add(egui::DragValue::new(&mut draft.height).range(240..=4320));
                        });
                        ui.checkbox(&mut draft.fullscreen, t("settings.fullscreen"));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(t("settings.launcher_language"));
                        let languages = lang::available();
                        let selected_name = languages
                            .iter()
                            .find(|language| language.id == draft.launcher_language)
                            .map(|language| language.name.clone())
                            .unwrap_or_else(|| draft.launcher_language.clone());
                        with_white_input(ui, |ui| {
                            egui::ComboBox::from_id_salt("settings-launcher-language")
                                .selected_text(selected_name)
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    set_light_controls(ui);
                                    for language in &languages {
                                        ui.selectable_value(
                                            &mut draft.launcher_language,
                                            language.id.to_owned(),
                                            &language.name,
                                        );
                                    }
                                });
                        });
                    });
                    ui.checkbox(
                        &mut draft.use_launcher_language,
                        t("settings.use_launcher_language"),
                    );
                    ui.checkbox(
                        &mut draft.hide_launcher_during_game,
                        t("settings.hide_launcher"),
                    );
                    ui.separator();
                    ui.heading(t("settings.section.arguments"));
                    ui.add_sized(
                        [ui.available_width(), 34.0],
                        egui::TextEdit::singleline(&mut draft.minecraft_arguments)
                            .text_color(Color32::WHITE)
                            .hint_text(t("settings.arguments_hint")),
                    );
                    ui.separator();
                    ui.heading(t("settings.section.java_memory"));
                    ui.horizontal_wrapped(|ui| {
                        let java = draft
                            .java_path
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| t("settings.java_auto").to_owned());
                        ui.label(RichText::new(java).color(DARK_TEXT));
                        if dialog_button(
                            ui,
                            t("settings.browse_java"),
                            Color32::from_rgb(34, 103, 126),
                        ) {
                            browse_java = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(t("settings.launcher_memory"));
                        with_visible_slider(ui, |ui| {
                            ui.add(
                                egui::Slider::new(&mut draft.memory_mb, 512..=16247)
                                    .step_by(256.0)
                                    .show_value(false),
                            );
                        });
                        with_white_input(ui, |ui| {
                            ui.add(
                                egui::DragValue::new(&mut draft.memory_mb)
                                    .range(512..=16247)
                                    .suffix(t("common.mb_suffix")),
                            );
                        });
                    });
                    ui.separator();
                    ui.heading(tf!(
                        "settings.section.pack_memory",
                        pack = self.settings.selected_modpack
                    ));
                    ui.checkbox(
                        &mut self.pack_launch_settings.use_launcher_memory,
                        t("settings.use_launcher_memory"),
                    );
                    if !self.pack_launch_settings.use_launcher_memory {
                        ui.horizontal(|ui| {
                            ui.label(t("settings.pack_memory"));
                            with_visible_slider(ui, |ui| {
                                ui.add(
                                    egui::Slider::new(
                                        &mut self.pack_launch_settings.memory_mb,
                                        512..=16247,
                                    )
                                    .step_by(256.0)
                                    .show_value(false),
                                );
                            });
                            with_white_input(ui, |ui| {
                                ui.add(
                                    egui::DragValue::new(&mut self.pack_launch_settings.memory_mb)
                                        .range(512..=16247)
                                        .suffix(t("common.mb_suffix")),
                                );
                            });
                        });
                    }
                    if let Some((message, error)) = &self.status {
                        ui.colored_label(if *error { Color32::DARK_RED } else { GREEN }, message);
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if dialog_button(ui, t("common.save"), PINK) {
                            save = true;
                        }
                        if dialog_button(ui, t("common.cancel"), Color32::from_rgb(34, 103, 126)) {
                            close = true;
                        }
                    });
                });
            });
        close |= !window_open;
        if browse_directory {
            let current = self
                .settings_draft
                .as_ref()
                .map(|draft| draft.minecraft_dir.clone())
                .unwrap_or_default();
            if let Some(path) = rfd::FileDialog::new()
                .set_title(t("settings.pick_game_folder"))
                .set_directory(current)
                .pick_folder()
            {
                self.directory_edit = path.display().to_string();
                if let Some(draft) = self.settings_draft.as_mut() {
                    draft.minecraft_dir = path;
                }
            }
        }
        if browse_java {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Java", &["exe"])
                .pick_file()
            {
                if let Some(draft) = self.settings_draft.as_mut() {
                    draft.java_path = Some(path);
                }
            }
        }
        if close {
            self.settings_open = false;
            self.settings_draft = None;
        }
        if save {
            let Some(draft) = self.settings_draft.as_ref() else {
                return;
            };
            if !draft.minecraft_dir.is_dir() {
                self.status = Some((t("status.game_folder_not_found").to_owned(), true));
            } else if draft.width < 320 || draft.height < 240 {
                self.status = Some((t("status.invalid_resolution").to_owned(), true));
            } else if draft.java_path.as_ref().is_some_and(|path| !path.is_file()) {
                self.status = Some((t("status.java_not_found").to_owned(), true));
            } else if let Err(error) = launcher::save_settings(draft) {
                self.status = Some((error, true));
            } else if let Err(error) = launcher::save_pack_launch_settings(
                &draft.minecraft_dir,
                &self.settings.selected_modpack,
                &self.pack_launch_settings,
            ) {
                self.status = Some((error, true));
            } else {
                self.settings = draft.clone();
                lang::set_language(&self.settings.launcher_language);
                self.refresh_packs();
                self.settings_draft = None;
                self.settings_open = false;
                self.status = Some((t("status.settings_saved").to_owned(), false));
                self.push_console(t("console.settings_saved"), false);
            }
        }
    }

    fn draw_create(&mut self, ctx: &egui::Context) {
        if !self.create_open {
            return;
        }
        self.request_loader_versions();
        let mut close = false;
        let mut window_open = true;
        let mut create = false;
        egui::Window::new(t("create.window_title"))
            .open(&mut window_open)
            .collapsible(false)
            .resizable(true)
            .default_size([650.0, 590.0])
            .show(ctx, |ui| {
                set_light_controls(ui);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading(t("create.heading"));
                    ui.label(
                        RichText::new(t("create.description"))
                            .size(12.0)
                            .color(MUTED),
                    );
                    ui.add_sized(
                        [ui.available_width(), 34.0],
                        egui::TextEdit::singleline(&mut self.create_name)
                            .text_color(Color32::WHITE)
                            .hint_text(t("create.name_hint")),
                    );
                    ui.separator();
                    if let Some(catalog) = self.catalog.as_ref() {
                        let loaders = catalog.loader_types.clone();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(t("create.loader"));
                            let selected = loaders
                                .get(self.selected_loader)
                                .map(|loader| loader.name.as_str())
                                .unwrap_or_else(|| t("create.no_loaders"));
                            with_white_input(ui, |ui| {
                                egui::ComboBox::from_id_salt("create-loader")
                                    .selected_text(selected)
                                    .width(170.0)
                                    .show_ui(ui, |ui| {
                                        set_light_controls(ui);
                                        for (index, loader) in loaders.iter().enumerate() {
                                            if ui
                                                .selectable_value(
                                                    &mut self.selected_loader,
                                                    index,
                                                    &loader.name,
                                                )
                                                .changed()
                                            {
                                                self.selected_game_version = 0;
                                                self.selected_loader_version = 0;
                                                self.loader_versions_key = None;
                                                self.loader_versions.clear();
                                            }
                                        }
                                    });
                            });
                            let games = selected_games(catalog, self.selected_loader);
                            if self.selected_game_version >= games.len() {
                                self.selected_game_version = 0;
                            }
                            ui.label("Minecraft");
                            let game_name = games
                                .get(self.selected_game_version)
                                .map(|game| game.name.as_str())
                                .unwrap_or_else(|| t("create.no_versions"));
                            with_white_input(ui, |ui| {
                                egui::ComboBox::from_id_salt("create-game")
                                    .selected_text(game_name)
                                    .width(150.0)
                                    .show_ui(ui, |ui| {
                                        set_light_controls(ui);
                                        for (index, game) in games.iter().enumerate() {
                                            if ui
                                                .selectable_value(
                                                    &mut self.selected_game_version,
                                                    index,
                                                    &game.name,
                                                )
                                                .changed()
                                            {
                                                self.loader_versions_key = None;
                                                self.loader_versions.clear();
                                                self.selected_loader_version = 0;
                                            }
                                        }
                                    });
                            });
                        });
                        if self.loader_versions_loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(t("create.loading_loader_versions"));
                            });
                        } else if !self.loader_versions.is_empty() {
                            let selected = self
                                .loader_versions
                                .get(self.selected_loader_version)
                                .map(|version| version.name.as_str())
                                .unwrap_or_else(|| t("create.select_version"));
                            ui.horizontal(|ui| {
                                ui.label(t("create.loader_version"));
                                with_white_input(ui, |ui| {
                                    egui::ComboBox::from_id_salt("create-loader-version")
                                        .selected_text(selected)
                                        .width(250.0)
                                        .show_ui(ui, |ui| {
                                            set_light_controls(ui);
                                            for (index, version) in
                                                self.loader_versions.iter().enumerate()
                                            {
                                                let label =
                                                    if version.maturity.as_deref().is_some_and(
                                                        |value| value.contains("recomme"),
                                                    ) {
                                                        tf!(
                                                            "create.recommended",
                                                            version = version.name
                                                        )
                                                    } else {
                                                        version.name.clone()
                                                    };
                                                ui.selectable_value(
                                                    &mut self.selected_loader_version,
                                                    index,
                                                    label,
                                                );
                                            }
                                        });
                                });
                            });
                        }
                    } else if self.catalog_loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t("create.loading_catalog"));
                        });
                    }
                    if let Some(error) = &self.catalog_error {
                        ui.colored_label(Color32::DARK_RED, error);
                    }
                    ui.separator();
                    ui.heading(t("create.memory_heading"));
                    ui.checkbox(
                        &mut self.create_use_launcher_memory,
                        t("create.use_launcher_memory"),
                    );
                    if !self.create_use_launcher_memory {
                        ui.horizontal(|ui| {
                            ui.label(t("settings.pack_memory"));
                            with_visible_slider(ui, |ui| {
                                ui.add(
                                    egui::Slider::new(&mut self.create_memory_mb, 512..=16247)
                                        .step_by(256.0)
                                        .show_value(false),
                                );
                            });
                            with_white_input(ui, |ui| {
                                ui.add(
                                    egui::DragValue::new(&mut self.create_memory_mb)
                                        .range(512..=16247)
                                        .suffix(t("common.mb_suffix")),
                                );
                            });
                        });
                    }
                    if let Some(progress) = &self.install_progress {
                        ui.separator();
                        ui.label(format!(
                            "{} · {}/{}",
                            progress.stage, progress.completed, progress.total
                        ));
                        ui.add(
                            egui::ProgressBar::new(progress.fraction.clamp(0.0, 1.0))
                                .show_percentage(),
                        );
                        ui.label(RichText::new(&progress.detail).size(11.0).color(MUTED));
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !self.install_busy,
                                egui::Button::new(
                                    RichText::new(t("create.create_button"))
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(PINK),
                            )
                            .clicked()
                        {
                            create = true;
                        }
                        if ui
                            .add_enabled(
                                !self.install_busy,
                                egui::Button::new(
                                    RichText::new(t("common.cancel")).color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(34, 103, 126)),
                            )
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        close |= !window_open;
        if close && !self.install_busy {
            self.create_open = false;
        }
        if create {
            self.start_install(ctx);
        }
    }
}

impl eframe::App for LauncherApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.poll_events(&ctx);
        egui::Frame::new()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(24, 10))
            .show(root, |ui| {
                ui.set_min_size(ui.available_size());
                ui.vertical(|ui| {
                    self.draw_header(ui, &ctx);
                    ui.add_space(10.0);
                    if let Some((message, error)) = &self.status {
                        ui.colored_label(if *error { RED } else { GREEN }, message);
                        ui.add_space(5.0);
                    }
                    self.draw_console(ui);
                });
            });
        self.draw_settings(&ctx);
        self.draw_create(&ctx);
        self.draw_repair_confirmation(&ctx);
        self.draw_delete_confirmation(&ctx);
        if self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.catalog_loading
            || self.loader_versions_loading
            || self.install_busy
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}

fn spawn_or_offer_repair(settings: LauncherSettings, sender: Sender<AppEvent>, ctx: egui::Context) {
    thread::spawn(move || match launcher::spawn_game_timed(&settings) {
        Ok((child, timing)) => wait_for_game(child, settings, timing, sender, ctx),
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
            let _ = ctx.request_repaint();
        }
    });
}

fn spawn_game_process(settings: LauncherSettings, sender: Sender<AppEvent>, ctx: egui::Context) {
    thread::spawn(move || match launcher::spawn_game_timed(&settings) {
        Ok((child, timing)) => wait_for_game(child, settings, timing, sender, ctx),
        Err(error) => {
            let _ = sender.send(AppEvent::GameFailed(error));
            let _ = ctx.request_repaint();
        }
    });
}

fn wait_for_game(
    mut child: Child,
    settings: LauncherSettings,
    timing: launcher::LaunchTimings,
    sender: Sender<AppEvent>,
    ctx: egui::Context,
) {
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
    let exit_code = match child.wait() {
        Ok(status) => status.code().unwrap_or(1) as u8,
        Err(error) => {
            let _ = sender.send(AppEvent::GameFailed(tf!(
                "launch.error.wait_game",
                error = error
            )));
            let _ = ctx.request_repaint();
            return;
        }
    };
    if let Some(reader) = stdout {
        let _ = reader.join();
    }
    if let Some(reader) = stderr {
        let _ = reader.join();
    }
    let _ = sender.send(AppEvent::GameExited(exit_code));
    let _ = ctx.request_repaint();
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if value >= KIB * KIB * KIB {
        format!("{:.2} GiB", value / (KIB * KIB * KIB))
    } else if value >= KIB * KIB {
        format!("{:.1} MiB", value / (KIB * KIB))
    } else if value >= KIB {
        format!("{:.0} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    stream: R,
    sender: Sender<AppEvent>,
    is_error: bool,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&bytes)
                        .trim_end_matches(['\r', '\n'])
                        .to_owned();
                    if !line.is_empty() {
                        let _ = sender.send(AppEvent::Log(line, is_error));
                    }
                }
            }
        }
    })
}

fn load_tinted_icon(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let rgba = image::load_from_memory(bytes)
        .expect("embedded launcher icon must be a valid PNG")
        .to_rgba8();
    let [width, height] = [rgba.width() as usize, rgba.height() as usize];
    let white_with_alpha: Vec<u8> = rgba
        .pixels()
        .flat_map(|pixel| [255, 255, 255, pixel[3]])
        .collect();
    let color_image = egui::ColorImage::from_rgba_unmultiplied([width, height], &white_with_alpha);
    ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR)
}

fn draw_icon_action(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    label: &str,
    fill: Color32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(70.0, 57.0), egui::Sense::click());
    let painter = ui.painter();
    let background = if response.hovered() {
        Color32::from_rgb(43, 91, 112)
    } else {
        fill
    };
    painter.rect_filled(rect, egui::CornerRadius::same(8), background);
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 17.0),
        Vec2::splat(23.0),
    );
    painter.image(
        texture.id(),
        icon_rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 9.0),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.5),
        TEXT,
    );
    response.clicked()
}

fn draw_create_button(ui: &mut egui::Ui) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(150.0, 36.0), egui::Sense::click());
    let fill = if response.hovered() { PINK_LIGHT } else { PINK };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(7), fill);
    let center = egui::pos2(rect.left() + 20.0, rect.center().y);
    ui.painter().line_segment(
        [center - Vec2::new(5.5, 0.0), center + Vec2::new(5.5, 0.0)],
        Stroke::new(2.0, TEXT),
    );
    ui.painter().line_segment(
        [center - Vec2::new(0.0, 5.5), center + Vec2::new(0.0, 5.5)],
        Stroke::new(2.0, TEXT),
    );
    ui.painter().text(
        egui::pos2(rect.center().x + 8.0, rect.center().y),
        Align2::CENTER_CENTER,
        t("main.create"),
        egui::FontId::proportional(14.0),
        TEXT,
    );
    response.clicked()
}

fn draw_pack_combo(
    ui: &mut egui::Ui,
    selected: &mut String,
    packs: &[ModpackInfo],
) -> Option<String> {
    let label = if selected.is_empty() {
        t("main.no_packs").to_owned()
    } else {
        selected.clone()
    };
    let mut remove_requested = None;
    egui::ComboBox::from_id_salt("pack-list")
        .selected_text(RichText::new(label).color(PACK_LIST_TEXT))
        .width(180.0)
        .show_ui(ui, |ui| {
            let visuals = ui.visuals_mut();
            visuals.override_text_color = Some(PACK_LIST_TEXT);
            visuals.window_fill = PANEL;
            visuals.panel_fill = PANEL;
            visuals.widgets.inactive.bg_fill = PANEL;
            visuals.widgets.inactive.fg_stroke.color = PACK_LIST_TEXT;
            visuals.widgets.hovered.bg_fill = PANEL_LIGHT;
            visuals.widgets.hovered.fg_stroke.color = PACK_LIST_TEXT;
            for pack in packs {
                ui.horizontal(|ui| {
                    let row_width = ui.available_width().min(180.0);
                    let label_width = (row_width - 22.0).max(64.0);
                    let row = ui.add_sized(
                        [label_width, 22.0],
                        egui::Button::selectable(
                            *selected == pack.id,
                            RichText::new(&pack.id).color(PACK_LIST_TEXT),
                        )
                        .truncate(),
                    );
                    if row.clicked() {
                        *selected = pack.id.clone();
                    }
                    let (cross_rect, cross_response) =
                        ui.allocate_exact_size(Vec2::new(20.0, 22.0), egui::Sense::click());
                    let cross_response =
                        cross_response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if row.hovered() || cross_response.hovered() {
                        let painter = ui.painter();
                        if cross_response.hovered() {
                            painter.rect_filled(
                                cross_rect.shrink(2.0),
                                egui::CornerRadius::same(3),
                                Color32::from_rgb(93, 42, 55),
                            );
                        }
                        let center = cross_rect.center();
                        let color = Color32::from_rgb(239, 79, 105);
                        painter.line_segment(
                            [center - Vec2::new(4.5, 4.5), center + Vec2::new(4.5, 4.5)],
                            Stroke::new(2.5, color),
                        );
                        painter.line_segment(
                            [center + Vec2::new(4.5, -4.5), center + Vec2::new(-4.5, 4.5)],
                            Stroke::new(2.5, color),
                        );
                    }
                    if cross_response.clicked() {
                        remove_requested = Some(pack.id.clone());
                    }
                });
            }
        });
    remove_requested
}

fn selected_games(catalog: &Catalog, loader_index: usize) -> Vec<GameVersion> {
    let Some(loader) = catalog.loader_types.get(loader_index) else {
        return Vec::new();
    };
    catalog
        .game_versions
        .get(&loader.id)
        .cloned()
        .unwrap_or_default()
}

fn with_vanilla_entry(mut catalog: Catalog) -> Catalog {
    if catalog.loader_types.iter().any(|loader| loader.id == 0) {
        return catalog;
    }
    let mut seen = std::collections::HashSet::new();
    let mut games = Vec::new();
    for versions in catalog.game_versions.values() {
        for version in versions {
            if seen.insert(version.name.clone()) {
                games.push(version.clone());
            }
        }
    }
    games.sort_by(|left, right| right.name.cmp(&left.name));
    catalog.loader_types.insert(
        0,
        LoaderType {
            id: 0,
            name: "Vanilla".to_owned(),
        },
    );
    catalog.game_versions.insert(0, games);
    catalog
}

fn dialog_button(ui: &mut egui::Ui, label: &str, fill: Color32) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(Color32::WHITE))
            .fill(fill)
            .min_size(Vec2::new(92.0, 34.0)),
    )
    .clicked()
}

fn with_white_input(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        add_contents(ui);
    });
}

fn with_visible_slider(ui: &mut egui::Ui, add_slider: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.widgets.inactive.bg_fill = SLIDER_RAIL;
        visuals.widgets.hovered.bg_fill = SLIDER_RAIL;
        visuals.widgets.active.bg_fill = SLIDER_RAIL;
        visuals.selection.bg_fill = Color32::from_rgb(35, 128, 154);
        add_slider(ui);
    });
}

fn set_light_controls(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(DARK_TEXT);
    visuals.panel_fill = LIGHT;
    visuals.window_fill = LIGHT;
    visuals.weak_text_color = Some(INPUT_HINT);
    visuals.widgets.inactive.bg_fill = Color32::WHITE;
    visuals.widgets.inactive.fg_stroke.color = DARK_TEXT;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(222, 234, 239);
    visuals.widgets.hovered.fg_stroke.color = DARK_TEXT;
    visuals.widgets.active.bg_fill = PINK;
    visuals.widgets.active.fg_stroke.color = Color32::WHITE;
    visuals.selection.bg_fill = PINK;
}

fn set_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = LIGHT;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke.color = TEXT;
    visuals.widgets.hovered.bg_fill = PANEL_LIGHT;
    visuals.widgets.hovered.fg_stroke.color = Color32::WHITE;
    visuals.widgets.active.bg_fill = PINK;
    visuals.selection.bg_fill = PINK;
    ctx.set_visuals(visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.visuals.window_fill = LIGHT;
    });
}
