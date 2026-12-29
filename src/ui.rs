use crate::ely::{self, ElyAccount, ElyLoginResult};
use crate::lang::{self, t, tf};
use crate::launcher::{self, LauncherSettings, ModpackInfo, PackLaunchSettings};
use crate::versions::{
    self, Catalog, CreateSpec, GameVersion, InstallProgress, LoaderType, LoaderVersion,
};
use eframe::egui::{self, Align, Align2, Color32, Layout, RichText, Stroke, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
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
    PackSettingsFinished {
        previous_id: String,
        result: Result<String, String>,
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
}

fn load_app_icon() -> egui::IconData {
    let icon_image = image::load_from_memory(include_bytes!("icons/icon.png"))
        .expect("embedded launcher icon must be a valid PNG")
        .into_rgba8();
    egui::IconData {
        width: icon_image.width(),
        height: icon_image.height(),
        rgba: icon_image.into_raw(),
    }
}

fn settings_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-settings")
}

fn create_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-create")
}

fn ely_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("prplauncher-ely")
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
    modpack: egui::TextureHandle,
    tlskincape: egui::TextureHandle,
    ely: egui::TextureHandle,
}

pub fn run(settings: LauncherSettings) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PRP Launcher · by ankvei")
            .with_icon(load_app_icon())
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

#[derive(Clone)]
struct PackSettingsDraft {
    version_id: String,
    name: String,
    tlauncher_native_profile: bool,
    version_info: versions::ModpackVersionInfo,
    loader_versions: Vec<LoaderVersion>,
    selected_loader_version: usize,
    loader_versions_loading: bool,
    loader_versions_checked: bool,
    update_loader: bool,
    loader_versions_error: Option<String>,
    launch: PackLaunchSettings,
}

struct LauncherApp {
    settings: LauncherSettings,
    icon: Arc<egui::IconData>,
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
    pack_settings_open: bool,
    pack_settings_draft: Option<PackSettingsDraft>,
    pack_settings_busy: bool,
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
    create_tl_skin_cape: bool,
    install_busy: bool,
    install_progress: Option<InstallProgress>,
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
    fn new(cc: &eframe::CreationContext<'_>, settings: LauncherSettings) -> Self {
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
        let startup_error = workspace_status
            .as_ref()
            .err()
            .cloned()
            .or_else(|| ely_load_error.clone());
        let (sender, receiver) = mpsc::channel();
        let mut app = Self {
            directory_edit: settings.minecraft_dir.display().to_string(),
            settings,
            icon: Arc::new(load_app_icon()),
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
            status: startup_error.map(|error| (error, true)),
            clipboard_notice: None,
            settings_open: false,
            settings_draft: None,
            pack_settings_open: false,
            pack_settings_draft: None,
            pack_settings_busy: false,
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
            create_tl_skin_cape: false,
            install_busy: false,
            install_progress: None,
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
        self.console.push_back(ConsoleLine {
            text: text.into(),
            is_error,
        });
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
                    self.status = Some((error, true));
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
        self.ely_window_open = true;
        self.ely_error = None;
        self.ely_message = None;
        self.ely_remove_pending = None;
        self.ensure_ely_skins(ctx);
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
                return;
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
            let _ = ctx.request_repaint();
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
                self.ely_error = Some(error);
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
                error = launcher::save_settings(&self.settings).err();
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
            let _ = ctx.request_repaint();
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
            let _ = ctx.request_repaint();
        });
    }

    fn set_child_viewports_visible(&self, ctx: &egui::Context, visible: bool) {
        if self.settings_open {
            ctx.send_viewport_cmd_to(
                settings_viewport_id(),
                egui::ViewportCommand::Visible(visible),
            );
        }
        if self.create_open {
            ctx.send_viewport_cmd_to(
                create_viewport_id(),
                egui::ViewportCommand::Visible(visible),
            );
        }
        if self.ely_window_open {
            ctx.send_viewport_cmd_to(ely_viewport_id(), egui::ViewportCommand::Visible(visible));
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
            self.status = Some((error, true));
        }
    }

    fn open_pack_settings(&mut self, version_id: String) {
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
        {
            self.status = Some((t("status.cannot_edit_pack_busy").to_owned(), true));
            return;
        }
        let version_info =
            versions::inspect_modpack_version(&self.settings.minecraft_dir, &version_id)
                .unwrap_or_default();
        let tlauncher_native_profile =
            launcher::is_external_tlauncher_profile(&self.settings.minecraft_dir, &version_id);
        self.pack_settings_draft = Some(PackSettingsDraft {
            name: version_id.clone(),
            tlauncher_native_profile,
            version_info,
            loader_versions: Vec::new(),
            selected_loader_version: 0,
            loader_versions_loading: false,
            loader_versions_checked: false,
            update_loader: false,
            loader_versions_error: None,
            launch: launcher::load_pack_launch_settings(&self.settings.minecraft_dir, &version_id),
            version_id,
        });
        self.pack_settings_open = true;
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
            let _ = ctx.request_repaint();
        });
    }

    fn save_pack_settings(&mut self, ctx: &egui::Context) {
        if self.pack_settings_busy {
            return;
        }
        if self.launch_in_progress || self.repair_busy || self.install_busy || self.pack_delete_busy
        {
            self.status = Some((t("status.cannot_edit_pack_busy").to_owned(), true));
            return;
        }
        let Some(draft) = self.pack_settings_draft.clone() else {
            return;
        };
        let previous_id = draft.version_id;
        let new_id = draft.name.trim().to_owned();
        let requested_settings = draft.launch;
        let update_loader_id = draft
            .update_loader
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
                            let _ = ctx.request_repaint();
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
            let _ = ctx.request_repaint();
        });
    }

    fn start_game(&mut self, ctx: &egui::Context) {
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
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
        let pack_skin_settings = launcher::load_pack_launch_settings(
            &self.settings.minecraft_dir,
            &self.settings.selected_modpack,
        );
        if pack_skin_settings.tl_skin_cape && self.active_ely_account().is_some() {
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
        if self.launch_in_progress
            || self.repair_busy
            || self.install_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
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
        let minecraft_dir = self.settings.minecraft_dir.clone();
        thread::spawn(move || {
            let result = versions::load_catalog()
                .map(|catalog| with_optifine_profiles(with_vanilla_entry(catalog), &minecraft_dir));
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
        if loader.id == versions::OPTIFINE_PROFILE_LOADER_ID {
            self.loader_versions = vec![LoaderVersion {
                id: 0,
                name: t("create.optifine_integrated").to_owned(),
                maturity: None,
            }];
            self.loader_versions_loading = false;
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
                loader_id: loader.id,
                game_id: game.id,
                result,
            });
        });
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        if self.install_busy
            || self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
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
        let optifine_profile = if loader_type.id == versions::OPTIFINE_PROFILE_LOADER_ID {
            let Some(profile_id) = game_version.local_profile_id.clone() else {
                self.status = Some((t("create.optifine_profile_missing").to_owned(), true));
                return;
            };
            Some(profile_id)
        } else {
            None
        };
        let pack_loader_type = if optifine_profile.is_some() {
            LoaderType {
                id: 0,
                name: "Vanilla".to_owned(),
            }
        } else {
            loader_type
        };
        let pack_loader_version = if optifine_profile.is_some() {
            LoaderVersion {
                id: 0,
                name: "Vanilla".to_owned(),
                maturity: None,
            }
        } else {
            loader_version
        };
        let spec = CreateSpec {
            name: name.clone(),
            loader_type: pack_loader_type,
            game_version,
            loader_version: pack_loader_version,
            use_launcher_memory: self.create_use_launcher_memory,
            memory_mb: self.create_memory_mb,
            tl_skin_cape: self.create_tl_skin_cape,
        };
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        self.install_busy = true;
        self.install_progress = None;
        self.push_console(tf!("console.creating_pack", name = name), false);
        thread::spawn(move || {
            let mut progress = |progress| {
                let _ = sender.send(AppEvent::InstallProgress(progress));
                let _ = ctx.request_repaint();
            };
            let created = if let Some(source_profile) = optifine_profile.as_deref() {
                versions::create_optifine_modpack(
                    &minecraft_dir,
                    source_profile,
                    &spec,
                    &mut progress,
                )
            } else {
                versions::create_modpack(&minecraft_dir, &spec, &mut progress)
            };
            let result = created.map(|()| name);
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
                        self.set_child_viewports_visible(ctx, false);
                    }
                }
                AppEvent::GameExited(code) => {
                    self.launch_in_progress = false;
                    self.launch_clock = None;
                    self.status = Some((tf!("status.game_exited", code = code), code != 0));
                    self.push_console(tf!("console.game_exited", code = code), code != 0);
                    if self.settings.hide_launcher_during_game {
                        self.set_child_viewports_visible(ctx, true);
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
                        self.set_child_viewports_visible(ctx, true);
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
                            tf!("status.repair_required", version = plan.version_id()),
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
                            self.status = Some((error.clone(), true));
                            self.push_console(error, true);
                        }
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
                            Err(error) => draft.loader_versions_error = Some(error),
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
                AppEvent::ElyAuthFinished(result) => {
                    self.ely_auth_busy = false;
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
                            ely::remove_cached_skin(&account.id);
                            self.request_skin(ctx, &account.id, &account.username);
                            self.settings.active_ely_account = Some(account.id.clone());
                            if save_error.is_none() {
                                save_error = launcher::save_settings(&self.settings).err();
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
                            ely::remove_cached_skin(&account_id);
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
                            if self.settings_open {
                                ctx.send_viewport_cmd_to(
                                    settings_viewport_id(),
                                    egui::ViewportCommand::Focus,
                                );
                            } else {
                                self.settings_draft = Some(self.settings.clone());
                                self.directory_edit =
                                    self.settings.minecraft_dir.display().to_string();
                                self.settings_open = true;
                            }
                        }
                    });
                });
            });
        ui.add_space(14.0);
        let active_ely = self.active_ely_account().cloned();
        let ely_tooltip = match &active_ely {
            Some(account) => tf!("main.ely_account_active", account = account.username),
            None => t("main.ely_account").to_owned(),
        };
        let mut nickname_commit = false;
        let mut ely_clicked = false;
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
                ui.spacing_mut().item_spacing.x = 4.0;
                let width = ui.available_width().min(205.0);
                if let Some(account) = &active_ely {
                    let mut display = account.username.clone();
                    ui.add_sized(
                        [width, 18.0],
                        egui::TextEdit::singleline(&mut display)
                            .interactive(false)
                            .text_color(MUTED),
                    )
                    .on_hover_text(t("main.nickname_ely_locked"));
                } else {
                    let response = ui.add_sized(
                        [width, 18.0],
                        egui::TextEdit::singleline(&mut self.nickname)
                            .text_color(Color32::WHITE)
                            .hint_text(
                                RichText::new(t("main.nickname_hint"))
                                    .color(Color32::from_rgb(175, 190, 198)),
                            ),
                    );
                    if response.lost_focus()
                        || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        nickname_commit = true;
                    }
                }
                if draw_ely_button(ui, &ely_tooltip, &self.icons.ely) {
                    ely_clicked = true;
                }
            });
            if nickname_commit {
                self.commit_nickname(true);
            }
            if ely_clicked {
                if self.ely_window_open {
                    ctx.send_viewport_cmd_to(ely_viewport_id(), egui::ViewportCommand::Focus);
                } else {
                    self.open_ely_window(ctx);
                }
            }
            ui.add_space(14.0);
            ui.label(
                RichText::new(t("main.pack"))
                    .size(10.0)
                    .strong()
                    .color(MUTED),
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
            let create_clicked = draw_create_button(ui);
            if create_clicked
                && !self.launch_in_progress
                && !self.repair_busy
                && !self.install_busy
                && !self.pack_delete_busy
                && !self.pack_settings_busy
            {
                if self.create_open {
                    ctx.send_viewport_cmd_to(create_viewport_id(), egui::ViewportCommand::Focus);
                } else {
                    self.create_open = true;
                    self.ensure_catalog();
                }
            }
            if ui
                .add_enabled(
                    !self.launch_in_progress
                        && !self.repair_busy
                        && !self.install_busy
                        && !self.pack_delete_busy
                        && !self.pack_settings_busy,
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

    fn draw_ely_window(&mut self, ctx: &egui::Context) {
        if !self.ely_window_open {
            return;
        }
        let accounts = self.ely_accounts.clone();
        let active_id = self.settings.active_ely_account.clone();
        let active_account_missing = active_id
            .as_deref()
            .is_some_and(|id| !accounts.iter().any(|account| account.id == id));
        let builder = egui::ViewportBuilder::default()
            .with_title(t("ely.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([660.0, 540.0])
            .with_min_inner_size([520.0, 360.0])
            .with_resizable(true)
            .with_app_id("prplauncher-ely");
        let (close_requested, actions) = ctx.show_viewport_immediate(
            ely_viewport_id(),
            builder,
            |ui, _class| {
                let close_requested = ui.input(|i| i.viewport().close_requested());
                let mut actions = ElyWindowActions::default();
                egui::Frame::new()
                    .fill(LIGHT)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        set_light_controls(ui);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(t("ely.info"))
                                        .size(11.0)
                                        .color(Color32::from_rgb(90, 110, 118)),
                                );
                                ui.add_space(2.0);
                                if let Some(message) = &self.ely_message {
                                    ui.colored_label(Color32::from_rgb(24, 118, 68), message);
                                }
                                if let Some(error) = &self.ely_error {
                                    ui.colored_label(Color32::DARK_RED, error);
                                }
                                ui.add_space(4.0);
                                if accounts.is_empty() {
                                    ui.label(t("ely.no_accounts"));
                                    if active_account_missing
                                        && dialog_button(
                                            ui,
                                            t("ely.play_without"),
                                            Color32::from_rgb(34, 103, 126),
                                        )
                                    {
                                        actions.play_without = true;
                                    }
                                } else {
                                    for account in &accounts {
                                        let is_active =
                                            active_id.as_deref() == Some(account.id.as_str());
                                        let removing = self.ely_remove_pending.as_deref()
                                            == Some(account.id.as_str());
                                        egui::Frame::new()
                                            .fill(Color32::from_rgb(222, 234, 239))
                                            .stroke(Stroke::new(
                                                1.0,
                                                if is_active {
                                                    Color32::from_rgb(46, 140, 80)
                                                } else {
                                                    Color32::from_rgb(198, 213, 220)
                                                },
                                            ))
                                            .corner_radius(egui::CornerRadius::same(8))
                                            .inner_margin(egui::Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    let texture = self
                                                        .skin_textures
                                                        .get(&account.id)
                                                        .unwrap_or(&self.fallback_skin);
                                                    ui.add(
                                                        egui::Image::new((
                                                            texture.id(),
                                                            Vec2::new(32.0, 64.0),
                                                        ))
                                                        .fit_to_exact_size(Vec2::new(32.0, 64.0)),
                                                    );
                                                    ui.add_space(4.0);
                                                    ui.vertical(|ui| {
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(&account.username)
                                                                    .size(16.0)
                                                                    .strong()
                                                                    .color(DARK_TEXT),
                                                            );
                                                            if is_active {
                                                                ui.label(
                                                                    RichText::new(
                                                                        t("ely.active_badge"),
                                                                    )
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        24, 118, 68,
                                                                    )),
                                                                );
                                                            }
                                                        });
                                                        if !account.login.trim().is_empty() {
                                                            ui.label(
                                                                RichText::new(tf!(
                                                                    "ely.login_label",
                                                                    login = account.login
                                                                ))
                                                                .size(11.0)
                                                                .color(Color32::from_rgb(
                                                                    90, 110, 118,
                                                                )),
                                                            );
                                                        }
                                                        if self.skin_loading.contains(&account.id) {
                                                            ui.horizontal(|ui| {
                                                                ui.spinner();
                                                                ui.label(
                                                                    RichText::new(
                                                                        t("ely.skin_loading"),
                                                                    )
                                                                    .size(11.0)
                                                                    .color(DARK_TEXT),
                                                                );
                                                            });
                                                        } else if let Some(error) =
                                                            self.skin_errors.get(&account.id)
                                                        {
                                                            ui.label(
                                                                RichText::new(tf!(
                                                                    "ely.skin_error",
                                                                    error = error
                                                                ))
                                                                .size(11.0)
                                                                .color(Color32::DARK_RED),
                                                            );
                                                        }
                                                        ui.add_space(2.0);
                                                        if removing {
                                                            ui.horizontal_wrapped(|ui| {
                                                                ui.label(
                                                                    RichText::new(
                                                                        t("ely.remove_confirm"),
                                                                    )
                                                                    .strong()
                                                                    .color(DARK_TEXT),
                                                                );
                                                                if dialog_button(
                                                                    ui,
                                                                    t("ely.remove"),
                                                                    Color32::from_rgb(177, 52, 70),
                                                                ) {
                                                                    actions.remove_id =
                                                                        Some(account.id.clone());
                                                                }
                                                                if dialog_button(
                                                                    ui,
                                                                    t("common.cancel"),
                                                                    Color32::from_rgb(34, 103, 126),
                                                                ) {
                                                                    actions.cancel_remove = true;
                                                                }
                                                            });
                                                        } else {
                                                            ui.horizontal_wrapped(|ui| {
                                                                if is_active {
                                                                    if dialog_button(
                                                                        ui,
                                                                        t("ely.play_without"),
                                                                        Color32::from_rgb(
                                                                            34, 103, 126,
                                                                        ),
                                                                    ) {
                                                                        actions.play_without = true;
                                                                    }
                                                                } else if dialog_button(
                                                                    ui,
                                                                    t("ely.select"),
                                                                    Color32::from_rgb(34, 103, 126),
                                                                ) {
                                                                    actions.select_id =
                                                                        Some(account.id.clone());
                                                                }
                                                                let refreshing = self
                                                                    .ely_refresh_busy
                                                                    .as_deref()
                                                                    == Some(account.id.as_str());
                                                                if ui
                                                                    .add_enabled(
                                                                        self.ely_refresh_busy
                                                                            .is_none(),
                                                                        egui::Button::new(
                                                                            RichText::new(
                                                                                if refreshing {
                                                                                    t("ely.refreshing")
                                                                                } else {
                                                                                    t("ely.refresh")
                                                                                },
                                                                            )
                                                                            .strong()
                                                                            .color(Color32::WHITE),
                                                                        )
                                                                        .fill(PINK)
                                                                        .min_size(Vec2::new(
                                                                            92.0, 34.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    actions.refresh_id =
                                                                        Some(account.id.clone());
                                                                }
                                                                if dialog_button(
                                                                    ui,
                                                                    t("ely.change_skin"),
                                                                    Color32::from_rgb(34, 103, 126),
                                                                ) {
                                                                    actions.open_skin_page = true;
                                                                }
                                                                if dialog_button(
                                                                    ui,
                                                                    t("ely.remove"),
                                                                    Color32::from_rgb(150, 60, 72),
                                                                ) {
                                                                    actions.confirm_remove_id =
                                                                        Some(account.id.clone());
                                                                }
                                                            });
                                                        }
                                                    });
                                                });
                                            });
                                    }
                                }
                                ui.add_space(6.0);
                                ui.separator();
                                if !self.ely_add_open {
                                    ui.horizontal(|ui| {
                                        let label = if accounts.is_empty() {
                                            t("ely.add_account")
                                        } else {
                                            t("ely.add_another")
                                        };
                                        if dialog_button(ui, label, PINK) {
                                            actions.start_add = true;
                                        }
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.heading(if accounts.is_empty() {
                                            t("ely.add_heading")
                                        } else {
                                            t("ely.add_another_heading")
                                        });
                                        if self.ely_auth_busy {
                                            ui.spinner();
                                        }
                                    });
                                    ui.label(
                                        RichText::new(t("ely.add_hint"))
                                            .size(11.0)
                                            .color(Color32::from_rgb(90, 110, 118)),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label(t("ely.login"));
                                        ui.add_sized(
                                            [ui.available_width().min(320.0), 28.0],
                                            egui::TextEdit::singleline(&mut self.ely_login)
                                                .text_color(Color32::WHITE)
                                                .hint_text(t("ely.login_hint")),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(t("ely.password"));
                                        let response = ui.add_sized(
                                            [ui.available_width().min(320.0), 28.0],
                                            egui::TextEdit::singleline(&mut self.ely_password)
                                                .password(true)
                                                .text_color(Color32::WHITE)
                                                .hint_text(t("ely.password_hint")),
                                        );
                                        if !self.ely_awaiting_totp
                                            && response.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        {
                                            actions.submit_login = true;
                                        }
                                    });
                                    if self.ely_awaiting_totp {
                                        ui.label(
                                            RichText::new(t("ely.totp_required"))
                                                .size(11.0)
                                                .strong()
                                                .color(DARK_TEXT),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(t("ely.totp"));
                                            let response = ui.add_sized(
                                                [ui.available_width().min(220.0), 28.0],
                                                egui::TextEdit::singleline(&mut self.ely_totp)
                                                    .text_color(Color32::WHITE)
                                                    .hint_text(t("ely.totp_hint")),
                                            );
                                            if self.ely_totp_needs_focus {
                                                response.request_focus();
                                                self.ely_totp_needs_focus = false;
                                            }
                                            if response.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                            {
                                                actions.submit_login = true;
                                            }
                                        });
                                    }
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        let submit_label = if self.ely_awaiting_totp {
                                            t("ely.submit_totp")
                                        } else {
                                            t("ely.sign_in")
                                        };
                                        if ui
                                            .add_enabled(
                                                !self.ely_auth_busy,
                                                egui::Button::new(
                                                    RichText::new(submit_label)
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(PINK)
                                                .min_size(Vec2::new(120.0, 34.0)),
                                            )
                                            .clicked()
                                        {
                                            actions.submit_login = true;
                                        }
                                        if ui
                                            .add_enabled(
                                                !self.ely_auth_busy,
                                                egui::Button::new(
                                                    RichText::new(t("common.cancel"))
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(Color32::from_rgb(34, 103, 126))
                                                .min_size(Vec2::new(92.0, 34.0)),
                                            )
                                            .clicked()
                                        {
                                            actions.cancel_add = true;
                                        }
                                        if self.ely_auth_busy {
                                            ui.label(t("ely.signing_in"));
                                        }
                                    });
                                }
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if dialog_button(
                                        ui,
                                        t("ely.close"),
                                        Color32::from_rgb(34, 103, 126),
                                    ) {
                                        actions.close_window = true;
                                    }
                                });
                            });
                    });
                (close_requested, actions)
            },
        );

        if close_requested || actions.close_window {
            self.ely_window_open = false;
            self.ely_remove_pending = None;
            if !self.ely_auth_busy {
                self.reset_ely_add_form();
            }
        }
        if let Some(id) = actions.confirm_remove_id {
            self.ely_remove_pending = Some(id);
        }
        if actions.cancel_remove {
            self.ely_remove_pending = None;
        }
        if let Some(id) = actions.remove_id {
            if let Some(account) = accounts.iter().find(|account| account.id == id).cloned() {
                self.remove_ely_account(&account);
            }
        }
        if let Some(id) = actions.select_id {
            if let Some(account) = accounts.iter().find(|account| account.id == id).cloned() {
                self.select_ely_account(&account);
            }
        }
        if let Some(id) = actions.refresh_id {
            if let Some(account) = accounts.iter().find(|account| account.id == id).cloned() {
                self.start_ely_refresh(ctx, &account);
            }
        }
        if actions.open_skin_page {
            if let Err(error) = ely::open_url(ely::SKIN_PAGE_URL) {
                self.ely_message = None;
                self.ely_error = Some(error);
            }
        }
        if actions.play_without {
            self.set_active_ely_account(None, Some(t("ely.playing_offline_message").to_owned()));
            self.push_console(t("console.ely_offline").to_owned(), false);
        }
        if actions.start_add {
            self.reset_ely_add_form();
            self.ely_add_open = true;
            self.ely_error = None;
            self.ely_message = None;
        }
        if actions.cancel_add {
            self.reset_ely_add_form();
        }
        if actions.submit_login {
            self.submit_ely_login(ctx);
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(t("settings.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([620.0, 600.0])
            .with_min_inner_size([460.0, 360.0])
            .with_resizable(true)
            .with_app_id("prplauncher-settings");
        let (close, save, browse_directory, browse_java) =
            ctx.show_viewport_immediate(settings_viewport_id(), builder, |ui, _class| {
                let mut close = ui.input(|i| i.viewport().close_requested());
                let mut save = false;
                let mut browse_directory = false;
                let mut browse_java = false;
                egui::Frame::new()
                    .fill(LIGHT)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        set_light_controls(ui);
                        let Some(draft) = self.settings_draft.as_mut() else {
                            return;
                        };
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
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
                                    if dialog_button(
                                        ui,
                                        t("common.browse"),
                                        Color32::from_rgb(34, 103, 126),
                                    ) {
                                        browse_directory = true;
                                    }
                                });
                                ui.separator();
                                ui.heading(t("settings.section.window_language"));
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(t("settings.resolution"));
                                    with_white_input(ui, |ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut draft.width)
                                                .range(320..=7680),
                                        );
                                    });
                                    ui.label("×");
                                    with_white_input(ui, |ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut draft.height)
                                                .range(240..=4320),
                                        );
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
                                if let Some((message, error)) = &self.status {
                                    ui.colored_label(
                                        if *error { Color32::DARK_RED } else { GREEN },
                                        message,
                                    );
                                }
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if dialog_button(ui, t("common.save"), PINK) {
                                        save = true;
                                    }
                                    if dialog_button(
                                        ui,
                                        t("common.cancel"),
                                        Color32::from_rgb(34, 103, 126),
                                    ) {
                                        close = true;
                                    }
                                });
                            });
                    });
                (close, save, browse_directory, browse_java)
            });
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
            let mut updated = draft.clone();
            updated.active_ely_account = self.settings.active_ely_account.clone();
            if !updated.minecraft_dir.is_dir() {
                self.status = Some((t("status.game_folder_not_found").to_owned(), true));
            } else if updated.width < 320 || updated.height < 240 {
                self.status = Some((t("status.invalid_resolution").to_owned(), true));
            } else if updated
                .java_path
                .as_ref()
                .is_some_and(|path| !path.is_file())
            {
                self.status = Some((t("status.java_not_found").to_owned(), true));
            } else if let Err(error) = launcher::save_settings(&updated) {
                self.status = Some((error, true));
            } else {
                self.settings = updated;
                lang::set_language(&self.settings.launcher_language);
                self.refresh_packs();
                self.settings_draft = None;
                self.settings_open = false;
                self.status = Some((t("status.settings_saved").to_owned(), false));
                self.push_console(t("console.settings_saved"), false);
            }
        }
    }

    fn draw_pack_settings(&mut self, ctx: &egui::Context) {
        if !self.pack_settings_open {
            return;
        }
        let pack_name = self
            .pack_settings_draft
            .as_ref()
            .map(|draft| draft.version_id.as_str())
            .unwrap_or_default()
            .to_owned();
        let ely_active = self.active_ely_account().is_some();
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-pack-settings-modal"))
            .frame(
                egui::Frame::new()
                    .fill(LIGHT)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(47, 76, 91)))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.set_max_width(500.0);
                ui.set_max_height(390.0);
                set_light_controls(ui);
                let mut save = false;
                let mut cancel = false;
                let mut delete = false;
                let mut check_loader_versions = false;
                let Some(draft) = self.pack_settings_draft.as_mut() else {
                    return (save, cancel, delete, check_loader_versions);
                };
                egui::ScrollArea::vertical()
                    .max_height(350.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading(tf!("pack.settings.title", pack = pack_name));
                        ui.separator();
                        ui.heading(t("pack.settings.version_info"));
                        ui.label(tf!(
                            "pack.settings.game_version",
                            version = if draft.version_info.game_version.is_empty() {
                                t("common.unknown")
                            } else {
                                &draft.version_info.game_version
                            }
                        ));
                        ui.label(tf!(
                            "pack.settings.loader",
                            loader = if draft.version_info.loader.is_empty() {
                                t("common.unknown")
                            } else {
                                &draft.version_info.loader
                            }
                        ));
                        ui.label(tf!(
                            "pack.settings.loader_version",
                            version = if draft.version_info.loader_version.is_empty() {
                                t("common.unknown")
                            } else {
                                &draft.version_info.loader_version
                            }
                        ));
                        if draft.tlauncher_native_profile {
                            ui.label(
                                RichText::new(t("pack.settings.tlauncher_native_profile_info"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        } else if draft.version_info.loader.eq_ignore_ascii_case("vanilla") {
                            ui.label(
                                RichText::new(t("pack.settings.vanilla_loader_no_updates"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        } else if !draft.loader_versions_checked {
                            if draft.loader_versions_loading {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(t("create.loading_loader_versions"));
                                });
                            } else if dialog_button(
                                ui,
                                t("pack.settings.check_loader_updates"),
                                Color32::from_rgb(34, 103, 126),
                            ) {
                                check_loader_versions = true;
                            }
                        } else if let Some(error) = &draft.loader_versions_error {
                            ui.colored_label(Color32::DARK_RED, error);
                            if dialog_button(
                                ui,
                                t("pack.settings.check_loader_updates"),
                                Color32::from_rgb(34, 103, 126),
                            ) {
                                check_loader_versions = true;
                            }
                        } else if draft.loader_versions.is_empty() {
                            ui.label(t("pack.settings.no_loader_versions"));
                        } else {
                            ui.label(t("pack.settings.available_loader_version"));
                            let selected_text = draft
                                .loader_versions
                                .get(draft.selected_loader_version)
                                .map(|version| version.name.as_str())
                                .unwrap_or_else(|| t("common.unknown"));
                            egui::ComboBox::from_id_salt("pack-loader-version")
                                .selected_text(selected_text)
                                .show_ui(ui, |ui| {
                                    for (index, version) in draft.loader_versions.iter().enumerate()
                                    {
                                        ui.selectable_value(
                                            &mut draft.selected_loader_version,
                                            index,
                                            &version.name,
                                        );
                                    }
                                });
                            let selected_is_different = draft
                                .loader_versions
                                .get(draft.selected_loader_version)
                                .is_some_and(|version| {
                                    version.name != draft.version_info.loader_version
                                });
                            if !selected_is_different {
                                draft.update_loader = false;
                                ui.label(t("pack.settings.current_loader_selected"));
                            }
                            ui.add_enabled(
                                selected_is_different,
                                egui::Checkbox::new(
                                    &mut draft.update_loader,
                                    t("pack.settings.update_loader_on_save"),
                                ),
                            );
                            if draft.update_loader && selected_is_different {
                                ui.colored_label(
                                    Color32::from_rgb(156, 100, 34),
                                    t("pack.settings.update_loader_warning"),
                                );
                            }
                        }
                        ui.separator();
                        ui.heading(t("pack.settings.name"));
                        ui.add_sized(
                            [ui.available_width(), 32.0],
                            egui::TextEdit::singleline(&mut draft.name).text_color(Color32::WHITE),
                        );
                        ui.separator();
                        ui.heading(t("settings.launcher_memory"));
                        ui.checkbox(
                            &mut draft.launch.use_launcher_memory,
                            t("settings.use_launcher_memory"),
                        );
                        if !draft.launch.use_launcher_memory {
                            ui.horizontal(|ui| {
                                ui.label(t("settings.pack_memory"));
                                with_visible_slider(ui, |ui| {
                                    ui.add(
                                        egui::Slider::new(&mut draft.launch.memory_mb, 512..=16247)
                                            .step_by(256.0)
                                            .show_value(false),
                                    );
                                });
                                with_white_input(ui, |ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut draft.launch.memory_mb)
                                            .range(512..=16247)
                                            .suffix(t("common.mb_suffix")),
                                    );
                                });
                            });
                        }
                        ui.separator();
                        ui.checkbox(
                            &mut draft.launch.tl_skin_cape,
                            t("pack.settings.enable_tl_skin_cape"),
                        );
                        ui.label(
                            RichText::new(if draft.tlauncher_native_profile {
                                t("pack.settings.tlauncher_native_skin_shared")
                            } else {
                                t("pack.settings.skin_help")
                            })
                            .size(11.0)
                            .color(MUTED),
                        );
                        if draft.launch.tl_skin_cape && ely_active {
                            ui.colored_label(
                                Color32::from_rgb(156, 100, 34),
                                t("skin.warning.ely_overlap"),
                            );
                        }
                        if self.pack_settings_busy {
                            ui.add_space(6.0);
                            if let Some(progress) = &self.install_progress {
                                ui.label(format!(
                                    "{} · {}/{} · {}",
                                    progress.stage,
                                    progress.completed,
                                    progress.total,
                                    progress.detail
                                ));
                                ui.add(
                                    egui::ProgressBar::new(progress.fraction.clamp(0.0, 1.0))
                                        .show_percentage(),
                                );
                            } else {
                                ui.label(t("status.saving_pack_settings"));
                            }
                        }
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            if dialog_button(ui, t("common.save"), PINK) {
                                save = true;
                            }
                            if dialog_button(
                                ui,
                                t("common.cancel"),
                                Color32::from_rgb(30, 123, 148),
                            ) {
                                cancel = true;
                            }
                            if dialog_button(
                                ui,
                                t("pack.settings.delete"),
                                Color32::from_rgb(156, 48, 65),
                            ) {
                                delete = true;
                            }
                        });
                    });
                (save, cancel, delete, check_loader_versions)
            });
        let close = modal.should_close();
        let (save, cancel, delete, check_loader_versions) = modal.inner;
        if delete && !self.pack_settings_busy {
            if let Some(draft) = self.pack_settings_draft.as_ref() {
                self.delete_pack_pending = Some(draft.version_id.clone());
            }
            self.pack_settings_open = false;
            self.pack_settings_draft = None;
        } else if (close || cancel) && !self.pack_settings_busy {
            self.pack_settings_open = false;
            self.pack_settings_draft = None;
        }
        if check_loader_versions {
            self.check_pack_loader_versions(ctx);
        }
        if save {
            self.save_pack_settings(ctx);
        }
    }

    fn draw_create(&mut self, ctx: &egui::Context) {
        if !self.create_open {
            return;
        }
        self.request_loader_versions();
        let builder = egui::ViewportBuilder::default()
            .with_title(t("create.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([650.0, 590.0])
            .with_min_inner_size([500.0, 400.0])
            .with_resizable(true)
            .with_app_id("prplauncher-create");
        let (close_requested, create, close) =
            ctx.show_viewport_immediate(create_viewport_id(), builder, |ui, _class| {
                let close_requested = ui.input(|i| i.viewport().close_requested());
                let mut close = false;
                let mut create = false;
                egui::Frame::new()
                    .fill(LIGHT)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        set_light_controls(ui);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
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
                                                    for (index, loader) in
                                                        loaders.iter().enumerate()
                                                    {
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
                                            .map(game_selection_label)
                                            .unwrap_or_else(|| t("create.no_versions").to_owned());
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
                                                                game_selection_label(game),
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
                                    if catalog.loader_types.get(self.selected_loader).is_some_and(
                                        |loader| loader.id == versions::OPTIFINE_PROFILE_LOADER_ID,
                                    ) {
                                        ui.label(
                                            RichText::new(t("create.optifine_profile_help"))
                                                .size(11.0)
                                                .color(MUTED),
                                        );
                                    }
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
                                                egui::ComboBox::from_id_salt(
                                                    "create-loader-version",
                                                )
                                                .selected_text(selected)
                                                .width(250.0)
                                                .show_ui(ui, |ui| {
                                                    set_light_controls(ui);
                                                    for (index, version) in
                                                        self.loader_versions.iter().enumerate()
                                                    {
                                                        let label = if version
                                                            .maturity
                                                            .as_deref()
                                                            .is_some_and(|value| {
                                                                value.contains("recomme")
                                                            }) {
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
                                                egui::Slider::new(
                                                    &mut self.create_memory_mb,
                                                    512..=16247,
                                                )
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
                                ui.separator();
                                ui.checkbox(
                                    &mut self.create_tl_skin_cape,
                                    t("pack.settings.enable_tl_skin_cape"),
                                );
                                if self.create_tl_skin_cape && self.active_ely_account().is_some() {
                                    ui.colored_label(
                                        Color32::from_rgb(156, 100, 34),
                                        t("skin.warning.ely_overlap"),
                                    );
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
                                    ui.label(
                                        RichText::new(&progress.detail).size(11.0).color(MUTED),
                                    );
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
                                                RichText::new(t("common.cancel"))
                                                    .color(Color32::WHITE),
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
                (close_requested, create, close)
            });
        let close = close || close_requested;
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
        self.draw_pack_settings(&ctx);
        self.draw_create(&ctx);
        self.draw_repair_confirmation(&ctx);
        self.draw_delete_confirmation(&ctx);
        self.draw_ely_window(&ctx);
        if self.launch_in_progress
            || self.repair_busy
            || self.pack_delete_busy
            || self.pack_settings_busy
            || self.catalog_loading
            || self.loader_versions_loading
            || self.install_busy
            || self.ely_auth_busy
            || self.ely_refresh_busy.is_some()
            || !self.skin_loading.is_empty()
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

fn spawn_or_offer_repair(settings: LauncherSettings, sender: Sender<AppEvent>, ctx: egui::Context) {
    thread::spawn(move || {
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
                let _ = ctx.request_repaint();
                return;
            }
        }
        match launcher::spawn_game_timed(&settings) {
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

fn load_icon(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let rgba = image::load_from_memory(bytes)
        .expect("embedded launcher icon must be a valid PNG")
        .to_rgba8();
    let [width, height] = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied([width, height], rgba.as_raw());
    ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR)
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

fn draw_ely_button(ui: &mut egui::Ui, tooltip: &str, icon: &egui::TextureHandle) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(22.0, 18.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let painter = ui.painter();
    let icon_rect = egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0));
    painter.image(
        icon.id(),
        icon_rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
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
    minecraft_dir: &std::path::Path,
    selected: &mut String,
    packs: &[ModpackInfo],
    settings_icon: &egui::TextureHandle,
    tlskincape_icon: &egui::TextureHandle,
) -> Option<String> {
    let button_size = Vec2::new(190.0, 36.0);
    let (button_rect, _) = ui.allocate_exact_size(button_size, egui::Sense::hover());
    let gear_width = 28.0;
    let tl_icon_width = 22.0;
    let selected_exists = packs.iter().any(|pack| pack.id == *selected);
    let selected_has_skin =
        selected_exists && versions::has_tl_skin_cape_support(minecraft_dir, selected);
    let controls_width = gear_width
        + if selected_has_skin {
            tl_icon_width
        } else {
            0.0
        };
    let toggle_rect = egui::Rect::from_min_max(
        button_rect.min,
        egui::pos2(button_rect.right() - controls_width, button_rect.bottom()),
    );
    let gear_rect = egui::Rect::from_min_max(
        egui::pos2(button_rect.right() - gear_width, button_rect.top()),
        button_rect.max,
    );
    let gear_response = ui
        .interact(
            gear_rect,
            ui.make_persistent_id("pack-list-current-settings"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let toggle_response = ui.interact(
        toggle_rect,
        ui.make_persistent_id("pack-list-toggle"),
        egui::Sense::click(),
    );
    let button_fill = if selected_exists {
        if toggle_response.hovered() || gear_response.hovered() {
            PINK_LIGHT
        } else {
            PINK
        }
    } else if toggle_response.hovered() || gear_response.hovered() {
        PANEL_LIGHT
    } else {
        PANEL
    };
    let painter = ui.painter();
    painter.rect_filled(button_rect, egui::CornerRadius::same(7), button_fill);
    let button_label = if selected_exists {
        selected.as_str()
    } else {
        t("main.no_packs")
    };
    let button_text_rect = egui::Rect::from_min_max(
        egui::pos2(button_rect.left() + 10.0, button_rect.top()),
        egui::pos2(
            button_rect.right() - controls_width - 18.0,
            button_rect.bottom(),
        ),
    );
    painter.with_clip_rect(button_text_rect).text(
        egui::pos2(button_rect.left() + 10.0, button_rect.center().y),
        Align2::LEFT_CENTER,
        button_label,
        egui::FontId::proportional(12.5),
        if selected_exists {
            Color32::WHITE
        } else {
            PACK_LIST_TEXT
        },
    );
    let arrow_x = button_rect.right() - controls_width - 10.0;
    let arrow_y = button_rect.center().y + 1.0;
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(arrow_x - 4.0, arrow_y - 2.0),
            egui::pos2(arrow_x + 4.0, arrow_y - 2.0),
            egui::pos2(arrow_x, arrow_y + 3.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
    painter.image(
        settings_icon.id(),
        egui::Rect::from_center_size(gear_rect.center(), Vec2::splat(16.0)),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    if selected_has_skin {
        let badge_rect = egui::Rect::from_center_size(
            egui::pos2(
                gear_rect.left() - tl_icon_width * 0.5,
                button_rect.center().y,
            ),
            Vec2::splat(16.0),
        );
        painter.image(
            tlskincape_icon.id(),
            badge_rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    let popup_id = ui.make_persistent_id("pack-list-popup");
    let mut settings_requested = if gear_response.clicked() && selected_exists {
        Some(selected.clone())
    } else {
        None
    };
    egui::Popup::menu(&toggle_response)
        .id(popup_id)
        .width(button_rect.width())
        .frame(
            egui::Frame::new()
                .fill(Color32::BLACK)
                .stroke(Stroke::NONE)
                .corner_radius(egui::CornerRadius::ZERO)
                .shadow(egui::Shadow::NONE)
                .inner_margin(egui::Margin::same(0)),
        )
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|popup_ui| {
            popup_ui.visuals_mut().window_fill = Color32::BLACK;
            popup_ui.visuals_mut().panel_fill = Color32::BLACK;
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
                )
                .auto_shrink([false, false])
                .show(popup_ui, |popup_ui| {
                    popup_ui.spacing_mut().item_spacing.y = 1.0;
                    for pack in packs {
                        let has_skin = versions::has_tl_skin_cape_support(minecraft_dir, &pack.id);
                        let width = popup_ui.available_width().max(button_rect.width());
                        let (row_rect, _) = popup_ui
                            .allocate_exact_size(Vec2::new(width, 28.0), egui::Sense::hover());
                        let row_gear_width = 28.0;
                        let badge_width = if has_skin { 22.0 } else { 0.0 };
                        let row_controls_width = row_gear_width + badge_width;
                        let row_main_rect = egui::Rect::from_min_max(
                            row_rect.min,
                            egui::pos2(row_rect.right() - row_controls_width, row_rect.bottom()),
                        );
                        let row_gear_rect = egui::Rect::from_min_max(
                            egui::pos2(row_rect.right() - row_gear_width, row_rect.top()),
                            row_rect.max,
                        );
                        let row_selected = *selected == pack.id;
                        let row_id = popup_ui.make_persistent_id(("pack-row", &pack.id));
                        let row_response =
                            popup_ui.interact(row_main_rect, row_id, egui::Sense::click());
                        let row_gear_response = popup_ui
                            .interact(
                                row_gear_rect,
                                popup_ui.make_persistent_id(("pack-gear", &pack.id)),
                                egui::Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let row_hovered = row_response.hovered() || row_gear_response.hovered();
                        let row_fill = if row_selected {
                            PINK
                        } else if row_hovered {
                            Color32::from_rgb(34, 34, 34)
                        } else {
                            Color32::BLACK
                        };
                        let row_painter = popup_ui.painter();
                        row_painter.rect_filled(row_rect, egui::CornerRadius::ZERO, row_fill);
                        let text_rect = egui::Rect::from_min_max(
                            egui::pos2(row_rect.left() + 8.0, row_rect.top()),
                            egui::pos2(row_rect.right() - row_controls_width, row_rect.bottom()),
                        );
                        row_painter.with_clip_rect(text_rect).text(
                            egui::pos2(row_rect.left() + 8.0, row_rect.center().y),
                            Align2::LEFT_CENTER,
                            &pack.id,
                            egui::FontId::proportional(12.0),
                            if row_selected || row_hovered {
                                Color32::WHITE
                            } else {
                                Color32::from_rgb(165, 165, 165)
                            },
                        );
                        if has_skin {
                            let badge_rect = egui::Rect::from_center_size(
                                egui::pos2(
                                    row_gear_rect.left() - badge_width * 0.5,
                                    row_rect.center().y,
                                ),
                                Vec2::splat(16.0),
                            );
                            row_painter.image(
                                tlskincape_icon.id(),
                                badge_rect,
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        row_painter.image(
                            settings_icon.id(),
                            egui::Rect::from_center_size(row_gear_rect.center(), Vec2::splat(16.0)),
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        if row_response.clicked() {
                            *selected = pack.id.clone();
                            egui::Popup::close_id(popup_ui.ctx(), popup_id);
                        }
                        if row_gear_response.clicked() {
                            settings_requested = Some(pack.id.clone());
                            egui::Popup::close_id(popup_ui.ctx(), popup_id);
                        }
                    }
                });
        });
    settings_requested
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
    if !catalog.loader_types.iter().any(|loader| loader.id == 0) {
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
    }
    catalog
}

fn with_optifine_profiles(mut catalog: Catalog, minecraft_dir: &std::path::Path) -> Catalog {
    if catalog
        .loader_types
        .iter()
        .any(|loader| loader.id == versions::OPTIFINE_PROFILE_LOADER_ID)
    {
        return catalog;
    }
    let profiles = versions::discover_optifine_profiles(minecraft_dir);
    if profiles.is_empty() {
        return catalog;
    }
    let vanilla_versions = catalog.game_versions.get(&0).cloned().unwrap_or_default();
    let games = profiles
        .into_iter()
        .enumerate()
        .map(|(index, profile)| {
            let id = vanilla_versions
                .iter()
                .find(|version| version.name == profile.game_version)
                .map(|version| version.id)
                .unwrap_or(index as u64 + 1);
            GameVersion {
                id,
                name: profile.game_version,
                local_profile_id: Some(profile.version_id.clone()),
                local_profile_label: Some(if profile.build.is_empty() {
                    profile.version_id
                } else {
                    format!("{} · {}", profile.version_id, profile.build)
                }),
            }
        })
        .collect();
    catalog.loader_types.push(LoaderType {
        id: versions::OPTIFINE_PROFILE_LOADER_ID,
        name: t("create.optifine_profile_loader").to_owned(),
    });
    catalog
        .game_versions
        .insert(versions::OPTIFINE_PROFILE_LOADER_ID, games);
    catalog
}

fn game_selection_label(game: &GameVersion) -> String {
    match game.local_profile_label.as_deref() {
        Some(profile) => format!("{} · {}", game.name, profile),
        None => game.name.clone(),
    }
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
