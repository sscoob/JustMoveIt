pub mod qr;
pub mod widgets;

use crate::archive::{month_name, precreate_month_folders};
use crate::config::AppConfig;
use crate::engine::{WorkerCommand, WorkerEvent, WorkerHandle};
use crate::install;
use crate::model::{
    format_bytes, format_eta, ActivityRecord, AgeFilter, CustomDateMode, DeviceState,
    FolderLayout, FolderPlanEntry, ScanProgress, ScanResult, TransferMode, TransferProgress,
    TransferSummary,
};
use crate::organizer::{
    execute_local_organize, scan_local_folder_with_progress, LocalOrganizePlan,
};
use crate::wifi_drop::{ReceivedFile, WifiDropServer, WifiEvent};
use chrono::{Datelike, Local};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame,
    Layout, Margin, Pos2, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use widgets::{
    alert_banner, card_header, filter_chip, hardware_button, inset_panel, oled_card,
    paint_instrument_bar, paint_led_dot, paint_logo_mark, pill_tag, primary_cta, solid_pill_tag,
    telemetry_tile, Palette,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    UsbSync,
    WifiFiles,
    OrganizePc,
    Activity,
    Settings,
}

enum LocalOrgEvent {
    ScanProgress(ScanProgress),
    Scanned(Result<LocalOrganizePlan, String>),
    Progress(TransferProgress),
    Finished(TransferSummary),
}

pub struct JustMoveItApp {
    data_dir: PathBuf,
    config: AppConfig,
    tab: Tab,
    worker: WorkerHandle,
    scanning: bool,
    scan_progress: ScanProgress,
    scan: ScanResult,
    scan_error: Option<String>,
    selected_device_id: Option<String>,
    transferring: bool,
    progress: Option<TransferProgress>,
    last_summary: Option<TransferSummary>,
    show_all_plan_folders: bool,
    total_synced_items: usize,
    total_copied_bytes: u64,
    total_freed_bytes: u64,
    activities: Vec<ActivityRecord>,
    wifi_server: Option<WifiDropServer>,
    wifi_received: Vec<ReceivedFile>,
    wifi_error: Option<String>,
    // Organize PC Folder state
    pc_source_dir: Option<PathBuf>,
    pc_scanning: bool,
    pc_scan_progress: ScanProgress,
    pc_plan: Option<LocalOrganizePlan>,
    pc_error: Option<String>,
    pc_running: bool,
    pc_progress: Option<TransferProgress>,
    pc_summary: Option<TransferSummary>,
    pc_cancel: Arc<AtomicBool>,
    pc_rx: Option<Receiver<LocalOrgEvent>>,
    // Settings UI state
    confirm_reset: bool,
    install_status_msg: Option<String>,
    precreate_status_msg: Option<String>,
    copied_link_toast: bool,
}

impl JustMoveItApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        data_dir: PathBuf,
        mock_device_dir: Option<PathBuf>,
        initial_tab: Tab,
        auto_start_wifi: bool,
        initial_pc_source: Option<PathBuf>,
    ) -> Self {
        load_windows_fonts(&cc.egui_ctx);
        let config = AppConfig::load(&data_dir);
        apply_visuals(&cc.egui_ctx, config.dark_mode);

        let worker = WorkerHandle::spawn(
            data_dir.clone(),
            config.clone(),
            mock_device_dir,
            Some(cc.egui_ctx.clone()),
        );

        let mut app = Self {
            data_dir,
            config,
            tab: initial_tab,
            worker,
            scanning: true,
            scan_progress: ScanProgress {
                stage: "Looking for connected iPhone...".to_string(),
                ..ScanProgress::default()
            },
            scan: ScanResult::default(),
            scan_error: None,
            selected_device_id: None,
            transferring: false,
            progress: None,
            last_summary: None,
            show_all_plan_folders: false,
            total_synced_items: 0,
            total_copied_bytes: 0,
            total_freed_bytes: 0,
            activities: Vec::new(),
            wifi_server: None,
            wifi_received: Vec::new(),
            wifi_error: None,
            pc_source_dir: None,
            pc_scanning: false,
            pc_scan_progress: ScanProgress::default(),
            pc_plan: None,
            pc_error: None,
            pc_running: false,
            pc_progress: None,
            pc_summary: None,
            pc_cancel: Arc::new(AtomicBool::new(false)),
            pc_rx: None,
            confirm_reset: false,
            install_status_msg: None,
            precreate_status_msg: None,
            copied_link_toast: false,
        };

        if auto_start_wifi {
            app.toggle_wifi_server(&cc.egui_ctx);
        }
        if let Some(src) = initial_pc_source {
            app.start_pc_scan(src, &cc.egui_ctx, true);
        }

        app
    }

    fn save_config(&self) {
        let _ = self.config.save(&self.data_dir);
    }

    /// Full USB rescan (for Refresh button or switching device).
    fn trigger_scan(&mut self) {
        if self.transferring {
            return;
        }
        self.scanning = true;
        self.scan_progress = ScanProgress {
            stage: "Refreshing iPhone connection...".to_string(),
            ..ScanProgress::default()
        };
        self.scan_error = None;
        let _ = self.worker.tx.send(WorkerCommand::ScanNow {
            preferred_device_id: self.selected_device_id.clone(),
            config: self.config.clone(),
        });
    }

    /// Instant (<10ms) recomputation of counts and folder preview from cached scan items (no USB wait!).
    fn recompute_plan(&mut self) {
        if self.transferring {
            return;
        }
        let _ = self.worker.tx.send(WorkerCommand::RecomputePlan {
            config: self.config.clone(),
        });
    }

    fn start_transfer(&mut self) {
        let Some(dev) = self.scan.device.clone() else {
            return;
        };
        if self.scan.new_items.is_empty() || self.transferring {
            return;
        }
        if self.config.age_filter == AgeFilter::Custom
            && self.config.custom_filter.validation_error().is_some()
        {
            return;
        }
        self.transferring = true;
        self.last_summary = None;
        self.progress = Some(TransferProgress {
            current_index: 0,
            total_items: self.scan.new_items.len(),
            bytes_done: 0,
            total_bytes: self.scan.total_new_bytes,
            current_file: "Preparing transfer...".to_string(),
            current_folder: String::new(),
            stage: "Starting".to_string(),
            speed_bytes_per_sec: 0.0,
            verified_count: 0,
            freed_bytes: 0,
        });
        let _ = self.worker.tx.send(WorkerCommand::StartTransfer {
            device: dev,
            items: self.scan.new_items.clone(),
            config: self.config.clone(),
        });
    }

    fn toggle_wifi_server(&mut self, ctx: &egui::Context) {
        if let Some(mut srv) = self.wifi_server.take() {
            srv.stop();
            self.wifi_error = None;
            self.copied_link_toast = false;
            return;
        }
        match WifiDropServer::start(
            self.config.destination_dir.clone(),
            self.data_dir.clone(),
            self.config.folder_layout,
            self.config.archive_start_year,
            Some(ctx.clone()),
        ) {
            Ok(srv) => {
                self.wifi_server = Some(srv);
                self.wifi_error = None;
            }
            Err(e) => {
                self.wifi_error = Some(e);
            }
        }
    }

    fn start_pc_scan(&mut self, folder: PathBuf, ctx: &egui::Context, clear_summary: bool) {
        if self.pc_running {
            return;
        }
        self.pc_source_dir = Some(folder.clone());
        self.pc_scanning = true;
        self.pc_scan_progress = ScanProgress {
            stage: "Scanning PC folder...".to_string(),
            current_folder: folder.to_string_lossy().to_string(),
            ..ScanProgress::default()
        };
        self.pc_error = None;
        if clear_summary {
            self.pc_summary = None;
        }
        self.pc_cancel.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&self.pc_cancel);
        let cfg = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.pc_rx = Some(rx);
        let ctx_c = ctx.clone();

        thread::spawn(move || {
            let tx_p = tx.clone();
            let ctx_p = ctx_c.clone();
            let res = scan_local_folder_with_progress(&folder, &cfg, &cancel, &mut |p| {
                let _ = tx_p.send(LocalOrgEvent::ScanProgress(p));
                ctx_p.request_repaint();
            });
            let _ = tx.send(LocalOrgEvent::Scanned(res));
            ctx_c.request_repaint();
        });
    }

    fn start_pc_organize(&mut self, move_files: bool, ctx: &egui::Context) {
        let Some(plan) = self.pc_plan.clone() else {
            return;
        };
        if plan.items.is_empty() || self.pc_running {
            return;
        }
        self.pc_running = true;
        self.pc_summary = None;
        self.pc_cancel.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&self.pc_cancel);
        let cfg = self.config.clone();
        let data_dir = self.data_dir.clone();
        let (tx, rx) = mpsc::channel();
        self.pc_rx = Some(rx);
        let ctx_c = ctx.clone();

        thread::spawn(move || {
            let summary = execute_local_organize(
                &plan,
                move_files,
                &cfg,
                &data_dir,
                &cancel,
                |p| {
                    let _ = tx.send(LocalOrgEvent::Progress(p));
                    ctx_c.request_repaint();
                },
            );
            let _ = tx.send(LocalOrgEvent::Finished(summary));
            ctx_c.request_repaint();
        });
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                WorkerEvent::Scanning(p) => {
                    self.scanning = true;
                    self.scan_progress = p;
                }
                WorkerEvent::ScanComplete(res) => {
                    self.scanning = false;
                    self.scan_error = None;
                    if let Some(d) = &res.device {
                        self.selected_device_id = Some(d.id.clone());
                    }
                    self.scan = res;
                }
                WorkerEvent::ScanError(err) => {
                    self.scanning = false;
                    self.scan_error = Some(err);
                }
                WorkerEvent::Progress(p) => {
                    self.progress = Some(p);
                }
                WorkerEvent::TransferFinished(summary) => {
                    self.transferring = false;
                    self.progress = None;
                    self.last_summary = Some(summary);
                }
                WorkerEvent::ManifestStats {
                    total_synced_items,
                    total_copied_bytes,
                    total_freed_bytes,
                    activities,
                } => {
                    self.total_synced_items = total_synced_items;
                    self.total_copied_bytes = total_copied_bytes;
                    self.total_freed_bytes = total_freed_bytes;
                    self.activities = activities;
                }
            }
        }

        let mut reload_stats = false;
        if let Some(srv) = &self.wifi_server {
            while let Ok(evt) = srv.rx.try_recv() {
                match evt {
                    WifiEvent::FileReceived(f) => {
                        self.wifi_received.insert(0, f);
                        reload_stats = true;
                    }
                    WifiEvent::Error(e) => {
                        self.wifi_error = Some(e);
                    }
                }
            }
        }

        let mut finished_pc = false;
        if let Some(rx) = &self.pc_rx {
            while let Ok(evt) = rx.try_recv() {
                match evt {
                    LocalOrgEvent::ScanProgress(p) => {
                        self.pc_scan_progress = p;
                    }
                    LocalOrgEvent::Scanned(Ok(plan)) => {
                        self.pc_scanning = false;
                        self.pc_plan = Some(plan);
                        self.pc_error = None;
                    }
                    LocalOrgEvent::Scanned(Err(e)) => {
                        self.pc_scanning = false;
                        self.pc_error = Some(e);
                    }
                    LocalOrgEvent::Progress(p) => {
                        self.pc_progress = Some(p);
                    }
                    LocalOrgEvent::Finished(summary) => {
                        self.pc_running = false;
                        self.pc_progress = None;
                        self.pc_summary = Some(summary);
                        reload_stats = true;
                        finished_pc = true;
                    }
                }
            }
        }
        if finished_pc {
            if let Some(src) = self.pc_source_dir.clone() {
                // Re-scan source folder WITHOUT wiping the completion summary banner!
                self.start_pc_scan(src, ctx, false);
            }
        }

        if reload_stats {
            let _ = self.worker.tx.send(WorkerCommand::ReloadManifest);
        }
    }
}

impl Drop for JustMoveItApp {
    fn drop(&mut self) {
        self.worker.cancel_flag.store(true, Ordering::Relaxed);
        self.pc_cancel.store(true, Ordering::Relaxed);
        let _ = self.worker.tx.send(WorkerCommand::Shutdown);
        if let Some(mut srv) = self.wifi_server.take() {
            srv.stop();
        }
    }
}

impl eframe::App for JustMoveItApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        let pal = Palette::for_mode(self.config.dark_mode);

        // Top OLED Instrument Navigation Bar
        egui::TopBottomPanel::top("top_bar")
            .exact_height(60.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal.card)
                    .inner_margin(Margin::symmetric(20, 10)),
            )
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(panel_rect.min.x - 20.0, panel_rect.max.y + 9.5),
                        Pos2::new(panel_rect.max.x + 20.0, panel_rect.max.y + 9.5),
                    ],
                    Stroke::new(1.0_f32, pal.border),
                );
                ui.horizontal_centered(|ui| {
                    paint_logo_mark(ui, 28.0, &pal);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("JustMoveIt")
                            .size(16.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(4.0);
                    pill_tag(ui, &format!("v{}", install::APP_VERSION), pal.muted, &pal);

                    ui.add_space(16.0);

                    // Segmented navigation rail
                    Frame::new()
                        .fill(pal.card_alt)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(Margin::symmetric(4, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                for (tab, label) in [
                                    (Tab::UsbSync, "USB Sync"),
                                    (Tab::WifiFiles, "Wi-Fi Files"),
                                    (Tab::OrganizePc, "Organize PC"),
                                    (Tab::Activity, "Activity"),
                                    (Tab::Settings, "Settings"),
                                ] {
                                    let active = self.tab == tab;
                                    let fill = if active {
                                        pal.accent
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let text_col = if active { pal.accent_ink } else { pal.muted };
                                    let btn = Button::new(
                                        RichText::new(label).size(12.5).strong().color(text_col),
                                    )
                                    .fill(fill)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(Vec2::new(0.0, 28.0));
                                    if ui.add(btn).clicked() {
                                        self.tab = tab;
                                        self.confirm_reset = false;
                                    }
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.config.dark_mode { "Light" } else { "OLED" };
                        if hardware_button(ui, label, &pal, 30.0) {
                            self.config.dark_mode = !self.config.dark_mode;
                            apply_visuals(ctx, self.config.dark_mode);
                            self.save_config();
                        }
                    });
                });
            });

        // Main Matte Canvas
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal.canvas)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::UsbSync => self.render_usb_sync(ui, &pal),
                        Tab::WifiFiles => self.render_wifi_files(ui, ctx, &pal),
                        Tab::OrganizePc => self.render_organize_pc(ui, ctx, &pal),
                        Tab::Activity => self.render_activity(ui, &pal),
                        Tab::Settings => self.render_settings(ui, &pal),
                    });
            });
    }
}

impl JustMoveItApp {
    fn render_usb_sync(&mut self, ui: &mut Ui, pal: &Palette) {
        // 1. HERO DEVICE & TELEMETRY WIDGET
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let (dot_col, status_tag, tag_col) = if self.transferring {
                (pal.orange, "ACTIVE TRANSFER", pal.orange)
            } else if self.scanning {
                (pal.accent, "SCANNING", pal.accent)
            } else if let Some(dev) = &self.scan.device {
                if dev.state == DeviceState::Ready {
                    (pal.accent, "CONNECTED", pal.accent)
                } else {
                    (pal.orange, "LOCKED", pal.orange)
                }
            } else {
                (pal.dim, "STANDBY", pal.muted)
            };

            card_header(
                ui,
                pal,
                Some(dot_col),
                "iPhone Telemetry",
                Some((status_tag, tag_col)),
            );
            ui.add_space(10.0);

            if self.scanning {
                // LIVE SCAN PROGRESS TELEMETRY
                let sp = self.scan_progress.clone();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format_count(sp.items_found))
                                .size(38.0)
                                .strong()
                                .color(pal.ink),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} discovered · {}",
                                pluralize(sp.items_found, "item", "items"),
                                format_bytes(sp.bytes_found)
                            ))
                            .size(12.5)
                            .color(pal.muted),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        let cancel_btn = Button::new(
                            RichText::new("Cancel Scan").size(12.0).strong().color(pal.orange),
                        )
                        .fill(pal.orange_soft)
                        .stroke(Stroke::new(1.0_f32, pal.orange))
                        .corner_radius(CornerRadius::same(9))
                        .min_size(Vec2::new(92.0, 30.0));
                        if ui.add(cancel_btn).clicked() {
                            self.worker.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    });
                });

                ui.add_space(12.0);

                let (frac, left_lbl, right_lbl) = if sp.folders_total > 0 {
                    let f = (sp.folders_scanned as f32 / sp.folders_total as f32).clamp(0.0, 1.0);
                    (
                        Some(f),
                        format!("{} / {} folders", sp.folders_scanned, sp.folders_total),
                        format!("{:.0}%", f * 100.0),
                    )
                } else {
                    (None, sp.stage.clone(), "SCANNING".to_string())
                };

                paint_instrument_bar(
                    ui,
                    frac,
                    34.0,
                    pal.accent,
                    pal,
                    Some(&left_lbl),
                    Some(&right_lbl),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&sp.stage).size(12.0).strong().color(pal.ink));
                    if !sp.current_folder.is_empty() {
                        ui.label(RichText::new("·").color(pal.dim));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&sp.current_folder).size(11.5).color(pal.muted),
                            )
                            .truncate(),
                        );
                    }
                });
            } else if let Some(dev) = self.scan.device.clone() {
                // CONNECTED DEVICE HERO READOUT
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&dev.name)
                                    .size(20.0)
                                    .strong()
                                    .color(pal.ink),
                            );
                            if !dev.manufacturer.is_empty() {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(&dev.manufacturer)
                                        .size(12.0)
                                        .color(pal.dim),
                                );
                            }
                        });
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.transferring && hardware_button(ui, "Refresh USB", pal, 30.0) {
                            self.trigger_scan();
                        }
                    });
                });

                if dev.state == DeviceState::Ready {
                    ui.add_space(10.0);

                    // Oversized tabular readout + breakdown
                    ui.horizontal(|ui| {
                        let new_count = self.scan.new_items.len();
                        ui.label(
                            RichText::new(format_count(new_count))
                                .size(42.0)
                                .strong()
                                .color(if new_count > 0 { pal.ink } else { pal.accent }),
                        );
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.add_space(6.0);
                            if new_count > 0 {
                                ui.horizontal(|ui| {
                                    solid_pill_tag(
                                        ui,
                                        &format_bytes(self.scan.total_new_bytes),
                                        pal.accent,
                                        pal.accent_ink,
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("ready to sort").size(13.0).color(pal.muted),
                                    );
                                });
                                ui.add_space(3.0);
                                let mut parts = Vec::new();
                                if self.scan.photo_count > 0 {
                                    parts.push(format!(
                                        "{} {}",
                                        self.scan.photo_count,
                                        pluralize(self.scan.photo_count, "photo", "photos")
                                    ));
                                }
                                if self.scan.video_count > 0 {
                                    parts.push(format!(
                                        "{} {}",
                                        self.scan.video_count,
                                        pluralize(self.scan.video_count, "video", "videos")
                                    ));
                                }
                                if self.scan.file_count > 0 {
                                    parts.push(format!(
                                        "{} {}",
                                        self.scan.file_count,
                                        pluralize(self.scan.file_count, "file", "files")
                                    ));
                                }
                                if self.scan.sidecar_count > 0 {
                                    parts.push(format!("{} edits", self.scan.sidecar_count));
                                }
                                ui.label(
                                    RichText::new(parts.join("  ·  "))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                            } else {
                                ui.label(
                                    RichText::new("All matched items are already backed up")
                                        .size(14.0)
                                        .strong()
                                        .color(pal.accent),
                                );
                                let mut sub = Vec::new();
                                if self.scan.filtered_out_by_age_count > 0 {
                                    sub.push(format!(
                                        "{} kept by filter",
                                        self.scan.filtered_out_by_age_count
                                    ));
                                }
                                if self.scan.already_synced_count + self.scan.already_in_archive_count
                                    > 0
                                {
                                    sub.push(format!(
                                        "{} already in archive",
                                        self.scan.already_synced_count
                                            + self.scan.already_in_archive_count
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

                    // iPhone Storage Ruler Gauge
                    if dev.storage_total_bytes > 0 {
                        ui.add_space(12.0);
                        let used = dev
                            .storage_total_bytes
                            .saturating_sub(dev.storage_free_bytes);
                        let ratio = (used as f32 / dev.storage_total_bytes as f32).clamp(0.0, 1.0);
                        let bar_col = if ratio > 0.88 {
                            pal.danger
                        } else if ratio > 0.72 {
                            pal.orange
                        } else {
                            pal.accent
                        };
                        let left_lbl = format!(
                            "STORAGE  {} / {}",
                            format_bytes(used),
                            format_bytes(dev.storage_total_bytes)
                        );
                        let right_lbl = format!("{} FREE", format_bytes(dev.storage_free_bytes));
                        paint_instrument_bar(
                            ui,
                            Some(ratio),
                            28.0,
                            bar_col,
                            pal,
                            Some(&left_lbl),
                            Some(&right_lbl),
                        );
                    }
                } else {
                    ui.add_space(10.0);
                    alert_banner(
                        ui,
                        "iPhone is locked or untrusted. Unlock your screen, tap 'Trust This Computer', then click Refresh USB.",
                        pal.orange_soft,
                        pal.orange,
                    );
                }
            } else {
                // NO IPHONE CONNECTED
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Connect your iPhone via USB")
                                .size(22.0)
                                .strong()
                                .color(pal.ink),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "1. Plug in USB cable   ·   2. Unlock iPhone & tap Trust   ·   3. Auto-detects in 2 seconds",
                            )
                            .size(12.5)
                            .color(pal.muted),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if hardware_button(ui, "Scan Now", pal, 32.0) {
                            self.trigger_scan();
                        }
                    });
                });
            }

            if let Some(err) = &self.scan_error {
                ui.add_space(10.0);
                alert_banner(ui, err, pal.danger_soft, pal.danger);
            }
            if let Some(warn) = &self.scan.warning {
                ui.add_space(10.0);
                alert_banner(ui, warn, pal.orange_soft, pal.orange);
            }
        });

        ui.add_space(12.0);

        // 2. LIVE TRANSFER PROGRESS WIDGET (shown while transferring)
        if let Some(p) = self.progress.clone() {
            self.render_progress_card(ui, &p, pal, false);
            ui.add_space(12.0);
        }

        // 3. COMPLETION SUMMARY BANNER (shown right after transfer)
        if let Some(summary) = self.last_summary.clone() {
            render_summary_banner(ui, &summary, pal);
            ui.add_space(12.0);
        }

        // 4. CONTROL DECK: MODE + FILTERS + DESTINATION
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(
                ui,
                pal,
                None,
                "Transfer Mode & Smart Filter",
                Some((
                    if self.config.age_filter == AgeFilter::Custom {
                        "CUSTOM FILTER"
                    } else {
                        self.config.age_filter.label()
                    },
                    pal.accent,
                )),
            );
            ui.add_space(10.0);

            // Mode Cards (2 equal columns)
            ui.columns(2, |cols| {
                let is_move = self.config.mode == TransferMode::MoveAndFreeSpace;
                if mode_tile(
                    &mut cols[0],
                    "Move & Free Space",
                    "Copy, SHA-256 verify on SSD, then delete from iPhone",
                    "FREES STORAGE",
                    is_move,
                    pal.orange,
                    pal,
                    !self.transferring,
                ) {
                    self.config.mode = TransferMode::MoveAndFreeSpace;
                    self.save_config();
                    self.recompute_plan();
                }

                let is_backup = self.config.mode == TransferMode::BackupOnly;
                if mode_tile(
                    &mut cols[1],
                    "Backup Only",
                    "Copy & sort new items to PC, keep originals on iPhone",
                    "SAFE COPY",
                    is_backup,
                    pal.accent,
                    pal,
                    !self.transferring,
                ) {
                    self.config.mode = TransferMode::BackupOnly;
                    self.save_config();
                    self.recompute_plan();
                }
            });

            ui.add_space(14.0);

            // Filter Presets + Media Type Quick Toggles inside a clean recessed panel
            inset_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());

                let mut filter_changed = false;

                // Row 1: Date filter presets (including Custom!)
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("DATE SCOPE")
                            .size(10.5)
                            .strong()
                            .color(pal.dim),
                    );
                    ui.add_space(6.0);
                    for f in [
                        AgeFilter::All,
                        AgeFilter::KeepCurrentMonth,
                        AgeFilter::OlderThan30Days,
                        AgeFilter::OlderThan90Days,
                        AgeFilter::Custom,
                    ] {
                        let sel = self.config.age_filter == f;
                        if ui
                            .add_enabled_ui(!self.transferring, |ui| {
                                filter_chip(ui, f.label(), sel, pal)
                            })
                            .inner
                            && !sel
                        {
                            self.config.age_filter = f;
                            filter_changed = true;
                        }
                    }
                });

                // Custom Filter Expanded Controls
                if self.config.age_filter == AgeFilter::Custom {
                    ui.add_space(10.0);
                    Frame::new()
                        .fill(pal.card)
                        .stroke(Stroke::new(1.0_f32, pal.border_hi))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());

                            // Custom date rule selector
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("RULE")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.dim),
                                );
                                ui.add_space(4.0);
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

                            ui.add_space(8.0);

                            // Rule-specific inputs
                            match self.config.custom_filter.date_mode {
                                CustomDateMode::OlderThanDays => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("Older than")
                                                .size(12.5)
                                                .color(pal.ink),
                                        );
                                        let resp = ui.add_enabled(
                                            !self.transferring,
                                            egui::DragValue::new(
                                                &mut self.config.custom_filter.older_than_days,
                                            )
                                            .range(1..=3650)
                                            .suffix(" days"),
                                        );
                                        if resp.changed() {
                                            filter_changed = true;
                                        }
                                        ui.add_space(8.0);
                                        for d in [7u32, 14, 45, 60, 180, 365] {
                                            let lbl = format!("{d}d");
                                            if ui
                                                .add_enabled_ui(!self.transferring, |ui| {
                                                    filter_chip(
                                                        ui,
                                                        &lbl,
                                                        self.config.custom_filter.older_than_days
                                                            == d,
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
                                            RichText::new("Items before (YYYY-MM-DD):")
                                                .size(12.5)
                                                .color(pal.ink),
                                        );
                                        let resp = ui.add_enabled(
                                            !self.transferring,
                                            TextEdit::singleline(
                                                &mut self.config.custom_filter.before_date,
                                            )
                                            .desired_width(115.0)
                                            .hint_text("2026-09-15"),
                                        );
                                        if resp.changed() {
                                            filter_changed = true;
                                        }
                                        ui.label(
                                            RichText::new("Strictly earlier than this date")
                                                .size(11.5)
                                                .color(pal.muted),
                                        );
                                    });
                                }
                                CustomDateMode::DateRange => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("From:").size(12.5).color(pal.ink));
                                        let r1 = ui.add_enabled(
                                            !self.transferring,
                                            TextEdit::singleline(
                                                &mut self.config.custom_filter.from_date,
                                            )
                                            .desired_width(110.0)
                                            .hint_text("2025-01-01"),
                                        );
                                        ui.label(RichText::new("To:").size(12.5).color(pal.ink));
                                        let r2 = ui.add_enabled(
                                            !self.transferring,
                                            TextEdit::singleline(
                                                &mut self.config.custom_filter.to_date,
                                            )
                                            .desired_width(110.0)
                                            .hint_text("2026-09-15"),
                                        );
                                        if r1.changed() || r2.changed() {
                                            filter_changed = true;
                                        }
                                        ui.label(
                                            RichText::new("(inclusive)")
                                                .size(11.5)
                                                .color(pal.muted),
                                        );
                                    });
                                }
                                CustomDateMode::AnyDate => {
                                    ui.label(
                                        RichText::new(
                                            "Includes all dates — combine with min file size or media types below.",
                                        )
                                        .size(12.0)
                                        .color(pal.muted),
                                    );
                                }
                            }

                            ui.add_space(8.0);

                            // Min file size filter (great for grabbing giant videos first!)
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("MIN SIZE")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.dim),
                                );
                                ui.add_space(4.0);
                                for (mb, lbl) in [
                                    (0u32, "Any"),
                                    (10, "≥ 10 MB"),
                                    (50, "≥ 50 MB"),
                                    (100, "≥ 100 MB"),
                                    (250, "≥ 250 MB"),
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
                                let resp = ui.add_enabled(
                                    !self.transferring,
                                    egui::DragValue::new(&mut self.config.custom_filter.min_size_mb)
                                        .range(0..=10_000)
                                        .suffix(" MB"),
                                );
                                if resp.changed() {
                                    filter_changed = true;
                                }
                            });

                            if let Some(err) = self.config.custom_filter.validation_error() {
                                ui.add_space(6.0);
                                ui.label(RichText::new(err).size(11.5).color(pal.danger));
                            }
                        });
                }

                ui.add_space(8.0);

                // Row 2: Instant Media Type toggles
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("MEDIA TYPES")
                            .size(10.5)
                            .strong()
                            .color(pal.dim),
                    );
                    ui.add_space(6.0);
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
                    if self.scan.filtered_out_by_age_count > 0 {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!(
                                "{} excluded by filter",
                                self.scan.filtered_out_by_age_count
                            ))
                            .size(11.5)
                            .color(pal.dim),
                        );
                    }
                });

                if filter_changed {
                    self.save_config();
                    self.recompute_plan();
                }
            });

            ui.add_space(12.0);

            // Destination Archive Bar
            inset_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("ARCHIVE DESTINATION")
                                    .size(10.0)
                                    .strong()
                                    .color(pal.dim),
                            );
                            if let Some(free) = self.scan.dest_free_bytes {
                                ui.add_space(6.0);
                                pill_tag(
                                    ui,
                                    &format!("{} FREE ON PC", format_bytes(free)),
                                    pal.accent,
                                    pal,
                                );
                            }
                        });
                        ui.add_space(3.0);
                        let dest_str = self.config.destination_dir.to_string_lossy().to_string();
                        ui.add(
                            egui::Label::new(
                                RichText::new(&dest_str).size(13.0).strong().color(pal.ink),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&dest_str);
                        ui.label(
                            RichText::new(self.config.folder_layout.short_label())
                                .size(11.0)
                                .color(pal.muted),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if hardware_button(ui, "Open", pal, 30.0) {
                            open_folder_in_explorer(&self.config.destination_dir);
                        }
                        ui.add_space(4.0);
                        if !self.transferring && hardware_button(ui, "Change", pal, 30.0) {
                            if let Some(folder) = rfd::FileDialog::new()
                                .set_title("Choose Archive Destination Folder")
                                .set_directory(&self.config.destination_dir)
                                .pick_folder()
                            {
                                self.config.destination_dir = folder;
                                self.save_config();
                                self.recompute_plan();
                            }
                        }
                    });
                });
            });

            ui.add_space(14.0);

            // Primary One-Click Action Button
            let custom_invalid = self.config.age_filter == AgeFilter::Custom
                && self.config.custom_filter.validation_error().is_some();
            let ready = !self.transferring
                && !self.scanning
                && !custom_invalid
                && self
                    .scan
                    .device
                    .as_ref()
                    .map(|d| d.state == DeviceState::Ready)
                    .unwrap_or(false)
                && !self.scan.new_items.is_empty();

            let (cta_label, cta_accent, cta_ink) = if self.transferring {
                (
                    "Transfer in progress...".to_string(),
                    pal.well,
                    pal.dim,
                )
            } else if custom_invalid {
                (
                    "Fix custom date format to continue".to_string(),
                    pal.well,
                    pal.dim,
                )
            } else if self.scan.new_items.is_empty() {
                (
                    "Nothing new to move".to_string(),
                    pal.well,
                    pal.dim,
                )
            } else {
                let verb = match self.config.mode {
                    TransferMode::MoveAndFreeSpace => "Move & Sort",
                    TransferMode::BackupOnly => "Backup & Sort",
                };
                let n = self.scan.new_items.len();
                let col = match self.config.mode {
                    TransferMode::MoveAndFreeSpace => pal.accent,
                    TransferMode::BackupOnly => pal.accent,
                };
                (
                    format!(
                        "{verb} {} {}  ({})",
                        format_count(n),
                        pluralize(n, "item", "items"),
                        format_bytes(self.scan.total_new_bytes)
                    ),
                    col,
                    pal.accent_ink,
                )
            };

            if primary_cta(ui, &cta_label, cta_accent, cta_ink, ready, pal) {
                self.start_transfer();
            }
        });

        // 5. LIVE CHRONOLOGICAL SORTING PREVIEW WIDGET
        if !self.scan.folder_plan.is_empty() && !self.transferring {
            ui.add_space(12.0);
            oled_card(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let badge = if self.scan.new_folders_count > 0 {
                    format!(
                        "{} FOLDERS · {} NEW",
                        self.scan.folder_plan.len(),
                        self.scan.new_folders_count
                    )
                } else {
                    format!("{} FOLDERS", self.scan.folder_plan.len())
                };
                card_header(
                    ui,
                    pal,
                    Some(pal.accent),
                    "Chronological Sorting Preview",
                    Some((&badge, pal.accent)),
                );
                ui.add_space(10.0);
                render_folder_plan_rows(
                    ui,
                    &self.scan.folder_plan,
                    &mut self.show_all_plan_folders,
                    pal,
                );
            });
        }
    }

    fn render_wifi_files(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let active = self.wifi_server.is_some();
            card_header(
                ui,
                pal,
                Some(if active { pal.accent } else { pal.dim }),
                "Wi-Fi Files Drop",
                Some((
                    if active { "LISTENING" } else { "OFFLINE" },
                    if active { pal.accent } else { pal.muted },
                )),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Transfer iOS Files App Documents Over Wi-Fi")
                            .size(18.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(
                            "Send PDFs, ZIPs, Voice Memos, or photos from Safari — auto-sorted into your numbered archive with zero iPhone app.",
                        )
                        .size(12.5)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let lbl = if active { "Stop Server" } else { "Start Wi-Fi Drop" };
                    let (fill, ink) = if active {
                        (pal.orange, Color32::WHITE)
                    } else {
                        (pal.accent, pal.accent_ink)
                    };
                    let btn = Button::new(RichText::new(lbl).size(13.0).strong().color(ink))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(10))
                        .min_size(Vec2::new(135.0, 36.0));
                    if ui.add(btn).clicked() {
                        self.toggle_wifi_server(ctx);
                    }
                });
            });

            if let Some(err) = &self.wifi_error {
                ui.add_space(10.0);
                alert_banner(ui, err, pal.danger_soft, pal.danger);
            }

            if let Some(srv) = &self.wifi_server {
                let info = srv.info.clone();
                ui.add_space(14.0);
                inset_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        // Crisp white quiet-zone frame around QR so iPhone Camera scans instantly in OLED dark mode
                        Frame::new()
                            .fill(Color32::WHITE)
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                qr::paint_qr(ui, &info.url, 150.0);
                            });

                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("SCAN WITH IPHONE CAMERA")
                                    .size(10.5)
                                    .strong()
                                    .color(pal.accent),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(&info.short_url)
                                    .size(16.0)
                                    .strong()
                                    .color(pal.ink),
                            );
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("6-DIGIT SESSION PIN")
                                    .size(10.0)
                                    .strong()
                                    .color(pal.dim),
                            );
                            ui.label(
                                RichText::new(&info.pin)
                                    .size(30.0)
                                    .strong()
                                    .color(pal.accent),
                            );
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if hardware_button(ui, "Copy Direct Link", pal, 30.0) {
                                    ctx.copy_text(info.url.clone());
                                    self.copied_link_toast = true;
                                }
                                if self.copied_link_toast {
                                    ui.add_space(6.0);
                                    pill_tag(ui, "COPIED", pal.accent, pal);
                                }
                            });
                        });
                    });
                });
            }
        });

        if !self.wifi_received.is_empty() {
            ui.add_space(12.0);
            oled_card(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                card_header(
                    ui,
                    pal,
                    Some(pal.accent),
                    "Received This Session",
                    Some((&format!("{} FILES", self.wifi_received.len()), pal.accent)),
                );
                ui.add_space(8.0);
                for f in &self.wifi_received {
                    inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&f.name).size(13.0).strong().color(pal.ink));
                            ui.add_space(6.0);
                            pill_tag(ui, &f.relative_folder, pal.accent, pal);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format_bytes(f.size))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
            });
        }
    }

    fn render_organize_pc(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(
                ui,
                pal,
                Some(if self.pc_running {
                    pal.orange
                } else if self.pc_scanning {
                    pal.accent
                } else {
                    pal.muted
                }),
                "Organize Local PC Folder",
                Some((
                    if self.pc_running {
                        "ORGANIZING"
                    } else if self.pc_scanning {
                        "SCANNING"
                    } else {
                        "EXIF + MP4 SORT"
                    },
                    pal.accent,
                )),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Auto-Sort Any Messy Folder Into Your Archive")
                            .size(18.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(
                            "Reads true EXIF / MP4 capture dates and sorts into your chronological numbered month folders with SHA-256 verification.",
                        )
                        .size(12.5)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !self.pc_running && hardware_button(ui, "Choose Folder", pal, 34.0) {
                        if let Some(folder) = rfd::FileDialog::new()
                            .set_title("Choose Messy PC Folder to Organize")
                            .pick_folder()
                        {
                            self.start_pc_scan(folder, ctx, true);
                        }
                    }
                });
            });

            if let Some(src) = &self.pc_source_dir {
                ui.add_space(10.0);
                inset_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("SOURCE").size(10.0).strong().color(pal.dim));
                        ui.add_space(6.0);
                        let s = src.to_string_lossy().to_string();
                        ui.add(
                            egui::Label::new(RichText::new(&s).size(12.5).strong().color(pal.ink))
                                .truncate(),
                        )
                        .on_hover_text(&s);
                    });
                });
            }

            if self.pc_scanning {
                ui.add_space(12.0);
                let sp = self.pc_scan_progress.clone();
                let (frac, left_lbl, right_lbl) = if sp.folders_total > 0 {
                    let f = (sp.folders_scanned as f32 / sp.folders_total as f32).clamp(0.0, 1.0);
                    (
                        Some(f),
                        format!("{} items · {}", sp.items_found, format_bytes(sp.bytes_found)),
                        format!("{:.0}%", f * 100.0),
                    )
                } else {
                    (None, sp.stage.clone(), "SCANNING".to_string())
                };
                paint_instrument_bar(
                    ui,
                    frac,
                    32.0,
                    pal.accent,
                    pal,
                    Some(&left_lbl),
                    Some(&right_lbl),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&sp.stage).size(12.0).color(pal.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if hardware_button(ui, "Cancel", pal, 26.0) {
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
            ui.add_space(12.0);
            self.render_progress_card(ui, &p, pal, true);
        }

        if let Some(summary) = self.pc_summary.clone() {
            ui.add_space(12.0);
            render_summary_banner(ui, &summary, pal);
        }

        if let Some(plan) = self.pc_plan.clone() {
            if !self.pc_running && !self.pc_scanning {
                ui.add_space(12.0);
                oled_card(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    card_header(
                        ui,
                        pal,
                        Some(pal.accent),
                        "PC Folder Sort Preview",
                        Some((
                            &format!(
                                "{} ITEMS · {}",
                                plan.items.len(),
                                format_bytes(plan.total_bytes)
                            ),
                            pal.accent,
                        )),
                    );
                    ui.add_space(10.0);

                    if plan.items.is_empty() {
                        ui.label(
                            RichText::new("No unsorted files found in this folder.")
                                .size(13.0)
                                .color(pal.muted),
                        );
                    } else {
                        let mut show_all = self.show_all_plan_folders;
                        render_folder_plan_rows(ui, &plan.folder_plan, &mut show_all, pal);
                        self.show_all_plan_folders = show_all;

                        ui.add_space(12.0);
                        ui.columns(2, |cols| {
                            if primary_cta(
                                &mut cols[0],
                                &format!("Move & Sort {} items", plan.items.len()),
                                pal.accent,
                                pal.accent_ink,
                                true,
                                pal,
                            ) {
                                self.start_pc_organize(true, ctx);
                            }
                            let btn = Button::new(
                                RichText::new("Copy & Sort (Keep Originals)")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.ink),
                            )
                            .fill(pal.card_alt)
                            .stroke(Stroke::new(1.0_f32, pal.border_hi))
                            .corner_radius(CornerRadius::same(12))
                            .min_size(Vec2::new(cols[1].available_width(), 46.0));
                            if cols[1].add(btn).clicked() {
                                self.start_pc_organize(false, ctx);
                            }
                        });
                    }
                });
            }
        }
    }

    fn render_activity(&mut self, ui: &mut Ui, pal: &Palette) {
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, pal, Some(pal.accent), "Lifetime Telemetry", None);
            ui.add_space(10.0);
            ui.columns(3, |cols| {
                telemetry_tile(
                    &mut cols[0],
                    "Synced Items",
                    &format_count(self.total_synced_items),
                    Some("SHA-256 verified"),
                    Some(pal.ink),
                    pal,
                );
                telemetry_tile(
                    &mut cols[1],
                    "Total Backed Up",
                    &format_bytes(self.total_copied_bytes),
                    Some("Saved to PC"),
                    Some(pal.accent),
                    pal,
                );
                telemetry_tile(
                    &mut cols[2],
                    "iPhone Space Freed",
                    &format_bytes(self.total_freed_bytes),
                    Some("Reclaimed storage"),
                    Some(pal.orange),
                    pal,
                );
            });
        });

        ui.add_space(12.0);

        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(
                ui,
                pal,
                None,
                "Transfer History",
                Some((&format!("{} RUNS", self.activities.len()), pal.muted)),
            );
            ui.add_space(10.0);

            if self.activities.is_empty() {
                ui.label(
                    RichText::new("No transfers recorded yet.")
                        .size(13.0)
                        .color(pal.muted),
                );
            } else {
                for rec in self.activities.iter().rev().take(30) {
                    inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&rec.action)
                                            .size(13.5)
                                            .strong()
                                            .color(pal.ink),
                                    );
                                    ui.add_space(6.0);
                                    pill_tag(ui, &rec.source, pal.muted, pal);
                                    if rec.warnings > 0 {
                                        ui.add_space(4.0);
                                        pill_tag(
                                            ui,
                                            &format!("{} WARN", rec.warnings),
                                            pal.orange,
                                            pal,
                                        );
                                    }
                                });
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(format!(
                                        "{} {}  ·  {} copied  ·  {} freed",
                                        format_count(rec.item_count),
                                        pluralize(rec.item_count, "item", "items"),
                                        format_bytes(rec.bytes_moved),
                                        format_bytes(rec.bytes_freed)
                                    ))
                                    .size(12.0)
                                    .color(pal.muted),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let local_t = rec.timestamp.with_timezone(&Local);
                                ui.label(
                                    RichText::new(local_t.format("%b %d, %H:%M").to_string())
                                        .size(11.5)
                                        .color(pal.dim),
                                );
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
            }
        });
    }

    fn render_settings(&mut self, ui: &mut Ui, pal: &Palette) {
        // 1. Archive & Folder Layout
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, pal, Some(pal.accent), "Archive & Folder Layout", None);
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
                    .radio(sel, RichText::new(layout.short_label()).size(13.0).color(pal.ink))
                    .clicked()
                    && !sel
                {
                    self.config.folder_layout = layout;
                    changed = true;
                }
            }

            if self.config.folder_layout == FolderLayout::ArchiveTimeline {
                ui.add_space(10.0);
                inset_panel(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Numbering start year (01_January):")
                                .size(12.5)
                                .color(pal.ink),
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
                        ui.add_space(12.0);
                        let now_year = Local::now().year();
                        let label = format!("Pre-create Months up to Dec {now_year}");
                        if hardware_button(ui, &label, pal, 30.0) {
                            match precreate_month_folders(
                                &self.config.destination_dir,
                                self.config.archive_start_year,
                                1,
                                now_year,
                                12,
                                &["Photos", "Videos", "Files"],
                            ) {
                                Ok(n) => {
                                    self.precreate_status_msg = Some(format!(
                                        "Created {n} missing month {} (skipped existing/tagged folders).",
                                        pluralize(n, "folder", "folders")
                                    ));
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
                        ui.label(RichText::new(msg).size(12.0).color(pal.accent));
                    }
                });
            }

            if changed {
                self.save_config();
                self.recompute_plan();
            }
        });

        ui.add_space(12.0);

        // 2. Media & Transfer Preferences
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, pal, None, "Safety & Transfer Preferences", None);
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
                self.save_config();
                self.recompute_plan();
            }
        });

        ui.add_space(12.0);

        // 3. Maintenance & Windows Integration
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, pal, None, "Sync Memory & Windows App", None);
            ui.add_space(10.0);

            ui.horizontal_wrapped(|ui| {
                if !self.confirm_reset {
                    if hardware_button(ui, "Reset Backup Memory", pal, 32.0) {
                        self.confirm_reset = true;
                    }
                } else {
                    let btn = Button::new(
                        RichText::new("Confirm Reset (Re-scan All)")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.danger)
                    .corner_radius(CornerRadius::same(10))
                    .min_size(Vec2::new(0.0, 32.0));
                    if ui.add(btn).clicked() {
                        self.confirm_reset = false;
                        let _ = self.worker.tx.send(WorkerCommand::ResetManifest {
                            config: self.config.clone(),
                        });
                    }
                    if hardware_button(ui, "Cancel", pal, 32.0) {
                        self.confirm_reset = false;
                    }
                }

                ui.add_space(8.0);
                if hardware_button(ui, "Repair Start Menu Shortcut", pal, 32.0) {
                    match install::install_current_exe() {
                        Ok(msg) => self.install_status_msg = Some(msg),
                        Err(e) => self.install_status_msg = Some(format!("Error: {e}")),
                    }
                }
            });

            if let Some(msg) = &self.install_status_msg {
                ui.add_space(8.0);
                ui.label(RichText::new(msg).size(12.0).color(pal.muted));
            }
        });
    }

    fn render_progress_card(
        &mut self,
        ui: &mut Ui,
        p: &TransferProgress,
        pal: &Palette,
        is_pc: bool,
    ) {
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let accent = if p.stage.to_ascii_lowercase().contains("free") {
                pal.orange
            } else {
                pal.accent
            };

            card_header(
                ui,
                pal,
                Some(accent),
                &format!("Live Transfer · {}", p.stage),
                Some((
                    &format!("{} / {}", p.current_index, p.total_items),
                    accent,
                )),
            );
            ui.add_space(10.0);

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

            // Giant percentage + speed readout + Stop button
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{:.0}%", frac * 100.0))
                        .size(38.0)
                        .strong()
                        .color(pal.ink),
                );
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        solid_pill_tag(
                            ui,
                            &format!("{speed_mbs:.1} MB/s"),
                            accent,
                            pal.accent_ink,
                        );
                        ui.add_space(6.0);
                        ui.label(RichText::new(&eta).size(13.0).color(pal.muted));
                    });
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(format!(
                            "{} / {}",
                            format_bytes(p.bytes_done),
                            format_bytes(p.total_bytes)
                        ))
                        .size(12.0)
                        .color(pal.muted),
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    let stop_btn = Button::new(
                        RichText::new("Stop Safely")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.orange)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(10))
                    .min_size(Vec2::new(98.0, 34.0));
                    if ui.add(stop_btn).clicked() {
                        if is_pc {
                            self.pc_cancel.store(true, Ordering::Relaxed);
                        } else {
                            self.worker.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    }
                });
            });

            ui.add_space(10.0);

            // Signature Tall Neon Ruler-Ticked Progress Bar
            paint_instrument_bar(
                ui,
                Some(frac),
                36.0,
                accent,
                pal,
                Some(&p.current_file),
                Some(&format!("{:.0}%", frac * 100.0)),
            );

            ui.add_space(10.0);

            // Current folder + verified / freed strip
            ui.horizontal(|ui| {
                if !p.current_folder.is_empty() {
                    ui.label(RichText::new("INTO").size(10.0).strong().color(pal.dim));
                    ui.add(
                        egui::Label::new(
                            RichText::new(&p.current_folder)
                                .size(12.0)
                                .strong()
                                .color(pal.ink),
                        )
                        .truncate(),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if p.freed_bytes > 0 {
                        pill_tag(
                            ui,
                            &format!("{} FREED", format_bytes(p.freed_bytes)),
                            pal.orange,
                            pal,
                        );
                        ui.add_space(6.0);
                    }
                    pill_tag(
                        ui,
                        &format!("{} VERIFIED", p.verified_count),
                        pal.accent,
                        pal,
                    );
                });
            });
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn mode_tile(
    ui: &mut Ui,
    title: &str,
    desc: &str,
    tag: &str,
    selected: bool,
    accent: Color32,
    pal: &Palette,
    enabled: bool,
) -> bool {
    let fill = if selected {
        Color32::from_rgba_unmultiplied(
            accent.r(),
            accent.g(),
            accent.b(),
            if pal.dark { 22 } else { 18 },
        )
    } else {
        pal.card_alt
    };
    let stroke = if selected {
        Stroke::new(1.5_f32, accent)
    } else {
        Stroke::new(1.0_f32, pal.border)
    };

    let resp = Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                paint_led_dot(ui, if selected { accent } else { pal.dim }, selected && pal.dark);
                ui.add_space(4.0);
                ui.label(RichText::new(title).size(14.0).strong().color(pal.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    pill_tag(ui, tag, if selected { accent } else { pal.dim }, pal);
                });
            });
            ui.add_space(4.0);
            ui.label(RichText::new(desc).size(11.5).color(pal.muted));
        })
        .response;

    if !enabled {
        return false;
    }
    let click = ui.interact(resp.rect, ui.id().with(title), Sense::click());
    if click.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    click.clicked()
}

fn render_folder_plan_rows(
    ui: &mut Ui,
    folders: &[FolderPlanEntry],
    show_all: &mut bool,
    pal: &Palette,
) {
    let limit = if *show_all { folders.len() } else { 6 };
    for entry in folders.iter().take(limit) {
        inset_panel(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&entry.relative_dir)
                        .size(12.5)
                        .strong()
                        .color(pal.ink),
                );
                if entry.will_create {
                    ui.add_space(6.0);
                    solid_pill_tag(ui, "+ NEW", pal.accent, pal.accent_ink);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format_bytes(entry.total_bytes))
                            .size(12.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            entry.item_count,
                            pluralize(entry.item_count, "item", "items")
                        ))
                        .size(12.0)
                        .color(pal.muted),
                    );
                });
            });
        });
        ui.add_space(5.0);
    }

    if folders.len() > 6 {
        ui.add_space(4.0);
        let label = if *show_all {
            "Show fewer folders".to_string()
        } else {
            format!("Show all {} folders", folders.len())
        };
        if hardware_button(ui, &label, pal, 28.0) {
            *show_all = !*show_all;
        }
    }
}

fn render_summary_banner(ui: &mut Ui, summary: &TransferSummary, pal: &Palette) {
    let has_issues = summary.failed_count > 0 || summary.delete_failed_count > 0;
    let accent = if summary.cancelled || has_issues {
        pal.orange
    } else {
        pal.accent
    };

    oled_card(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if summary.cancelled {
            "Transfer Stopped Safely"
        } else if has_issues {
            "Completed With Warnings"
        } else {
            "Transfer Complete & Verified"
        };
        card_header(ui, pal, Some(accent), title, None);
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} copied ({})  ·  {} SHA-256 verified  ·  {} freed ({})",
                    summary.copied_count,
                    format_bytes(summary.bytes_copied),
                    summary.verified_count,
                    summary.deleted_count,
                    format_bytes(summary.bytes_freed)
                ))
                .size(13.0)
                .strong()
                .color(pal.ink),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if hardware_button(ui, "Open Archive", pal, 28.0) {
                    open_folder_in_explorer(&summary.destination);
                }
            });
        });

        if !summary.issues.is_empty() {
            ui.add_space(8.0);
            for issue in summary.issues.iter().take(5) {
                ui.label(RichText::new(format!("• {issue}")).size(11.5).color(pal.orange));
            }
            if summary.issues.len() > 5 {
                ui.label(
                    RichText::new(format!("...and {} more warnings", summary.issues.len() - 5))
                        .size(11.5)
                        .color(pal.muted),
                );
            }
        }
    });
}

fn format_count(n: usize) -> String {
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

fn pluralize<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
    if count == 1 {
        singular
    } else {
        plural
    }
}

fn open_folder_in_explorer(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn();
    }
}

fn apply_visuals(ctx: &egui::Context, dark: bool) {
    let pal = Palette::for_mode(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = pal.canvas;
    visuals.window_fill = pal.card;
    visuals.extreme_bg_color = pal.well;
    visuals.widgets.noninteractive.bg_fill = pal.card;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.inactive.bg_fill = pal.card_alt;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.hovered.bg_fill = pal.well;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border_hi);
    visuals.widgets.active.bg_fill = pal.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent_ink);
    ctx.set_visuals(visuals);
}

fn load_windows_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\seguisb.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "segoe_ui".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

// Keep `month_name` import clean if unused directly in UI
#[allow(dead_code)]
fn _month_preview(m: u32) -> &'static str {
    month_name(m)
}
