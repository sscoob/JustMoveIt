use super::components::{centered_column, format_count, open_folder_in_explorer, pluralize};
use super::widgets::{
    danger_button, hairline_divider, mono, pill_tag, secondary_button, semibold, stat_strip_3,
    surface_panel, Palette,
};
use super::JustMoveItApp;
use crate::archive::precreate_month_folders;
use crate::engine::WorkerCommand;
use crate::install;
use crate::model::{format_bytes, FolderLayout};
use chrono::{Datelike, Local};
use eframe::egui::{self, Align, Layout, RichText, Ui};

impl JustMoveItApp {
    pub(super) fn render_settings(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        centered_column(ui, 760.0, |ui| {
            // Page header
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(semibold("Settings", 22.0, pal.ink));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Archive structure, transfer behavior, and local sync memory.")
                            .size(13.0)
                            .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(mono(format!("JustMoveIt v{}", install::APP_VERSION), 12.0, pal.dim));
                });
            });

            ui.add_space(16.0);

            // 1. Archive & Folder Layout
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(semibold("Archive layout", 15.0, pal.ink));
                ui.add_space(10.0);

                let mut changed = false;
                for layout in [
                    FolderLayout::ArchiveTimeline,
                    FolderLayout::YearMonth,
                    FolderLayout::ByType,
                    FolderLayout::OriginalFolders,
                ] {
                    let sel = self.config.folder_layout == layout;
                    if ui
                        .radio(
                            sel,
                            RichText::new(layout.short_label())
                                .size(13.0)
                                .color(pal.ink),
                        )
                        .clicked()
                        && !sel
                    {
                        self.config.folder_layout = layout;
                        changed = true;
                    }
                    ui.add_space(3.0);
                }

                if self.config.folder_layout == FolderLayout::ArchiveTimeline {
                    ui.add_space(8.0);
                    hairline_divider(ui, pal);
                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Numbering start year (01_January):")
                                .size(12.5)
                                .color(pal.muted),
                        );
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.config.archive_start_year)
                                    .range(2010..=2040),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.add_space(10.0);
                        let now_year = Local::now().year();
                        let label = format!("Pre-create months up to Dec {now_year}");
                        if secondary_button(ui, &label, pal, 28.0) {
                            match precreate_month_folders(
                                &self.config.destination_dir,
                                self.config.archive_start_year,
                                1,
                                now_year,
                                12,
                                &["Photos", "Videos", "Files"],
                            ) {
                                Ok(n) => {
                                    self.precreate_status_msg = None;
                                    self.notify(
                                        ctx,
                                        format!(
                                            "Created {} month {}",
                                            format_count(n),
                                            pluralize(n, "folder", "folders")
                                        ),
                                        false,
                                    );
                                    if let Some(src) = self.pc_source_dir.clone() {
                                        self.start_pc_scan(src, ctx, false);
                                    }
                                    self.recompute_plan();
                                }
                                Err(e) => {
                                    self.precreate_status_msg = Some(format!("Error: {e}"));
                                }
                            }
                        }
                    });
                    if let Some(msg) = &self.precreate_status_msg {
                        ui.add_space(6.0);
                        ui.label(RichText::new(msg).size(12.0).color(pal.danger));
                    }
                }

                if changed {
                    self.save_config(ctx);
                    self.recompute_plan();
                }
            });

            ui.add_space(14.0);

            // 2. Transfer preferences
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(semibold("Transfer preferences", 15.0, pal.ink));
                ui.add_space(10.0);

                let mut changed = false;
                if ui
                    .checkbox(
                        &mut self.config.include_sidecars,
                        RichText::new("Include iPhone edit sidecars (.AAE / .XMP) paired with photos")
                            .size(13.0)
                            .color(pal.ink),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.add_space(4.0);
                if ui
                    .checkbox(
                        &mut self.config.keep_awake,
                        RichText::new("Keep Windows awake during long USB transfers")
                            .size(13.0)
                            .color(pal.ink),
                    )
                    .changed()
                {
                    changed = true;
                }
                ui.add_space(4.0);
                if ui
                    .checkbox(
                        &mut self.config.sound_on_complete,
                        RichText::new("Play subtle chime when transfer finishes")
                            .size(13.0)
                            .color(pal.ink),
                    )
                    .changed()
                {
                    changed = true;
                }

                if changed {
                    self.save_config(ctx);
                    self.recompute_plan();
                }
            });

            ui.add_space(14.0);

            // 3. Sync memory & Windows integration
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let redundant = self
                    .manifest_raw_lines
                    .saturating_sub(self.total_synced_items);
                ui.horizontal(|ui| {
                    ui.label(semibold("Sync memory & app", 15.0, pal.ink));
                    if redundant > 0 || self.manifest_corrupt_lines > 0 {
                        pill_tag(
                            ui,
                            &format!("{} redundant", format_count(redundant)),
                            pal.caution,
                            pal,
                        );
                    } else {
                        pill_tag(ui, "Healthy", pal.accent, pal);
                    }
                });
                ui.add_space(12.0);

                let tracked_val = format_count(self.total_synced_items);
                let disk_val = format_bytes(self.manifest_bytes);
                let runs_val = format_count(self.activities.len());
                let disk_sub = if redundant > 0 {
                    format!(
                        "{} lines ({} compactable)",
                        format_count(self.manifest_raw_lines),
                        format_count(redundant)
                    )
                } else {
                    format!("{} lines · compact", format_count(self.manifest_raw_lines))
                };
                stat_strip_3(
                    ui,
                    [
                        (
                            "Tracked items",
                            &tracked_val,
                            Some("Unique fingerprints"),
                            Some(pal.ink),
                        ),
                        (
                            "Manifest size",
                            &disk_val,
                            Some(disk_sub.as_str()),
                            Some(if redundant > 0 { pal.caution } else { pal.ink }),
                        ),
                        (
                            "Activity runs",
                            &runs_val,
                            Some("Exportable as CSV"),
                            Some(pal.ink),
                        ),
                    ],
                    pal,
                );

                ui.add_space(12.0);
                hairline_divider(ui, pal);
                ui.add_space(12.0);

                ui.horizontal_wrapped(|ui| {
                    if secondary_button(ui, "Compact Sync Memory", pal, 30.0)
                        && self.worker.tx.send(WorkerCommand::CompactManifest).is_err()
                    {
                        self.notify(ctx, "Background worker unavailable — restart app", true);
                    }

                    if secondary_button(ui, "Open App Data", pal, 30.0) {
                        if std::fs::create_dir_all(&self.data_dir).is_ok() {
                            open_folder_in_explorer(&self.data_dir);
                        } else {
                            self.notify(ctx, "Cannot open app data folder", true);
                        }
                    }

                    if secondary_button(ui, "Repair Start Menu Shortcut", pal, 30.0) {
                        match install::install_current_exe() {
                            Ok(_) => {
                                self.install_status_msg = None;
                                self.notify(ctx, "Start Menu shortcut repaired", false);
                            }
                            Err(e) => self.install_status_msg = Some(format!("Error: {e}")),
                        }
                    }

                    if !self.confirm_reset {
                        if secondary_button(ui, "Reset Backup Memory", pal, 30.0) {
                            self.confirm_reset = true;
                        }
                    } else {
                        if danger_button(ui, "Confirm Reset", pal, 30.0) {
                            self.confirm_reset = false;
                            if self
                                .worker
                                .tx
                                .send(WorkerCommand::ResetManifest {
                                    config: self.config.clone(),
                                })
                                .is_err()
                            {
                                self.notify(
                                    ctx,
                                    "Background worker unavailable — restart app",
                                    true,
                                );
                            }
                        }
                        if secondary_button(ui, "Cancel", pal, 30.0) {
                            self.confirm_reset = false;
                        }
                    }
                });

                if let Some(msg) = &self.install_status_msg {
                    ui.add_space(8.0);
                    ui.label(RichText::new(msg).size(12.0).color(pal.danger));
                }
            });
        });
    }
}
