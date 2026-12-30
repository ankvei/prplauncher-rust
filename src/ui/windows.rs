use super::*;

impl LauncherApp {
    pub(super) fn draw_ely_window(&mut self, ctx: &egui::Context) {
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
            .with_transparent(true)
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
                                        .color(MUTED),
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
                                            .fill(PANEL)
                                            .stroke(Stroke::new(
                                                1.0,
                                                if is_active {
                                                    Color32::from_rgb(46, 140, 80)
                                                } else {
                                                    Color32::from_rgba_unmultiplied(225, 235, 250, 76)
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
                                                                    .color(TEXT),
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
                                                                    .color(TEXT),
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
                                                                    .color(TEXT),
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
                                            .color(MUTED),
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
                                                .color(TEXT),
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

    pub(super) fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(t("settings.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([620.0, 600.0])
            .with_min_inner_size([460.0, 360.0])
            .with_resizable(true)
            .with_transparent(true)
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
                                ui.heading(t("settings.curseforge_api_key"));
                                ui.add_sized(
                                    [ui.available_width(), 34.0],
                                    egui::TextEdit::singleline(
                                        draft.curseforge_api_key.get_or_insert_with(String::new),
                                    )
                                    .password(true)
                                    .text_color(Color32::WHITE)
                                    .hint_text(t("settings.curseforge_api_key_hint")),
                                );
                                ui.label(
                                    RichText::new(t("settings.curseforge_api_key_help"))
                                        .size(11.0)
                                        .color(MUTED),
                                );
                                ui.separator();
                                ui.heading(t("settings.section.java_memory"));
                                ui.horizontal_wrapped(|ui| {
                                    let java = draft
                                        .java_path
                                        .as_ref()
                                        .map(|path| path.display().to_string())
                                        .unwrap_or_else(|| t("settings.java_auto").to_owned());
                                    ui.label(RichText::new(java).color(TEXT));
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

    pub(super) fn draw_pack_settings(&mut self, ctx: &egui::Context) {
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
                        if !draft.is_modpack {
                            ui.label(
                                RichText::new(t("pack.settings.version_profile_info"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        } else if draft.tlauncher_native_profile {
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
                        if draft.is_modpack {
                            ui.add_sized(
                                [ui.available_width(), 32.0],
                                egui::TextEdit::singleline(&mut draft.name)
                                    .text_color(Color32::WHITE),
                            );
                        } else {
                            ui.label(&draft.version_id);
                        }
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
                            if draft.is_modpack
                                && dialog_button(
                                    ui,
                                    t("pack.settings.delete"),
                                    Color32::from_rgb(156, 48, 65),
                                )
                            {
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

    pub(super) fn draw_create(&mut self, ctx: &egui::Context) {
        let window_ids = self.create_windows.keys().copied().collect::<Vec<_>>();
        let background_progress = self.install_progress.clone();
        for window_id in window_ids {
            self.load_create_window_state(window_id);
            let close = self.draw_create_window(window_id, ctx);
            self.save_create_window_state(window_id);
            if close {
                self.create_windows.remove(&window_id);
                ctx.send_viewport_cmd_to(
                    create_viewport_id(window_id),
                    egui::ViewportCommand::Close,
                );
            }
        }
        self.active_create_window = None;
        self.install_busy = self
            .create_windows
            .values()
            .any(|window| window.install_busy);
        self.loader_versions_loading = self
            .create_windows
            .values()
            .any(|window| window.form.loader_versions_loading);
        self.mrpack_preview_loading = self
            .create_windows
            .values()
            .any(|window| window.form.import_preview_loading);
        self.install_progress = background_progress;
    }

    fn draw_create_window(&mut self, window_id: u64, ctx: &egui::Context) -> bool {
        let detected_import_profile = self.mrpack_preview.as_ref().is_some_and(|preview| {
            preview.format != versions::ImportFormat::GenericZip || !preview.profiles.is_empty()
        });
        if !detected_import_profile {
            self.request_loader_versions();
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(t("create.window_title"))
            .with_icon(self.icon.clone())
            .with_inner_size([650.0, 590.0])
            .with_min_inner_size([500.0, 400.0])
            .with_resizable(true)
            .with_transparent(true)
            .with_app_id("prplauncher-create");
        let (
            close_requested,
            minimized,
            create,
            choose_mrpack,
            install_mrpack,
            cancel_import,
            cancel_install,
            close,
            open_settings,
        ) = ctx.show_viewport_immediate(create_viewport_id(window_id), builder, |ui, _class| {
            let close_requested = ui.input(|i| i.viewport().close_requested());
            let minimized = ui.input(|i| i.viewport().minimized.unwrap_or(false));
            let mut close = false;
            let mut create = false;
            let mut choose_mrpack = false;
            let mut install_mrpack = false;
            let mut cancel_import = false;
            let mut cancel_install = false;
            let mut open_settings = false;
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
                            if !detected_import_profile {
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
                                                            self.loader_versions_loading = false;
                                                            self.loader_versions_error = None;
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
                                                            self.selected_loader_version = 0;
                                                            self.loader_versions_key = None;
                                                            self.loader_versions.clear();
                                                            self.loader_versions_loading = false;
                                                            self.loader_versions_error = None;
                                                        }
                                                    }
                                                });
                                        });
                                    });
                                    if catalog.loader_types.get(self.selected_loader).is_some_and(
                                        |loader| {
                                            loader.id == versions::OPTIFINE_INSTALLER_LOADER_ID
                                        },
                                    ) {
                                        ui.label(
                                            RichText::new(t("create.optifine_installer_help"))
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
                                if let Some(error) = &self.loader_versions_error {
                                    ui.colored_label(Color32::DARK_RED, error);
                                }
                            }
                            ui.add_space(4.0);
                            if ui
                                .add_enabled(
                                    !self.install_busy,
                                    egui::Button::new(t("import.choose_button")),
                                )
                                .clicked()
                            {
                                choose_mrpack = true;
                            }
                            if self.mrpack_preview_loading {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(t("import.reading_archive"));
                                });
                            }
                            if let Some(preview) = self.mrpack_preview.as_mut() {
                                let format_label = match preview.format {
                                    versions::ImportFormat::Modrinth => t("import.format.modrinth"),
                                    versions::ImportFormat::MultiMc => t("import.format.multimc"),
                                    versions::ImportFormat::CurseForge => {
                                        t("import.format.curseforge")
                                    }
                                    versions::ImportFormat::GenericZip => {
                                        t("import.format.generic_zip")
                                    }
                                };
                                ui.label(RichText::new(format_label).strong());
                                if preview.format == versions::ImportFormat::CurseForge
                                    && self
                                        .settings
                                        .curseforge_api_key
                                        .as_deref()
                                        .is_none_or(str::is_empty)
                                    && !versions::curseforge_proxy_configured()
                                {
                                    ui.colored_label(
                                        Color32::DARK_RED,
                                        t("import.curseforge_key_required"),
                                    );
                                    if ui.button(t("import.open_settings")).clicked() {
                                        open_settings = true;
                                    }
                                }
                                ui.label(RichText::new(t("import.preview_heading")).strong());
                                ui.label(tf!(
                                    "import.preview_version",
                                    version = preview.version_id
                                ));
                                if preview.profiles.len() > 1 {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(t("import.select_profile"));
                                        let selected_label = preview
                                            .profiles
                                            .iter()
                                            .find(|profile| {
                                                Some(profile.id.as_str())
                                                    == preview.selected_profile_id.as_deref()
                                            })
                                            .map(|profile| {
                                                format!(
                                                    "{} · {} {}",
                                                    profile.id,
                                                    profile.loader,
                                                    profile.loader_version
                                                )
                                            })
                                            .unwrap_or_else(|| {
                                                t("create.select_version").to_owned()
                                            });
                                        with_white_input(ui, |ui| {
                                            egui::ComboBox::from_id_salt("import-version-profile")
                                                .selected_text(selected_label)
                                                .width(300.0)
                                                .show_ui(ui, |ui| {
                                                    set_light_controls(ui);
                                                    for profile in &preview.profiles {
                                                        let label = format!(
                                                            "{} · {} {}",
                                                            profile.id,
                                                            profile.loader,
                                                            profile.loader_version
                                                        );
                                                        let profile_id = profile.id.clone();
                                                        if ui
                                                            .selectable_value(
                                                                &mut preview.selected_profile_id,
                                                                Some(profile_id.clone()),
                                                                label,
                                                            )
                                                            .changed()
                                                        {
                                                            preview.name = profile_id.clone();
                                                            preview.version_id = profile_id.clone();
                                                            self.create_name = profile_id;
                                                        }
                                                    }
                                                });
                                        });
                                    });
                                }
                                let selected_profile = preview.profiles.iter().find(|profile| {
                                    Some(profile.id.as_str())
                                        == preview.selected_profile_id.as_deref()
                                });
                                let game_version = selected_profile
                                    .map(|profile| profile.game_version.as_str())
                                    .unwrap_or(preview.game_version.as_str());
                                let loader = selected_profile
                                    .map(|profile| profile.loader.as_str())
                                    .unwrap_or(preview.loader.as_str());
                                let loader_version = selected_profile
                                    .map(|profile| profile.loader_version.as_str())
                                    .unwrap_or(preview.loader_version.as_str());
                                if game_version.is_empty() {
                                    ui.label(t("import.version_select_hint"));
                                } else {
                                    ui.label(tf!("import.preview_game", version = game_version));
                                }
                                ui.label(tf!(
                                    "import.preview_loader",
                                    loader = loader,
                                    version = loader_version
                                ));
                                ui.label(tf!(
                                    "import.preview_files",
                                    mods = preview.mod_count,
                                    files = preview.file_count
                                ));
                                if preview.format == versions::ImportFormat::MultiMc {
                                    ui.checkbox(
                                        &mut self.import_include_saves,
                                        t("import.include_saves"),
                                    );
                                    ui.checkbox(
                                        &mut self.import_include_options,
                                        t("import.include_options"),
                                    );
                                }
                                if let Some(path) = self.mrpack_path.as_ref() {
                                    ui.label(
                                        RichText::new(path.display().to_string())
                                            .size(10.0)
                                            .color(MUTED),
                                    );
                                }
                                let name_is_valid =
                                    versions::validate_pack_name(self.create_name.trim()).is_ok();
                                let target_exists = name_is_valid
                                    && self
                                        .settings
                                        .minecraft_dir
                                        .join("versions")
                                        .join(self.create_name.trim())
                                        .exists();
                                if target_exists {
                                    ui.colored_label(
                                        Color32::DARK_RED,
                                        tf!(
                                            "install.error.version_exists",
                                            name = self.create_name.trim()
                                        ),
                                    );
                                }
                                let curseforge_ready = preview.format
                                    != versions::ImportFormat::CurseForge
                                    || self
                                        .settings
                                        .curseforge_api_key
                                        .as_deref()
                                        .is_some_and(|key| !key.trim().is_empty())
                                    || versions::curseforge_proxy_configured();
                                ui.horizontal(|ui| {
                                    if self.install_busy {
                                        if ui.button(t("install.cancel_current")).clicked() {
                                            cancel_install = true;
                                        }
                                    } else {
                                        if ui
                                            .add_enabled(
                                                name_is_valid && !target_exists && curseforge_ready,
                                                egui::Button::new(t("import.install_button"))
                                                    .fill(PINK),
                                            )
                                            .clicked()
                                        {
                                            install_mrpack = true;
                                        }
                                        if ui.button(t("import.cancel_import")).clicked() {
                                            cancel_import = true;
                                        }
                                    }
                                });
                            }
                            if let Some(error) = &self.mrpack_preview_error {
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
                                if progress.stage == t("progress.stage.cf_manual_download") {
                                    if let Some((url, filename)) = progress.detail.split_once('|') {
                                        ui.hyperlink_to(
                                            RichText::new(tf!(
                                                "import.open_file_page",
                                                file = filename
                                            ))
                                            .size(11.0),
                                            url,
                                        );
                                    }
                                } else {
                                    ui.label(
                                        RichText::new(&progress.detail).size(11.0).color(MUTED),
                                    );
                                }
                            }
                            ui.separator();
                            if self.mrpack_preview.is_none() {
                                ui.horizontal(|ui| {
                                    if self.install_busy {
                                        if ui.button(t("install.cancel_current")).clicked() {
                                            cancel_install = true;
                                        }
                                    } else {
                                        if ui
                                            .add(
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
                                        if ui.button(t("common.cancel")).clicked() {
                                            close = true;
                                        }
                                    }
                                });
                            }
                        });
                });
            (
                close_requested,
                minimized,
                create,
                choose_mrpack,
                install_mrpack,
                cancel_import,
                cancel_install,
                close,
                open_settings,
            )
        });
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.minimized = minimized;
        }
        let close = close || close_requested;
        if open_settings {
            self.open_settings_window(ctx);
        }
        if cancel_import && !self.install_busy {
            self.cancel_import_selection();
        }
        if cancel_install {
            self.cancel_current_install();
        }
        if choose_mrpack {
            self.choose_mrpack(window_id, ctx);
        }
        if install_mrpack {
            self.start_mrpack_install(window_id, ctx);
        } else if create {
            self.start_install(window_id, ctx);
        }
        close && !self.install_busy
    }
}
