use super::components::{centered_column, format_count, open_folder_in_explorer, pluralize};
use super::qr;
use super::widgets::{
    alert_banner, compact_primary_button, ghost_button, hairline_divider, mono, paint_status_dot,
    pill_tag, secondary_button, semibold, surface_panel, Palette,
};
use super::JustMoveItApp;
use crate::model::format_bytes;
use crate::system::allow_wifi_drop_firewall;
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Shape, Ui, Vec2};

impl JustMoveItApp {
    pub(super) fn render_wifi_files(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        centered_column(ui, 840.0, |ui| {
            let active = self.wifi_server.is_some();

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(semibold("Wi-Fi Files", 22.0, pal.ink));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Send photos, videos, or documents from iPhone Safari on the same Wi-Fi.",
                        )
                        .size(13.0)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let clicked = if active {
                        secondary_button(ui, "Stop Server", pal, 36.0)
                    } else {
                        compact_primary_button(
                            ui,
                            "Start Wi-Fi Drop",
                            Vec2::new(148.0, 36.0),
                            pal,
                        )
                    };
                    if clicked {
                        self.toggle_wifi_server(ctx);
                    }
                });
            });

            ui.add_space(16.0);

            let mut switch_ip: Option<String> = None;

            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());

                if let Some(err) = &self.wifi_error {
                    alert_banner(ui, err, pal.danger_soft, pal.danger);
                    ui.add_space(12.0);
                }

                if let Some(srv) = &self.wifi_server {
                    let info = srv.info.clone();
                    ui.horizontal(|ui| {
                        qr::paint_qr(ui, &info.url, 172.0);
                        ui.add_space(20.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                paint_status_dot(ui, pal.accent);
                                ui.label(semibold("Listening on local Wi-Fi", 12.5, pal.accent));
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(mono(&info.short_url, 16.0, pal.ink).strong());
                                // Show network adapter switcher ONLY when 2+ live IPv4 adapters exist (WSL/VPN/Ethernet)
                                if info.adapters.len() > 1 {
                                    ui.add_space(6.0);
                                    let cur_label = info
                                        .adapters
                                        .iter()
                                        .find(|a| a.ip == info.active_ip)
                                        .map(|a| {
                                            if a.is_virtual {
                                                format!("{} (Virtual)", a.name)
                                            } else {
                                                a.name.clone()
                                            }
                                        })
                                        .unwrap_or_else(|| info.active_ip.clone());
                                    egui::ComboBox::from_id_salt("wifi_adapter_picker")
                                        .selected_text(
                                            RichText::new(cur_label).size(11.5).color(pal.muted),
                                        )
                                        .show_ui(ui, |ui| {
                                            for adapter in &info.adapters {
                                                let sel = adapter.ip == info.active_ip;
                                                let tag = if adapter.is_virtual {
                                                    " (Virtual)"
                                                } else {
                                                    ""
                                                };
                                                let row_lbl = format!(
                                                    "{}{} — {}",
                                                    adapter.name, tag, adapter.ip
                                                );
                                                if ui.selectable_label(sel, row_lbl).clicked()
                                                    && !sel
                                                {
                                                    switch_ip = Some(adapter.ip.clone());
                                                }
                                            }
                                        });
                                }
                            });
                            ui.add_space(12.0);
                            ui.label(RichText::new("Session PIN").size(11.5).color(pal.dim));
                            let formatted_pin = if info.pin.len() == 6 {
                                format!("{} · {}", &info.pin[..3], &info.pin[3..])
                            } else {
                                info.pin.clone()
                            };
                            ui.label(mono(formatted_pin, 30.0, pal.ink).strong());
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                if secondary_button(ui, "Copy Direct Link", pal, 30.0) {
                                    ctx.copy_text(info.url.clone());
                                    self.notify(ctx, "Wi-Fi link copied", false);
                                }
                                if secondary_button(ui, "Allow in Windows Firewall", pal, 30.0) {
                                    match allow_wifi_drop_firewall() {
                                        Ok(()) => self.notify(
                                            ctx,
                                            "Private-network firewall rule added",
                                            false,
                                        ),
                                        Err(e) => self.notify(ctx, e, true),
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Saving to").size(11.5).color(pal.dim));
                                let dest_str = self.config.destination_dir.to_string_lossy();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(dest_str.as_ref())
                                            .size(12.0)
                                            .color(pal.muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(dest_str.as_ref());
                            });
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "If Safari won't load, verify Windows Wi-Fi network profile is set to Private.",
                                )
                                .size(11.0)
                                .color(pal.dim),
                            );
                            if !info.lan_ip_detected {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "No Wi-Fi/LAN IP detected (showing 127.0.0.1). Connect PC and iPhone to the same Wi-Fi, then restart Wi-Fi Drop.",
                                    )
                                    .size(11.5)
                                    .color(pal.caution),
                                );
                            }
                        });
                    });
                } else if ui.available_width() < 560.0 {
                    for (idx, (heading, desc)) in [
                        ("1. Start Server", "Creates a private LAN address and 6-digit PIN."),
                        ("2. Scan QR on iPhone", "Point iPhone Camera at the code — zero app install."),
                        ("3. Auto-Sorted", "Files land directly in your numbered month archive."),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if idx > 0 {
                            ui.add_space(8.0);
                            hairline_divider(ui, pal);
                            ui.add_space(8.0);
                        }
                        ui.label(semibold(heading, 13.5, pal.ink));
                        ui.add_space(2.0);
                        ui.label(RichText::new(desc).size(12.5).color(pal.muted));
                    }
                } else {
                    ui.columns(3, |cols| {
                        for (idx, (heading, desc)) in [
                            ("1. Start Server", "Creates a private LAN address and 6-digit PIN."),
                            ("2. Scan QR on iPhone", "Point iPhone Camera at the code — zero app install."),
                            ("3. Auto-Sorted", "Files land directly in your numbered month archive."),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            cols[idx].vertical(|ui| {
                                ui.label(semibold(heading, 13.5, pal.ink));
                                ui.add_space(4.0);
                                ui.label(RichText::new(desc).size(12.5).color(pal.muted));
                            });
                        }
                    });
                }
            });

            if let Some(ip) = switch_ip {
                if let Some(srv) = &mut self.wifi_server {
                    srv.select_adapter_ip(&ip);
                    self.notify(ctx, format!("QR switched to {ip}"), false);
                }
            }

            if !self.wifi_received.is_empty() {
                ui.add_space(14.0);
                let mut clear_received = false;
                let total_received_bytes: u64 = self.wifi_received.iter().map(|f| f.size).sum();
                surface_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(semibold("Received this session", 15.0, pal.ink));
                        ui.label(mono(
                            format!(
                                "{} {} · {}",
                                format_count(self.wifi_received.len()),
                                pluralize(self.wifi_received.len(), "file", "files"),
                                format_bytes(total_received_bytes)
                            ),
                            12.0,
                            pal.muted,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ghost_button(ui, "Clear list", pal.muted, pal, 24.0) {
                                clear_received = true;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    for (idx, f) in self.wifi_received.iter().enumerate() {
                        if idx > 0 {
                            hairline_divider(ui, pal);
                        }
                        // Paint hover fill BEHIND row text via Shape::Noop
                        let bg_idx = ui.painter().add(Shape::Noop);
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(34.0);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("Open").size(11.5).color(pal.accent));
                                ui.label(mono(format_bytes(f.size), 12.0, pal.muted));
                                if f.duplicate {
                                    pill_tag(ui, "Already saved", pal.muted, pal);
                                }
                                pill_tag(ui, &f.relative_folder, pal.accent, pal);
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(
                                        egui::Label::new(semibold(&f.name, 13.0, pal.ink))
                                            .truncate(),
                                    );
                                });
                            });
                        });
                        if let Some(dir) = f.saved_path.parent() {
                            let click = ui
                                .interact(
                                    row.response.rect,
                                    row.response.id.with(("wifi_open", idx)),
                                    Sense::click(),
                                )
                                .on_hover_text(dir.display().to_string());
                            if click.hovered() {
                                ui.painter().set(
                                    bg_idx,
                                    Shape::rect_filled(
                                        row.response.rect.expand2(Vec2::new(4.0, 0.0)),
                                        CornerRadius::same(6),
                                        pal.surface_hover.gamma_multiply(0.75),
                                    ),
                                );
                            }
                            if click
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                open_folder_in_explorer(dir);
                            }
                        }
                    }
                });
                if clear_received {
                    self.wifi_received.clear();
                }
            }
        });
    }
}
