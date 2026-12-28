use crate::install;
use crate::model::{
    format_bytes, format_duration, format_eta, ActivityRecord, FolderPlanEntry, TransferMode,
    TransferProgress, TransferSummary,
};
use crate::ui::widgets::{
    alert_banner, ghost_button, hairline_divider, mono, paint_icon, paint_icon_in,
    paint_progress_bar, paint_stage_pipeline, pill_tag, secondary_button, semibold, stat_strip_3,
    surface_panel, Icon, Palette, Throughput, SEMIBOLD_FAMILY,
};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Layout,
    Pos2, Rect, RichText, Sense, Shape, Stroke, TextEdit, Ui, Vec2,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct FolderPreview {
    pub expanded: bool,
    pub query: String,
    pub inspected: HashSet<String>,
    pub excluded_folders: HashSet<String>,
    pub sort_by_size: bool,
}

impl FolderPreview {
    /// Drops excluded folder keys that no longer appear in the refreshed plan.
    pub fn prune_excluded(&mut self, folders: &[FolderPlanEntry]) {
        if self.excluded_folders.is_empty() {
            return;
        }
        let valid: HashSet<&str> = folders.iter().map(|f| f.relative_dir.as_str()).collect();
        self.excluded_folders.retain(|k| valid.contains(k.as_str()));
    }
}

/// Centers content horizontally within `max_width` so wide/maximized monitors stay balanced & legible.
pub(super) fn centered_column(ui: &mut Ui, max_width: f32, add_contents: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let target = avail.min(max_width).max(200.0);
    let side = ((avail - target) * 0.5).max(0.0);
    ui.horizontal(|ui| {
        if side > 0.5 {
            ui.add_space(side);
        }
        ui.allocate_ui_with_layout(
            Vec2::new(target, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(target);
                add_contents(ui);
            },
        );
    });
}

pub(super) fn segmented_option(ui: &mut Ui, label: &str, selected: bool, pal: &Palette) -> bool {
    let fill = if selected {
        pal.surface
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0_f32, pal.border_hi)
    } else {
        Stroke::NONE
    };
    let text = if selected {
        semibold(label, 13.0, pal.ink)
    } else {
        RichText::new(label).size(13.0).color(pal.muted)
    };
    let btn = Button::new(text)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(7));
    let resp = ui.add_sized([ui.available_width(), 32.0], btn);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(super) fn legend_dot(ui: &mut Ui, color: Color32, label: &str, pal: &Palette) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.4, color);
        ui.label(RichText::new(label).size(12.0).color(pal.muted));
    });
}

pub(super) fn render_progress_panel(
    ui: &mut Ui,
    p: &TransferProgress,
    speed: &Throughput,
    move_pipeline: bool,
    is_pc: bool,
    pal: &Palette,
) -> bool {
    let mut stop_clicked = false;
    surface_panel(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());

        ui.horizontal(|ui| {
            ui.label(semibold(
                format!(
                    "{} · {} / {}",
                    p.stage,
                    format_count(p.current_index),
                    format_count(p.total_items)
                ),
                18.0,
                pal.ink,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Stop Safely", pal, 32.0) {
                    stop_clicked = true;
                }
            });
        });

        ui.add_space(10.0);
        paint_stage_pipeline(ui, &p.stage, move_pipeline, is_pc, pal);
        ui.add_space(14.0);

        let frac = if p.total_bytes > 0 {
            (p.bytes_done as f32 / p.total_bytes as f32).clamp(0.0, 1.0)
        } else if p.total_items > 0 {
            (p.current_index as f32 / p.total_items as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let speed_mbs = p.speed_bytes_per_sec / (1024.0 * 1024.0);
        let remaining_bytes = p.total_bytes.saturating_sub(p.bytes_done);
        let eta = if p.speed_bytes_per_sec > 1.0 {
            format_eta(remaining_bytes as f64 / p.speed_bytes_per_sec)
        } else {
            "calculating...".to_string()
        };

        ui.horizontal(|ui| {
            ui.label(mono(format!("{:.0}%", frac * 100.0), 36.0, pal.ink).strong());
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(mono(format!("{speed_mbs:.1} MB/s"), 13.5, pal.accent).strong());
                    ui.label(RichText::new(format!("·  {eta}")).size(13.0).color(pal.muted));
                });
                ui.label(mono(
                    format!(
                        "{} / {}",
                        format_bytes(p.bytes_done),
                        format_bytes(p.total_bytes)
                    ),
                    12.0,
                    pal.dim,
                ));
            });
        });

        ui.add_space(12.0);
        speed.paint(ui, pal);
        ui.add_space(10.0);
        paint_progress_bar(
            ui,
            Some(frac),
            pal.accent,
            pal,
            Some(&p.current_file),
            Some(&format!("{:.0}%", frac * 100.0)),
        );

        ui.add_space(10.0);
        hairline_divider(ui, pal);
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if p.freed_bytes > 0 {
                    pill_tag(
                        ui,
                        &format!("{} freed", format_bytes(p.freed_bytes)),
                        pal.caution,
                        pal,
                    );
                }
                pill_tag(
                    ui,
                    &format!("{} verified", format_count(p.verified_count)),
                    pal.accent,
                    pal,
                );
                if !p.current_folder.is_empty() {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new("Into").size(11.5).color(pal.dim));
                        ui.add(
                            egui::Label::new(semibold(&p.current_folder, 12.0, pal.ink)).truncate(),
                        );
                    });
                }
            });
        });
    });
    stop_clicked
}

pub(super) fn render_folder_plan_rows(
    ui: &mut Ui,
    folders: &[FolderPlanEntry],
    preview: &mut FolderPreview,
    pal: &Palette,
) {
    const PAGE: usize = 6;
    if folders.len() <= PAGE {
        preview.query.clear();
        preview.expanded = false;
    } else {
        ui.horizontal(|ui| {
            let response = ui.add(
                TextEdit::singleline(&mut preview.query)
                    .hint_text("Filter folders...")
                    .desired_width(240.0),
            );
            if response.changed() {
                preview.expanded = false;
            }
            if !preview.query.is_empty() && secondary_button(ui, "Clear", pal, 24.0) {
                preview.query.clear();
                preview.expanded = false;
            }
        });
        ui.add_space(6.0);
    }

    let mut ordered: Vec<&FolderPlanEntry> = folders.iter().collect();
    if preview.sort_by_size {
        ordered.sort_by(|a, b| {
            b.total_bytes.cmp(&a.total_bytes).then_with(|| {
                crate::archive::natural_folder_sort_key(&a.relative_dir)
                    .cmp(&crate::archive::natural_folder_sort_key(&b.relative_dir))
            })
        });
    }

    let max_bytes = folders
        .iter()
        .map(|f| f.total_bytes)
        .max()
        .unwrap_or(1)
        .max(1);
    let query = preview.query.trim().to_lowercase();
    let mut count = 0;
    let mut rendered = 0usize;

    for entry in ordered {
        if !query.is_empty() && !entry.relative_dir.to_lowercase().contains(&query) {
            continue;
        }
        count += 1;
        if count > PAGE && !preview.expanded {
            if query.is_empty() {
                count = folders.len();
                break;
            }
            continue;
        }
        if rendered > 0 {
            hairline_divider(ui, pal);
        }
        rendered += 1;

        let is_inspected = preview.inspected.contains(&entry.relative_dir);
        let is_excluded = preview.excluded_folders.contains(&entry.relative_dir);
        let has_samples = !entry.sample_files.is_empty();
        let mut toggle_inspect = false;
        let mut open_existing = false;
        let mut include_checked = !is_excluded;
        let mut checkbox_clicked = false;
        let mut checkbox_hovered = false;

        let name_col = if is_excluded { pal.dim } else { pal.ink };
        let meta_col = if is_excluded { pal.dim } else { pal.muted };

        // Paint hover fill BEHIND row text using Shape::Noop placeholder
        let bg_idx = ui.painter().add(Shape::Noop);
        let row_resp = ui.vertical(|ui| {
            ui.add_space(5.0);
            let header_resp = ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Fixed right-aligned tabular column: Size (74px)
                    ui.allocate_ui_with_layout(
                        Vec2::new(74.0, 22.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.label(mono(format_bytes(entry.total_bytes), 12.0, name_col).strong());
                        },
                    );
                    // Fixed right-aligned tabular column: Count (64px)
                    ui.allocate_ui_with_layout(
                        Vec2::new(64.0, 22.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            let count_str = format!(
                                "{} {}",
                                format_count(entry.item_count),
                                pluralize(entry.item_count, "item", "items")
                            );
                            ui.label(RichText::new(count_str).size(11.5).color(meta_col));
                        },
                    );
                    // Fixed right-aligned tabular column: Badge / Open (48px)
                    ui.allocate_ui_with_layout(
                        Vec2::new(48.0, 22.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            if is_excluded {
                                pill_tag(ui, "Skip", pal.dim, pal);
                            } else if entry.will_create {
                                pill_tag(ui, "New", pal.accent, pal);
                            } else if ghost_button(ui, "Open", pal.accent, pal, 22.0) {
                                open_existing = true;
                            }
                        },
                    );
                    // Flexible left-aligned include checkbox + chevron + folder path
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let cb = ui
                            .checkbox(&mut include_checked, "")
                            .on_hover_text(if is_excluded {
                                "Include this folder in transfer"
                            } else {
                                "Skip this folder"
                            });
                        checkbox_clicked = cb.changed();
                        checkbox_hovered = cb.hovered();
                        if has_samples {
                            let (cr, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            paint_icon_in(
                                ui.painter(),
                                cr,
                                if is_inspected {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                if is_inspected { pal.accent } else { pal.dim },
                            );
                        }
                        ui.add(
                            egui::Label::new(semibold(&entry.relative_dir, 12.5, name_col))
                                .truncate(),
                        );
                    });
                });
            });

            if has_samples && !open_existing && !checkbox_clicked && !checkbox_hovered {
                let row_click = ui.interact(
                    header_resp.response.rect,
                    ui.id().with(("folder_row", &entry.relative_dir)),
                    Sense::click(),
                );
                if row_click.hovered() {
                    ui.painter().set(
                        bg_idx,
                        Shape::rect_filled(
                            header_resp.response.rect.expand2(Vec2::new(4.0, 2.0)),
                            CornerRadius::same(6),
                            pal.surface_hover.gamma_multiply(0.65),
                        ),
                    );
                }
                if row_click
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    toggle_inspect = true;
                }
            }

            // Stacked proportional byte-share underline (photos cobalt · videos amber · files neutral)
            ui.add_space(3.0);
            let bar_w = ui.available_width().max(1.0);
            let (br, _) = ui.allocate_exact_size(Vec2::new(bar_w, 2.5), Sense::hover());
            let bar_frac = (entry.total_bytes as f32 / max_bytes as f32).clamp(0.03, 1.0);
            ui.painter().rect_filled(br, CornerRadius::same(1), pal.well);

            if !is_excluded {
                let total_w = br.width() * bar_frac;
                let cnt_total = (entry.photo_count
                    + entry.sidecar_count
                    + entry.video_count
                    + entry.file_count)
                    .max(1) as f32;
                let mut sx = br.min.x;
                for (cnt, col) in [
                    (entry.photo_count + entry.sidecar_count, pal.accent),
                    (entry.video_count, pal.caution),
                    (entry.file_count, pal.neutral_series),
                ] {
                    if cnt == 0 {
                        continue;
                    }
                    let sw = total_w * (cnt as f32 / cnt_total);
                    let x2 = (sx + sw).min(br.min.x + total_w);
                    if x2 > sx + 0.5 {
                        ui.painter().rect_filled(
                            Rect::from_min_max(Pos2::new(sx, br.min.y), Pos2::new(x2, br.max.y)),
                            CornerRadius::same(1),
                            col.gamma_multiply(0.80),
                        );
                        sx = x2;
                    }
                }
            }

            if is_inspected && has_samples {
                ui.add_space(5.0);
                for (fname, fsize) in &entry.sample_files {
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(mono(format_bytes(*fsize), 11.0, meta_col));
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(mono(fname, 11.0, name_col)).truncate(),
                                );
                            });
                        });
                    });
                }
                if entry.item_count > entry.sample_files.len() {
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        let rem = entry.item_count - entry.sample_files.len();
                        ui.label(
                            RichText::new(format!(
                                "+ {} more {}",
                                format_count(rem),
                                pluralize(rem, "file", "files")
                            ))
                            .size(10.5)
                            .color(pal.dim),
                        );
                    });
                }
            }
            ui.add_space(5.0);
        });
        let _ = row_resp.response;

        if checkbox_clicked {
            if include_checked {
                preview.excluded_folders.remove(&entry.relative_dir);
            } else {
                preview.excluded_folders.insert(entry.relative_dir.clone());
            }
        }
        if toggle_inspect {
            if is_inspected {
                preview.inspected.remove(&entry.relative_dir);
            } else {
                preview.inspected.insert(entry.relative_dir.clone());
            }
        }
        if open_existing {
            open_folder_in_explorer(&entry.full_path);
        }
    }

    if count == 0 {
        ui.label(RichText::new("No matching folders").size(12.5).color(pal.muted));
    } else if count > PAGE {
        ui.add_space(6.0);
        let label = if preview.expanded {
            "Show fewer folders".into()
        } else {
            format!("Show all {} folders", format_count(count))
        };
        if secondary_button(ui, &label, pal, 28.0) {
            preview.expanded = !preview.expanded;
        }
    }
}

/// Renders the Verified Transfer Receipt banner with distinct status icon, iOS transcode guidance,
/// post-Move Recently Deleted reminder, and slow-transfer tip.
/// Returns `(dismissed, copied_receipt, copied_archive_path)`.
pub(super) fn render_summary_banner(
    ui: &mut Ui,
    ctx: &egui::Context,
    summary: &TransferSummary,
    expand_issues: &mut bool,
    is_pc: bool,
    pal: &Palette,
) -> (bool, bool, bool) {
    let has_issues = summary.failed_count > 0 || summary.delete_failed_count > 0;
    let (status_icon, accent, title) = if summary.cancelled {
        (Icon::Stop, pal.caution, "Transfer stopped safely")
    } else if has_issues {
        (Icon::Warning, pal.caution, "Completed with warnings")
    } else {
        (Icon::Check, pal.accent, "Transfer complete & verified")
    };
    let mut dismissed = false;
    let mut copied_receipt = false;
    let mut copied_dest_path = false;

    surface_panel(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());

        ui.horizontal(|ui| {
            paint_icon(ui, status_icon, 16.0, accent);
            ui.label(semibold(title, 15.0, pal.ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if summary.elapsed_secs > 0.0 || summary.peak_bytes_per_sec > 0.0 {
                    let mut parts = Vec::new();
                    if summary.elapsed_secs > 0.0 {
                        parts.push(format_duration(summary.elapsed_secs));
                    }
                    if summary.peak_bytes_per_sec >= 1024.0 * 1024.0 {
                        parts.push(format!(
                            "Peak {:.1} MB/s",
                            summary.peak_bytes_per_sec / (1024.0 * 1024.0)
                        ));
                    }
                    ui.label(mono(parts.join(" · "), 11.5, pal.muted));
                }
            });
        });

        ui.add_space(10.0);
        let copied_sub = if summary.skipped_count > 0 {
            format!(
                "{} · {} matched",
                format_bytes(summary.bytes_copied),
                format_count(summary.skipped_count)
            )
        } else {
            format_bytes(summary.bytes_copied)
        };
        let verified_sub = if summary.mode == TransferMode::MoveAndFreeSpace {
            "100% readback"
        } else {
            "Stream SHA-256"
        };
        let freed_sub = format!(
            "{} {} cleared",
            format_count(summary.deleted_count),
            pluralize(summary.deleted_count, "item", "items")
        );
        let copied_val = format_count(summary.copied_count);
        let verified_val = format_count(summary.verified_count);
        let freed_val = format_bytes(summary.bytes_freed);
        stat_strip_3(
            ui,
            [
                (
                    if summary.mode == TransferMode::MoveAndFreeSpace {
                        "Moved"
                    } else {
                        "Copied"
                    },
                    &copied_val,
                    Some(copied_sub.as_str()),
                    Some(pal.ink),
                ),
                (
                    "SHA-256 verified",
                    &verified_val,
                    Some(verified_sub),
                    Some(pal.accent),
                ),
                (
                    "Space freed",
                    &freed_val,
                    Some(freed_sub.as_str()),
                    Some(pal.ink),
                ),
            ],
            pal,
        );

        // Actionable iOS Automatic transcode guidance
        if summary.transcode_detected {
            ui.add_space(10.0);
            alert_banner(
                ui,
                "iPhone converted files during copy. On iPhone open Settings → Photos → Transfer to Mac or PC → Keep Originals (faster, no errors).",
                pal.caution_soft,
                pal.caution,
            );
        }

        // Actionable iOS Recently Deleted reminder after Move & Free Space
        if !is_pc
            && summary.mode == TransferMode::MoveAndFreeSpace
            && summary.deleted_count > 0
        {
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Next on iPhone: open Photos → Albums → Recently Deleted → Delete All to reclaim this storage right away.",
                )
                .size(12.0)
                .color(pal.muted),
            );
        }

        // Read-only slow-transfer diagnostic tip (< 8 MB/s sustained across a real batch)
        if !is_pc && summary.slow_transfer {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(
                        "Slow USB speed (<8 MB/s). Try a rear motherboard USB port (no hub) or add your archive folder to Windows Security → Exclusions.",
                    )
                    .size(11.5)
                    .color(pal.muted),
                );
                if ghost_button(ui, "Copy Folder Path", pal.accent, pal, 22.0) {
                    ctx.copy_text(summary.destination.to_string_lossy().to_string());
                    copied_dest_path = true;
                }
            });
        }

        if !summary.created_folder_names.is_empty() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("New folders").size(11.5).color(pal.dim));
                for name in summary.created_folder_names.iter().take(4) {
                    pill_tag(ui, name, pal.accent, pal);
                }
                if summary.created_folder_names.len() > 4 {
                    ui.label(
                        RichText::new(format!("+{} more", summary.created_folder_names.len() - 4))
                            .size(11.5)
                            .color(pal.muted),
                    );
                }
            });
        }

        ui.add_space(10.0);
        hairline_divider(ui, pal);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("Saved to {}", summary.destination.display()))
                    .size(11.5)
                    .color(pal.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Done", pal, 28.0) {
                    dismissed = true;
                }
                if secondary_button(ui, "Open Archive", pal, 28.0) {
                    open_folder_in_explorer(&summary.destination);
                }
                if secondary_button(ui, "Copy Receipt", pal, 28.0) {
                    let mut receipt = format!(
                        "JustMoveIt v{} — {}\nCopied: {} ({})\nSHA-256 Verified: {}\nFreed: {} ({} items)\nDuration: {}\nDestination: {}",
                        install::APP_VERSION,
                        title,
                        summary.copied_count,
                        format_bytes(summary.bytes_copied),
                        summary.verified_count,
                        format_bytes(summary.bytes_freed),
                        summary.deleted_count,
                        format_duration(summary.elapsed_secs),
                        summary.destination.display()
                    );
                    if !summary.issues.is_empty() {
                        receipt.push_str(&format!("\nWarnings ({}):", summary.issues.len()));
                        for iss in summary.issues.iter().take(20) {
                            receipt.push_str(&format!("\n- {iss}"));
                        }
                    }
                    ctx.copy_text(receipt);
                    copied_receipt = true;
                }
            });
        });

        if !summary.issues.is_empty() {
            ui.add_space(8.0);
            let show_n = if *expand_issues {
                summary.issues.len()
            } else {
                5
            };
            for issue in summary.issues.iter().take(show_n) {
                ui.label(
                    RichText::new(format!("• {issue}"))
                        .size(11.5)
                        .color(pal.caution),
                );
            }
            if summary.issues.len() > 5 {
                ui.add_space(4.0);
                let toggle_lbl = if *expand_issues {
                    "Show fewer warnings".to_string()
                } else {
                    format!("Show all {} warnings", format_count(summary.issues.len()))
                };
                if secondary_button(ui, &toggle_lbl, pal, 24.0) {
                    *expand_issues = !*expand_issues;
                }
            }
        }
    });
    (dismissed, copied_receipt, copied_dest_path)
}

pub(super) fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub(super) fn export_activities_csv(
    path: &Path,
    activities: &[ActivityRecord],
) -> Result<(), String> {
    let mut out = String::from(
        "timestamp,source,action,items,bytes_moved,bytes_freed,warnings,destination\n",
    );
    for rec in activities {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            csv_escape(&rec.timestamp.to_rfc3339()),
            csv_escape(&rec.source),
            csv_escape(&rec.action),
            rec.item_count,
            rec.bytes_moved,
            rec.bytes_freed,
            rec.warnings,
            csv_escape(&rec.destination),
        ));
    }
    std::fs::write(path, out).map_err(|e| format!("Failed saving CSV: {e}"))
}

pub(super) fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub(super) fn pluralize<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
    if count == 1 {
        singular
    } else {
        plural
    }
}

pub(super) fn common_user_folders() -> &'static [(&'static str, PathBuf)] {
    static CACHED: std::sync::OnceLock<Vec<(&'static str, PathBuf)>> = std::sync::OnceLock::new();
    CACHED.get_or_init(crate::system::known_user_media_folders)
}

pub(super) fn open_folder_in_explorer(path: &Path) {
    if !path.is_dir() {
        return;
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
}

pub(super) fn apply_visuals(ctx: &egui::Context, dark: bool) {
    let pal = Palette::for_mode(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = pal.canvas;
    visuals.text_cursor.blink = false;
    visuals.window_fill = pal.surface;
    visuals.extreme_bg_color = pal.well;
    visuals.widgets.noninteractive.bg_fill = pal.surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.inactive.bg_fill = pal.well;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border_hi);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.hovered.bg_fill = pal.surface_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border_hi);
    visuals.widgets.active.bg_fill = pal.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent_ink);
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| style.spacing.button_padding.x = 9.0);
}

pub(super) fn load_windows_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded_regular = false;
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".to_owned());
        loaded_regular = true;
    }

    // Dedicated real Semibold family (Segoe UI Semibold -> fallback Segoe UI Bold -> fallback Proportional)
    let mut semibold_stack = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for path in [
        r"C:\Windows\Fonts\seguisb.ttf",
        r"C:\Windows\Fonts\segoeuib.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("segoe_sb".to_owned(), Arc::new(FontData::from_owned(bytes)));
            semibold_stack.insert(0, "segoe_sb".to_owned());
            if !loaded_regular {
                fonts
                    .families
                    .entry(FontFamily::Proportional)
                    .or_default()
                    .insert(0, "segoe_sb".to_owned());
            }
            break;
        }
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD_FAMILY.into()), semibold_stack);

    let mono_candidates = [
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\consola.ttf",
    ];
    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "win_mono".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}
