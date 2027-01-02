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

const ICON_TEXTURE_OPTIONS: egui::TextureOptions =
    egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));

pub(super) fn decode_embedded_image(bytes: &[u8], name: &str) -> image::RgbaImage {
    match image::load_from_memory(bytes) {
        Ok(image) => image.to_rgba8(),
        Err(error) => {
            eprintln!("Could not decode embedded {name} image: {error}");
            image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 0]))
        }
    }
}

pub(super) fn format_bytes(bytes: u64) -> String {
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

pub(super) fn spawn_reader<R: Read + Send + 'static>(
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

pub(super) fn load_icon(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let rgba = decode_embedded_image(bytes, name);
    let [width, height] = [rgba.width() as usize, rgba.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied([width, height], rgba.as_raw());
    ctx.load_texture(name, color_image, ICON_TEXTURE_OPTIONS)
}

pub(super) fn load_tinted_icon(
    ctx: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> egui::TextureHandle {
    let rgba = decode_embedded_image(bytes, name);
    let [width, height] = [rgba.width() as usize, rgba.height() as usize];
    let white_with_alpha: Vec<u8> = rgba
        .pixels()
        .flat_map(|pixel| [255, 255, 255, pixel[3]])
        .collect();
    let color_image = egui::ColorImage::from_rgba_unmultiplied([width, height], &white_with_alpha);
    ctx.load_texture(name, color_image, ICON_TEXTURE_OPTIONS)
}

pub(super) fn load_modrinth_icon_variants(
    ctx: &egui::Context,
    bytes: &[u8],
) -> (egui::TextureHandle, egui::TextureHandle) {
    let rgba = decode_embedded_image(bytes, "Modrinth icon");
    let [width, height] = [rgba.width() as usize, rgba.height() as usize];
    let normal = egui::ColorImage::from_rgba_unmultiplied([width, height], rgba.as_raw());
    let lightened_pixels: Vec<u8> = rgba
        .pixels()
        .flat_map(|pixel| {
            let [r, g, b, a] = pixel.0;
            let lighten =
                |channel: u8| (channel as u16 + ((255u16 - channel as u16) * 22 + 50) / 100) as u8;
            [lighten(r), lighten(g), lighten(b), a]
        })
        .collect();
    let lightened = egui::ColorImage::from_rgba_unmultiplied([width, height], &lightened_pixels);
    (
        ctx.load_texture("modrinth", normal, ICON_TEXTURE_OPTIONS),
        ctx.load_texture("modrinth-hover", lightened, ICON_TEXTURE_OPTIONS),
    )
}

pub(super) fn draw_modrinth_button(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    hover_texture: &egui::TextureHandle,
    label: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(70.0, 57.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    let pressed = response.is_pointer_button_down_on();
    let hovered = response.hovered();
    let active_texture = if hovered { hover_texture } else { texture };
    let icon_size = if pressed { 20.7 } else { 23.0 };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 17.0),
        Vec2::splat(icon_size),
    );
    let painter = ui.painter();
    painter.image(
        active_texture.id(),
        icon_rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 9.0),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.5),
        if hovered { Color32::WHITE } else { TEXT },
    );
    response.clicked()
}

pub(super) fn draw_icon_action(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    label: &str,
    fill: Color32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(70.0, 57.0), egui::Sense::click());
    let painter = ui.painter();
    let background = if response.hovered() {
        Color32::from_rgba_unmultiplied(43, 91, 112, 220)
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

pub(super) fn draw_info_button(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    tooltip: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
        );
    }
    ui.painter().image(
        texture.id(),
        egui::Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    response.clicked()
}

pub(super) fn draw_microsoft_sign_in_button(
    ui: &mut egui::Ui,
    icon: &egui::TextureHandle,
    label: &str,
    tooltip: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(92.0, 36.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let fill = if response.is_pointer_button_down_on() {
        Color32::from_rgb(229, 229, 229)
    } else if response.hovered() {
        Color32::from_rgb(245, 245, 245)
    } else {
        Color32::WHITE
    };
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::ZERO, fill);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::ZERO,
        Stroke::new(1.0, Color32::from_rgb(138, 138, 138)),
        egui::StrokeKind::Inside,
    );
    painter.image(
        icon.id(),
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + 17.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.text(
        egui::pos2(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        Color32::from_rgb(91, 91, 91),
    );
    response.clicked()
}

pub(super) fn draw_ely_button(
    ui: &mut egui::Ui,
    tooltip: &str,
    icon: &egui::TextureHandle,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::click());
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip);
    let painter = ui.painter();
    let icon_rect = egui::Rect::from_center_size(rect.center(), Vec2::splat(23.0));
    painter.image(
        icon.id(),
        icon_rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    response.clicked()
}

pub(super) fn draw_create_button(ui: &mut egui::Ui) -> bool {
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

fn selected_first_packs<'a>(packs: &'a [ModpackInfo], selected: &str) -> Vec<&'a ModpackInfo> {
    let mut ordered = Vec::with_capacity(packs.len());
    if let Some(active) = packs.iter().find(|pack| pack.id == selected) {
        ordered.push(active);
    }
    ordered.extend(packs.iter().filter(|pack| pack.id != selected));
    ordered
}

pub(super) fn draw_pack_combo(
    ui: &mut egui::Ui,
    minecraft_dir: &std::path::Path,
    selected: &mut String,
    packs: &[ModpackInfo],
    settings_icon: &egui::TextureHandle,
    tlskincape_icon: &egui::TextureHandle,
) -> Option<String> {
    const PACK_TEXT_LEFT_PADDING: f32 = 8.0;
    const PACK_TEXT_SIZE: f32 = 12.0;

    let button_size = Vec2::new(190.0, 36.0);
    let (button_rect, _) = ui.allocate_exact_size(button_size, egui::Sense::hover());
    let popup_id = ui.make_persistent_id("pack-list-popup");
    let popup_was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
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
    let local_popup_anchor = button_rect.left_top();
    let popup_anchor = ui
        .ctx()
        .layer_transform_to_global(toggle_response.layer_id)
        .map(|transform| transform * local_popup_anchor)
        .unwrap_or(local_popup_anchor);
    let button_label = if selected_exists {
        selected.as_str()
    } else {
        t("main.no_packs")
    };
    if !popup_was_open {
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
        let button_text_rect = egui::Rect::from_min_max(
            egui::pos2(
                button_rect.left() + PACK_TEXT_LEFT_PADDING,
                button_rect.top(),
            ),
            egui::pos2(
                button_rect.right() - controls_width - 18.0,
                button_rect.bottom(),
            ),
        );
        painter.with_clip_rect(button_text_rect).text(
            egui::pos2(
                button_rect.left() + PACK_TEXT_LEFT_PADDING,
                button_rect.center().y,
            ),
            Align2::LEFT_CENTER,
            button_label,
            egui::FontId::proportional(PACK_TEXT_SIZE),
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
    }
    let mut settings_requested = if gear_response.clicked() && selected_exists {
        Some(selected.clone())
    } else {
        None
    };
    egui::Popup::menu(&toggle_response)
        .id(popup_id)
        .at_position(popup_anchor)
        .align(egui::RectAlign::BOTTOM_START)
        .width(button_rect.width())
        .gap(0.0)
        .frame(
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(11, 13, 19, 238))
                .stroke(Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(8))
                .shadow(egui::Shadow::NONE)
                .inner_margin(egui::Margin::same(0)),
        )
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|popup_ui| {
            popup_ui.visuals_mut().window_fill = Color32::from_rgba_unmultiplied(11, 13, 19, 238);
            popup_ui.visuals_mut().panel_fill = Color32::from_rgba_unmultiplied(11, 13, 19, 238);
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .content_margin(egui::Margin::same(0))
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
                )
                .auto_shrink([false, true])
                .show(popup_ui, |popup_ui| {
                    popup_ui.spacing_mut().item_spacing.y = 1.0;
                    let ordered_packs = selected_first_packs(packs, selected);
                    for (index, pack) in ordered_packs.into_iter().enumerate() {
                        let has_skin = versions::has_tl_skin_cape_support(minecraft_dir, &pack.id);
                        let width = popup_ui.available_width().max(button_rect.width());
                        let (row_rect, _) = popup_ui.allocate_exact_size(
                            Vec2::new(width, button_size.y),
                            egui::Sense::hover(),
                        );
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
                            PANEL_LIGHT
                        } else {
                            Color32::from_rgba_unmultiplied(11, 13, 19, 170)
                        };
                        let row_corner_radius = match (index == 0, index + 1 == packs.len()) {
                            (true, true) => egui::CornerRadius::same(8),
                            (true, false) => egui::CornerRadius {
                                nw: 8,
                                ne: 8,
                                sw: 0,
                                se: 0,
                            },
                            (false, true) => egui::CornerRadius {
                                nw: 0,
                                ne: 0,
                                sw: 8,
                                se: 8,
                            },
                            (false, false) => egui::CornerRadius::ZERO,
                        };
                        let row_painter = popup_ui.painter();
                        row_painter.rect_filled(row_rect, row_corner_radius, row_fill);
                        let text_rect = egui::Rect::from_min_max(
                            egui::pos2(row_rect.left() + PACK_TEXT_LEFT_PADDING, row_rect.top()),
                            egui::pos2(row_rect.right() - row_controls_width, row_rect.bottom()),
                        );
                        row_painter.with_clip_rect(text_rect).text(
                            egui::pos2(
                                row_rect.left() + PACK_TEXT_LEFT_PADDING,
                                row_rect.center().y,
                            ),
                            Align2::LEFT_CENTER,
                            &pack.id,
                            egui::FontId::proportional(PACK_TEXT_SIZE),
                            if row_selected || row_hovered {
                                Color32::WHITE
                            } else {
                                MUTED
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

pub(super) fn selected_games(catalog: &Catalog, loader_index: usize) -> Vec<GameVersion> {
    let Some(loader) = catalog.loader_types.get(loader_index) else {
        return Vec::new();
    };
    catalog
        .game_versions
        .get(&loader.id)
        .cloned()
        .unwrap_or_default()
}

fn natural_version_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let left = left.as_bytes();
    let right = right.as_bytes();
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left.len() && right_index < right.len() {
        if left[left_index].is_ascii_digit() && right[right_index].is_ascii_digit() {
            let left_start = left_index;
            let right_start = right_index;
            while left_index < left.len() && left[left_index].is_ascii_digit() {
                left_index += 1;
            }
            while right_index < right.len() && right[right_index].is_ascii_digit() {
                right_index += 1;
            }
            let left_number = &left[left_start..left_index];
            let right_number = &right[right_start..right_index];
            let left_significant = left_number
                .iter()
                .position(|digit| *digit != b'0')
                .map(|index| &left_number[index..])
                .unwrap_or(&left_number[left_number.len()..]);
            let right_significant = right_number
                .iter()
                .position(|digit| *digit != b'0')
                .map(|index| &right_number[index..])
                .unwrap_or(&right_number[right_number.len()..]);
            match left_significant
                .len()
                .cmp(&right_significant.len())
                .then_with(|| left_significant.cmp(right_significant))
            {
                Ordering::Equal => {}
                ordering => return ordering,
            }
        } else {
            match left[left_index]
                .to_ascii_lowercase()
                .cmp(&right[right_index].to_ascii_lowercase())
            {
                Ordering::Equal => {
                    left_index += 1;
                    right_index += 1;
                }
                ordering => return ordering,
            }
        }
    }
    left.len().cmp(&right.len())
}

pub(super) fn with_vanilla_entry(mut catalog: Catalog) -> Catalog {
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
        games.sort_by(|left, right| natural_version_cmp(&right.name, &left.name));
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

pub(super) fn with_optifine_installer_entry(mut catalog: Catalog) -> Catalog {
    if !catalog
        .loader_types
        .iter()
        .any(|loader| loader.id == versions::OPTIFINE_INSTALLER_LOADER_ID)
    {
        let vanilla_versions = catalog.game_versions.get(&0).cloned().unwrap_or_default();
        catalog.loader_types.push(LoaderType {
            id: versions::OPTIFINE_INSTALLER_LOADER_ID,
            name: t("create.optifine_installer_loader").to_owned(),
        });
        catalog
            .game_versions
            .insert(versions::OPTIFINE_INSTALLER_LOADER_ID, vanilla_versions);
    }
    catalog
}

pub(super) fn game_selection_label(game: &GameVersion) -> String {
    game.name.clone()
}

pub(super) fn dialog_button(ui: &mut egui::Ui, label: &str, fill: Color32) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).strong().color(Color32::WHITE))
            .fill(fill)
            .min_size(Vec2::new(92.0, 34.0)),
    )
    .clicked()
}

pub(super) fn with_white_input(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        add_contents(ui);
    });
}

pub(super) fn with_visible_slider(ui: &mut egui::Ui, add_slider: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(77, 89, 105);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(90, 105, 124);
        visuals.widgets.active.bg_fill = Color32::from_rgb(90, 105, 124);
        visuals.widgets.inactive.fg_stroke.width = 2.0;
        visuals.widgets.hovered.fg_stroke.width = 2.5;
        visuals.widgets.active.fg_stroke.width = 2.5;
        visuals.selection.bg_fill = Color32::from_rgb(60, 164, 190);
        add_slider(ui);
    });
}

fn should_scroll_to_message(
    previous: Option<&str>,
    current: Option<&str>,
    scroll_on_change: bool,
) -> bool {
    current.is_some_and(|current| {
        previous.is_none() || (scroll_on_change && previous != Some(current))
    })
}

pub(super) fn show_scroll_message(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    message: Option<&str>,
    color: Color32,
    scroll_on_change: bool,
) {
    let id = ui.make_persistent_id(("scroll-message", id_salt));
    let previous = ui.ctx().data(|data| data.get_temp::<String>(id));
    if should_scroll_to_message(previous.as_deref(), message, scroll_on_change) {
        if let Some(message) = message {
            let response = ui.colored_label(color, message);
            ui.scroll_to_rect(response.rect, Some(Align::Center));
        }
    } else if let Some(message) = message {
        ui.colored_label(color, message);
    }
    if let Some(message) = message {
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, message.to_owned()));
    } else {
        ui.ctx().data_mut(|data| data.remove_temp::<String>(id));
    }
}

pub(super) fn memory_slider(ui: &mut egui::Ui, memory_mb: &mut u32) {
    let max_memory = launcher::max_memory_mb();
    let presets = launcher::memory_presets(max_memory);
    let mut selected = presets
        .iter()
        .enumerate()
        .min_by_key(|(_, preset)| preset.abs_diff(*memory_mb))
        .map(|(index, _)| index as u32)
        .unwrap_or_default();
    let width_fraction = if max_memory >= 131_072 {
        0.68
    } else if max_memory >= 65_536 {
        0.58
    } else if max_memory >= 32_768 {
        0.46
    } else if max_memory > 16_384 {
        0.36
    } else {
        0.28
    };
    let slider_width = (ui.available_width() * width_fraction)
        .max(150.0)
        .min(ui.available_width());
    ui.horizontal(|ui| {
        with_visible_slider(ui, |ui| {
            ui.add_sized(
                [slider_width, 36.0],
                egui::Slider::new(&mut selected, 0..=(presets.len() - 1) as u32)
                    .integer()
                    .show_value(false),
            );
        });
        *memory_mb = presets[selected as usize];
        ui.label(
            RichText::new(format!("{}{}", memory_mb, t("common.mb_suffix")))
                .size(16.0)
                .strong()
                .color(TEXT),
        );
    });
}

pub(super) fn set_light_controls(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = LIGHT;
    visuals.window_fill = LIGHT;
    visuals.extreme_bg_color = Color32::from_rgb(10, 12, 17);
    visuals.text_edit_bg_color = Some(Color32::from_rgba_unmultiplied(10, 12, 18, 232));
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(235, 242, 255, 44));
    visuals.window_corner_radius = egui::CornerRadius::same(12);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke.color = TEXT;
    visuals.widgets.inactive.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 230, 245, 42));
    visuals.widgets.hovered.bg_fill = PANEL_LIGHT;
    visuals.widgets.hovered.fg_stroke.color = Color32::WHITE;
    visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(235, 242, 255, 86));
    visuals.widgets.active.bg_fill = PINK;
    visuals.widgets.active.fg_stroke.color = Color32::WHITE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, PINK_LIGHT);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
        &mut visuals.widgets.noninteractive,
    ] {
        widget.corner_radius = egui::CornerRadius::same(8);
    }
    visuals.selection.bg_fill = PINK;
}

pub(super) fn load_modrinth_font_fallbacks(ctx: &egui::Context) {
    let Some(windows_dir) = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot"))
    else {
        return;
    };
    let fonts_dir = PathBuf::from(windows_dir).join("Fonts");
    let candidates = [
        ("modrinth-symbols", "seguisym.ttf"),
        ("modrinth-cjk-sc", "msyh.ttc"),
        ("modrinth-cjk-jp", "YuGothR.ttc"),
        ("modrinth-cjk-kr", "malgun.ttf"),
    ];
    let mut definitions = egui::FontDefinitions::default();
    let mut loaded_any = false;
    for (name, filename) in candidates {
        let path = fonts_dir.join(filename);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        definitions
            .font_data
            .insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            definitions
                .families
                .entry(family)
                .or_default()
                .push(name.to_owned());
        }
        loaded_any = true;
    }
    if loaded_any {
        ctx.set_fonts(definitions);
    }
}

pub(super) fn set_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = LIGHT;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.extreme_bg_color = Color32::from_rgb(10, 12, 17);
    visuals.text_edit_bg_color = Some(Color32::from_rgba_unmultiplied(10, 12, 18, 232));
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(235, 242, 255, 44));
    visuals.window_corner_radius = egui::CornerRadius::same(12);
    visuals.menu_corner_radius = egui::CornerRadius::same(10);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke.color = TEXT;
    visuals.widgets.inactive.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 230, 245, 42));
    visuals.widgets.hovered.bg_fill = PANEL_LIGHT;
    visuals.widgets.hovered.fg_stroke.color = Color32::WHITE;
    visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(235, 242, 255, 86));
    visuals.widgets.active.bg_fill = PINK;
    visuals.widgets.active.fg_stroke.color = Color32::WHITE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, PINK_LIGHT);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
        &mut visuals.widgets.noninteractive,
    ] {
        widget.corner_radius = egui::CornerRadius::same(8);
    }
    visuals.selection.bg_fill = PINK;
    ctx.set_visuals(visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.visuals.window_fill = LIGHT;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_message_requests_follow_new_messages_without_fighting_manual_scroll() {
        assert!(should_scroll_to_message(None, Some("failed"), false));
        assert!(!should_scroll_to_message(
            Some("failed"),
            Some("failed"),
            true
        ));
        assert!(should_scroll_to_message(
            Some("failed"),
            Some("new failure"),
            true
        ));
        assert!(!should_scroll_to_message(
            Some("progress 10%"),
            Some("progress 20%"),
            false
        ));
        assert!(!should_scroll_to_message(Some("failed"), None, true));
    }

    #[test]
    fn invalid_embedded_image_uses_a_transparent_fallback() {
        let image = decode_embedded_image(b"not an image", "test icon");
        assert_eq!(image.dimensions(), (1, 1));
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 0]);
    }

    #[test]
    fn selected_modpack_is_first_and_other_packs_keep_their_order() {
        let packs = vec![
            ModpackInfo {
                id: "1.20.1".to_owned(),
            },
            ModpackInfo {
                id: "1.20.1-forge".to_owned(),
            },
            ModpackInfo {
                id: "1.21.1".to_owned(),
            },
        ];

        let ids = selected_first_packs(&packs, "1.20.1-forge")
            .into_iter()
            .map(|pack| pack.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(ids, ["1.20.1-forge", "1.20.1", "1.21.1"]);
    }

    #[test]
    fn missing_selected_modpack_keeps_natural_order() {
        let packs = vec![
            ModpackInfo {
                id: "1.20.1".to_owned(),
            },
            ModpackInfo {
                id: "1.21.1".to_owned(),
            },
        ];

        let ids = selected_first_packs(&packs, "missing")
            .into_iter()
            .map(|pack| pack.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(ids, ["1.20.1", "1.21.1"]);
    }

    #[test]
    fn embedded_about_icon_is_a_valid_png() {
        let icon = image::load_from_memory(include_bytes!("../icons/info.png"))
            .expect("embedded about icon should decode as PNG");
        assert!(icon.width() > 0);
        assert!(icon.height() > 0);
    }

    #[test]
    fn embedded_modrinth_icon_is_a_valid_image() {
        let icon = image::load_from_memory(include_bytes!("../icons/modrinth.png"))
            .expect("embedded Modrinth icon should decode");
        assert!(icon.width() > 0);
        assert!(icon.height() > 0);
    }

    #[test]
    fn embedded_microsoft_logo_is_a_valid_image() {
        let logo = image::load_from_memory(include_bytes!("../icons/mslogo.png"))
            .expect("embedded Microsoft logo should decode");
        assert!(logo.width() > 0);
        assert!(logo.height() > 0);
    }

    #[test]
    fn vanilla_catalog_versions_sort_by_numeric_version_segments_descending() {
        let catalog = Catalog {
            loader_types: vec![LoaderType {
                id: 1,
                name: "Forge".to_owned(),
            }],
            game_versions: HashMap::from([(
                1,
                ["1.9.4", "26.1.1", "1.20.4", "1.8.9", "26.2", "1.21.1"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| GameVersion {
                        id: index as u64,
                        name: name.to_owned(),
                    })
                    .collect(),
            )]),
        };

        let catalog = with_vanilla_entry(catalog);
        let names = catalog.game_versions[&0]
            .iter()
            .map(|version| version.name.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            ["26.2", "26.1.1", "1.21.1", "1.20.4", "1.9.4", "1.8.9"]
        );
    }

    #[test]
    fn natural_version_comparison_orders_numeric_components_not_lexically() {
        assert!(natural_version_cmp("1.20.4", "1.9.4").is_gt());
        assert!(natural_version_cmp("26.2", "26.1.11").is_gt());
        assert!(natural_version_cmp("1.8.9", "1.8.10").is_lt());
    }
}
