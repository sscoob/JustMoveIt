use super::components::{
    centered_column, format_count, open_folder_in_explorer, pluralize, render_folder_plan_rows,
    render_progress_panel, render_summary_banner, segmented_option,
};
use super::widgets::{
    alert_banner, compact_primary_button, filter_chip, ghost_button, hairline_divider, mono,
    paint_media_mix_bar, paint_progress_bar, paint_standby_emblem, paint_status_dot,
    paint_storage_reclaim_bar, primary_cta, secondary_button, semibold, surface_panel, Palette,
};
use super::{JustMoveItApp, Tab};
use crate::model::{
    format_bytes, format_duration, AgeFilter, CustomDateMode, DeviceState, ScanProgress,
    TransferMode,
};
use eframe::egui::{self, Align, CornerRadius, Frame, Layout, Margin, RichText, TextEdit, Ui, Vec2};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

impl JustMoveItApp {
    pub(super) fn render_usb_sync(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        // STATE 1: LIVE TRANSFER IN PROGRESS (focused centered studio view)
        if let Some(p) = self.progress.clone() {
            let mut stop_now = false;
            centered_column(ui, 720.0, |ui| {
                stop_now = render_progress_panel(
                    ui,
                    &p,
                    &self.usb_speed,
                    self.config.mode == TransferMode::MoveAndFreeSpace,
                    false,
                    pal,
                );
            });
            if stop_now {
                self.worker.cancel_flag.store(true, Ordering::Relaxed);
            }
            return;
        }

        // STATE 2: SCANNING IPHONE (focused centered progress view)
        if self.scanning {
            let sp: ScanProgress = self.scan_progress.clone();
            let avail_h = ui.available_height();
            let top_pad = ((avail_h - 240.0) * 0.28).max(16.0);
            ui.add_space(top_pad);
            centered_column(ui, 560.0, |ui| {
                surface_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(semibold("Scanning iPhone", 19.0, pal.ink));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, "Cancel", pal, 28.0) {
                                self.worker.cancel_flag.store(true, Ordering::Relaxed);
                            }
                        });
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label(mono(format_count(sp.items_found), 34.0, pal.ink).strong());
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} found · {}",
                                    pluralize(sp.items_found, "item", "items"),
                                    format_bytes(sp.bytes_found)
                                ))
                                .size(13.0)
                                .color(pal.muted),
                            );
                        });
                    });
                    ui.add_space(14.0);
                    let (frac, left_lbl, right_lbl) = if sp.folders_total > 0 {
                        let f =
                            (sp.folders_scanned as f32 / sp.folders_total as f32).clamp(0.0, 1.0);
                        (
                            Some(f),
                            format!(
                                "{} / {} folders",
                                format_count(sp.folders_scanned),
                                format_count(sp.folders_total)
                            ),
                            format!("{:.0}%", f * 100.0),
                        )
                    } else {
                        (None, sp.stage.clone(), "Scanning".to_string())
                    };
                    paint_progress_bar(
                        ui,
                        frac,
                        pal.accent,
                        pal,
                        Some(&left_lbl),
                        Some(&right_lbl),
                    );
                    if !sp.current_folder.is_empty() {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(mono(&sp.current_folder, 11.5, pal.dim)).truncate(),
                        );
                    }
                });
            });
            return;
        }

        // STATE 3: DISCONNECTED / STANDBY (calm, centered empty state)
        if self.scan.device.is_none() {
            let avail_h = ui.available_height();
            let top_pad = if self.last_summary.is_some() {
                8.0
            } else {
                ((avail_h - 360.0) * 0.30).max(18.0)
            };
            ui.add_space(top_pad);

            centered_column(ui, 540.0, |ui| {
                if let Some(summary) = self.last_summary.clone() {
                    let (dismissed, copied, copied_path) = render_summary_banner(
                        ui,
                        ctx,
                        &summary,
                        &mut self.expand_summary_issues,
                        false,
                        pal,
                    );
                    if copied {
                        self.notify(ctx, "Transfer receipt copied", false);
                    }
                    if copied_path {
                        self.notify(ctx, "Archive folder path copied", false);
                    }
                    if dismissed {
                        self.last_summary = None;
                        self.expand_summary_issues = false;
                    }
                    ui.add_space(14.0);
                }

                let mut switched_archive: Option<PathBuf> = None;
                let mut open_wifi_tab = false;
                let mut do_scan = false;

                surface_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add_space(14.0);

                    ui.vertical_centered(|ui| {
                        paint_standby_emblem(ui, pal);
                        ui.add_space(14.0);
                        ui.label(semibold("Connect your iPhone", 22.0, pal.ink));
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Plug in with USB, unlock your screen, and tap Trust.\nJustMoveIt detects it automatically.",
                            )
                            .size(13.0)
                            .color(pal.muted),
                        );
                        ui.add_space(20.0);

                        if compact_primary_button(
                            ui,
                            "Scan for iPhone",
                            Vec2::new(176.0, 38.0),
                            pal,
                        ) {
                            do_scan = true;
                        }

                        ui.add_space(6.0);
                        if ghost_button(ui, "Or send files over Wi-Fi →", pal.muted, pal, 28.0) {
                            open_wifi_tab = true;
                        }
                    });

                    if let Some(err) = &self.scan_error {
                        ui.add_space(14.0);
                        alert_banner(ui, err, pal.danger_soft, pal.danger);
                    }

                    ui.add_space(16.0);
                    hairline_divider(ui, pal);
                    ui.add_space(12.0);

                    switched_archive = self.render_destination_row(ui, pal);
                });

                if do_scan {
                    self.trigger_scan();
                }
                if open_wifi_tab {
                    self.select_tab(Tab::WifiFiles);
                }
                if let Some(folder) = switched_archive {
                    self.config.record_destination(folder);
                    self.archive_snap = None;
                    self.dup_result = None;
                    self.verify_result = None;
                    self.usb_preview.excluded_folders.clear();
                    self.save_config(ctx);
                    self.recompute_plan();
                }
            });
            return;
        }

        // STATE 4: CONNECTED (Two-column split workbench on wide screens; compact single column below)
        let wide_split =
            ui.available_width() >= 960.0 && !self.scan.folder_plan.is_empty() && !self.plan_pending;
        let max_w = if wide_split { 1220.0 } else { 820.0 };

        centered_column(ui, max_w, |ui| {
            if let Some(summary) = self.last_summary.clone() {
                let (dismissed, copied_receipt, copied_path) = render_summary_banner(
                    ui,
                    ctx,
                    &summary,
                    &mut self.expand_summary_issues,
                    false,
                    pal,
                );
                if copied_receipt {
                    self.notify(ctx, "Transfer receipt copied", false);
                }
                if copied_path {
                    self.notify(ctx, "Archive folder path copied", false);
                }
                if dismissed {
                    self.last_summary = None;
                    self.expand_summary_issues = false;
                }
                ui.add_space(12.0);
            }

            if wide_split {
                let avail = ui.available_width();
                let gap = 18.0;
                let left_w = 576.0_f32.min(avail * 0.50);
                let right_w = (avail - left_w - gap).max(340.0);

                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(left_w);
                            self.render_usb_controls_surface(ui, ctx, pal, true);
                        },
                    );
                    ui.add_space(gap);
                    ui.allocate_ui_with_layout(
                        Vec2::new(right_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(right_w);
                            self.render_usb_preview_surface(ui, pal);
                        },
                    );
                });
            } else {
                self.render_usb_controls_surface(ui, ctx, pal, false);
                if !self.scan.folder_plan.is_empty() && !self.plan_pending {
                    ui.add_space(12.0);
                    self.render_usb_preview_surface(ui, pal);
                }
            }
        });
    }

    fn render_usb_controls_surface(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        pal: &Palette,
        compact_vertical: bool,
    ) {
        let Some(dev) = self.scan.device.clone() else {
            return;
        };

        let mut switch_device_to: Option<String> = None;
        let mut switched_archive: Option<PathBuf> = None;
        let mut trigger_start = false;
        let mut do_refresh = false;

        surface_panel(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            // 1. Device header row
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.transferring && secondary_button(ui, "Refresh", pal, 28.0) {
                        do_refresh = true;
                    }
                    if !self.transferring && self.scan.all_devices.len() > 1 {
                        egui::ComboBox::from_id_salt("usb_device_picker")
                            .selected_text(
                                RichText::new(format!(
                                    "{} devices",
                                    format_count(self.scan.all_devices.len())
                                ))
                                .size(11.5)
                                .color(pal.muted),
                            )
                            .show_ui(ui, |ui| {
                                for d in &self.scan.all_devices {
                                    let sel = d.id == dev.id;
                                    if ui.selectable_label(sel, &d.name).clicked() && !sel {
                                        switch_device_to = Some(d.id.clone());
                                    }
                                }
                            });
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let dot = if dev.state == DeviceState::Ready {
                            pal.accent
                        } else {
                            pal.caution
                        };
                        paint_status_dot(ui, dot);
                        ui.add(egui::Label::new(semibold(&dev.name, 18.0, pal.ink)).truncate());
                    });
                });
            });

            let selected = self.selected_usb_stats();

            if dev.state == DeviceState::Ready {
                ui.add_space(8.0);

                // Summary count + media mix (reflects active folder checkboxes live in 0ms)
                let new_count = selected.count;
                ui.horizontal(|ui| {
                    ui.label(mono(format_count(new_count), 34.0, pal.ink).strong());
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        if new_count > 0 {
                            ui.horizontal(|ui| {
                                ui.label(
                                    mono(format_bytes(selected.total_bytes), 13.5, pal.accent)
                                        .strong(),
                                );
                                ui.label(
                                    RichText::new("ready to sort").size(13.0).color(pal.muted),
                                );
                            });
                            let mut parts = Vec::new();
                            if selected.photo_count > 0 {
                                parts.push(format!(
                                    "{} {}",
                                    format_count(selected.photo_count),
                                    pluralize(selected.photo_count, "photo", "photos")
                                ));
                            }
                            if selected.video_count > 0 {
                                parts.push(format!(
                                    "{} {}",
                                    format_count(selected.video_count),
                                    pluralize(selected.video_count, "video", "videos")
                                ));
                            }
                            if selected.file_count > 0 {
                                parts.push(format!(
                                    "{} {}",
                                    format_count(selected.file_count),
                                    pluralize(selected.file_count, "file", "files")
                                ));
                            }
                            if selected.sidecar_count > 0 {
                                parts.push(format!("{} edits", format_count(selected.sidecar_count)));
                            }
                            if selected.total_bytes >= 1024 * 1024 {
                                let speed_bps = self
                                    .config
                                    .last_usb_speed_bps
                                    .unwrap_or(25.0 * 1024.0 * 1024.0);
                                let est_secs =
                                    (selected.total_bytes as f64 / speed_bps).max(1.0);
                                parts.push(format!("~{}", format_duration(est_secs)));
                            }
                            ui.label(
                                RichText::new(parts.join("  ·  "))
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                            ui.add_space(3.0);
                            paint_media_mix_bar(
                                ui,
                                selected.photo_bytes,
                                selected.video_bytes,
                                selected.file_bytes,
                                210.0,
                                pal,
                            );
                        } else if !self.scan.new_items.is_empty() {
                            ui.label(semibold("All folders skipped", 13.5, pal.ink));
                            ui.label(
                                RichText::new(format!(
                                    "{} folders unchecked in preview",
                                    format_count(self.usb_preview.excluded_folders.len())
                                ))
                                .size(12.0)
                                .color(pal.muted),
                            );
                        } else {
                            ui.label(semibold("Nothing new matches this filter", 13.5, pal.ink));
                            let mut sub = Vec::new();
                            if self.scan.filtered_out_by_age_count > 0 {
                                sub.push(format!(
                                    "{} excluded by filter",
                                    format_count(self.scan.filtered_out_by_age_count)
                                ));
                            }
                            let archived = self.scan.already_synced_count
                                + self.scan.already_in_archive_count;
                            if archived > 0 {
                                sub.push(format!(
                                    "{} already in archive",
                                    format_count(archived)
                                ));
                            }
                            if !sub.is_empty() {
                                ui.label(
                                    RichText::new(sub.join("  ·  "))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                            }
                        }
                    });
                });

                // Segmented storage bar with reclaim preview
                if dev.storage_total_bytes > 0 {
                    ui.add_space(8.0);
                    let reclaim_bytes = if self.config.mode == TransferMode::MoveAndFreeSpace {
                        selected.total_bytes
                    } else {
                        0
                    };
                    paint_storage_reclaim_bar(
                        ui,
                        dev.storage_total_bytes,
                        dev.storage_free_bytes,
                        reclaim_bytes,
                        pal,
                    );
                }
            }

            if let Some(err) = &self.scan_error {
                ui.add_space(10.0);
                alert_banner(ui, err, pal.danger_soft, pal.danger);
            }
            if let Some(warn) = &self.scan.warning {
                ui.add_space(10.0);
                alert_banner(ui, warn, pal.caution_soft, pal.caution);
            }

            ui.add_space(if compact_vertical { 12.0 } else { 10.0 });
            hairline_divider(ui, pal);
            ui.add_space(if compact_vertical { 12.0 } else { 10.0 });

            // 2. Segmented Mode Switch (capped cleanly so it never stretches weirdly on wide single-col views)
            let is_move = self.config.mode == TransferMode::MoveAndFreeSpace;
            let mut mode_changed = false;
            let seg_w = ui.available_width().min(460.0);
            ui.allocate_ui_with_layout(
                Vec2::new(seg_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    Frame::new()
                        .fill(pal.well)
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::same(3))
                        .show(ui, |ui| {
                            ui.columns(2, |cols| {
                                if segmented_option(&mut cols[0], "Move & Free Space", is_move, pal)
                                    && !self.transferring
                                    && !is_move
                                {
                                    self.config.mode = TransferMode::MoveAndFreeSpace;
                                    mode_changed = true;
                                }
                                if segmented_option(&mut cols[1], "Backup Only", !is_move, pal)
                                    && !self.transferring
                                    && is_move
                                {
                                    self.config.mode = TransferMode::BackupOnly;
                                    mode_changed = true;
                                }
                            });
                        });
                },
            );
            ui.add_space(5.0);
            let mode_desc = if is_move {
                "Copies, verifies with SHA-256, then removes originals from iPhone."
            } else {
                "Copies and sorts to your PC. Keeps everything untouched on iPhone."
            };
            ui.label(RichText::new(mode_desc).size(12.0).color(pal.muted));
            if mode_changed {
                self.save_config(ctx);
                self.recompute_plan();
            }

            ui.add_space(10.0);

            // 3. Calm Filter Rows
            let mut filter_changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new("Date").size(12.0).color(pal.dim));
                ui.add_space(4.0);
                for (f, short) in [
                    (AgeFilter::All, "All"),
                    (AgeFilter::KeepCurrentMonth, "Keep this month"),
                    (AgeFilter::OlderThan30Days, "30d+"),
                    (AgeFilter::OlderThan90Days, "90d+"),
                    (AgeFilter::Custom, "Custom"),
                ] {
                    let sel = self.config.age_filter == f;
                    if ui
                        .add_enabled_ui(!self.transferring, |ui| filter_chip(ui, short, sel, pal))
                        .inner
                        && !sel
                    {
                        self.config.age_filter = f;
                        filter_changed = true;
                    }
                }
            });

            if self.config.age_filter == AgeFilter::Custom {
                ui.add_space(6.0);
                Frame::new()
                    .fill(pal.well)
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            ui.label(RichText::new("Rule").size(11.5).color(pal.dim));
                            for dm in [
                                CustomDateMode::OlderThanDays,
                                CustomDateMode::BeforeDate,
                                CustomDateMode::DateRange,
                                CustomDateMode::AnyDate,
                            ] {
                                let sel = self.config.custom_filter.date_mode == dm;
                                if ui
                                    .add_enabled_ui(!self.transferring, |ui| {
                                        filter_chip(ui, dm.label(), sel, pal)
                                    })
                                    .inner
                                    && !sel
                                {
                                    self.config.custom_filter.date_mode = dm;
                                    filter_changed = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        match self.config.custom_filter.date_mode {
                            CustomDateMode::OlderThanDays => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Older than").size(12.0).color(pal.ink));
                                    if ui
                                        .add_enabled(
                                            !self.transferring,
                                            egui::DragValue::new(
                                                &mut self.config.custom_filter.older_than_days,
                                            )
                                            .range(1..=3650)
                                            .suffix(" days"),
                                        )
                                        .changed()
                                    {
                                        filter_changed = true;
                                    }
                                    for d in [7u32, 14, 45, 60, 180, 365] {
                                        let lbl = format!("{d}d");
                                        if ui
                                            .add_enabled_ui(!self.transferring, |ui| {
                                                filter_chip(
                                                    ui,
                                                    &lbl,
                                                    self.config.custom_filter.older_than_days == d,
                                                    pal,
                                                )
                                            })
                                            .inner
                                        {
                                            self.config.custom_filter.older_than_days = d;
                                            filter_changed = true;
                                        }
                                    }
                                });
                            }
                            CustomDateMode::BeforeDate => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Before (YYYY-MM-DD):")
                                            .size(12.0)
                                            .color(pal.ink),
                                    );
                                    if ui
                                        .add_enabled(
                                            !self.transferring,
                                            TextEdit::singleline(
                                                &mut self.config.custom_filter.before_date,
                                            )
                                            .desired_width(110.0)
                                            .hint_text("2026-09-15"),
                                        )
                                        .changed()
                                    {
                                        filter_changed = true;
                                    }
                                });
                            }
                            CustomDateMode::DateRange => {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("From").size(12.0).color(pal.ink));
                                    let r1 = ui.add_enabled(
                                        !self.transferring,
                                        TextEdit::singleline(
                                            &mut self.config.custom_filter.from_date,
                                        )
                                        .desired_width(102.0)
                                        .hint_text("2025-01-01"),
                                    );
                                    ui.label(RichText::new("to").size(12.0).color(pal.ink));
                                    let r2 = ui.add_enabled(
                                        !self.transferring,
                                        TextEdit::singleline(
                                            &mut self.config.custom_filter.to_date,
                                        )
                                        .desired_width(102.0)
                                        .hint_text("2026-09-15"),
                                    );
                                    if r1.changed() || r2.changed() {
                                        filter_changed = true;
                                    }
                                });
                            }
                            CustomDateMode::AnyDate => {
                                ui.label(
                                    RichText::new(
                                        "All dates included — combine with size or media toggles.",
                                    )
                                    .size(11.5)
                                    .color(pal.muted),
                                );
                            }
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            ui.label(RichText::new("Min size").size(11.5).color(pal.dim));
                            for (mb, lbl) in [
                                (0u32, "Any"),
                                (10, "10 MB+"),
                                (50, "50 MB+"),
                                (100, "100 MB+"),
                                (250, "250 MB+"),
                            ] {
                                if ui
                                    .add_enabled_ui(!self.transferring, |ui| {
                                        filter_chip(
                                            ui,
                                            lbl,
                                            self.config.custom_filter.min_size_mb == mb,
                                            pal,
                                        )
                                    })
                                    .inner
                                {
                                    self.config.custom_filter.min_size_mb = mb;
                                    filter_changed = true;
                                }
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new("Custom").size(11.5).color(pal.dim));
                            if ui
                                .add_enabled(
                                    !self.transferring,
                                    egui::DragValue::new(&mut self.config.custom_filter.min_size_mb)
                                        .range(0..=10_000)
                                        .suffix(" MB"),
                                )
                                .changed()
                            {
                                filter_changed = true;
                            }
                        });
                        if let Some(err) = self.config.custom_filter.validation_error() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(err).size(11.5).color(pal.danger));
                        }
                    });
            }

            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new("Include").size(12.0).color(pal.dim));
                if ui
                    .add_enabled_ui(!self.transferring, |ui| {
                        filter_chip(ui, "Photos", self.config.include_photos, pal)
                    })
                    .inner
                {
                    self.config.include_photos = !self.config.include_photos;
                    filter_changed = true;
                }
                if ui
                    .add_enabled_ui(!self.transferring, |ui| {
                        filter_chip(ui, "Videos", self.config.include_videos, pal)
                    })
                    .inner
                {
                    self.config.include_videos = !self.config.include_videos;
                    filter_changed = true;
                }
                if ui
                    .add_enabled_ui(!self.transferring, |ui| {
                        filter_chip(ui, "Files", self.config.include_other_files, pal)
                    })
                    .inner
                {
                    self.config.include_other_files = !self.config.include_other_files;
                    filter_changed = true;
                }

                let heavy_active = self.config.age_filter == AgeFilter::Custom
                    && self.config.custom_filter.date_mode == CustomDateMode::AnyDate
                    && self.config.custom_filter.min_size_mb == 50
                    && self.config.include_videos
                    && !self.config.include_photos
                    && !self.config.include_other_files;
                if ui
                    .add_enabled_ui(!self.transferring, |ui| {
                        filter_chip(ui, "Heavy Videos 50MB+", heavy_active, pal)
                    })
                    .inner
                {
                    if heavy_active {
                        self.config.age_filter = AgeFilter::All;
                        self.config.custom_filter.min_size_mb = 0;
                        self.config.include_photos = true;
                        self.config.include_videos = true;
                        self.config.include_other_files = true;
                    } else {
                        self.config.age_filter = AgeFilter::Custom;
                        self.config.custom_filter.date_mode = CustomDateMode::AnyDate;
                        self.config.custom_filter.min_size_mb = 50;
                        self.config.include_photos = false;
                        self.config.include_videos = true;
                        self.config.include_other_files = false;
                    }
                    filter_changed = true;
                }

                if self.scan.filtered_out_by_age_count > 0 {
                    ui.label(
                        RichText::new(format!(
                            "{} excluded",
                            format_count(self.scan.filtered_out_by_age_count)
                        ))
                        .size(11.5)
                        .color(pal.dim),
                    );
                }
            });

            if filter_changed {
                self.save_config(ctx);
                self.recompute_plan();
            }

            ui.add_space(10.0);
            hairline_divider(ui, pal);
            ui.add_space(10.0);

            // 4. Destination Row
            switched_archive = self.render_destination_row(ui, pal);

            ui.add_space(12.0);

            // 5. THE SINGLE PRIMARY CTA
            let verb = match self.config.mode {
                TransferMode::MoveAndFreeSpace => "Move & Sort",
                TransferMode::BackupOnly => "Backup & Sort",
            };
            let n = selected.count;
            let label = if self.transferring {
                "Transfer in progress...".into()
            } else if self.config.age_filter == AgeFilter::Custom
                && self.config.custom_filter.validation_error().is_some()
            {
                "Fix custom dates to continue".into()
            } else if self.scanning || self.plan_pending {
                "Updating preview...".into()
            } else if self.scan_error.is_some() {
                "Refresh USB to try again".into()
            } else if dev.state != DeviceState::Ready {
                "Unlock iPhone to continue".into()
            } else if n == 0 && !self.scan.new_items.is_empty() {
                "All folders skipped".into()
            } else if n == 0 {
                "No new items match this filter".into()
            } else {
                format!(
                    "{verb} {} {}  ·  {}",
                    format_count(n),
                    pluralize(n, "item", "items"),
                    format_bytes(selected.total_bytes)
                )
            };
            if primary_cta(ui, &label, pal.accent, pal.accent_ink, self.can_transfer(), pal) {
                trigger_start = true;
            }
        });

        if do_refresh {
            self.trigger_scan();
        }
        if let Some(new_id) = switch_device_to {
            self.selected_device_id = Some(new_id);
            self.trigger_scan();
        }
        if let Some(folder) = switched_archive {
            self.config.record_destination(folder);
            self.archive_snap = None;
            self.dup_result = None;
            self.verify_result = None;
            self.usb_preview.excluded_folders.clear();
            self.save_config(ctx);
            self.recompute_plan();
        }
        if trigger_start {
            self.start_transfer();
        }
    }

    pub(super) fn render_destination_row(&mut self, ui: &mut Ui, pal: &Palette) -> Option<PathBuf> {
        let mut switched_archive: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Open", pal, 28.0) {
                    if std::fs::create_dir_all(&self.config.destination_dir).is_ok() {
                        open_folder_in_explorer(&self.config.destination_dir);
                    } else {
                        self.notify(ui.ctx(), "Cannot open archive folder", true);
                    }
                }
                if !self.transferring && secondary_button(ui, "Change", pal, 28.0) {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Choose Archive Destination Folder")
                        .set_directory(&self.config.destination_dir)
                        .pick_folder()
                    {
                        switched_archive = Some(folder);
                    }
                }
                if !self.transferring && self.config.recent_destinations.len() > 1 {
                    egui::ComboBox::from_id_salt("recent_archives_combo")
                        .selected_text(RichText::new("Recent").size(12.0).color(pal.ink))
                        .width(74.0)
                        .show_ui(ui, |ui| {
                            for recent in &self.config.recent_destinations {
                                let sel = *recent == self.config.destination_dir;
                                let txt = recent.to_string_lossy();
                                if ui.selectable_label(sel, txt.as_ref()).clicked() && !sel {
                                    switched_archive = Some(recent.clone());
                                }
                            }
                        });
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Saving to").size(12.0).color(pal.dim));
                        if let Some(free) = self.scan.dest_free_bytes {
                            ui.label(mono(
                                format!("·  {} free", format_bytes(free)),
                                11.5,
                                pal.muted,
                            ));
                        }
                    });
                    let dest = self.config.destination_dir.to_string_lossy();
                    ui.add(egui::Label::new(semibold(dest.as_ref(), 12.5, pal.ink)).truncate())
                        .on_hover_text(dest.as_ref());
                });
            });
        });
        switched_archive
    }

    fn render_usb_preview_surface(&mut self, ui: &mut Ui, pal: &Palette) {
        surface_panel(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let count = self.scan.folder_plan.len();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if count > 1 {
                        if filter_chip(ui, "Largest", self.usb_preview.sort_by_size, pal) {
                            self.usb_preview.sort_by_size = true;
                        }
                        if filter_chip(ui, "Chronological", !self.usb_preview.sort_by_size, pal) {
                            self.usb_preview.sort_by_size = false;
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(semibold("Folder preview", 15.0, pal.ink));
                        ui.add_space(4.0);
                        let skipped_folders = self.usb_preview.excluded_folders.len();
                        let mut meta = format!(
                            "{} {}",
                            format_count(count),
                            pluralize(count, "folder", "folders")
                        );
                        if self.scan.new_folders_count > 0 {
                            meta.push_str(&format!(
                                " · {} new",
                                format_count(self.scan.new_folders_count)
                            ));
                        }
                        if skipped_folders > 0 {
                            meta.push_str(&format!(" · {} skipped", format_count(skipped_folders)));
                        }
                        ui.label(RichText::new(meta).size(12.0).color(pal.muted));
                        if skipped_folders > 0
                            && ghost_button(ui, "Select all", pal.accent, pal, 22.0)
                        {
                            self.usb_preview.excluded_folders.clear();
                        }
                    });
                });
            });
            ui.add_space(6.0);
            render_folder_plan_rows(ui, &self.scan.folder_plan, &mut self.usb_preview, pal);
        });
    }
}
