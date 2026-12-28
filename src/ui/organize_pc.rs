use super::components::{
    centered_column, common_user_folders, format_count, pluralize, render_folder_plan_rows,
    render_progress_panel, render_summary_banner,
};
use super::widgets::{
    alert_banner, compact_primary_button, filter_chip, ghost_button, hairline_divider, mono,
    paint_drop_folder_emblem, paint_progress_bar, primary_cta, secondary_button, semibold,
    surface_panel, tactile, Palette,
};
use super::{same_archive_settings, JustMoveItApp};
use crate::engine::DISK_SPACE_BUFFER_BYTES;
use crate::model::format_bytes;
use eframe::egui::{self, Align, Button, CornerRadius, Layout, RichText, Stroke, Ui, Vec2};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

impl JustMoveItApp {
    pub(super) fn render_organize_pc(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        if !self.pc_running
            && self
                .pc_config
                .as_ref()
                .is_some_and(|cfg| !same_archive_settings(cfg, &self.config))
        {
            if let Some(src) = self.pc_source_dir.clone() {
                self.start_pc_scan(src, ctx, true);
            }
        }

        centered_column(ui, 920.0, |ui| {
            // Page header
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(semibold("Organize PC", 22.0, pal.ink));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Drop any folder onto this window or choose one to sort by EXIF & video capture date.",
                        )
                        .size(13.0)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.pc_running && secondary_button(ui, "Choose Folder", pal, 34.0) {
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title("Choose Messy PC Folder to Organize")
                            .pick_folder()
                        {
                            self.start_pc_scan(folder, ctx, true);
                        }
                    }
                });
            });

            ui.add_space(14.0);

            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());

                if !self.pc_running {
                    let quick_dirs = common_user_folders();
                    if !quick_dirs.is_empty() {
                        let mut picked_quick: Option<PathBuf> = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new("Quick pick").size(12.0).color(pal.dim));
                            for &(label, ref path) in quick_dirs {
                                let active = self.pc_source_dir.as_ref() == Some(path);
                                if filter_chip(ui, label, active, pal) {
                                    picked_quick = Some(path.clone());
                                }
                            }
                        });
                        if let Some(folder) = picked_quick {
                            self.start_pc_scan(folder, ctx, true);
                        }
                    }
                }

                if let Some(src) = &self.pc_source_dir {
                    ui.add_space(10.0);
                    hairline_divider(ui, pal);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Source").size(12.0).color(pal.dim));
                        ui.add_space(6.0);
                        let s = src.to_string_lossy().to_string();
                        ui.add(egui::Label::new(semibold(&s, 12.5, pal.ink)).truncate())
                            .on_hover_text(&s);
                    });
                } else if !self.pc_scanning && !self.pc_running {
                    // Calm centered empty drop-zone emblem when no folder is chosen yet
                    ui.add_space(12.0);
                    hairline_divider(ui, pal);
                    ui.add_space(22.0);
                    let mut pick_now = false;
                    ui.vertical_centered(|ui| {
                        paint_drop_folder_emblem(ui, pal);
                        ui.add_space(10.0);
                        ui.label(semibold("Drop a messy folder here", 16.0, pal.ink));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Reads true EXIF & QuickTime capture dates, previews every destination folder, and verifies SHA-256 before moving.",
                            )
                            .size(12.5)
                            .color(pal.muted),
                        );
                        ui.add_space(14.0);
                        if compact_primary_button(
                            ui,
                            "Choose Folder to Sort",
                            Vec2::new(190.0, 36.0),
                            pal,
                        ) {
                            pick_now = true;
                        }
                    });
                    ui.add_space(18.0);
                    if pick_now {
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title("Choose Messy PC Folder to Organize")
                            .pick_folder()
                        {
                            self.start_pc_scan(folder, ctx, true);
                        }
                    }
                }

                if self.pc_scanning {
                    ui.add_space(12.0);
                    let sp = self.pc_scan_progress.clone();
                    let (frac, left_lbl, right_lbl) = if sp.folders_total > 0 {
                        let f =
                            (sp.folders_scanned as f32 / sp.folders_total as f32).clamp(0.0, 1.0);
                        (
                            Some(f),
                            format!(
                                "{} items · {}",
                                format_count(sp.items_found),
                                format_bytes(sp.bytes_found)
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
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&sp.stage).size(12.0).color(pal.muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, "Cancel", pal, 26.0) {
                                self.pc_cancel.store(true, Ordering::Relaxed);
                            }
                        });
                    });
                }

                if let Some(err) = &self.pc_error {
                    ui.add_space(10.0);
                    alert_banner(ui, err, pal.danger_soft, pal.danger);
                }
            });

            if let Some(p) = self.pc_progress.clone() {
                ui.add_space(14.0);
                if render_progress_panel(
                    ui,
                    &p,
                    &self.pc_speed,
                    p.stage == "Moving",
                    true,
                    pal,
                ) {
                    self.pc_cancel.store(true, Ordering::Relaxed);
                }
            }

            if let Some(summary) = self.pc_summary.clone() {
                ui.add_space(14.0);
                let (dismissed, copied_receipt, copied_path) = render_summary_banner(
                    ui,
                    ctx,
                    &summary,
                    &mut self.expand_summary_issues,
                    true,
                    pal,
                );
                if copied_receipt {
                    self.notify(ctx, "Transfer receipt copied", false);
                }
                if copied_path {
                    self.notify(ctx, "Archive folder path copied", false);
                }
                if dismissed {
                    self.pc_summary = None;
                    self.expand_summary_issues = false;
                }
            }

            let mut organize = None;
            if let Some(plan) = &self.pc_plan {
                if !self.pc_running && !self.pc_scanning {
                    let (selected_count, selected_bytes) =
                        if self.pc_preview.excluded_folders.is_empty() {
                            (plan.items.len(), plan.total_bytes)
                        } else {
                            let excl = &self.pc_preview.excluded_folders;
                            plan.items
                                .iter()
                                .filter(|i| !excl.contains(&i.planned_rel_dir))
                                .fold((0usize, 0u64), |(c, b), i| {
                                    (c + 1, b.saturating_add(i.device_item.size))
                                })
                        };
                    ui.add_space(14.0);
                    surface_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if plan.folder_plan.len() > 1 {
                                    if filter_chip(ui, "Largest", self.pc_preview.sort_by_size, pal)
                                    {
                                        self.pc_preview.sort_by_size = true;
                                    }
                                    if filter_chip(
                                        ui,
                                        "Chronological",
                                        !self.pc_preview.sort_by_size,
                                        pal,
                                    ) {
                                        self.pc_preview.sort_by_size = false;
                                    }
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.label(semibold("Sort preview", 15.0, pal.ink));
                                    let skipped_folders = self.pc_preview.excluded_folders.len();
                                    let mut meta = format!(
                                        "{} {} · {}",
                                        format_count(selected_count),
                                        pluralize(selected_count, "item", "items"),
                                        format_bytes(selected_bytes)
                                    );
                                    if skipped_folders > 0 {
                                        meta.push_str(&format!(
                                            " · {} skipped",
                                            format_count(skipped_folders)
                                        ));
                                    }
                                    ui.label(mono(meta, 12.0, pal.muted));
                                    if skipped_folders > 0
                                        && ghost_button(ui, "Select all", pal.accent, pal, 22.0)
                                    {
                                        self.pc_preview.excluded_folders.clear();
                                    }
                                });
                            });
                        });
                        ui.add_space(6.0);

                        if plan.skipped_unreadable_count > 0 {
                            alert_banner(
                                ui,
                                &format!(
                                    "{} unreadable file(s) or subfolder(s) were skipped during scan.",
                                    format_count(plan.skipped_unreadable_count)
                                ),
                                pal.caution_soft,
                                pal.caution,
                            );
                            ui.add_space(8.0);
                        }

                        if plan.items.is_empty() {
                            ui.label(
                                RichText::new("No unsorted files found in this folder.")
                                    .size(13.0)
                                    .color(pal.muted),
                            );
                        } else {
                            if let Some(free) = plan.dest_free_bytes {
                                if selected_bytes > 0
                                    && selected_bytes.saturating_add(DISK_SPACE_BUFFER_BYTES) > free
                                {
                                    alert_banner(
                                        ui,
                                        &format!(
                                            "Low free space on destination drive: {} free, {} selected. Same-drive Move & Sort needs no extra space; Copy & Sort requires free space.",
                                            format_bytes(free),
                                            format_bytes(selected_bytes)
                                        ),
                                        pal.caution_soft,
                                        pal.caution,
                                    );
                                    ui.add_space(10.0);
                                }
                            }
                            render_folder_plan_rows(
                                ui,
                                &plan.folder_plan,
                                &mut self.pc_preview,
                                pal,
                            );

                            ui.add_space(14.0);
                            hairline_divider(ui, pal);
                            ui.add_space(12.0);
                            let can_sort = selected_count > 0;
                            ui.columns(2, |cols| {
                                let move_lbl = if can_sort {
                                    format!(
                                        "Move & Sort {} {}",
                                        format_count(selected_count),
                                        pluralize(selected_count, "item", "items")
                                    )
                                } else {
                                    "All folders skipped".to_string()
                                };
                                if primary_cta(
                                    &mut cols[0],
                                    &move_lbl,
                                    pal.accent,
                                    pal.accent_ink,
                                    can_sort,
                                    pal,
                                ) {
                                    organize = Some(true);
                                }
                                let fill = if !can_sort {
                                    pal.well
                                } else if pal.dark {
                                    pal.surface_hover
                                } else {
                                    pal.surface
                                };
                                let btn = Button::new(
                                    RichText::new("Copy & Sort (Keep Originals)")
                                        .size(13.5)
                                        .color(if can_sort { pal.ink } else { pal.dim }),
                                )
                                .fill(fill)
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if can_sort { pal.border_hi } else { pal.border },
                                ))
                                .corner_radius(CornerRadius::same(10));
                                let width = cols[1].available_width();
                                let copy = cols[1]
                                    .add_enabled_ui(can_sort, |ui| ui.add_sized([width, 44.0], btn))
                                    .inner;
                                if can_sort && tactile(copy, pal.accent, 10, &cols[1]) {
                                    organize = Some(false);
                                }
                            });
                        }
                    });
                }
            }
            if let Some(move_files) = organize {
                self.start_pc_organize(move_files, ctx);
            }
        });
    }
}
