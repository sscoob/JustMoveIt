pub mod qr;

use crate::config::AppConfig;
use crate::engine::{WorkerCommand, WorkerEvent, WorkerHandle};
use crate::install;
use crate::model::{
    format_bytes, format_eta, ActivityRecord, DeviceState, FolderLayout, ScanResult, TransferMode,
    TransferProgress, TransferSummary,
};
use crate::wifi_drop::{ReceivedFile, WifiDropServer, WifiEvent};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame,
    Layout, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    UsbSync,
    WifiFiles,
    Activity,
    Settings,
}

struct Palette {
    bg: Color32,
    surface: Color32,
    surface_alt: Color32,
    border: Color32,
    ink: Color32,
    muted: Color32,
    accent: Color32,
    accent_soft: Color32,
    success: Color32,
    success_soft: Color32,
    warn: Color32,
    warn_soft: Color32,
    danger: Color32,
}

impl Palette {
    fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                bg: Color32::from_rgb(13, 13, 15),
                surface: Color32::from_rgb(22, 22, 26),
                surface_alt: Color32::from_rgb(30, 30, 35),
                border: Color32::from_rgb(46, 46, 54),
                ink: Color32::from_rgb(245, 245, 247),
                muted: Color32::from_rgb(156, 156, 166),
                accent: Color32::from_rgb(59, 130, 246),
                accent_soft: Color32::from_rgba_unmultiplied(59, 130, 246, 28),
                success: Color32::from_rgb(34, 197, 94),
                success_soft: Color32::from_rgba_unmultiplied(34, 197, 94, 28),
                warn: Color32::from_rgb(245, 158, 11),
                warn_soft: Color32::from_rgba_unmultiplied(245, 158, 11, 28),
                danger: Color32::from_rgb(239, 68, 68),
            }
        } else {
            Self {
                bg: Color32::from_rgb(255, 255, 255),
                surface: Color32::from_rgb(247, 247, 249),
                surface_alt: Color32::from_rgb(238, 239, 243),
                border: Color32::from_rgb(226, 226, 232),
                ink: Color32::from_rgb(17, 17, 19),
                muted: Color32::from_rgb(100, 100, 112),
                accent: Color32::from_rgb(37, 99, 235),
                accent_soft: Color32::from_rgb(235, 242, 255),
                success: Color32::from_rgb(22, 163, 74),
                success_soft: Color32::from_rgb(236, 253, 243),
                warn: Color32::from_rgb(217, 119, 6),
                warn_soft: Color32::from_rgb(255, 247, 230),
                danger: Color32::from_rgb(220, 38, 38),
            }
        }
    }
}

pub struct JustMoveItApp {
    data_dir: PathBuf,
    config: AppConfig,
    tab: Tab,
    worker: WorkerHandle,
    scanning: bool,
    scan: ScanResult,
    scan_error: Option<String>,
    selected_device_id: Option<String>,
    transferring: bool,
    progress: Option<TransferProgress>,
    last_summary: Option<TransferSummary>,
    total_synced_items: usize,
    total_copied_bytes: u64,
    total_freed_bytes: u64,
    activities: Vec<ActivityRecord>,
    wifi_server: Option<WifiDropServer>,
    wifi_received: Vec<ReceivedFile>,
    wifi_error: Option<String>,
    confirm_reset: bool,
    install_status_msg: Option<String>,
    copied_link_toast: bool,
}

impl JustMoveItApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        data_dir: PathBuf,
        mock_device_dir: Option<PathBuf>,
        initial_tab: Tab,
        auto_start_wifi: bool,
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
            scan: ScanResult::default(),
            scan_error: None,
            selected_device_id: None,
            transferring: false,
            progress: None,
            last_summary: None,
            total_synced_items: 0,
            total_copied_bytes: 0,
            total_freed_bytes: 0,
            activities: Vec::new(),
            wifi_server: None,
            wifi_received: Vec::new(),
            wifi_error: None,
            confirm_reset: false,
            install_status_msg: None,
            copied_link_toast: false,
        };

        if auto_start_wifi {
            app.toggle_wifi_server(&cc.egui_ctx);
        }

        app
    }

    fn save_config(&self) {
        let _ = self.config.save(&self.data_dir);
    }

    fn trigger_scan(&mut self) {
        if self.transferring {
            return;
        }
        self.scanning = true;
        self.scan_error = None;
        let _ = self.worker.tx.send(WorkerCommand::ScanNow {
            preferred_device_id: self.selected_device_id.clone(),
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
        self.transferring = true;
        self.last_summary = None;
        self.progress = Some(TransferProgress {
            current_index: 0,
            total_items: self.scan.new_items.len(),
            bytes_done: 0,
            total_bytes: self.scan.total_new_bytes,
            current_file: "Preparing...".to_string(),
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

    fn poll_events(&mut self) {
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                WorkerEvent::Scanning => {
                    self.scanning = true;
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
        if reload_stats {
            let _ = self.worker.tx.send(WorkerCommand::ReloadManifest);
        }
    }
}

impl Drop for JustMoveItApp {
    fn drop(&mut self) {
        self.worker.cancel_flag.store(true, Ordering::Relaxed);
        let _ = self.worker.tx.send(WorkerCommand::Shutdown);
        if let Some(mut srv) = self.wifi_server.take() {
            srv.stop();
        }
    }
}

impl eframe::App for JustMoveItApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();
        let pal = Palette::for_mode(self.config.dark_mode);

        // Top Navigation Bar
        egui::TopBottomPanel::top("top_bar")
            .exact_height(56.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal.bg)
                    .inner_margin(Margin::symmetric(22, 10)),
            )
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(panel_rect.min.x - 22.0, panel_rect.max.y + 9.5),
                        Pos2::new(panel_rect.max.x + 22.0, panel_rect.max.y + 9.5),
                    ],
                    Stroke::new(1.0_f32, pal.border),
                );
                ui.horizontal_centered(|ui| {
                    // Brand mark + name
                    paint_logo_mark(ui, 26.0, pal.accent);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("JustMoveIt")
                            .size(16.5)
                            .strong()
                            .color(pal.ink),
                    );

                    ui.add_space(20.0);

                    // Clean minimal tab pills
                    for (tab, label) in [
                        (Tab::UsbSync, "USB Sync"),
                        (Tab::WifiFiles, "iPhone Files"),
                        (Tab::Activity, "Activity"),
                        (Tab::Settings, "Settings"),
                    ] {
                        let active = self.tab == tab;
                        let fill = if active {
                            pal.ink
                        } else {
                            Color32::TRANSPARENT
                        };
                        let text_col = if active { pal.bg } else { pal.muted };
                        let btn = Button::new(RichText::new(label).size(13.5).strong().color(text_col))
                            .fill(fill)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(0.0, 32.0));
                        if ui.add(btn).clicked() {
                            self.tab = tab;
                            self.confirm_reset = false;
                        }
                        ui.add_space(2.0);
                    }

                    // Right side: theme toggle
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.config.dark_mode { "Light" } else { "Dark" };
                        let btn = Button::new(RichText::new(label).size(12.5).color(pal.muted))
                            .fill(pal.surface)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(56.0, 30.0));
                        if ui.add(btn).clicked() {
                            self.config.dark_mode = !self.config.dark_mode;
                            apply_visuals(ctx, self.config.dark_mode);
                            self.save_config();
                        }
                    });
                });
            });

        // Main Content Canvas
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal.bg)
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    match self.tab {
                        Tab::UsbSync => self.render_usb_sync(ui, &pal),
                        Tab::WifiFiles => self.render_wifi_files(ui, ctx, &pal),
                        Tab::Activity => self.render_activity(ui, &pal),
                        Tab::Settings => self.render_settings(ui, &pal),
                    }
                });
            });
    }
}

impl JustMoveItApp {
    fn render_usb_sync(&mut self, ui: &mut Ui, pal: &Palette) {
        // 1. Device Status Card
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                let (dot_col, title_text) = match (&self.scan.device, self.scanning) {
                    (Some(d), _) if d.state == DeviceState::Ready => (pal.success, d.name.clone()),
                    (Some(d), _) => (pal.warn, format!("{} (Locked)", d.name)),
                    (None, true) => (pal.accent, "Looking for iPhone...".to_string()),
                    (None, false) => (pal.muted, "No iPhone connected".to_string()),
                };

                paint_status_dot(ui, dot_col);
                ui.add_space(4.0);
                ui.label(RichText::new(title_text).size(16.0).strong().color(pal.ink));

                if self.scan.all_devices.len() > 1 && !self.transferring {
                    ui.add_space(8.0);
                    egui::ComboBox::from_id_salt("device_picker")
                        .selected_text(
                            self.scan
                                .device
                                .as_ref()
                                .map(|d| d.name.as_str())
                                .unwrap_or("Select device"),
                        )
                        .show_ui(ui, |ui| {
                            let all = self.scan.all_devices.clone();
                            for dev in all {
                                let selected = self.selected_device_id.as_deref() == Some(&dev.id);
                                if ui.selectable_label(selected, &dev.name).clicked() {
                                    self.selected_device_id = Some(dev.id);
                                    self.trigger_scan();
                                }
                            }
                        });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let refresh_btn = Button::new(
                        RichText::new(if self.scanning { "Scanning..." } else { "Refresh" })
                            .size(12.5)
                            .color(pal.ink),
                    )
                    .fill(pal.bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(78.0, 30.0));

                    if ui.add_enabled(!self.transferring && !self.scanning, refresh_btn).clicked() {
                        self.trigger_scan();
                    }
                });
            });

            ui.add_space(10.0);

            if let Some(err) = &self.scan_error {
                banner(ui, pal.warn_soft, pal.warn, err);
            } else if let Some(dev) = &self.scan.device {
                if dev.state == DeviceState::LockedOrUntrusted {
                    banner(
                        ui,
                        pal.warn_soft,
                        pal.warn,
                        "1. Unlock your iPhone   2. Tap \"Trust\" on your iPhone screen   — checking automatically...",
                    );
                } else {
                    let new_count = self.scan.new_items.len();
                    if new_count > 0 {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} new {}",
                                    new_count,
                                    if new_count == 1 { "item" } else { "items" }
                                ))
                                .size(24.0)
                                .strong()
                                .color(pal.ink),
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(format!(
                                    "({})",
                                    format_bytes(self.scan.total_new_bytes)
                                ))
                                .size(18.0)
                                .color(pal.accent)
                                .strong(),
                            );
                        });
                        ui.add_space(4.0);
                        let mut parts = Vec::new();
                        if self.scan.photo_count > 0 {
                            parts.push(pluralize(self.scan.photo_count, "photo", "photos"));
                        }
                        if self.scan.video_count > 0 {
                            parts.push(pluralize(self.scan.video_count, "video", "videos"));
                        }
                        if self.scan.file_count > 0 {
                            parts.push(pluralize(self.scan.file_count, "file", "files"));
                        }
                        if self.scan.sidecar_count > 0 {
                            parts.push(pluralize(self.scan.sidecar_count, "edit", "edits"));
                        }
                        if self.scan.already_synced_count > 0 {
                            parts.push(format!(
                                "{} already backed up",
                                self.scan.already_synced_count
                            ));
                        }
                        ui.label(RichText::new(parts.join("  ·  ")).size(13.0).color(pal.muted));
                    } else {
                        ui.label(
                            RichText::new("Everything on your iPhone is already backed up.")
                                .size(17.0)
                                .strong()
                                .color(pal.success),
                        );
                        if self.scan.already_synced_count > 0 {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} items previously synced and skipped automatically.",
                                    self.scan.already_synced_count
                                ))
                                .size(13.0)
                                .color(pal.muted),
                            );
                        }
                    }

                    // Storage bar if reported by device
                    if dev.storage_total_bytes > 0 {
                        ui.add_space(12.0);
                        let used = dev
                            .storage_total_bytes
                            .saturating_sub(dev.storage_free_bytes);
                        let frac = (used as f32 / dev.storage_total_bytes as f32).clamp(0.0, 1.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("iPhone Storage")
                                    .size(12.0)
                                    .strong()
                                    .color(pal.muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} free of {}",
                                        format_bytes(dev.storage_free_bytes),
                                        format_bytes(dev.storage_total_bytes)
                                    ))
                                    .size(12.0)
                                    .color(pal.muted),
                                );
                            });
                        });
                        ui.add_space(4.0);
                        let bar_color = if frac > 0.88 { pal.warn } else { pal.accent };
                        paint_progress_bar(ui, frac, 7.0, pal.surface_alt, bar_color);
                    }
                }
            } else {
                ui.label(
                    RichText::new("Plug in your iPhone with a USB cable, unlock it, and tap Trust.")
                        .size(13.5)
                        .color(pal.muted),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "JustMoveIt detects your iPhone automatically. No iTunes or iPhone app needed.",
                    )
                    .size(12.5)
                    .color(pal.muted),
                );
            }
        });

        ui.add_space(14.0);

        // 2. Mode Selector (Move & Free Space vs Backup Only)
        ui.columns(2, |cols| {
            let move_selected = self.config.mode == TransferMode::MoveAndFreeSpace;
            if mode_card(
                &mut cols[0],
                pal,
                "Move & Free Space",
                "Copies to PC, verifies 100%, then deletes from iPhone",
                move_selected,
                !self.transferring,
            ) {
                self.config.mode = TransferMode::MoveAndFreeSpace;
                self.save_config();
            }

            let backup_selected = self.config.mode == TransferMode::BackupOnly;
            if mode_card(
                &mut cols[1],
                pal,
                "Backup Only",
                "Copies new items to PC and keeps them on iPhone",
                backup_selected,
                !self.transferring,
            ) {
                self.config.mode = TransferMode::BackupOnly;
                self.save_config();
            }
        });

        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Safe by design: every file is SHA-256 verified on your PC before anything is removed from your iPhone.",
            )
            .size(12.0)
            .color(pal.muted),
        );

        ui.add_space(14.0);

        // 3. Destination Folder Row
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Save to").size(13.0).strong().color(pal.muted));
                ui.add_space(6.0);
                let path_str = self.config.destination_dir.to_string_lossy().to_string();
                let path_max_w = (ui.available_width() - 160.0).max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(path_max_w, 30.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&path_str).size(13.5).strong().color(pal.ink))
                                .truncate(),
                        )
                        .on_hover_text(&path_str);
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let open_btn = Button::new(RichText::new("Open").size(12.5).color(pal.ink))
                        .fill(pal.bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(62.0, 30.0));
                    if ui.add(open_btn).clicked() {
                        open_folder_in_explorer(&self.config.destination_dir);
                    }

                    ui.add_space(6.0);

                    let change_btn = Button::new(RichText::new("Change").size(12.5).color(pal.ink))
                        .fill(pal.bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(72.0, 30.0));
                    if ui.add_enabled(!self.transferring, change_btn).clicked() {
                        if let Some(picked) = rfd::FileDialog::new()
                            .set_title("Choose backup folder for iPhone files")
                            .pick_folder()
                        {
                            self.config.destination_dir = picked;
                            self.save_config();
                        }
                    }
                });
            });
        });

        ui.add_space(18.0);

        // 4. Primary Action Button OR Live Progress Panel
        if self.transferring {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(p) = &self.progress {
                    let frac = if p.total_bytes > 0 {
                        (p.bytes_done as f32 / p.total_bytes as f32).clamp(0.0, 1.0)
                    } else if p.total_items > 0 {
                        (p.current_index as f32 / p.total_items as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {} of {}  ·  {}",
                                p.stage, p.current_index, p.total_items, p.current_file
                            ))
                            .size(13.5)
                            .strong()
                            .color(pal.ink),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let rem_bytes = p.total_bytes.saturating_sub(p.bytes_done) as f64;
                            let eta = if p.speed_bytes_per_sec > 100.0 {
                                format_eta(rem_bytes / p.speed_bytes_per_sec)
                            } else {
                                "calculating...".to_string()
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{}/s  ·  {}",
                                    format_bytes(p.speed_bytes_per_sec as u64),
                                    eta
                                ))
                                .size(12.5)
                                .color(pal.muted),
                            );
                        });
                    });

                    ui.add_space(8.0);
                    paint_progress_bar(ui, frac, 10.0, pal.surface_alt, pal.accent);
                    ui.add_space(10.0);

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} / {}  ·  Verified: {}  ·  Freed: {}",
                                format_bytes(p.bytes_done),
                                format_bytes(p.total_bytes),
                                p.verified_count,
                                format_bytes(p.freed_bytes),
                            ))
                            .size(12.5)
                            .color(pal.muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let stop_btn = Button::new(
                                RichText::new("Stop").size(13.0).strong().color(pal.danger),
                            )
                            .fill(pal.bg)
                            .stroke(Stroke::new(1.0_f32, pal.danger))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(76.0, 32.0));
                            if ui.add(stop_btn).clicked() {
                                self.worker.cancel_flag.store(true, Ordering::Relaxed);
                            }
                        });
                    });
                }
            });
        } else {
            let ready = self
                .scan
                .device
                .as_ref()
                .map(|d| d.state == DeviceState::Ready)
                .unwrap_or(false);
            let count = self.scan.new_items.len();
            let can_run = ready && count > 0 && !self.scanning;

            let label = if !ready {
                "Plug in & unlock your iPhone to start".to_string()
            } else if count == 0 {
                "All Caught Up — 0 New Items".to_string()
            } else {
                let sz = format_bytes(self.scan.total_new_bytes);
                match self.config.mode {
                    TransferMode::MoveAndFreeSpace => {
                        format!("Move {count} Items & Free {sz}")
                    }
                    TransferMode::BackupOnly => {
                        format!("Backup {count} Items ({sz})")
                    }
                }
            };

            let fill = if can_run { pal.accent } else { pal.surface_alt };
            let txt_col = if can_run { Color32::WHITE } else { pal.muted };

            let big_btn = Button::new(RichText::new(label).size(15.5).strong().color(txt_col))
                .fill(fill)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(12));

            let avail_w = ui.available_width();
            if ui
                .add_enabled_ui(can_run, |ui| ui.add_sized(Vec2::new(avail_w, 50.0), big_btn))
                .inner
                .clicked()
            {
                self.start_transfer();
            }
        }

        // 5. Completion Summary Banner
        if let Some(summary) = self.last_summary.clone() {
            ui.add_space(14.0);
            let has_issues = !summary.issues.is_empty() || summary.cancelled || summary.failed_count > 0;
            let (bg, fg) = if has_issues {
                (pal.warn_soft, pal.warn)
            } else {
                (pal.success_soft, pal.success)
            };

            Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0_f32, fg))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let headline = if summary.cancelled {
                            format!(
                                "Stopped early — {} verified safely ({} freed).",
                                summary.verified_count,
                                format_bytes(summary.bytes_freed)
                            )
                        } else if summary.mode == TransferMode::MoveAndFreeSpace {
                            format!(
                                "Done! {} items moved & verified · {} freed from your iPhone.",
                                summary.verified_count,
                                format_bytes(summary.bytes_freed)
                            )
                        } else {
                            format!(
                                "Done! {} items backed up & verified ({}).",
                                summary.verified_count,
                                format_bytes(summary.bytes_copied)
                            )
                        };
                        ui.label(RichText::new(headline).size(14.0).strong().color(fg));

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    Button::new(RichText::new("Dismiss").size(12.0).color(pal.muted))
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                )
                                .clicked()
                            {
                                self.last_summary = None;
                            }
                            ui.add_space(4.0);
                            if ui
                                .add(
                                    Button::new(RichText::new("Open Folder").size(12.5).strong().color(pal.ink))
                                        .fill(pal.bg)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .corner_radius(CornerRadius::same(8)),
                                )
                                .clicked()
                            {
                                open_folder_in_explorer(&summary.destination);
                            }
                        });
                    });

                    if !summary.issues.is_empty() {
                        ui.add_space(8.0);
                        for issue in summary.issues.iter().take(5) {
                            ui.label(RichText::new(format!("• {issue}")).size(12.5).color(pal.ink));
                        }
                        if summary.issues.len() > 5 {
                            ui.label(
                                RichText::new(format!(
                                    "...and {} more item(s).",
                                    summary.issues.len() - 5
                                ))
                                .size(12.0)
                                .color(pal.muted),
                            );
                        }
                    }
                });
        }
    }

    fn render_wifi_files(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        ui.label(
            RichText::new("iPhone Files (Wi-Fi Drop)")
                .size(20.0)
                .strong()
                .color(pal.ink),
        );
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Apple blocks the iPhone \"Files\" app (PDFs, ZIPs, Voice Memos, Docs) over USB. Use Wi-Fi Drop to move any iPhone file straight to your PC — no iPhone app required.",
                )
                .size(13.5)
                .color(pal.muted),
            )
            .wrap(),
        );

        ui.add_space(14.0);

        let running = self.wifi_server.is_some();
        let toggle_label = if running {
            "Stop Wi-Fi Drop"
        } else {
            "Start Wi-Fi Drop"
        };
        let fill = if running { pal.surface_alt } else { pal.accent };
        let fg = if running { pal.ink } else { Color32::WHITE };

        if ui
            .add_sized(
                Vec2::new(190.0, 40.0),
                Button::new(RichText::new(toggle_label).size(14.0).strong().color(fg))
                    .fill(fill)
                    .stroke(if running {
                        Stroke::new(1.0_f32, pal.border)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(10)),
            )
            .clicked()
        {
            self.toggle_wifi_server(ctx);
        }

        if let Some(err) = &self.wifi_error {
            ui.add_space(10.0);
            banner(ui, pal.warn_soft, pal.warn, err);
        }

        if let Some(srv) = &self.wifi_server {
            let info = srv.info.clone();
            ui.add_space(16.0);
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    qr::paint_qr(ui, &info.url, 172.0);
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("1. Point your iPhone Camera at this QR code")
                                .size(14.0)
                                .strong()
                                .color(pal.ink),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("2. Tap the Safari link — no login needed")
                                .size(13.5)
                                .color(pal.muted),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("3. Tap \"Choose Files from iPhone\" to send")
                                .size(13.5)
                                .color(pal.muted),
                        );

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&info.short_url)
                                    .size(13.5)
                                    .strong()
                                    .color(pal.accent),
                            );
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(if self.copied_link_toast {
                                            "Copied!"
                                        } else {
                                            "Copy Link"
                                        })
                                        .size(12.0)
                                        .color(pal.ink),
                                    )
                                    .fill(pal.bg)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                ui.ctx().copy_text(info.url.clone());
                                self.copied_link_toast = true;
                            }
                        });

                        ui.add_space(6.0);
                        let pin_fmt = format!("{} {}", &info.pin[..3], &info.pin[3..]);
                        ui.label(
                            RichText::new(format!("Manual PIN: {pin_fmt}"))
                                .size(13.0)
                                .strong()
                                .color(pal.ink),
                        );

                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Both devices must be on the same Wi-Fi. If Windows Firewall prompts, allow Private networks.",
                                )
                                .size(11.5)
                                .color(pal.muted),
                            )
                            .wrap(),
                        );
                    });
                });
            });
        }

        if !self.wifi_received.is_empty() {
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Received ({})", self.wifi_received.len()))
                        .size(14.5)
                        .strong()
                        .color(pal.ink),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            Button::new(RichText::new("Open iPhone Files Folder").size(12.5).color(pal.ink))
                                .fill(pal.surface)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .clicked()
                    {
                        open_folder_in_explorer(&self.config.destination_dir.join("iPhone Files"));
                    }
                });
            });
            ui.add_space(6.0);
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for f in self.wifi_received.iter().take(15) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&f.name).size(13.0).strong().color(pal.ink));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format_bytes(f.size))
                                    .size(12.5)
                                    .color(pal.success),
                            );
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        }
    }

    fn render_activity(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.label(RichText::new("Activity").size(20.0).strong().color(pal.ink));
        ui.add_space(12.0);

        ui.columns(2, |cols| {
            stat_card(
                &mut cols[0],
                pal,
                "Total Backed Up",
                &format_bytes(self.total_copied_bytes),
                &format!("{} files tracked", self.total_synced_items),
            );
            stat_card(
                &mut cols[1],
                pal,
                "Total iPhone Space Freed",
                &format_bytes(self.total_freed_bytes),
                "Verified before removal",
            );
        });

        ui.add_space(16.0);
        if self.activities.is_empty() {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("No transfers yet. Plug in your iPhone on the USB Sync tab to get started.")
                        .size(13.5)
                        .color(pal.muted),
                );
            });
            return;
        }

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, rec) in self.activities.iter().rev().take(30).enumerate() {
                if i > 0 {
                    ui.separator();
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} · {} ({} {})",
                                rec.action,
                                rec.source,
                                rec.item_count,
                                if rec.item_count == 1 { "item" } else { "items" }
                            ))
                            .size(13.5)
                            .strong()
                            .color(pal.ink),
                        );
                        let local_time = rec
                            .timestamp
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M");
                        let detail = if rec.bytes_freed > 0 {
                            format!(
                                "{local_time}  ·  {} copied  ·  {} freed",
                                format_bytes(rec.bytes_moved),
                                format_bytes(rec.bytes_freed)
                            )
                        } else {
                            format!("{local_time}  ·  {}", format_bytes(rec.bytes_moved))
                        };
                        ui.label(RichText::new(detail).size(12.0).color(pal.muted));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let dest_path = PathBuf::from(&rec.destination);
                        if ui
                            .add(
                                Button::new(RichText::new("Open").size(12.0).color(pal.ink))
                                    .fill(pal.bg)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(6)),
                            )
                            .clicked()
                        {
                            open_folder_in_explorer(&dest_path);
                        }
                    });
                });
                ui.add_space(4.0);
            }
        });
    }

    fn render_settings(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.label(RichText::new("Settings").size(20.0).strong().color(pal.ink));
        ui.add_space(12.0);

        let mut changed = false;
        let mut need_rescan = false;

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Folder organization")
                    .size(14.5)
                    .strong()
                    .color(pal.ink),
            );
            ui.add_space(6.0);
            for (layout, label) in [
                (FolderLayout::YearMonth, "By Year / Month  (2026 / 2026-12 / IMG_0001.HEIC)"),
                (FolderLayout::ByType, "By Type  (Photos / Videos / Files)"),
                (FolderLayout::OriginalFolders, "Original iPhone folders  (DCIM / 100APPLE)"),
            ] {
                if ui
                    .radio_value(&mut self.config.folder_layout, layout, label)
                    .changed()
                {
                    changed = true;
                }
            }
        });

        ui.add_space(12.0);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("File types to include")
                    .size(14.5)
                    .strong()
                    .color(pal.ink),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut self.config.include_photos, "Photos (.HEIC, .JPG, .PNG)").changed() {
                    changed = true;
                    need_rescan = true;
                }
                ui.add_space(12.0);
                if ui.checkbox(&mut self.config.include_videos, "Videos (.MOV, .MP4)").changed() {
                    changed = true;
                    need_rescan = true;
                }
                ui.add_space(12.0);
                if ui.checkbox(&mut self.config.include_sidecars, "Edit Sidecars (.AAE)").changed() {
                    changed = true;
                    need_rescan = true;
                }
                ui.add_space(12.0);
                if ui.checkbox(&mut self.config.include_other_files, "Other Files").changed() {
                    changed = true;
                    need_rescan = true;
                }
            });
        });

        if changed {
            self.save_config();
            if need_rescan {
                self.trigger_scan();
            }
        }

        ui.add_space(12.0);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Sync memory")
                            .size(14.5)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} files remembered so they won't be copied twice.",
                            self.total_synced_items
                        ))
                        .size(12.5)
                        .color(pal.muted),
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.confirm_reset {
                        if ui
                            .add(
                                Button::new(RichText::new("Cancel").size(12.5).color(pal.ink))
                                    .fill(pal.bg)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(8)),
                            )
                            .clicked()
                        {
                            self.confirm_reset = false;
                        }
                        ui.add_space(6.0);
                        if ui
                            .add(
                                Button::new(RichText::new("Yes, Reset").size(12.5).strong().color(Color32::WHITE))
                                    .fill(pal.danger)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(8)),
                            )
                            .clicked()
                        {
                            self.confirm_reset = false;
                            let _ = self.worker.tx.send(WorkerCommand::ResetManifest {
                                config: self.config.clone(),
                            });
                        }
                    } else if ui
                        .add_enabled(
                            !self.transferring,
                            Button::new(RichText::new("Reset Sync Memory").size(12.5).color(pal.danger))
                                .fill(pal.bg)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(142.0, 32.0)),
                        )
                        .clicked()
                    {
                        self.confirm_reset = true;
                    }
                });
            });
        });

        ui.add_space(12.0);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("JustMoveIt v{}", install::APP_VERSION))
                            .size(14.0)
                            .strong()
                            .color(pal.ink),
                    );
                    let status = if install::is_installed() {
                        "Installed in Windows Start Menu (searchable in Windows Search)"
                    } else {
                        "Running portable — click Install to add to Windows Search & Start Menu"
                    };
                    ui.label(RichText::new(status).size(12.5).color(pal.muted));
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !install::is_installed()
                        && ui
                            .add(
                                Button::new(RichText::new("Install to Start Menu").size(12.5).strong().color(Color32::WHITE))
                                    .fill(pal.accent)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(Vec2::new(152.0, 32.0)),
                            )
                            .clicked()
                    {
                        match install::install_current_exe() {
                            Ok(msg) => self.install_status_msg = Some(msg),
                            Err(err) => self.install_status_msg = Some(err),
                        }
                    }
                });
            });
            if let Some(msg) = &self.install_status_msg {
                ui.add_space(6.0);
                ui.label(RichText::new(msg).size(12.0).color(pal.accent));
            }
        });
    }
}

fn card_frame(pal: &Palette) -> Frame {
    Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(16))
}

fn mode_card(
    ui: &mut Ui,
    pal: &Palette,
    title: &str,
    subtitle: &str,
    selected: bool,
    enabled: bool,
) -> bool {
    let fill = if selected { pal.accent_soft } else { pal.surface };
    let border = if selected {
        Stroke::new(2.0_f32, pal.accent)
    } else {
        Stroke::new(1.0_f32, pal.border)
    };

    let resp = Frame::new()
        .fill(fill)
        .stroke(border)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.set_min_height(62.0);
                ui.horizontal(|ui| {
                    let title_col = if selected { pal.accent } else { pal.ink };
                    ui.label(RichText::new(title).size(14.5).strong().color(title_col));
                    if selected {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new("Active").size(11.5).strong().color(pal.accent));
                        });
                    }
                });
                ui.add_space(5.0);
                ui.add(egui::Label::new(RichText::new(subtitle).size(12.5).color(pal.muted)).wrap());
            });
        })
        .response;

    if !enabled {
        return false;
    }
    let interact = ui.interact(resp.rect, ui.id().with(title), Sense::click());
    interact.clicked()
}

fn stat_card(ui: &mut Ui, pal: &Palette, label: &str, value: &str, sub: &str) {
    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.label(RichText::new(label).size(12.5).color(pal.muted));
            ui.add_space(4.0);
            ui.label(RichText::new(value).size(22.0).strong().color(pal.ink));
            ui.add_space(2.0);
            ui.label(RichText::new(sub).size(12.0).color(pal.muted));
        });
    });
}

fn banner(ui: &mut Ui, bg: Color32, fg: Color32, text: &str) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(13.0).strong().color(fg));
        });
}

fn paint_status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
}

fn paint_progress_bar(ui: &mut Ui, fraction: f32, height: f32, bg: Color32, fill: Color32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let radius = CornerRadius::same((height / 2.0) as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    let fill_w = (rect.width() * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { height } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w.min(rect.width()), height));
        painter.rect_filled(fill_rect, radius, fill);
    }
}

fn paint_logo_mark(ui: &mut Ui, size: f32, accent: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(17, 17, 19));

    let phone = Rect::from_min_max(
        Pos2::new(rect.min.x + size * 0.20, rect.min.y + size * 0.24),
        Pos2::new(rect.min.x + size * 0.44, rect.min.y + size * 0.76),
    );
    p.rect_stroke(phone, CornerRadius::same(2), Stroke::new(1.8_f32, Color32::WHITE), StrokeKind::Inside);

    let y_mid = rect.center().y;
    let x1 = rect.min.x + size * 0.50;
    let x2 = rect.min.x + size * 0.78;
    p.line_segment([Pos2::new(x1, y_mid), Pos2::new(x2, y_mid)], Stroke::new(2.2_f32, accent));
    p.line_segment(
        [Pos2::new(x2 - size * 0.14, y_mid - size * 0.14), Pos2::new(x2, y_mid)],
        Stroke::new(2.2_f32, accent),
    );
    p.line_segment(
        [Pos2::new(x2 - size * 0.14, y_mid + size * 0.14), Pos2::new(x2, y_mid)],
        Stroke::new(2.2_f32, accent),
    );
}

fn pluralize(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("{count} {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn open_folder_in_explorer(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
}

fn apply_visuals(ctx: &egui::Context, dark: bool) {
    let pal = Palette::for_mode(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.bg;
    visuals.extreme_bg_color = pal.surface;
    visuals.selection.bg_fill = pal.accent;
    visuals.widgets.noninteractive.fg_stroke.color = pal.ink;
    visuals.widgets.inactive.bg_fill = pal.surface;
    visuals.widgets.inactive.weak_bg_fill = pal.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    ctx.set_visuals(visuals);
}

fn load_windows_fonts(ctx: &egui::Context) {
    let font_path = Path::new(r"C:\Windows\Fonts\segoeui.ttf");
    if let Ok(bytes) = std::fs::read(font_path) {
        let mut fonts = FontDefinitions::default();
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".to_owned());
        ctx.set_fonts(fonts);
    }
}
