use super::components::{
    centered_column, export_activities_csv, format_count, legend_dot, open_folder_in_explorer,
    pluralize,
};
use super::widgets::{
    danger_button, ghost_button, hairline_divider, mono, paint_archive_spectrum_chart,
    paint_progress_bar, pill_tag, secondary_button, semibold, stat_strip_3, surface_panel, Palette,
};
use super::JustMoveItApp;
use crate::model::format_bytes;
use chrono::Local;
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Shape, Ui, Vec2};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

impl JustMoveItApp {
    pub(super) fn render_activity(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        let needs_snap = match &self.archive_snap {
            None => true,
            Some(s) => s.root != self.config.destination_dir,
        };
        if self
            .dup_result
            .as_ref()
            .is_some_and(|r| r.root != self.config.destination_dir)
        {
            self.dup_result = None;
            self.dup_confirm_recycle = false;
            self.dup_confirm_group = None;
        }
        if self
            .verify_result
            .as_ref()
            .is_some_and(|r| !r.archive_root.as_os_str().is_empty() && r.archive_root != self.config.destination_dir)
        {
            self.verify_result = None;
        }
        if needs_snap && !self.archive_scanning {
            self.refresh_archive_snapshot(ctx);
        }

        let mut export_csv_now = false;
        let mut do_refresh_archive = false;
        let mut open_month_folder: Option<PathBuf> = None;
        let mut start_dup_scan = false;
        let mut cancel_dup_scan = false;
        let mut recycle_job: Option<(Vec<PathBuf>, u64)> = None;
        let mut start_verify = false;
        let mut cancel_verify = false;

        centered_column(ui, 1020.0, |ui| {
            // Page header
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(semibold("Activity", 22.0, pal.ink));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Archive growth, integrity checks, duplicate audit, and verified transfer history.",
                        )
                        .size(13.0)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.activities.is_empty() && secondary_button(ui, "Export CSV", pal, 32.0)
                    {
                        export_csv_now = true;
                    }
                });
            });

            ui.add_space(16.0);

            // 1. Clean 3-column Lifetime Stats Strip with vertical hairlines
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let synced_val = format_count(self.total_synced_items);
                let copied_val = format_bytes(self.total_copied_bytes);
                let freed_val = format_bytes(self.total_freed_bytes);
                stat_strip_3(
                    ui,
                    [
                        (
                            "Verified items",
                            &synced_val,
                            Some("SHA-256 checked"),
                            Some(pal.ink),
                        ),
                        (
                            "Backed up to PC",
                            &copied_val,
                            Some("Lifetime total"),
                            Some(pal.accent),
                        ),
                        (
                            "iPhone space freed",
                            &freed_val,
                            Some("Reclaimed storage"),
                            Some(pal.ink),
                        ),
                    ],
                    pal,
                );
            });

            ui.add_space(14.0);

            // 2. Archive Storage Spectrum + Health Summary
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if secondary_button(ui, "Open Archive", pal, 28.0) {
                            open_folder_in_explorer(&self.config.destination_dir);
                        }
                        if !self.archive_scanning && secondary_button(ui, "Refresh", pal, 28.0) {
                            do_refresh_archive = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(semibold("Archive Storage Spectrum", 15.0, pal.ink));
                            if let Some(snap) = &self.archive_snap {
                                ui.label(mono(
                                    format!(
                                        "{} {} · {}",
                                        format_count(snap.months.len()),
                                        pluralize(snap.months.len(), "month", "months"),
                                        format_bytes(snap.total_bytes)
                                    ),
                                    12.0,
                                    pal.muted,
                                ));
                            }
                        });
                    });
                });

                ui.add_space(4.0);
                let root_str = self.config.destination_dir.to_string_lossy().to_string();
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&root_str).size(12.0).color(pal.dim))
                            .truncate(),
                    )
                    .on_hover_text(&root_str);
                    if let Some(snap) = &self.archive_snap {
                        let mut health = Vec::new();
                        if snap.zero_byte_files > 0 {
                            health.push(format!("{} 0-byte", format_count(snap.zero_byte_files)));
                        }
                        if snap.unreadable_files > 0 {
                            health.push(format!(
                                "{} unreadable",
                                format_count(snap.unreadable_files)
                            ));
                        }
                        if snap.orphan_sidecars > 0 {
                            health.push(format!(
                                "{} orphan sidecars",
                                format_count(snap.orphan_sidecars)
                            ));
                        }
                        if !health.is_empty() {
                            pill_tag(ui, &health.join(" · "), pal.caution, pal);
                        }
                    }
                });

                ui.add_space(10.0);

                if self.archive_scanning && self.archive_snap.is_none() {
                    paint_progress_bar(
                        ui,
                        None,
                        pal.accent,
                        pal,
                        Some("Indexing archive months..."),
                        None,
                    );
                } else if let Some(snap) = &self.archive_snap {
                    if snap.months.is_empty() {
                        ui.label(
                            RichText::new(
                                "No archived month folders yet. Run USB Sync, Wi-Fi Files, or Organize PC to populate your timeline.",
                            )
                            .size(12.5)
                            .color(pal.muted),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            legend_dot(
                                ui,
                                pal.accent,
                                &format!(
                                    "{} {}",
                                    format_count(snap.photo_count),
                                    pluralize(snap.photo_count, "photo", "photos")
                                ),
                                pal,
                            );
                            legend_dot(
                                ui,
                                pal.caution,
                                &format!(
                                    "{} {}",
                                    format_count(snap.video_count),
                                    pluralize(snap.video_count, "video", "videos")
                                ),
                                pal,
                            );
                            if snap.file_count > 0 {
                                legend_dot(
                                    ui,
                                    pal.neutral_series,
                                    &format!(
                                        "{} {}",
                                        format_count(snap.file_count),
                                        pluralize(snap.file_count, "file", "files")
                                    ),
                                    pal,
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Hover to inspect · Click to open")
                                        .size(11.5)
                                        .color(pal.dim),
                                );
                            });
                        });
                        ui.add_space(8.0);
                        open_month_folder = paint_archive_spectrum_chart(ui, &snap.months, pal);
                    }
                }
            });

            ui.add_space(14.0);

            // 3. Archive Integrity Check ("Verify Archive")
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.verify_running {
                            if secondary_button(ui, "Cancel", pal, 28.0) {
                                cancel_verify = true;
                            }
                        } else if self.total_synced_items > 0
                            && secondary_button(
                                ui,
                                if self.verify_result.is_some() {
                                    "Re-Verify"
                                } else {
                                    "Verify Archive"
                                },
                                pal,
                                28.0,
                            )
                        {
                            start_verify = true;
                        }
                        if !self.verify_running {
                            ui.checkbox(
                                &mut self.verify_full_sha,
                                RichText::new("Full SHA-256").size(12.0).color(pal.muted),
                            )
                            .on_hover_text(
                                "Fast check verifies file existence & byte size. Enable Full SHA-256 to re-hash every file on disk.",
                            );
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(semibold("Archive Integrity", 15.0, pal.ink));
                            if let Some(res) = &self.verify_result {
                                if res.total_checked == 0 && res.other_archive_skipped > 0 {
                                    pill_tag(ui, "No entries here", pal.muted, pal);
                                } else if res.missing_count == 0 && res.changed_count == 0 {
                                    pill_tag(
                                        ui,
                                        &format!("{} intact", format_count(res.intact_count)),
                                        pal.accent,
                                        pal,
                                    );
                                } else {
                                    pill_tag(
                                        ui,
                                        &format!(
                                            "{} missing · {} changed",
                                            format_count(res.missing_count),
                                            format_count(res.changed_count)
                                        ),
                                        pal.caution,
                                        pal,
                                    );
                                }
                            }
                        });
                    });
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new(
                        "Re-checks every file recorded in your sync manifest to confirm nothing on your drive went missing or corrupted.",
                    )
                    .size(12.0)
                    .color(pal.muted),
                );

                if self.verify_running {
                    ui.add_space(10.0);
                    let vp = &self.verify_progress;
                    let (frac, left, right) = if vp.total > 0 {
                        let f = (vp.checked as f32 / vp.total as f32).clamp(0.0, 1.0);
                        (
                            Some(f),
                            format!(
                                "{} / {} · {}",
                                format_count(vp.checked),
                                format_count(vp.total),
                                vp.current_file
                            ),
                            format!("{:.0}%", f * 100.0),
                        )
                    } else {
                        (None, "Loading manifest...".to_string(), "Checking".to_string())
                    };
                    paint_progress_bar(ui, frac, pal.accent, pal, Some(&left), Some(&right));
                } else if let Some(res) = &self.verify_result {
                    ui.add_space(8.0);
                    hairline_divider(ui, pal);
                    ui.add_space(8.0);
                    if res.total_checked == 0 && res.other_archive_skipped > 0 {
                        ui.label(
                            RichText::new(format!(
                                "No manifest entries match this archive folder ({} recorded in other archive paths).",
                                format_count(res.other_archive_skipped)
                            ))
                            .size(12.0)
                            .color(pal.muted),
                        );
                    } else {
                        ui.label(mono(
                            format!(
                                "{} intact  ·  {} missing  ·  {} changed  ({})",
                                format_count(res.intact_count),
                                format_count(res.missing_count),
                                format_count(res.changed_count),
                                if res.full_sha256 {
                                    "SHA-256 verified"
                                } else {
                                    "size + presence check"
                                }
                            ),
                            12.0,
                            if res.missing_count == 0 && res.changed_count == 0 {
                                pal.ink
                            } else {
                                pal.caution
                            },
                        ));
                        if res.other_archive_skipped > 0 {
                            ui.label(
                                RichText::new(format!(
                                    "{} manifest {} on other archive paths skipped.",
                                    format_count(res.other_archive_skipped),
                                    pluralize(res.other_archive_skipped, "entry", "entries")
                                ))
                                .size(11.5)
                                .color(pal.dim),
                            );
                        }
                    }
                    for m in res.missing_samples.iter().take(5) {
                        ui.label(
                            RichText::new(format!("• Missing: {m}"))
                                .size(11.5)
                                .color(pal.caution),
                        );
                    }
                    for c in res.changed_samples.iter().take(5) {
                        ui.label(
                            RichText::new(format!("• Changed: {c}"))
                                .size(11.5)
                                .color(pal.danger),
                        );
                    }
                }
            });

            ui.add_space(14.0);

            // 4. Duplicate Audit & Safe Recycle Bin Cleanup
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.dup_scanning {
                            if secondary_button(ui, "Cancel", pal, 28.0) {
                                cancel_dup_scan = true;
                            }
                        } else if !self.dup_cleaning
                            && secondary_button(
                                ui,
                                if self.dup_result.is_some() {
                                    "Re-Scan"
                                } else {
                                    "Scan for Duplicates"
                                },
                                pal,
                                28.0,
                            )
                        {
                            start_dup_scan = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.label(semibold("Duplicate Audit", 15.0, pal.ink));
                            if let Some(res) = &self.dup_result {
                                if res.groups.is_empty() {
                                    pill_tag(ui, "Spotless", pal.accent, pal);
                                } else {
                                    pill_tag(
                                        ui,
                                        &format!(
                                            "{} {} · {}",
                                            format_count(res.duplicate_file_count),
                                            pluralize(res.duplicate_file_count, "extra", "extras"),
                                            format_bytes(res.reclaimable_bytes)
                                        ),
                                        pal.caution,
                                        pal,
                                    );
                                }
                            }
                        });
                    });
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new(
                        "2-pass size and SHA-256 verification. Originals stay untouched; duplicates move to the Windows Recycle Bin.",
                    )
                    .size(12.0)
                    .color(pal.muted),
                );

                if self.dup_scanning {
                    ui.add_space(10.0);
                    let p = &self.dup_progress;
                    let (frac, left_lbl, right_lbl) = if p.candidates_total > 0 {
                        let f = (p.hashed_files as f32 / p.candidates_total as f32).clamp(0.0, 1.0);
                        (
                            Some(f),
                            format!(
                                "{} ({} / {} matches)",
                                p.stage,
                                format_count(p.hashed_files),
                                format_count(p.candidates_total)
                            ),
                            format!("{:.0}%", f * 100.0),
                        )
                    } else {
                        (
                            None,
                            format!("{} ({} indexed)", p.stage, format_count(p.scanned_files)),
                            "Scanning".to_string(),
                        )
                    };
                    paint_progress_bar(
                        ui,
                        frac,
                        pal.accent,
                        pal,
                        Some(&left_lbl),
                        Some(&right_lbl),
                    );
                } else if self.dup_cleaning {
                    ui.add_space(10.0);
                    paint_progress_bar(
                        ui,
                        None,
                        pal.caution,
                        pal,
                        Some("Moving verified duplicates to Windows Recycle Bin..."),
                        None,
                    );
                } else if let Some(res) = &self.dup_result {
                    ui.add_space(10.0);
                    hairline_divider(ui, pal);
                    ui.add_space(10.0);
                    if res.zero_byte_files > 0 || res.unreadable_files > 0 {
                        ui.label(
                            RichText::new(format!(
                                "Note: {} zero-byte · {} unreadable file(s) skipped during audit.",
                                format_count(res.zero_byte_files),
                                format_count(res.unreadable_files)
                            ))
                            .size(11.5)
                            .color(pal.caution),
                        );
                        ui.add_space(6.0);
                    }
                    if res.groups.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "No exact duplicates found across {} archived files.",
                                format_count(res.scanned_files)
                            ))
                            .size(12.5)
                            .color(pal.ink),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(semibold(
                                format!(
                                    "{} duplicate {} · {} reclaimable",
                                    format_count(res.groups.len()),
                                    pluralize(res.groups.len(), "group", "groups"),
                                    format_bytes(res.reclaimable_bytes)
                                ),
                                13.0,
                                pal.ink,
                            ));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.dup_confirm_recycle {
                                    if secondary_button(
                                        ui,
                                        &format!(
                                            "Move {} to Recycle Bin",
                                            format_count(res.duplicate_file_count)
                                        ),
                                        pal,
                                        28.0,
                                    ) {
                                        self.dup_confirm_recycle = true;
                                        self.dup_confirm_group = None;
                                    }
                                } else {
                                    if secondary_button(ui, "Cancel", pal, 28.0) {
                                        self.dup_confirm_recycle = false;
                                    }
                                    if danger_button(ui, "Confirm Recycle Bin", pal, 28.0) {
                                        let all_dups: Vec<PathBuf> = res
                                            .groups
                                            .iter()
                                            .flat_map(|g| g.duplicates.iter().cloned())
                                            .collect();
                                        recycle_job = Some((all_dups, res.reclaimable_bytes));
                                    }
                                }
                            });
                        });

                        ui.add_space(8.0);
                        let limit = if self.dup_show_all {
                            res.groups.len()
                        } else {
                            6
                        };
                        for (gidx, grp) in res.groups.iter().take(limit).enumerate() {
                            if gidx > 0 {
                                hairline_divider(ui, pal);
                            }
                            ui.add_space(4.0);
                            let rel_keep = grp
                                .keep
                                .strip_prefix(&res.root)
                                .unwrap_or(&grp.keep)
                                .to_string_lossy();
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if self.dup_confirm_group == Some(gidx) {
                                        if secondary_button(ui, "Cancel", pal, 24.0) {
                                            self.dup_confirm_group = None;
                                        }
                                        if danger_button(ui, "Confirm", pal, 24.0) {
                                            self.dup_confirm_group = None;
                                            recycle_job =
                                                Some((grp.duplicates.clone(), grp.wasted_bytes()));
                                        }
                                    } else if secondary_button(ui, "Recycle", pal, 24.0) {
                                        self.dup_confirm_group = Some(gidx);
                                        self.dup_confirm_recycle = false;
                                    }
                                    ui.label(mono(
                                        format!("{} extra", format_bytes(grp.wasted_bytes())),
                                        11.5,
                                        pal.caution,
                                    ));
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        pill_tag(ui, "Keep", pal.accent, pal);
                                        ui.add(
                                            egui::Label::new(mono(rel_keep.as_ref(), 11.5, pal.ink))
                                                .truncate(),
                                        )
                                        .on_hover_text(grp.keep.display().to_string());
                                    });
                                });
                            });
                            for dup in &grp.duplicates {
                                let rel_dup = dup
                                    .strip_prefix(&res.root)
                                    .unwrap_or(dup)
                                    .to_string_lossy();
                                ui.horizontal(|ui| {
                                    ui.add_space(12.0);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if let Some(dir) = dup.parent() {
                                            if ghost_button(ui, "Open", pal.accent, pal, 20.0) {
                                                open_folder_in_explorer(dir);
                                            }
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            pill_tag(ui, "Dup", pal.caution, pal);
                                            ui.add(
                                                egui::Label::new(mono(
                                                    rel_dup.as_ref(),
                                                    11.0,
                                                    pal.muted,
                                                ))
                                                .truncate(),
                                            )
                                            .on_hover_text(dup.display().to_string());
                                        });
                                    });
                                });
                            }
                            ui.add_space(4.0);
                        }
                        if res.groups.len() > 6 {
                            ui.add_space(4.0);
                            let lbl = if self.dup_show_all {
                                "Show top 6 groups".to_string()
                            } else {
                                format!("Show all {} groups", format_count(res.groups.len()))
                            };
                            if secondary_button(ui, &lbl, pal, 26.0) {
                                self.dup_show_all = !self.dup_show_all;
                            }
                        }
                    }
                }
            });

            ui.add_space(14.0);

            // 5. Transfer History (Shape::Noop background-first hover; zero per-frame is_dir!)
            surface_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(semibold("Transfer History", 15.0, pal.ink));
                    ui.label(mono(
                        format!(
                            "{} {}",
                            format_count(self.activities.len()),
                            pluralize(self.activities.len(), "run", "runs")
                        ),
                        12.0,
                        pal.muted,
                    ));
                });
                ui.add_space(8.0);

                if self.activities.is_empty() {
                    ui.label(
                        RichText::new("No transfers recorded yet.")
                            .size(13.0)
                            .color(pal.muted),
                    );
                } else {
                    let limit = if self.show_all_activity {
                        self.activities.len()
                    } else {
                        30
                    };
                    for (idx, (rec, can_open)) in self
                        .activities
                        .iter()
                        .zip(self.activity_dest_exists.iter().copied())
                        .rev()
                        .take(limit)
                        .enumerate()
                    {
                        if idx > 0 {
                            hairline_divider(ui, pal);
                        }
                        let bg_idx = ui.painter().add(Shape::Noop);
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(44.0);
                            ui.vertical(|ui| {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(semibold(&rec.action, 13.0, pal.ink));
                                    ui.label(
                                        RichText::new(format!("·  {}", rec.source))
                                            .size(12.0)
                                            .color(pal.muted),
                                    );
                                    if rec.warnings > 0 {
                                        pill_tag(
                                            ui,
                                            &format!("{} warn", format_count(rec.warnings)),
                                            pal.caution,
                                            pal,
                                        );
                                    }
                                });
                                ui.label(mono(
                                    format!(
                                        "{} {}  ·  {} copied  ·  {} freed",
                                        format_count(rec.item_count),
                                        pluralize(rec.item_count, "item", "items"),
                                        format_bytes(rec.bytes_moved),
                                        format_bytes(rec.bytes_freed)
                                    ),
                                    11.5,
                                    pal.dim,
                                ));
                                ui.add_space(4.0);
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if can_open {
                                    ui.label(RichText::new("Open").size(11.5).color(pal.accent));
                                    ui.add_space(8.0);
                                }
                                let local_t = rec.timestamp.with_timezone(&Local);
                                ui.label(mono(
                                    local_t.format("%b %d, %H:%M").to_string(),
                                    11.5,
                                    pal.dim,
                                ));
                            });
                        });
                        if can_open {
                            let click = ui.interact(
                                row.response.rect,
                                row.response.id.with(("act_open", idx)),
                                Sense::click(),
                            );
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
                                .on_hover_text(&rec.destination)
                                .clicked()
                            {
                                open_folder_in_explorer(Path::new(&rec.destination));
                            }
                        }
                    }
                    if self.activities.len() > 30 {
                        ui.add_space(8.0);
                        let lbl = if self.show_all_activity {
                            "Show recent 30 runs".to_string()
                        } else {
                            format!("Show all {} runs", format_count(self.activities.len()))
                        };
                        if secondary_button(ui, &lbl, pal, 28.0) {
                            self.show_all_activity = !self.show_all_activity;
                        }
                    }
                }
            });
        });

        if do_refresh_archive {
            self.refresh_archive_snapshot(ctx);
        }
        if let Some(dir) = open_month_folder {
            open_folder_in_explorer(&dir);
        }
        if start_verify {
            self.start_archive_verify(ctx);
        }
        if cancel_verify {
            self.verify_cancel.store(true, Ordering::Relaxed);
        }
        if start_dup_scan {
            self.start_duplicate_audit(ctx);
        }
        if cancel_dup_scan {
            self.dup_cancel.store(true, Ordering::Relaxed);
        }
        if let Some((paths, bytes)) = recycle_job {
            self.recycle_duplicate_paths(paths, bytes, ctx);
        }
        if export_csv_now {
            if let Some(save_path) = rfd::FileDialog::new()
                .set_title("Export JustMoveIt Activity History")
                .set_file_name("justmoveit-activity.csv")
                .add_filter("CSV", &["csv"])
                .save_file()
            {
                match export_activities_csv(&save_path, &self.activities) {
                    Ok(()) => self.notify(
                        ctx,
                        format!("Exported {} runs to CSV", format_count(self.activities.len())),
                        false,
                    ),
                    Err(e) => self.notify(ctx, e, true),
                }
            }
        }
    }
}
