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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsUnsavedDecision {
    Save,
    Discard,
    KeepEditing,
}

fn settings_unsaved_changes_confirmation(
    ctx: &egui::Context,
    id: egui::Id,
) -> Option<SettingsUnsavedDecision> {
    let modal = egui::Modal::new(id)
        .backdrop_color(Color32::from_rgba_unmultiplied(0, 0, 0, 96))
        .frame(light_modal_frame())
        .show(ctx, |ui| {
            ui.set_min_width(360.0);
            set_light_controls(ui);
            ui.heading(t("common.unsaved_changes.title"));
            ui.label(t("common.unsaved_changes.body"));
            ui.add_space(8.0);
            let mut decision = None;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Button::new(t("common.unsaved_changes.discard"))
                            .fill(Color32::from_rgb(156, 48, 65)),
                    )
                    .clicked()
                {
                    decision = Some(SettingsUnsavedDecision::Discard);
                }
                if ui
                    .add(egui::Button::new(t("common.unsaved_changes.save")).fill(PINK))
                    .clicked()
                {
                    decision = Some(SettingsUnsavedDecision::Save);
                }
            });
            decision
        });
    modal.inner.or_else(|| {
        modal
            .should_close()
            .then_some(SettingsUnsavedDecision::KeepEditing)
    })
}

pub(super) fn unsaved_changes_confirmation(ctx: &egui::Context, id: egui::Id) -> Option<bool> {
    let modal = egui::Modal::new(id)
        .backdrop_color(Color32::from_rgba_unmultiplied(0, 0, 0, 96))
        .frame(light_modal_frame())
        .show(ctx, |ui| {
            ui.set_min_width(360.0);
            set_light_controls(ui);
            ui.heading(t("common.unsaved_changes.title"));
            ui.label(t("common.unsaved_changes.body"));
            ui.add_space(8.0);
            let mut decision = None;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Button::new(t("common.unsaved_changes.discard"))
                            .fill(Color32::from_rgb(156, 48, 65)),
                    )
                    .clicked()
                {
                    decision = Some(true);
                }
                if ui
                    .add(
                        egui::Button::new(t("common.unsaved_changes.keep_editing"))
                            .fill(Color32::from_rgb(34, 103, 126)),
                    )
                    .clicked()
                {
                    decision = Some(false);
                }
            });
            decision
        });
    modal
        .inner
        .or_else(|| modal.should_close().then_some(false))
}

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
                                show_scroll_message(
                                    ui,
                                    "ely-window-error",
                                    self.ely_error.as_deref(),
                                    Color32::DARK_RED,
                                    true,
                                );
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
                                                            show_scroll_message(
                                                                ui,
                                                                ("ely-skin-error", &account.id),
                                                                Some(error.as_str()),
                                                                Color32::DARK_RED,
                                                                true,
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
                                            [ui.available_width().min(320.0), 36.0],
                                            egui::TextEdit::singleline(&mut self.ely_login)
                                                .font(egui::FontId::proportional(16.0))
                                                .align(Align2::LEFT_CENTER)
                                                .text_color(Color32::WHITE)
                                                .hint_text(t("ely.login_hint")),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(t("ely.password"));
                                        let response = ui.add_sized(
                                            [ui.available_width().min(320.0), 36.0],
                                            egui::TextEdit::singleline(&mut self.ely_password)
                                                .font(egui::FontId::proportional(16.0))
                                                .align(Align2::LEFT_CENTER)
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
                                                [ui.available_width().min(220.0), 36.0],
                                                egui::TextEdit::singleline(&mut self.ely_totp)
                                                    .font(egui::FontId::proportional(16.0))
                                                    .align(Align2::LEFT_CENTER)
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

        if actions.close_window {
            self.ely_window_open = false;
            self.ely_remove_pending = None;
            if !self.ely_auth_busy {
                self.reset_ely_add_form();
            }
        } else if close_requested {
            let dirty = !self.ely_login.is_empty()
                || !self.ely_password.is_empty()
                || !self.ely_totp.is_empty()
                || self.ely_awaiting_totp;
            if dirty {
                ctx.send_viewport_cmd_to(ely_viewport_id(), egui::ViewportCommand::CancelClose);
                self.ely_discard_confirmation_open = true;
            } else {
                self.ely_window_open = false;
                self.ely_remove_pending = None;
                if !self.ely_auth_busy {
                    self.reset_ely_add_form();
                }
            }
        }
        if self.ely_discard_confirmation_open {
            if let Some(discard) = unsaved_changes_confirmation(
                ctx,
                egui::Id::unique("ely-discard-unsaved-confirmation"),
            ) {
                self.ely_discard_confirmation_open = false;
                if discard {
                    self.ely_window_open = false;
                    self.ely_remove_pending = None;
                    self.reset_ely_add_form();
                    ctx.send_viewport_cmd_to(ely_viewport_id(), egui::ViewportCommand::Close);
                }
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
        let settings_dirty = self
            .settings_draft
            .as_ref()
            .is_some_and(|draft| draft != &self.settings);
        let (
            close,
            save,
            browse_directory,
            browse_java,
            browse_curseforge_directory,
            reset_curseforge_directory,
        ) = ctx.show_viewport_immediate(settings_viewport_id(), builder, |ui, _class| {
            let mut close = false;
            let mut save = false;
            let mut browse_directory = false;
            let mut browse_java = false;
            let mut browse_curseforge_directory = false;
            let mut reset_curseforge_directory = false;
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
                                    [ui.available_width().min(430.0), 36.0],
                                    egui::TextEdit::singleline(&mut self.directory_edit)
                                        .font(egui::FontId::proportional(16.0))
                                        .align(Align2::LEFT_CENTER)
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
                                        egui::DragValue::new(&mut draft.width).range(320..=7680),
                                    );
                                });
                                ui.label("×");
                                with_white_input(ui, |ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut draft.height).range(240..=4320),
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
                                [ui.available_width(), 36.0],
                                egui::TextEdit::singleline(&mut draft.minecraft_arguments)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .text_color(Color32::WHITE)
                                    .hint_text(t("settings.arguments_hint")),
                            );
                            ui.separator();
                            ui.heading(t("settings.curseforge_api_key"));
                            let mut api_key_edit =
                                draft.curseforge_api_key.clone().unwrap_or_default();
                            if ui
                                .add_sized(
                                    [ui.available_width(), 36.0],
                                    egui::TextEdit::singleline(&mut api_key_edit)
                                        .font(egui::FontId::proportional(16.0))
                                        .align(Align2::LEFT_CENTER)
                                        .password(true)
                                        .text_color(Color32::WHITE)
                                        .hint_text(t("settings.curseforge_api_key_hint")),
                                )
                                .changed()
                            {
                                draft.curseforge_api_key =
                                    (!api_key_edit.is_empty()).then_some(api_key_edit);
                            }
                            ui.label(
                                RichText::new(t("settings.curseforge_api_key_help"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                            ui.label(t("settings.curseforge_download_directory"));
                            let detected_directory = draft
                                .curseforge_download_directory
                                .clone()
                                .or_else(|| launcher::browser_download_directory(None));
                            ui.label(
                                RichText::new(t("settings.curseforge_download_directory_help"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                            ui.horizontal_wrapped(|ui| {
                                let directory = detected_directory
                                    .as_ref()
                                    .map(|path| path.display().to_string())
                                    .unwrap_or_else(|| t("settings.downloads_folder").to_owned());
                                ui.label(RichText::new(directory).color(TEXT));
                                if dialog_button(
                                    ui,
                                    t("common.browse"),
                                    Color32::from_rgb(34, 103, 126),
                                ) {
                                    browse_curseforge_directory = true;
                                }
                                if draft.curseforge_download_directory.is_some()
                                    && dialog_button(
                                        ui,
                                        t("settings.use_browser_download_directory"),
                                        Color32::from_rgb(34, 103, 126),
                                    )
                                {
                                    reset_curseforge_directory = true;
                                }
                            });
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
                            ui.label(t("settings.launcher_memory"));
                            memory_slider(ui, &mut draft.memory_mb);
                            show_scroll_message(
                                ui,
                                "settings-error",
                                self.settings_error.as_deref(),
                                Color32::DARK_RED,
                                true,
                            );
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
            let close_requested = ui.input(|input| input.viewport().close_requested());
            if close_requested && settings_dirty {
                ui.ctx().send_viewport_cmd_to(
                    settings_viewport_id(),
                    egui::ViewportCommand::CancelClose,
                );
            }
            if close_requested {
                if settings_dirty {
                    close = false;
                    self.settings_discard_confirmation_open = true;
                } else {
                    close = true;
                }
            }
            if self.settings_discard_confirmation_open {
                if let Some(decision) = settings_unsaved_changes_confirmation(
                    ui.ctx(),
                    egui::Id::unique("settings-unsaved-changes"),
                ) {
                    self.settings_discard_confirmation_open = false;
                    match decision {
                        SettingsUnsavedDecision::Save => save = true,
                        SettingsUnsavedDecision::Discard => close = true,
                        SettingsUnsavedDecision::KeepEditing => {}
                    }
                }
            }
            (
                close,
                save,
                browse_directory,
                browse_java,
                browse_curseforge_directory,
                reset_curseforge_directory,
            )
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
        if browse_curseforge_directory {
            let current = self
                .settings_draft
                .as_ref()
                .and_then(|draft| draft.curseforge_download_directory.clone())
                .or_else(|| launcher::browser_download_directory(None));
            let mut dialog =
                rfd::FileDialog::new().set_title(t("settings.curseforge_download_directory"));
            if let Some(current) = current.filter(|path| path.is_dir()) {
                dialog = dialog.set_directory(current);
            }
            if let Some(path) = dialog.pick_folder() {
                if let Some(draft) = self.settings_draft.as_mut() {
                    draft.curseforge_download_directory = Some(path);
                }
            }
        }
        if reset_curseforge_directory {
            if let Some(draft) = self.settings_draft.as_mut() {
                draft.curseforge_download_directory = None;
            }
        }
        if close {
            self.settings_open = false;
            self.settings_draft = None;
            ctx.send_viewport_cmd_to(settings_viewport_id(), egui::ViewportCommand::Close);
        }
        if save {
            let Some(draft) = self.settings_draft.as_ref() else {
                return;
            };
            let mut updated = draft.clone();
            updated.active_ely_account = self.settings.active_ely_account.clone();
            if updated.curseforge_api_key.is_none() && self.settings.curseforge_api_key.is_some() {
                updated.curseforge_api_key_disabled = true;
            } else if updated.curseforge_api_key.is_some() {
                updated.curseforge_api_key_disabled = false;
            }
            if !updated.minecraft_dir.is_dir() {
                self.settings_error = Some(t("status.game_folder_not_found").to_owned());
            } else if updated.width < 320 || updated.height < 240 {
                self.settings_error = Some(t("status.invalid_resolution").to_owned());
            } else if updated
                .java_path
                .as_ref()
                .is_some_and(|path| !path.is_file())
            {
                self.settings_error = Some(t("status.java_not_found").to_owned());
            } else if updated
                .curseforge_download_directory
                .as_ref()
                .is_some_and(|path| !path.is_dir())
            {
                self.settings_error =
                    Some(t("settings.curseforge_download_directory_invalid").to_owned());
            } else if let Err(error) = launcher::save_settings(&updated) {
                self.settings_error = Some(error.user_message().render());
            } else {
                self.settings_error = None;
                self.settings_discard_confirmation_open = false;
                self.settings = updated;
                lang::set_language(&self.settings.launcher_language);
                self.refresh_packs();
                self.settings_draft = None;
                self.settings_open = false;
                ctx.send_viewport_cmd_to(settings_viewport_id(), egui::ViewportCommand::Close);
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
        let mut browse_pack_java = false;
        let mut reset_pack_java = false;
        let mut check_modrinth_updates = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-pack-settings-modal"))
            .backdrop_color(Color32::TRANSPARENT)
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
                ui.set_max_height(760.0);
                set_light_controls(ui);
                let mut save = false;
                let mut cancel = false;
                let mut delete = false;
                let mut copy = false;
                let mut check_loader_versions = false;
                let mut export_pack = false;
                let Some(draft) = self.pack_settings_draft.as_mut() else {
                    return (
                        save,
                        cancel,
                        delete,
                        copy,
                        check_loader_versions,
                        export_pack,
                    );
                };
                egui::ScrollArea::vertical()
                    .max_height(720.0)
                    .auto_shrink([false, true])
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
                        if let Some(modrinth) = &draft.modrinth {
                            ui.hyperlink_to(
                                tf!("pack.settings.modrinth_project", project = modrinth.title),
                                format!("https://modrinth.com/modpack/{}", modrinth.slug),
                            );
                            ui.label(tf!(
                                "pack.settings.modrinth_version",
                                version = modrinth.version_label
                            ));
                        }
                        if !draft.is_modpack {
                            ui.label(
                                RichText::new(t("pack.settings.version_profile_info"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        } else if draft.modrinth.is_some() {
                            if draft.modrinth_update_loading {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(t("pack.settings.checking_modrinth_updates"));
                                });
                            } else if let Some(update) = &draft.modrinth_update {
                                if let Some(version) = update {
                                    ui.colored_label(
                                        Color32::from_rgb(156, 100, 34),
                                        tf!(
                                            "pack.settings.modrinth_update_available",
                                            version = version
                                        ),
                                    );
                                } else {
                                    ui.label(t("pack.settings.modrinth_up_to_date"));
                                }
                                if dialog_button(
                                    ui,
                                    t("pack.settings.check_modrinth_updates"),
                                    Color32::from_rgb(34, 103, 126),
                                ) {
                                    check_modrinth_updates = true;
                                }
                            } else if dialog_button(
                                ui,
                                t("pack.settings.check_modrinth_updates"),
                                Color32::from_rgb(34, 103, 126),
                            ) {
                                check_modrinth_updates = true;
                            }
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
                            show_scroll_message(
                                ui,
                                ("pack-loader-versions-error", &draft.version_id),
                                Some(error),
                                Color32::DARK_RED,
                                true,
                            );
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
                                [ui.available_width(), 36.0],
                                egui::TextEdit::singleline(&mut draft.name)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .text_color(Color32::WHITE),
                            );
                        } else {
                            ui.label(&draft.version_id);
                        }
                        if draft.is_modpack {
                            ui.separator();
                            ui.heading(t("pack.settings.export"));
                            ui.label(
                                if draft.export_format == versions::ExportFormat::GenericZip {
                                    t("pack.export.full_zip_note")
                                } else {
                                    t("pack.export.local_files_note")
                                },
                            );
                            let selected_format = match draft.export_format {
                                versions::ExportFormat::Prism => t("pack.export.format.prism"),
                                versions::ExportFormat::Modrinth => {
                                    t("pack.export.format.modrinth")
                                }
                                versions::ExportFormat::CurseForge => {
                                    t("pack.export.format.curseforge")
                                }
                                versions::ExportFormat::GenericZip => t("pack.export.format.zip"),
                            };
                            egui::ComboBox::from_id_salt("pack-export-format")
                                .selected_text(selected_format)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut draft.export_format,
                                        versions::ExportFormat::Prism,
                                        t("pack.export.format.prism"),
                                    );
                                    ui.selectable_value(
                                        &mut draft.export_format,
                                        versions::ExportFormat::Modrinth,
                                        t("pack.export.format.modrinth"),
                                    );
                                    ui.selectable_value(
                                        &mut draft.export_format,
                                        versions::ExportFormat::CurseForge,
                                        t("pack.export.format.curseforge"),
                                    );
                                    ui.selectable_value(
                                        &mut draft.export_format,
                                        versions::ExportFormat::GenericZip,
                                        t("pack.export.format.zip"),
                                    );
                                });
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        !draft.export_busy,
                                        egui::Button::new(t("pack.export.button")).fill(PINK),
                                    )
                                    .clicked()
                                {
                                    export_pack = true;
                                }
                            });
                            if draft.export_busy {
                                if let Some(progress) = &draft.export_progress {
                                    let progress_message = format!(
                                        "{} · {}/{} · {}",
                                        progress.stage,
                                        progress.completed,
                                        progress.total,
                                        progress.detail
                                    );
                                    show_scroll_message(
                                        ui,
                                        ("pack-settings-progress", &draft.version_id),
                                        Some(&progress_message),
                                        MUTED,
                                        false,
                                    );
                                    ui.add_sized(
                                        [ui.available_width(), 18.0],
                                        egui::ProgressBar::new(progress.fraction.clamp(0.0, 1.0))
                                            .show_percentage(),
                                    );
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(t("pack.export.busy"));
                                    });
                                }
                            }
                        }
                        ui.separator();
                        ui.heading(t("pack.settings.launch_configuration"));
                        let mut use_launcher_settings = draft.launch.use_launcher_memory
                            && draft.launch.use_launcher_java
                            && draft.launch.use_launcher_arguments;
                        if ui
                            .checkbox(
                                &mut use_launcher_settings,
                                t("pack.settings.use_common_launcher_settings"),
                            )
                            .changed()
                        {
                            draft.launch.use_launcher_memory = use_launcher_settings;
                            draft.launch.use_launcher_java = use_launcher_settings;
                            draft.launch.use_launcher_arguments = use_launcher_settings;
                        }
                        if !use_launcher_settings {
                            draft.launch.use_launcher_memory = false;
                            draft.launch.use_launcher_java = false;
                            draft.launch.use_launcher_arguments = false;
                            ui.label(t("settings.pack_memory"));
                            memory_slider(ui, &mut draft.launch.memory_mb);
                            ui.label(t("pack.settings.java_for_this_build"));
                            let java = draft
                                .launch
                                .java_path
                                .as_ref()
                                .map(|path| path.display().to_string())
                                .unwrap_or_else(|| t("settings.java_auto").to_owned());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(java).color(TEXT));
                                if dialog_button(
                                    ui,
                                    t("settings.browse_java"),
                                    Color32::from_rgb(34, 103, 126),
                                ) {
                                    browse_pack_java = true;
                                }
                                if dialog_button(
                                    ui,
                                    t("settings.java_auto"),
                                    Color32::from_rgb(34, 103, 126),
                                ) {
                                    reset_pack_java = true;
                                }
                            });
                            ui.label(t("pack.settings.launch_arguments_for_this_build"));
                            ui.add_sized(
                                [ui.available_width(), 36.0],
                                egui::TextEdit::singleline(&mut draft.launch.minecraft_arguments)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .text_color(Color32::WHITE)
                                    .hint_text(t("settings.arguments_hint")),
                            );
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
                        show_scroll_message(
                            ui,
                            ("pack-settings-error", &draft.version_id),
                            draft.error.as_deref(),
                            Color32::DARK_RED,
                            true,
                        );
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
                            let actions_enabled = !draft.export_busy;
                            if ui
                                .add_enabled(
                                    actions_enabled,
                                    egui::Button::new(t("common.save")).fill(PINK),
                                )
                                .clicked()
                            {
                                save = true;
                            }
                            if ui
                                .add_enabled(
                                    actions_enabled,
                                    egui::Button::new(t("common.cancel"))
                                        .fill(Color32::from_rgb(30, 123, 148)),
                                )
                                .clicked()
                            {
                                cancel = true;
                            }
                            if draft.is_modpack
                                && ui
                                    .add_enabled(
                                        actions_enabled,
                                        egui::Button::new(t("pack.settings.copy"))
                                            .fill(PANEL_LIGHT),
                                    )
                                    .clicked()
                            {
                                copy = true;
                            }
                            if draft.is_modpack
                                && ui
                                    .add_enabled(
                                        actions_enabled,
                                        egui::Button::new(t("pack.settings.delete"))
                                            .fill(Color32::from_rgb(156, 48, 65)),
                                    )
                                    .clicked()
                            {
                                delete = true;
                            }
                        });
                    });
                (
                    save,
                    cancel,
                    delete,
                    copy,
                    check_loader_versions,
                    export_pack,
                )
            });
        let close = modal.should_close();
        let (save, cancel, delete, copy, check_loader_versions, export_pack) = modal.inner;
        if browse_pack_java {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Java", &["exe"])
                .pick_file()
            {
                if let Some(draft) = self.pack_settings_draft.as_mut() {
                    draft.launch.java_path = Some(path);
                }
            }
        }
        if reset_pack_java {
            if let Some(draft) = self.pack_settings_draft.as_mut() {
                draft.launch.java_path = None;
            }
        }
        let export_busy = self
            .pack_settings_draft
            .as_ref()
            .is_some_and(|draft| draft.export_busy);
        if cancel && !self.pack_settings_busy && !export_busy {
            self.finish_pack_settings_close_action(PackSettingsCloseAction::Close);
        } else {
            let requested_close_action = if delete {
                Some(PackSettingsCloseAction::Delete)
            } else if copy {
                Some(PackSettingsCloseAction::Copy)
            } else if close {
                Some(PackSettingsCloseAction::Close)
            } else {
                None
            };
            if cancel && !self.pack_settings_busy && !export_busy {
                self.finish_pack_settings_close_action(PackSettingsCloseAction::Close);
            } else if let Some(action) =
                requested_close_action.filter(|_| !self.pack_settings_busy && !export_busy)
            {
                let dirty = self
                    .pack_settings_draft
                    .as_ref()
                    .is_some_and(PackSettingsDraft::has_unsaved_changes);
                if dirty {
                    self.pack_settings_discard_action = Some(action);
                } else {
                    self.finish_pack_settings_close_action(action);
                }
            }
        }
        if self.pack_settings_discard_action.is_some() {
            if let Some(discard) = unsaved_changes_confirmation(
                ctx,
                egui::Id::unique("pack-settings-discard-unsaved-confirmation"),
            ) {
                let action = self.pack_settings_discard_action.take();
                if discard {
                    if let Some(action) = action {
                        self.finish_pack_settings_close_action(action);
                    }
                }
            }
        }
        if check_loader_versions {
            self.check_pack_loader_versions(ctx);
        }
        if check_modrinth_updates {
            self.check_pack_modrinth_updates(ctx);
        }
        if export_pack && !export_busy {
            self.start_pack_export(ctx);
        }
        if save && !export_busy {
            self.save_pack_settings(ctx);
        }
    }

    fn finish_pack_settings_close_action(&mut self, action: PackSettingsCloseAction) {
        let version_id = self
            .pack_settings_draft
            .as_ref()
            .map(|draft| draft.version_id.clone());
        match action {
            PackSettingsCloseAction::Close => {
                self.pack_settings_open = false;
                self.pack_settings_draft = None;
            }
            PackSettingsCloseAction::Copy => {
                if let Some(version_id) = version_id {
                    self.open_pack_copy_dialog(version_id);
                }
            }
            PackSettingsCloseAction::Delete => {
                self.delete_pack_pending = version_id;
                self.pack_settings_open = false;
                self.pack_settings_draft = None;
            }
        }
        self.pack_settings_discard_action = None;
    }

    fn start_pack_export(&mut self, ctx: &egui::Context) {
        if self.pack_settings_busy || self.pack_delete_busy || self.launch_in_progress {
            return;
        }
        let Some(draft) = self.pack_settings_draft.as_ref() else {
            return;
        };
        if !draft.is_modpack || draft.export_busy {
            return;
        }
        let version_id = draft.version_id.clone();
        let format = draft.export_format;
        let extension = format.extension();
        let description = match format {
            versions::ExportFormat::Prism => t("pack.export.format.prism"),
            versions::ExportFormat::Modrinth => t("pack.export.format.modrinth"),
            versions::ExportFormat::CurseForge => t("pack.export.format.curseforge"),
            versions::ExportFormat::GenericZip => t("pack.export.format.zip"),
        };
        let Some(destination) = rfd::FileDialog::new()
            .add_filter(description, &[extension])
            .set_file_name(format!("{version_id}.{extension}"))
            .save_file()
        else {
            return;
        };
        if let Some(draft) = self.pack_settings_draft.as_mut() {
            draft.export_busy = true;
            draft.export_progress = None;
            draft.error = None;
        }
        let minecraft_dir = self.settings.minecraft_dir.clone();
        let sender = self.sender.clone();
        let progress_sender = sender.clone();
        let ctx = ctx.clone();
        let progress_ctx = ctx.clone();
        thread::spawn(move || {
            let result = versions::export_modpack_with_progress(
                &minecraft_dir,
                &version_id,
                &destination,
                format,
                |progress| {
                    let _ = progress_sender.send(AppEvent::PackExportProgress {
                        version_id: version_id.clone(),
                        progress,
                    });
                    progress_ctx.request_repaint();
                },
            );
            let _ = sender.send(AppEvent::PackExportFinished { version_id, result });
            ctx.request_repaint();
        });
    }

    fn check_pack_modrinth_updates(&mut self, ctx: &egui::Context) {
        let Some(draft) = self.pack_settings_draft.as_mut() else {
            return;
        };
        if draft.modrinth_update_loading {
            return;
        }
        let Some(modrinth) = draft.modrinth.as_ref() else {
            return;
        };
        draft.modrinth_update_loading = true;
        draft.error = None;
        let version_id = draft.version_id.clone();
        let project_id = modrinth.project_id.clone();
        let project_slug = modrinth.slug.clone();
        let project_title = modrinth.title.clone();
        let source_version_id = modrinth.source_version_id.clone();
        let installed_version = modrinth.version_label.clone();
        let game_version = (!draft.version_info.game_version.is_empty())
            .then(|| draft.version_info.game_version.clone());
        let loader = versions::MODRINTH_SUPPORTED_LOADERS
            .iter()
            .find(|loader| loader.eq_ignore_ascii_case(&draft.version_info.loader))
            .map(|loader| (*loader).to_owned());
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let resolved_project_id = if !project_id.trim().is_empty() {
                Ok(project_id)
            } else {
                let from_version = (!source_version_id.trim().is_empty())
                    .then(|| versions::get_modrinth_version(&source_version_id).ok())
                    .flatten()
                    .map(|version| version.project_id)
                    .filter(|id| !id.trim().is_empty());
                let from_exact_search = if from_version.is_none() {
                    versions::search_modpacks(
                        &project_title,
                        game_version.as_deref(),
                        loader.as_deref(),
                        None,
                        versions::ModrinthSort::Relevance,
                        0,
                        100,
                    )
                    .ok()
                    .and_then(|page| {
                        page.hits
                            .into_iter()
                            .find(|hit| {
                                hit.title.eq_ignore_ascii_case(&project_title)
                                    || (!project_slug.is_empty()
                                        && hit.slug.eq_ignore_ascii_case(&project_slug))
                            })
                            .map(|hit| hit.project_id)
                    })
                } else {
                    None
                };
                from_version
                    .or(from_exact_search)
                    .filter(|id| !id.trim().is_empty())
                    .ok_or_else(|| t("modrinth.error.not_found").to_owned())
            };
            let result = resolved_project_id.and_then(|project_id| {
                versions::get_modrinth_versions(
                    &project_id,
                    game_version.as_deref(),
                    loader.as_deref(),
                )
                .map(|available| {
                    available
                        .first()
                        .map(versions::modrinth_version_label)
                        .filter(|latest| latest != &installed_version)
                })
            });
            let _ = sender.send(AppEvent::PackModrinthUpdateLoaded { version_id, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn draw_pack_copy_dialog(&mut self, ctx: &egui::Context) {
        if !self.pack_copy_open {
            return;
        }
        let source_name = self.pack_copy_source.clone().unwrap_or_default();
        let mut create = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("prplauncher-pack-copy"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(light_modal_frame())
            .show(ctx, |ui| {
                ui.set_min_size(Vec2::new(440.0, 210.0));
                ui.set_max_size(Vec2::new(440.0, 210.0));
                set_light_controls(ui);
                ui.heading(t("pack.copy.title"));
                ui.separator();
                ui.label(tf!("pack.copy.source", name = source_name));
                ui.add_space(6.0);
                ui.label(t("pack.copy.name"));
                ui.add_sized(
                    [ui.available_width(), 36.0],
                    egui::TextEdit::singleline(&mut self.pack_copy_name)
                        .font(egui::FontId::proportional(16.0))
                        .align(Align2::LEFT_CENTER)
                        .text_color(Color32::WHITE)
                        .hint_text(t("pack.copy.name_hint")),
                );
                if let Some(error) = &self.pack_copy_error {
                    ui.colored_label(Color32::DARK_RED, error);
                }
                if self.pack_copy_busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("pack.copy.busy"));
                    });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.pack_copy_busy,
                            egui::Button::new(t("pack.copy.confirm")).fill(PINK),
                        )
                        .clicked()
                    {
                        create = true;
                    }
                    if ui
                        .add_enabled(!self.pack_copy_busy, egui::Button::new(t("common.cancel")))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if create {
            self.start_pack_copy(ctx);
        }
        if cancel && !self.pack_copy_busy {
            self.pack_copy_open = false;
            self.pack_copy_source = None;
            self.pack_copy_error = None;
            self.pack_copy_initial_name = None;
            self.pack_copy_discard_confirmation_open = false;
        } else if modal.should_close() && !self.pack_copy_busy {
            let dirty = self
                .pack_copy_initial_name
                .as_deref()
                .is_some_and(|initial| initial != self.pack_copy_name);
            if dirty {
                self.pack_copy_discard_confirmation_open = true;
            } else {
                self.pack_copy_open = false;
                self.pack_copy_source = None;
                self.pack_copy_error = None;
                self.pack_copy_initial_name = None;
            }
        }
        if self.pack_copy_discard_confirmation_open {
            if let Some(discard) = unsaved_changes_confirmation(
                ctx,
                egui::Id::unique("pack-copy-discard-unsaved-confirmation"),
            ) {
                self.pack_copy_discard_confirmation_open = false;
                if discard {
                    self.pack_copy_open = false;
                    self.pack_copy_source = None;
                    self.pack_copy_error = None;
                    self.pack_copy_initial_name = None;
                }
            }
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
        let is_modrinth = self.modrinth_source.is_some();
        let detected_import_profile = is_modrinth
            || self.mrpack_preview.as_ref().is_some_and(|preview| {
                preview.format != versions::ImportFormat::GenericZip || !preview.profiles.is_empty()
            });
        if !detected_import_profile {
            self.request_loader_versions();
        }
        let confirm_discard_open = self
            .create_windows
            .get(&window_id)
            .is_some_and(|window| window.discard_confirmation_open);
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
            discard_confirmed,
            discard_cancelled,
            install_mrpack,
            install_modrinth,
            cancel_import,
            cancel_install,
            close,
            open_settings,
            open_cf_page,
            browse_java,
            reset_java,
            choose_manual_file,
        ) = ctx.show_viewport_immediate(create_viewport_id(window_id), builder, |ui, _class| {
            let close_requested = ui.input(|i| i.viewport().close_requested());
            let minimized = ui.input(|i| i.viewport().minimized.unwrap_or(false));
            let mut close = false;
            let mut create = false;
            let mut choose_mrpack = false;
            let mut install_mrpack = false;
            let mut install_modrinth = false;
            let mut cancel_import = false;
            let mut cancel_install = false;
            let mut open_settings = false;
            let mut open_cf_page = None;
            let mut browse_java = false;
            let mut reset_java = false;
            let mut choose_manual_file = false;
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
                                [ui.available_width(), 36.0],
                                egui::TextEdit::singleline(&mut self.create_name)
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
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
                                show_scroll_message(
                                    ui,
                                    ("create-catalog-error", window_id),
                                    self.catalog_error.as_deref(),
                                    Color32::DARK_RED,
                                    true,
                                );
                                show_scroll_message(
                                    ui,
                                    ("create-loader-error", window_id),
                                    self.loader_versions_error.as_deref(),
                                    Color32::DARK_RED,
                                    true,
                                );
                            }
                            ui.add_space(4.0);
                            if !is_modrinth {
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
                            }
                            if let Some(preview) =
                                self.mrpack_preview.as_mut().filter(|_| !is_modrinth)
                            {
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
                            if !is_modrinth {
                                show_scroll_message(
                                    ui,
                                    ("create-preview-error", window_id),
                                    self.mrpack_preview_error.as_deref(),
                                    Color32::DARK_RED,
                                    true,
                                );
                            }
                            if is_modrinth {
                                let source = self.modrinth_source.clone();
                                if let Some(source) = source {
                                    ui.separator();
                                    ui.label(RichText::new(t("modrinth.install_heading")).strong());
                                    ui.label(tf!(
                                        "modrinth.install_source",
                                        name = source.project_title
                                    ));
                                    ui.label(tf!(
                                        "modrinth.install_version",
                                        version = source.version_label
                                    ));
                                    if !source.game_versions.is_empty() {
                                        ui.label(tf!(
                                            "modrinth.install_game",
                                            versions = source.game_versions.join(", ")
                                        ));
                                    }
                                    if !source.loaders.is_empty() {
                                        ui.label(tf!(
                                            "modrinth.install_loader",
                                            loaders = source.loaders.join(", ")
                                        ));
                                    }
                                    ui.label(tf!(
                                        "modrinth.install_file",
                                        file = source.file.filename,
                                        size = format_bytes(source.file.size)
                                    ));
                                    let name_is_valid =
                                        versions::validate_pack_name(self.create_name.trim())
                                            .is_ok();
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
                                    ui.horizontal(|ui| {
                                        if self.install_busy {
                                            if ui.button(t("install.cancel_current")).clicked() {
                                                cancel_install = true;
                                            }
                                        } else {
                                            if ui
                                                .add_enabled(
                                                    name_is_valid && !target_exists,
                                                    egui::Button::new(t("import.install_button"))
                                                        .fill(PINK),
                                                )
                                                .clicked()
                                            {
                                                install_modrinth = true;
                                            }
                                            if ui.button(t("import.cancel_import")).clicked() {
                                                cancel_import = true;
                                            }
                                        }
                                    });
                                }
                            }
                            ui.separator();
                            ui.heading(t("pack.settings.launch_configuration"));
                            let mut use_launcher_settings =
                                self.create_launch_settings.use_launcher_memory
                                    && self.create_launch_settings.use_launcher_java
                                    && self.create_launch_settings.use_launcher_arguments;
                            if ui
                                .checkbox(
                                    &mut use_launcher_settings,
                                    t("pack.settings.use_common_launcher_settings"),
                                )
                                .changed()
                            {
                                self.create_launch_settings.use_launcher_memory =
                                    use_launcher_settings;
                                self.create_launch_settings.use_launcher_java =
                                    use_launcher_settings;
                                self.create_launch_settings.use_launcher_arguments =
                                    use_launcher_settings;
                            }
                            if !use_launcher_settings {
                                self.create_launch_settings.use_launcher_memory = false;
                                self.create_launch_settings.use_launcher_java = false;
                                self.create_launch_settings.use_launcher_arguments = false;
                                ui.label(t("settings.pack_memory"));
                                memory_slider(ui, &mut self.create_launch_settings.memory_mb);
                                ui.label(t("pack.settings.java_for_this_build"));
                                let java = self
                                    .create_launch_settings
                                    .java_path
                                    .as_ref()
                                    .map(|path| path.display().to_string())
                                    .unwrap_or_else(|| t("settings.java_auto").to_owned());
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(java).color(TEXT));
                                    if dialog_button(
                                        ui,
                                        t("settings.browse_java"),
                                        Color32::from_rgb(34, 103, 126),
                                    ) {
                                        browse_java = true;
                                    }
                                    if dialog_button(
                                        ui,
                                        t("settings.java_auto"),
                                        Color32::from_rgb(34, 103, 126),
                                    ) {
                                        reset_java = true;
                                    }
                                });
                                ui.label(t("pack.settings.launch_arguments_for_this_build"));
                                ui.add_sized(
                                    [ui.available_width(), 36.0],
                                    egui::TextEdit::singleline(
                                        &mut self.create_launch_settings.minecraft_arguments,
                                    )
                                    .font(egui::FontId::proportional(16.0))
                                    .align(Align2::LEFT_CENTER)
                                    .text_color(Color32::WHITE)
                                    .hint_text(t("settings.arguments_hint")),
                                );
                            }
                            ui.separator();
                            ui.checkbox(
                                &mut self.create_launch_settings.tl_skin_cape,
                                t("pack.settings.enable_tl_skin_cape"),
                            );
                            if self.create_launch_settings.tl_skin_cape
                                && self.active_ely_account().is_some()
                            {
                                ui.colored_label(
                                    Color32::from_rgb(156, 100, 34),
                                    t("skin.warning.ely_overlap"),
                                );
                            }
                            if let Some(progress) = &self.install_progress {
                                ui.separator();
                                let progress_message = format!(
                                    "{} · {}/{} · {}",
                                    progress.stage,
                                    progress.completed,
                                    progress.total,
                                    progress.detail
                                );
                                show_scroll_message(
                                    ui,
                                    ("create-progress", window_id),
                                    Some(&progress_message),
                                    MUTED,
                                    false,
                                );
                                ui.add(
                                    egui::ProgressBar::new(progress.fraction.clamp(0.0, 1.0))
                                        .show_percentage(),
                                );
                                if progress.stage == t("progress.stage.cf_manual_download") {
                                    let mut details = progress.detail.splitn(4, '|');
                                    let url = details.next().unwrap_or_default();
                                    let filename = details.next().unwrap_or_default();
                                    let downloads = details.next().unwrap_or_default();
                                    let reason = details.next().unwrap_or_default();
                                    ui.colored_label(
                                        Color32::from_rgb(177, 120, 46),
                                        t("import.cf_manual_instructions"),
                                    );
                                    if !filename.is_empty() && !downloads.is_empty() {
                                        ui.label(tf!(
                                            "import.cf_manual_save_path",
                                            file = filename,
                                            folder = downloads
                                        ));
                                    }
                                    if !reason.is_empty() {
                                        ui.label(RichText::new(reason).size(11.0).color(MUTED));
                                    }
                                    if !url.is_empty()
                                        && ui
                                            .button(tf!("import.open_file_page", file = filename))
                                            .clicked()
                                    {
                                        open_cf_page = Some(url.to_owned());
                                    }
                                    if ui.button(t("import.choose_downloaded_file")).clicked() {
                                        choose_manual_file = true;
                                    }
                                } else {
                                    ui.label(
                                        RichText::new(&progress.detail).size(11.0).color(MUTED),
                                    );
                                }
                            }
                            show_scroll_message(
                                ui,
                                ("create-install-error", window_id),
                                self.create_install_error.as_deref(),
                                Color32::DARK_RED,
                                true,
                            );
                            ui.separator();
                            if self.mrpack_preview.is_none() && !is_modrinth {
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
            let discard_decision = if confirm_discard_open {
                unsaved_changes_confirmation(
                    ui.ctx(),
                    egui::Id::unique(("create-discard-unsaved-confirmation", window_id)),
                )
            } else {
                None
            };
            let discard_confirmed = discard_decision == Some(true);
            let discard_cancelled = discard_decision == Some(false);
            (
                close_requested,
                minimized,
                create,
                choose_mrpack,
                discard_confirmed,
                discard_cancelled,
                install_mrpack,
                install_modrinth,
                cancel_import,
                cancel_install,
                close,
                open_settings,
                open_cf_page,
                browse_java,
                reset_java,
                choose_manual_file,
            )
        });
        if let Some(window) = self.create_windows.get_mut(&window_id) {
            window.minimized = minimized;
        }
        let close = close || close_requested;
        if open_settings {
            self.open_settings_window(ctx);
        }
        if let Some(url) = open_cf_page {
            match ely::open_url(&url) {
                Ok(()) => {
                    self.create_install_error = None;
                    if let Some(window) = self.create_windows.get_mut(&window_id) {
                        window.install_error = None;
                    }
                }
                Err(error) => {
                    let message = tf!("import.error.open_cf_page", error = error);
                    self.set_create_window_error(window_id, message.clone());
                    self.status = Some((message.clone(), true));
                    self.push_console(message, true);
                    self.focus_create_window(ctx, window_id);
                }
            }
        }
        if browse_java {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Java", &["exe"])
                .pick_file()
            {
                self.create_launch_settings.java_path = Some(path);
            }
        }
        if reset_java {
            self.create_launch_settings.java_path = None;
        }
        if choose_manual_file {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("CurseForge mod files", &["jar", "zip"])
                .pick_file()
            {
                if let Some(window) = self.create_windows.get(&window_id) {
                    if let Ok(mut selected) = window.manual_download_path.lock() {
                        *selected = Some(path.clone());
                        self.status = Some((
                            tf!("import.manual_file_selected", file = path.display()),
                            false,
                        ));
                    }
                }
            }
        }
        if cancel_import && !self.install_busy {
            self.cancel_import_selection();
            ctx.send_viewport_cmd_to(
                create_viewport_id(window_id),
                egui::ViewportCommand::InnerSize(Vec2::new(650.0, 590.0)),
            );
        }
        if cancel_install {
            self.cancel_current_install();
        }
        if choose_mrpack {
            self.choose_mrpack(window_id, ctx);
        }
        if install_mrpack {
            self.start_mrpack_install(window_id, ctx);
        } else if install_modrinth {
            self.start_modrinth_install(window_id, ctx);
        } else if create {
            self.start_install(window_id, ctx);
        }
        if discard_cancelled {
            if let Some(window) = self.create_windows.get_mut(&window_id) {
                window.discard_confirmation_open = false;
            }
        }
        if discard_confirmed && !self.install_busy {
            if let Some(window) = self.create_windows.get_mut(&window_id) {
                window.discard_confirmation_open = false;
            }
            return true;
        }
        if close && !self.install_busy {
            return true;
        }
        if close_requested && !self.install_busy {
            let dirty = !self.create_name.trim().is_empty()
                || self.selected_loader != 0
                || self.selected_game_version != 0
                || self.selected_loader_version != 0
                || self.create_launch_settings != launcher::PackLaunchSettings::default()
                || !self.import_include_saves
                || !self.import_include_options
                || self.mrpack_path.is_some()
                || self.modrinth_source.is_some();
            if dirty {
                ctx.send_viewport_cmd_to(
                    create_viewport_id(window_id),
                    egui::ViewportCommand::CancelClose,
                );
                if let Some(window) = self.create_windows.get_mut(&window_id) {
                    window.discard_confirmation_open = true;
                }
                return false;
            }
            return true;
        }
        if close_requested && self.install_busy {
            ctx.send_viewport_cmd_to(
                create_viewport_id(window_id),
                egui::ViewportCommand::CancelClose,
            );
        }
        false
    }
}
