pub mod qr;
pub mod widgets;

use crate::archive::{
    precreate_month_folders, scan_archive_duplicates, scan_archive_snapshot, ArchiveSnapshot,
    DuplicateAuditProgress, DuplicateAuditResult,
};
use crate::config::AppConfig;
use crate::engine::{WorkerCommand, WorkerEvent, WorkerHandle};
use crate::install;
use crate::model::{
    format_bytes, format_duration, format_eta, ActivityRecord, AgeFilter, CustomDateMode,
    DeviceState, FolderLayout, FolderPlanEntry, ScanProgress, ScanResult, TransferMode,
    TransferProgress, TransferSummary,
};
use crate::organizer::{
    execute_local_organize, scan_local_folder_with_progress, LocalOrganizePlan,
};
use crate::system::{
    allow_wifi_drop_firewall, move_files_to_recycle_bin, TaskbarProgress, WindowsChrome,
};
use crate::wifi_drop::{ReceivedFile, WifiDropServer, WifiEvent};
use chrono::{Datelike, Local};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Frame,
    Layout, Margin, Pos2, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use widgets::{
    alert_banner, card_header, filter_chip, hardware_button, inset_panel, oled_card,
    paint_archive_spectrum_chart, paint_instrument_bar, paint_led_dot, paint_logo_mark,
    paint_media_mix_bar, paint_stage_pipeline, paint_storage_reclaim_bar, pill_tag, primary_cta,
    solid_pill_tag, tactile, telemetry_tile, Palette, Throughput,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    UsbSync,
    WifiFiles,
    OrganizePc,
    Activity,
    Settings,
}

const TABS: [(Tab, &str, egui::Key); 5] = [
    (Tab::UsbSync, "USB Sync", egui::Key::Num1),
    (Tab::WifiFiles, "Wi-Fi Files", egui::Key::Num2),
    (Tab::OrganizePc, "Organize PC", egui::Key::Num3),
    (Tab::Activity, "Activity", egui::Key::Num4),
    (Tab::Settings, "Settings", egui::Key::Num5),
];

#[derive(Default)]
struct FolderPreview {
    expanded: bool,
    query: String,
    inspected: HashSet<String>,
    sort_by_size: bool,
}

struct Toast {
    message: String,
    expires: f64,
    warning: bool,
}

fn same_archive_settings(a: &AppConfig, b: &AppConfig) -> bool {
    a.destination_dir == b.destination_dir
        && a.folder_layout == b.folder_layout
        && a.archive_start_year == b.archive_start_year
        && a.include_photos == b.include_photos
        && a.include_videos == b.include_videos
        && a.include_other_files == b.include_other_files
        && a.include_sidecars == b.include_sidecars
}

fn same_usb_plan(a: &AppConfig, b: &AppConfig) -> bool {
    same_archive_settings(a, b)
        && a.mode == b.mode
        && a.age_filter == b.age_filter
        && a.custom_filter == b.custom_filter
}

enum LocalOrgEvent {
    ScanProgress(ScanProgress),
    Scanned(Result<LocalOrganizePlan, String>),
    Progress(TransferProgress),
    Finished(TransferSummary),
}

enum DupAuditEvent {
    Progress(DuplicateAuditProgress),
    Finished(DuplicateAuditResult),
    Recycled {
        recycled: usize,
        freed_bytes: u64,
        errors: Vec<String>,
    },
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
    plan_pending: bool,
    usb_preview: FolderPreview,
    usb_speed: Throughput,
    total_synced_items: usize,
    total_copied_bytes: u64,
    total_freed_bytes: u64,
    manifest_bytes: u64,
    manifest_raw_lines: usize,
    manifest_corrupt_lines: usize,
    activities: Vec<ActivityRecord>,
    wifi_server: Option<WifiDropServer>,
    wifi_received: Vec<ReceivedFile>,
    wifi_error: Option<String>,
    // Organize PC Folder state
    pc_source_dir: Option<PathBuf>,
    pc_config: Option<AppConfig>,
    pc_preview: FolderPreview,
    pc_speed: Throughput,
    pc_scanning: bool,
    pc_scan_progress: ScanProgress,
    pc_plan: Option<LocalOrganizePlan>,
    pc_error: Option<String>,
    pc_running: bool,
    pc_progress: Option<TransferProgress>,
    pc_summary: Option<TransferSummary>,
    pc_cancel: Arc<AtomicBool>,
    pc_rx: Option<Receiver<LocalOrgEvent>>,
    // Settings & Activity UI state
    confirm_reset: bool,
    show_all_activity: bool,
    expand_summary_issues: bool,
    install_status_msg: Option<String>,
    precreate_status_msg: Option<String>,
    toast: Option<Toast>,
    scroll_to_top: bool,
    resized_window: Option<(f32, f32)>,
    // Native Windows 11 DWM titlebar + Taskbar progress controller
    chrome: WindowsChrome,
    last_window_title: String,
    // Archive Storage Spectrum snapshot (scanned in background for Activity tab)
    archive_snap: Option<ArchiveSnapshot>,
    archive_scanning: bool,
    archive_rx: Option<Receiver<ArchiveSnapshot>>,
    // Archive Duplicate Audit & safe Recycle Bin cleanup state
    dup_scanning: bool,
    dup_cleaning: bool,
    dup_progress: DuplicateAuditProgress,
    dup_result: Option<DuplicateAuditResult>,
    dup_confirm_recycle: bool,
    dup_show_all: bool,
    dup_cancel: Arc<AtomicBool>,
    dup_rx: Option<Receiver<DupAuditEvent>>,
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
            plan_pending: false,
            usb_preview: FolderPreview::default(),
            usb_speed: Throughput::default(),
            total_synced_items: 0,
            total_copied_bytes: 0,
            total_freed_bytes: 0,
            manifest_bytes: 0,
            manifest_raw_lines: 0,
            manifest_corrupt_lines: 0,
            activities: Vec::new(),
            wifi_server: None,
            wifi_received: Vec::new(),
            wifi_error: None,
            pc_source_dir: None,
            pc_config: None,
            pc_preview: FolderPreview::default(),
            pc_speed: Throughput::default(),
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
            show_all_activity: false,
            expand_summary_issues: false,
            install_status_msg: None,
            precreate_status_msg: None,
            toast: None,
            scroll_to_top: false,
            resized_window: None,
            chrome: WindowsChrome::new(),
            last_window_title: "JustMoveIt".to_string(),
            archive_snap: None,
            archive_scanning: false,
            archive_rx: None,
            dup_scanning: false,
            dup_cleaning: false,
            dup_progress: DuplicateAuditProgress::default(),
            dup_result: None,
            dup_confirm_recycle: false,
            dup_show_all: false,
            dup_cancel: Arc::new(AtomicBool::new(false)),
            dup_rx: None,
        };

        if auto_start_wifi {
            app.toggle_wifi_server(&cc.egui_ctx);
        }
        if let Some(src) = initial_pc_source {
            app.start_pc_scan(src, &cc.egui_ctx, true);
        }
        if initial_tab == Tab::Activity {
            app.refresh_archive_snapshot(&cc.egui_ctx);
        }

        app
    }

    fn refresh_archive_snapshot(&mut self, ctx: &egui::Context) {
        if self.archive_scanning {
            return;
        }
        self.archive_scanning = true;
        let dest = self.config.destination_dir.clone();
        let (tx, rx) = mpsc::channel();
        self.archive_rx = Some(rx);
        let ctx_c = ctx.clone();
        thread::spawn(move || {
            let snap = scan_archive_snapshot(&dest);
            let _ = tx.send(snap);
            ctx_c.request_repaint();
        });
    }

    fn start_duplicate_audit(&mut self, ctx: &egui::Context) {
        if self.dup_scanning || self.dup_cleaning {
            return;
        }
        self.dup_cancel.store(true, Ordering::Relaxed);
        self.dup_cancel = Arc::new(AtomicBool::new(false));
        self.dup_scanning = true;
        self.dup_confirm_recycle = false;
        self.dup_result = None;
        self.dup_progress = DuplicateAuditProgress {
            stage: "Indexing archive file sizes...".to_string(),
            ..DuplicateAuditProgress::default()
        };
        let dest = self.config.destination_dir.clone();
        let cancel = Arc::clone(&self.dup_cancel);
        let (tx, rx) = mpsc::channel();
        self.dup_rx = Some(rx);
        let ctx_c = ctx.clone();
        thread::spawn(move || {
            let tx_p = tx.clone();
            let ctx_p = ctx_c.clone();
            let res = scan_archive_duplicates(&dest, &cancel, &mut |p| {
                let _ = tx_p.send(DupAuditEvent::Progress(p));
                ctx_p.request_repaint();
            });
            let _ = tx.send(DupAuditEvent::Finished(res));
            ctx_c.request_repaint();
        });
    }

    fn recycle_duplicate_paths(&mut self, paths: Vec<PathBuf>, expected_bytes: u64, ctx: &egui::Context) {
        if self.dup_scanning || self.dup_cleaning || paths.is_empty() {
            return;
        }
        self.dup_cleaning = true;
        self.dup_confirm_recycle = false;
        let (tx, rx) = mpsc::channel();
        self.dup_rx = Some(rx);
        let ctx_c = ctx.clone();
        thread::spawn(move || {
            let sizes: Vec<u64> = paths
                .iter()
                .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                .collect();
            let (recycled, errors) = move_files_to_recycle_bin(&paths);
            let actual_freed: u64 = paths
                .iter()
                .zip(sizes)
                .filter(|(p, _)| !p.exists())
                .map(|(_, s)| s)
                .sum();
            let freed_bytes = if actual_freed > 0 {
                actual_freed
            } else if recycled == paths.len() {
                expected_bytes
            } else {
                0
            };
            let _ = tx.send(DupAuditEvent::Recycled {
                recycled,
                freed_bytes,
                errors,
            });
            ctx_c.request_repaint();
        });
    }

    fn save_config(&self) {
        let _ = self.config.save(&self.data_dir);
        if let Some(srv) = &self.wifi_server {
            srv.update_target(
                self.config.destination_dir.clone(),
                self.config.folder_layout,
                self.config.archive_start_year,
            );
        }
    }

    fn notify(&mut self, ctx: &egui::Context, message: impl Into<String>, warning: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            expires: ctx.input(|i| i.time) + 2.5,
            warning,
        });
    }

    fn select_tab(&mut self, tab: Tab) {
        self.confirm_reset = false;
        self.dup_confirm_recycle = false;
        self.tab = tab;
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        ctx.input_mut(|i| {
            if (self.confirm_reset || self.dup_confirm_recycle)
                && i.consume_key(Modifiers::NONE, Key::Escape)
            {
                self.confirm_reset = false;
                self.dup_confirm_recycle = false;
            }
            if !i.modifiers.alt && !i.modifiers.shift {
                for (tab, _, key) in TABS {
                    if i.consume_key(Modifiers::CTRL, key) {
                        self.select_tab(tab);
                    }
                }
                if i.consume_key(Modifiers::NONE, Key::F5) || i.consume_key(Modifiers::CTRL, Key::R)
                {
                    self.trigger_scan();
                }
            }
        });
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            if self.pc_running {
                self.notify(ctx, "Wait for Organize PC to finish", true);
            } else if let Some(path) = dropped
                .iter()
                .filter_map(|f| f.path.as_ref())
                .find(|p| p.is_dir())
            {
                self.select_tab(Tab::OrganizePc);
                self.start_pc_scan(path.clone(), ctx, true);
                if dropped.len() > 1 {
                    self.notify(ctx, "Scanning the first folder only", true);
                }
            } else {
                self.notify(ctx, "Drop a folder to scan it", true);
            }
        }
    }

    fn paint_overlays(&mut self, ctx: &egui::Context, pal: &Palette) {
        let (hovering, now) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.time));
        if !hovering && self.toast.is_none() {
            return;
        }
        let mut p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            "feedback".into(),
        ));
        let screen = ctx.screen_rect().shrink(14.0);
        if hovering {
            let (color, text) = if self.pc_running {
                (pal.orange, "Wait for Organize PC to finish")
            } else {
                (pal.accent, "Drop a folder to scan in Organize PC")
            };
            p.rect_filled(screen, 16, pal.accent_soft);
            p.rect_stroke(
                screen,
                16,
                Stroke::new(2.0_f32, color),
                egui::StrokeKind::Inside,
            );
            let galley = p.layout_no_wrap(
                text.into(),
                egui::FontId::proportional(18.0),
                pal.accent_ink,
            );
            let rect = egui::Rect::from_center_size(screen.center(), galley.size());
            p.rect_filled(rect.expand(16.0), 16, color);
            p.galley(rect.min, galley, pal.accent_ink);
        }
        if let Some(toast) = &self.toast {
            let remaining = toast.expires - now;
            if remaining <= 0.0 {
                self.toast = None;
                return;
            }
            const FADE: f64 = 0.35;
            if remaining > FADE {
                ctx.request_repaint_after(Duration::from_secs_f64(remaining - FADE));
            } else {
                p.set_opacity((remaining / FADE) as f32);
                ctx.request_repaint_after(Duration::from_millis(16));
            }
            let color = if toast.warning {
                pal.orange
            } else {
                pal.accent
            };
            let galley = p.layout_no_wrap(
                toast.message.clone(),
                egui::FontId::proportional(13.0),
                pal.ink,
            );
            let rect = egui::Align2::RIGHT_BOTTOM
                .anchor_size(screen.right_bottom(), galley.size() + Vec2::new(48.0, 22.0));
            p.rect_filled(rect, 20, pal.card);
            p.rect_stroke(
                rect,
                20,
                Stroke::new(1.0_f32, pal.border_hi),
                egui::StrokeKind::Inside,
            );
            p.circle_filled(rect.left_center() + Vec2::new(16.0, 0.0), 4.0, color);
            p.galley(rect.min + Vec2::new(30.0, 11.0), galley, pal.ink);
        }
    }

    /// Full USB rescan (for Refresh button or switching device).
    fn trigger_scan(&mut self) {
        if self.transferring || self.scanning {
            return;
        }
        self.scanning = true;
        self.scan_progress = ScanProgress {
            stage: "Refreshing iPhone connection...".to_string(),
            ..ScanProgress::default()
        };
        self.scan_error = None;
        if self
            .worker
            .tx
            .send(WorkerCommand::ScanNow {
                preferred_device_id: self.selected_device_id.clone(),
                config: self.config.clone(),
            })
            .is_err()
        {
            self.scanning = false;
            self.scan_error = Some("USB service unavailable. Restart JustMoveIt.".into());
        }
    }

    /// Instant (<10ms) recomputation of counts and folder preview from cached scan items (no USB wait!).
    fn recompute_plan(&mut self) {
        if self.transferring {
            return;
        }
        self.plan_pending = self
            .worker
            .tx
            .send(WorkerCommand::RecomputePlan {
                config: self.config.clone(),
            })
            .is_ok();
        if !self.plan_pending {
            self.scan_error = Some("USB service unavailable. Restart JustMoveIt.".into());
        }
    }

    fn can_transfer(&self) -> bool {
        !self.transferring
            && !self.scanning
            && !self.plan_pending
            && self.scan_error.is_none()
            && self
                .scan
                .device
                .as_ref()
                .is_some_and(|d| d.state == DeviceState::Ready)
            && !self.scan.new_items.is_empty()
            && (self.config.age_filter != AgeFilter::Custom
                || self.config.custom_filter.validation_error().is_none())
    }

    fn start_transfer(&mut self) {
        if !self.can_transfer() {
            return;
        }
        let Some(dev) = self.scan.device.clone() else {
            return;
        };
        self.transferring = true;
        self.scroll_to_top = true;
        self.usb_speed = Throughput::default();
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
        if self
            .worker
            .tx
            .send(WorkerCommand::StartTransfer {
                device: dev,
                items: self.scan.new_items.clone(),
                config: self.config.clone(),
            })
            .is_err()
        {
            self.transferring = false;
            self.progress = None;
            self.scan_error = Some("USB service unavailable. Restart JustMoveIt.".into());
        }
    }

    fn toggle_wifi_server(&mut self, ctx: &egui::Context) {
        if let Some(mut srv) = self.wifi_server.take() {
            srv.stop();
            self.wifi_error = None;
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
        // A superseded scan must never resume when the next scan starts.
        self.pc_cancel.store(true, Ordering::Relaxed);
        self.pc_cancel = Arc::new(AtomicBool::new(false));
        self.pc_source_dir = Some(folder.clone());
        self.pc_config = Some(self.config.clone());
        self.pc_plan = None;
        self.pc_preview = FolderPreview::default();
        self.pc_scanning = true;
        self.pc_scan_progress = ScanProgress {
            stage: "Scanning PC folder...".to_string(),
            current_folder: folder.to_string_lossy().to_string(),
            ..ScanProgress::default()
        };
        self.pc_error = None;
        if clear_summary {
            self.pc_summary = None;
            self.scroll_to_top = true;
        }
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
        if self.pc_running || self.pc_scanning || self.pc_error.is_some() {
            return;
        }
        let Some(plan) = self.pc_plan.take() else {
            return;
        };
        if plan.items.is_empty() {
            return;
        }
        self.pc_running = true;
        self.pc_speed = Throughput::default();
        self.scroll_to_top = true;
        self.pc_summary = None;
        self.pc_cancel.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&self.pc_cancel);
        let cfg = self.config.clone();
        let data_dir = self.data_dir.clone();
        let (tx, rx) = mpsc::channel();
        self.pc_rx = Some(rx);
        let ctx_c = ctx.clone();

        thread::spawn(move || {
            let summary =
                execute_local_organize(&plan, move_files, &cfg, &data_dir, &cancel, |p| {
                    let _ = tx.send(LocalOrgEvent::Progress(p));
                    ctx_c.request_repaint();
                });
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
                WorkerEvent::ScanComplete(res, config) => {
                    if !same_usb_plan(&config, &self.config) {
                        continue;
                    }
                    self.plan_pending = false;
                    self.scanning = false;
                    self.scan_error = None;
                    if let Some(d) = &res.device {
                        self.selected_device_id = Some(d.id.clone());
                    }
                    self.scan = *res;
                }
                WorkerEvent::ScanError(err) => {
                    self.scanning = false;
                    self.plan_pending = false;
                    self.scan = ScanResult::default();
                    self.scan_error = Some(err);
                }
                WorkerEvent::Progress(p) => {
                    self.usb_speed.record(p.speed_bytes_per_sec);
                    self.progress = Some(p);
                }
                WorkerEvent::TransferFinished(summary) => {
                    self.transferring = false;
                    self.scanning = true;
                    self.progress = None;
                    self.expand_summary_issues = false;
                    if !summary.cancelled
                        && summary.bytes_copied >= 4 * 1024 * 1024
                        && summary.elapsed_secs >= 0.5
                    {
                        let measured = (summary.bytes_copied as f64 / summary.elapsed_secs)
                            .clamp(1_000_000.0, 500_000_000.0);
                        self.config.last_usb_speed_bps = Some(measured);
                        self.save_config();
                    }
                    self.last_summary = Some(summary);
                    self.archive_snap = None;
                    self.chrome.flash_if_unfocused();
                }
                WorkerEvent::ManifestCompacted(res) => match res {
                    Ok(0) => self.notify(ctx, "Sync memory is already compact", false),
                    Ok(removed) => self.notify(
                        ctx,
                        format!(
                            "Compacted sync memory (removed {} redundant {})",
                            format_count(removed),
                            pluralize(removed, "line", "lines")
                        ),
                        false,
                    ),
                    Err(e) => self.notify(ctx, e, true),
                },
                WorkerEvent::ManifestStats {
                    total_synced_items,
                    total_copied_bytes,
                    total_freed_bytes,
                    manifest_bytes,
                    manifest_raw_lines,
                    skipped_corrupt_lines,
                    activities,
                } => {
                    self.total_synced_items = total_synced_items;
                    self.total_copied_bytes = total_copied_bytes;
                    self.total_freed_bytes = total_freed_bytes;
                    self.manifest_bytes = manifest_bytes;
                    self.manifest_raw_lines = manifest_raw_lines;
                    self.manifest_corrupt_lines = skipped_corrupt_lines;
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
                        self.archive_snap = None;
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
                        self.pc_speed.record(p.speed_bytes_per_sec);
                        self.pc_progress = Some(p);
                    }
                    LocalOrgEvent::Finished(summary) => {
                        self.pc_running = false;
                        self.pc_progress = None;
                        self.pc_summary = Some(summary);
                        self.archive_snap = None;
                        self.chrome.flash_if_unfocused();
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

        if let Some(rx) = &self.archive_rx {
            let mut latest = None;
            while let Ok(snap) = rx.try_recv() {
                latest = Some(snap);
            }
            if let Some(snap) = latest {
                self.archive_snap = Some(snap);
                self.archive_scanning = false;
                self.archive_rx = None;
            }
        }

        let mut dup_events = Vec::new();
        if let Some(rx) = &self.dup_rx {
            while let Ok(evt) = rx.try_recv() {
                dup_events.push(evt);
            }
        }
        let mut rescan_after_recycle = false;
        for evt in dup_events {
            match evt {
                DupAuditEvent::Progress(p) => {
                    self.dup_progress = p;
                }
                DupAuditEvent::Finished(res) => {
                    self.dup_scanning = false;
                    self.dup_rx = None;
                    if res.cancelled {
                        self.notify(ctx, "Duplicate scan cancelled", true);
                    } else {
                        self.dup_result = Some(res);
                    }
                }
                DupAuditEvent::Recycled {
                    recycled,
                    freed_bytes,
                    errors,
                } => {
                    self.dup_cleaning = false;
                    self.dup_rx = None;
                    self.archive_snap = None;
                    self.dup_result = None;
                    if errors.is_empty() {
                        let msg = if freed_bytes > 0 {
                            format!(
                                "Moved {} {} to Recycle Bin ({} freed)",
                                recycled,
                                pluralize(recycled, "duplicate", "duplicates"),
                                format_bytes(freed_bytes)
                            )
                        } else {
                            format!(
                                "Moved {} {} to Recycle Bin",
                                recycled,
                                pluralize(recycled, "duplicate", "duplicates")
                            )
                        };
                        self.notify(ctx, msg, false);
                    } else {
                        self.notify(
                            ctx,
                            format!(
                                "Recycled {}, {} failed ({})",
                                recycled,
                                errors.len(),
                                errors[0]
                            ),
                            true,
                        );
                    }
                    rescan_after_recycle = true;
                }
            }
        }
        if rescan_after_recycle {
            self.refresh_archive_snapshot(ctx);
            self.start_duplicate_audit(ctx);
        }
    }

    fn sync_windows_chrome(&mut self, ctx: &egui::Context) {
        self.chrome.sync_theme(self.config.dark_mode);
        let (tb, desired_title) = if self.transferring {
            match &self.progress {
                Some(p) if p.total_bytes > 0 => {
                    let pct = ((p.bytes_done as f64 / p.total_bytes as f64) * 100.0).clamp(0.0, 100.0);
                    let mbs = p.speed_bytes_per_sec / (1024.0 * 1024.0);
                    let rem = p.total_bytes.saturating_sub(p.bytes_done);
                    let title = if p.speed_bytes_per_sec > 1.0 {
                        format!(
                            "JustMoveIt · {pct:.0}% · {mbs:.1} MB/s · {}",
                            format_eta(rem as f64 / p.speed_bytes_per_sec)
                        )
                    } else {
                        format!("JustMoveIt · {pct:.0}% · {}", p.stage)
                    };
                    (TaskbarProgress::Normal(p.bytes_done, p.total_bytes), title)
                }
                Some(p) if p.total_items > 0 => {
                    let pct = ((p.current_index as f64 / p.total_items as f64) * 100.0).clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.current_index as u64, p.total_items as u64),
                        format!("JustMoveIt · {pct:.0}%"),
                    )
                }
                _ => (TaskbarProgress::Indeterminate, "JustMoveIt · Transferring...".to_string()),
            }
        } else if self.pc_running {
            match &self.pc_progress {
                Some(p) if p.total_bytes > 0 => {
                    let pct = ((p.bytes_done as f64 / p.total_bytes as f64) * 100.0).clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.bytes_done, p.total_bytes),
                        format!("JustMoveIt · Organizing {pct:.0}%"),
                    )
                }
                Some(p) if p.total_items > 0 => {
                    let pct = ((p.current_index as f64 / p.total_items as f64) * 100.0).clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.current_index as u64, p.total_items as u64),
                        format!("JustMoveIt · Organizing {pct:.0}%"),
                    )
                }
                _ => (TaskbarProgress::Indeterminate, "JustMoveIt · Organizing...".to_string()),
            }
        } else if self.scanning || self.pc_scanning || self.dup_scanning || self.dup_cleaning {
            (TaskbarProgress::Indeterminate, "JustMoveIt".to_string())
        } else {
            (TaskbarProgress::Off, "JustMoveIt".to_string())
        };
        self.chrome.set_taskbar_progress(tb);
        if desired_title != self.last_window_title {
            self.last_window_title = desired_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(desired_title));
        }
    }
}

impl Drop for JustMoveItApp {
    fn drop(&mut self) {
        if let Some((w, h)) = self.resized_window {
            let prev = self.config.initial_window_size();
            if (w - prev[0]).abs() >= 4.0 || (h - prev[1]).abs() >= 4.0 {
                self.config.window_width = Some(w.clamp(760.0, 2400.0).round());
                self.config.window_height = Some(h.clamp(580.0, 1600.0).round());
                let _ = self.config.save(&self.data_dir);
            }
        }
        self.worker.cancel_flag.store(true, Ordering::Relaxed);
        self.pc_cancel.store(true, Ordering::Relaxed);
        self.dup_cancel.store(true, Ordering::Relaxed);
        let _ = self.worker.tx.send(WorkerCommand::Shutdown);
        if let Some(mut srv) = self.wifi_server.take() {
            srv.stop();
        }
    }
}

impl eframe::App for JustMoveItApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        self.handle_input(ctx);
        self.sync_windows_chrome(ctx);
        let sz = ctx.screen_rect().size();
        if sz.x >= 760.0 && sz.y >= 580.0 {
            let initial = self.config.initial_window_size();
            if (sz.x - initial[0]).abs() >= 4.0 || (sz.y - initial[1]).abs() >= 4.0 {
                self.resized_window = Some((sz.x, sz.y));
            }
        }
        let pal = Palette::for_mode(self.config.dark_mode);

        // Top OLED Instrument Navigation Bar
        egui::TopBottomPanel::top("top_bar")
            .exact_height(54.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal.card)
                    .inner_margin(Margin::symmetric(20, 8)),
            )
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(panel_rect.min.x - 20.0, panel_rect.max.y + 7.5),
                        Pos2::new(panel_rect.max.x + 20.0, panel_rect.max.y + 7.5),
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
                            ui.spacing_mut().interact_size.y = 28.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                ui.spacing_mut().button_padding.x = 9.0;
                                for (index, (tab, label, _)) in TABS.into_iter().enumerate() {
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
                                    let response =
                                        ui.add(btn).on_hover_text(format!("Ctrl+{}", index + 1));
                                    if tactile(response, pal.accent, 8, ui) {
                                        self.select_tab(tab);
                                    }
                                }
                            });
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if self.config.dark_mode {
                            "Light"
                        } else {
                            "OLED"
                        };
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
                    .inner_margin(Margin::symmetric(18, 10)),
            )
            .show(ctx, |ui| {
                let mut scroll = ScrollArea::vertical()
                    .id_salt(self.tab)
                    .auto_shrink([false, false]);
                if std::mem::take(&mut self.scroll_to_top) {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| match self.tab {
                    Tab::UsbSync => self.render_usb_sync(ui, ctx, &pal),
                    Tab::WifiFiles => self.render_wifi_files(ui, ctx, &pal),
                    Tab::OrganizePc => self.render_organize_pc(ui, ctx, &pal),
                    Tab::Activity => self.render_activity(ui, ctx, &pal),
                    Tab::Settings => {
                        if self.transferring {
                            ui.label("Settings are locked during USB transfer.");
                            ui.disable();
                        }
                        self.render_settings(ui, &pal);
                    }
                });
            });
        self.paint_overlays(ctx, &pal);
    }
}

impl JustMoveItApp {
    fn render_usb_sync(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        ui.spacing_mut().item_spacing.y = 3.0;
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
            ui.add_space(3.0);

            if self.scanning {
                // LIVE SCAN PROGRESS TELEMETRY
                let sp = self.scan_progress.clone();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format_count(sp.items_found))
                                .monospace()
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
                let mut switch_device_to: Option<String> = None;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.transferring && hardware_button(ui, "Refresh USB", pal, 27.0) {
                            self.trigger_scan();
                        }
                        if !self.transferring && self.scan.all_devices.len() > 1 {
                            egui::ComboBox::from_id_salt("usb_device_picker")
                                .selected_text(
                                    RichText::new(format!(
                                        "{} devices",
                                        self.scan.all_devices.len()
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
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&dev.name).size(18.0).strong().color(pal.ink),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                if let Some(new_id) = switch_device_to {
                    self.selected_device_id = Some(new_id);
                    self.trigger_scan();
                }

                if dev.state == DeviceState::Ready {

                    // Oversized tabular readout + breakdown + inline Media Mix strip
                    ui.horizontal(|ui| {
                        let new_count = self.scan.new_items.len();
                        ui.label(
                            RichText::new(format_count(new_count))
                                .monospace()
                                .size(40.0)
                                .strong()
                                .color(if new_count > 0 { pal.ink } else { pal.accent }),
                        );
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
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
                                ui.add_space(2.0);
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
                                if self.scan.total_new_bytes >= 1024 * 1024 {
                                    let speed_bps = self
                                        .config
                                        .last_usb_speed_bps
                                        .unwrap_or(25.0 * 1024.0 * 1024.0);
                                    let est_secs =
                                        (self.scan.total_new_bytes as f64 / speed_bps).max(1.0);
                                    parts.push(format!("~{} est.", format_duration(est_secs)));
                                }
                                ui.label(
                                    RichText::new(parts.join("  ·  "))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                paint_media_mix_bar(
                                    ui,
                                    self.scan.photo_bytes,
                                    self.scan.video_bytes,
                                    self.scan.file_bytes,
                                    260.0,
                                    pal,
                                );
                            } else {
                                ui.label(
                                    RichText::new("No new items match this filter")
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

                    // iPhone Storage Ruler Gauge with live Before -> After Reclaim Projection
                    if dev.storage_total_bytes > 0 {
                        ui.add_space(2.0);
                        let reclaim_bytes = if self.config.mode == TransferMode::MoveAndFreeSpace {
                            self.scan.total_new_bytes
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

        ui.add_space(6.0);

        // 2. LIVE TRANSFER PROGRESS WIDGET (shown while transferring)
        if let Some(p) = &self.progress {
            self.render_progress_card(ui, p, pal, false);
            ui.add_space(12.0);
        }

        // 3. CONTROL DECK: MODE + FILTERS + DESTINATION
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
            ui.add_space(4.0);

            // Mode Cards (2 equal columns)
            ui.columns(2, |cols| {
                let is_move = self.config.mode == TransferMode::MoveAndFreeSpace;
                if mode_tile(
                    &mut cols[0],
                    "Move & Free Space",
                    "Copy, verify with SHA-256, then delete from iPhone",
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
                    "Copy and sort on PC. Keep originals on iPhone.",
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

            ui.add_space(5.0);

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
                    ui.add_space(3.0);
                    Frame::new()
                        .fill(pal.card)
                        .stroke(Stroke::new(1.0_f32, pal.border_hi))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(10, 5))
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

                            ui.add_space(2.0);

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

                            ui.add_space(2.0);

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

                ui.add_space(3.0);

                // Row 2: Instant Media Type toggles + 1-click Heavy Videos preset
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

                    ui.add_space(4.0);
                    let heavy_active = self.config.age_filter == AgeFilter::Custom
                        && self.config.custom_filter.date_mode == CustomDateMode::AnyDate
                        && self.config.custom_filter.min_size_mb == 50
                        && self.config.include_videos
                        && !self.config.include_photos
                        && !self.config.include_other_files;
                    if ui
                        .add_enabled_ui(!self.transferring, |ui| {
                            filter_chip(ui, "Heavy Videos ≥50MB", heavy_active, pal)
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
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "{} excluded",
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

            ui.add_space(5.0);

            // Destination Archive Bar
            let mut switched_archive: Option<PathBuf> = None;
            inset_panel(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if hardware_button(ui, "Open", pal, 32.0) {
                            if std::fs::create_dir_all(&self.config.destination_dir).is_ok() {
                                open_folder_in_explorer(&self.config.destination_dir);
                            } else {
                                self.notify(ui.ctx(), "Cannot open archive folder", true);
                            }
                        }
                        if !self.transferring && hardware_button(ui, "Change", pal, 32.0) {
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
                                .width(78.0)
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
                                ui.label(RichText::new("ARCHIVE DESTINATION").size(10.5).strong().color(pal.dim));
                                if let Some(free) = self.scan.dest_free_bytes {
                                    pill_tag(ui, &format!("{} FREE", format_bytes(free)), pal.accent, pal);
                                }
                                let layout = match self.config.folder_layout {
                                    FolderLayout::ArchiveTimeline => "Numbered months",
                                    FolderLayout::YearMonth => "Year / month",
                                    FolderLayout::ByType => "By type",
                                    FolderLayout::OriginalFolders => "Original folders",
                                };
                                ui.label(RichText::new(layout).size(11.5).color(pal.muted))
                                    .on_hover_text(self.config.folder_layout.short_label());
                            });
                            let dest = self.config.destination_dir.to_string_lossy();
                            ui.add(egui::Label::new(RichText::new(dest.as_ref()).size(13.0).strong().color(pal.ink)).truncate())
                                .on_hover_text(dest.as_ref());
                        });
                    });
                });
            });
            if let Some(folder) = switched_archive {
                self.config.record_destination(folder);
                self.archive_snap = None;
                self.dup_result = None;
                self.save_config();
                self.recompute_plan();
            }

            ui.add_space(6.0);

            // Primary One-Click Action Button
            let (verb, color) = match self.config.mode {
                TransferMode::MoveAndFreeSpace => ("Move & Sort", pal.orange),
                TransferMode::BackupOnly => ("Backup & Sort", pal.accent),
            };
            let n = self.scan.new_items.len();
            let label = if self.transferring {
                "Transfer in progress…".into()
            } else if self.config.age_filter == AgeFilter::Custom
                && self.config.custom_filter.validation_error().is_some()
            {
                "Fix the custom dates to continue".into()
            } else if self.scanning || self.plan_pending {
                "Updating preview…".into()
            } else if self.scan_error.is_some() {
                "Refresh USB to try again".into()
            } else if self.scan.device.is_none() {
                format!("Connect iPhone to {verb}")
            } else if self.scan.device.as_ref().is_some_and(|d| d.state != DeviceState::Ready) {
                "Unlock iPhone to continue".into()
            } else if n == 0 {
                "No new items match this filter".into()
            } else {
                format!("{verb} {} {}  ·  {}", format_count(n), pluralize(n, "item", "items"), format_bytes(self.scan.total_new_bytes))
            };
            if primary_cta(ui, &label, color, pal.accent_ink, self.can_transfer(), pal) {
                self.start_transfer();
            }
        });

        // 4. VERIFIED TRANSFER RECEIPT BANNER (shown right after transfer)
        if let Some(summary) = self.last_summary.clone() {
            ui.add_space(8.0);
            let (dismissed, copied_receipt) =
                render_summary_banner(ui, ctx, &summary, &mut self.expand_summary_issues, pal);
            if copied_receipt {
                self.notify(ctx, "Transfer receipt copied", false);
            }
            if dismissed {
                self.last_summary = None;
                self.expand_summary_issues = false;
            }
        }

        // 5. LIVE CHRONOLOGICAL SORTING PREVIEW WIDGET
        if !self.scan.folder_plan.is_empty()
            && !self.transferring
            && !self.scanning
            && !self.plan_pending
        {
            ui.add_space(12.0);
            oled_card(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let count = self.scan.folder_plan.len();
                let mut badge = format!("{count} {}", pluralize(count, "FOLDER", "FOLDERS"));
                if self.scan.new_folders_count > 0 {
                    badge.push_str(&format!(" · {} NEW", self.scan.new_folders_count));
                }
                card_header(
                    ui,
                    pal,
                    Some(pal.accent),
                    "Chronological Sorting Preview",
                    Some((&badge, pal.accent)),
                );
                ui.add_space(10.0);
                render_folder_plan_rows(ui, &self.scan.folder_plan, &mut self.usb_preview, pal);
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
                        RichText::new("Send files from your iPhone")
                            .size(18.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(
                            "Use Safari on the same Wi-Fi network. Files go straight to your archive.",
                        )
                        .size(12.5)
                        .color(pal.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let lbl = if active { "Stop Server" } else { "Start Wi-Fi Drop" };
                    let (fill, ink) = if active {
                        (pal.orange, pal.accent_ink)
                    } else {
                        (pal.accent, pal.accent_ink)
                    };
                    let btn = Button::new(RichText::new(lbl).size(13.0).strong().color(ink))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(10))
                        .min_size(Vec2::new(135.0, 36.0));
                    if tactile(ui.add(btn), pal.ink, 10, ui) {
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
                        // Single crisp white quiet-zone QR card for instant iPhone Camera scanning
                        qr::paint_qr(ui, &info.url, 166.0);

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
                            let formatted_pin = if info.pin.len() == 6 {
                                format!("{} · {}", &info.pin[..3], &info.pin[3..])
                            } else {
                                info.pin.clone()
                            };
                            ui.label(
                                RichText::new(formatted_pin)
                                    .monospace()
                                    .size(30.0)
                                    .strong()
                                    .color(pal.accent),
                            );
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if hardware_button(ui, "Copy Direct Link", pal, 30.0) {
                                    ctx.copy_text(info.url.clone());
                                    self.notify(ctx, "Wi-Fi link copied", false);
                                }
                                if hardware_button(ui, "Allow in Windows Firewall", pal, 30.0) {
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
                                ui.label(
                                    RichText::new("SAVING TO")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.dim),
                                );
                                let dest_str = self.config.destination_dir.to_string_lossy();
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(dest_str.as_ref())
                                            .size(11.5)
                                            .color(pal.muted),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(dest_str.as_ref());
                            });
                            if !info.lan_ip_detected {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "No Wi-Fi/LAN IP detected (showing 127.0.0.1). Connect PC and iPhone to the same Wi-Fi, then restart Wi-Fi Drop.",
                                    )
                                    .size(11.5)
                                    .color(pal.orange),
                                );
                            }
                        });
                    });
                });
            } else {
                ui.add_space(10.0);
                ui.columns(3, |cols| {
                    for (idx, (step, heading, desc)) in [
                        ("01", "Start Server", "Generates a private LAN link and 6-digit PIN."),
                        ("02", "Scan on iPhone", "Point Camera at the QR code — no app install needed."),
                        ("03", "Auto-Sorted", "Photos, videos & PDFs land in numbered month folders."),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        inset_panel(pal).show(&mut cols[idx], |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!("STEP {step}"))
                                    .monospace()
                                    .size(10.0)
                                    .strong()
                                    .color(pal.accent),
                            );
                            ui.add_space(2.0);
                            ui.label(RichText::new(heading).size(13.5).strong().color(pal.ink));
                            ui.add_space(2.0);
                            ui.label(RichText::new(desc).size(11.5).color(pal.muted));
                        });
                    }
                });
            }
        });

        if !self.wifi_received.is_empty() {
            ui.add_space(12.0);
            let mut clear_received = false;
            let total_received_bytes: u64 = self.wifi_received.iter().map(|f| f.size).sum();
            oled_card(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                card_header(
                    ui,
                    pal,
                    Some(pal.accent),
                    "Received This Session",
                    Some((
                        &format!(
                            "{} {} · {}",
                            self.wifi_received.len(),
                            pluralize(self.wifi_received.len(), "FILE", "FILES"),
                            format_bytes(total_received_bytes)
                        ),
                        pal.accent,
                    )),
                );
                ui.add_space(8.0);
                for f in &self.wifi_received {
                    let row = inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("Open ↗").size(11.5).color(pal.accent));
                                ui.label(
                                    RichText::new(format_bytes(f.size))
                                        .size(12.0)
                                        .color(pal.muted),
                                );
                                if f.duplicate {
                                    pill_tag(ui, "ALREADY SAVED", pal.muted, pal);
                                }
                                pill_tag(ui, &f.relative_folder, pal.accent, pal);
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&f.name)
                                                .size(13.0)
                                                .strong()
                                                .color(pal.ink),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                        });
                    });
                    if let Some(dir) = f.saved_path.parent() {
                        let click = ui
                            .interact(
                                row.response.rect,
                                row.response.id.with("wifi_open"),
                                Sense::click(),
                            )
                            .on_hover_text(dir.display().to_string());
                        if tactile(click, pal.accent, 12, ui) {
                            open_folder_in_explorer(dir);
                        }
                    }
                    ui.add_space(6.0);
                }
                ui.add_space(2.0);
                if hardware_button(ui, "Clear Session List", pal, 28.0) {
                    clear_received = true;
                }
            });
            if clear_received {
                self.wifi_received.clear();
            }
        }
    }

    fn render_organize_pc(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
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
                        RichText::new("Drop a folder here or choose one")
                            .size(18.0)
                            .strong()
                            .color(pal.ink),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(
                            "Preview by capture date before moving or copying. Files are SHA-256 verified.",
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

            // One-click quick-pick chips for common Windows user media folders
            if !self.pc_running {
                let quick_dirs = common_user_folders();
                if !quick_dirs.is_empty() {
                    ui.add_space(8.0);
                    let mut picked_quick: Option<PathBuf> = None;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("QUICK PICK")
                                .size(10.0)
                                .strong()
                                .color(pal.dim),
                        );
                        ui.add_space(4.0);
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

        if let Some(p) = &self.pc_progress {
            ui.add_space(12.0);
            self.render_progress_card(ui, p, pal, true);
        }

        if let Some(summary) = self.pc_summary.clone() {
            ui.add_space(12.0);
            let (dismissed, copied_receipt) =
                render_summary_banner(ui, ctx, &summary, &mut self.expand_summary_issues, pal);
            if copied_receipt {
                self.notify(ctx, "Transfer receipt copied", false);
            }
            if dismissed {
                self.pc_summary = None;
                self.expand_summary_issues = false;
            }
        }

        let mut organize = None;
        if let Some(plan) = &self.pc_plan {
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
                                "{} {} · {}",
                                plan.items.len(),
                                pluralize(plan.items.len(), "ITEM", "ITEMS"),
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
                        if let Some(free) = plan.dest_free_bytes {
                            if plan.total_bytes.saturating_add(256 * 1024 * 1024) > free {
                                alert_banner(
                                    ui,
                                    &format!(
                                        "Low free space on destination drive: {} free, {} selected. Same-drive Move & Sort needs no extra space; Copy & Sort requires free space.",
                                        format_bytes(free),
                                        format_bytes(plan.total_bytes)
                                    ),
                                    pal.orange_soft,
                                    pal.orange,
                                );
                                ui.add_space(8.0);
                            }
                        }
                        render_folder_plan_rows(ui, &plan.folder_plan, &mut self.pc_preview, pal);

                        ui.add_space(12.0);
                        ui.columns(2, |cols| {
                            if primary_cta(
                                &mut cols[0],
                                &format!(
                                    "Move & Sort {} {}",
                                    plan.items.len(),
                                    pluralize(plan.items.len(), "item", "items")
                                ),
                                pal.orange,
                                pal.accent_ink,
                                true,
                                pal,
                            ) {
                                organize = Some(true);
                            }
                            let btn = Button::new(
                                RichText::new("Copy & Sort (Keep Originals)")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.ink),
                            )
                            .fill(pal.card_alt)
                            .stroke(Stroke::new(1.0_f32, pal.border_hi))
                            .corner_radius(CornerRadius::same(12));
                            let width = cols[1].available_width();
                            let copy = cols[1].add_sized([width, 46.0], btn);
                            if tactile(copy, pal.accent, 12, &cols[1]) {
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
    }

    fn render_activity(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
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
        }
        if needs_snap && !self.archive_scanning {
            self.refresh_archive_snapshot(ctx);
        }

        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(ui, pal, Some(pal.accent), "Lifetime Telemetry", None);
            ui.add_space(8.0);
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

        // ARCHIVE STORAGE SPECTRUM (Interactive OLED monthly bar chart)
        let mut do_refresh_archive = false;
        let mut open_month_folder: Option<PathBuf> = None;
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let badge_txt = if self.archive_scanning {
                "SCANNING ARCHIVE".to_string()
            } else if let Some(snap) = &self.archive_snap {
                format!(
                    "{} {} · {}",
                    snap.months.len(),
                    pluralize(snap.months.len(), "MONTH", "MONTHS"),
                    format_bytes(snap.total_bytes)
                )
            } else {
                "READY".to_string()
            };
            card_header(
                ui,
                pal,
                Some(pal.accent),
                "Archive Storage Spectrum",
                Some((&badge_txt, pal.accent)),
            );
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if hardware_button(ui, "Open Archive", pal, 27.0) {
                        open_folder_in_explorer(&self.config.destination_dir);
                    }
                    if !self.archive_scanning && hardware_button(ui, "Refresh", pal, 27.0) {
                        do_refresh_archive = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let root_str = self.config.destination_dir.to_string_lossy().to_string();
                        ui.add(
                            egui::Label::new(
                                RichText::new(&root_str).size(12.0).strong().color(pal.ink),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&root_str);
                    });
                });
            });

            ui.add_space(8.0);

            if self.archive_scanning && self.archive_snap.is_none() {
                paint_instrument_bar(
                    ui,
                    None,
                    28.0,
                    pal.accent,
                    pal,
                    Some("Indexing archive months..."),
                    Some("SCANNING"),
                );
            } else if let Some(snap) = &self.archive_snap {
                if snap.months.is_empty() {
                    inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(
                                "No archived month folders with files yet. Once you run USB Sync, Wi-Fi Drop, or Organize PC, every month lights up here.",
                            )
                            .size(12.5)
                            .color(pal.muted),
                        );
                    });
                } else {
                    // Compact legend + media mix bar above the spectrum
                    ui.horizontal_wrapped(|ui| {
                        pill_tag(
                            ui,
                            &format!(
                                "{} {}",
                                format_count(snap.photo_count),
                                pluralize(snap.photo_count, "PHOTO", "PHOTOS")
                            ),
                            pal.accent,
                            pal,
                        );
                        pill_tag(
                            ui,
                            &format!(
                                "{} {}",
                                format_count(snap.video_count),
                                pluralize(snap.video_count, "VIDEO", "VIDEOS")
                            ),
                            pal.orange,
                            pal,
                        );
                        if snap.file_count > 0 {
                            pill_tag(
                                ui,
                                &format!(
                                    "{} {}",
                                    format_count(snap.file_count),
                                    pluralize(snap.file_count, "FILE", "FILES")
                                ),
                                pal.muted,
                                pal,
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new("Hover a bar to inspect · Click to open folder")
                                    .size(11.0)
                                    .color(pal.dim),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    paint_media_mix_bar(
                        ui,
                        snap.photo_bytes,
                        snap.video_bytes,
                        snap.file_bytes,
                        ui.available_width(),
                        pal,
                    );
                    ui.add_space(8.0);
                    open_month_folder = paint_archive_spectrum_chart(ui, &snap.months, pal);
                }
            }
        });
        if do_refresh_archive {
            self.refresh_archive_snapshot(ctx);
        }
        if let Some(dir) = open_month_folder {
            open_folder_in_explorer(&dir);
        }

        ui.add_space(12.0);

        // ARCHIVE DUPLICATE AUDIT & SAFE RECYCLE BIN CLEANUP
        let mut start_dup_scan = false;
        let mut cancel_dup_scan = false;
        let mut recycle_job: Option<(Vec<PathBuf>, u64)> = None;
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (dot_col, badge_txt, badge_col) = if self.dup_cleaning {
                (pal.orange, "MOVING TO RECYCLE BIN".to_string(), pal.orange)
            } else if self.dup_scanning {
                (pal.accent, "VERIFYING SHA-256".to_string(), pal.accent)
            } else if let Some(res) = &self.dup_result {
                if res.groups.is_empty() {
                    (pal.accent, "SPOTLESS".to_string(), pal.accent)
                } else {
                    (
                        pal.orange,
                        format!(
                            "{} {} · {} RECLAIMABLE",
                            res.duplicate_file_count,
                            pluralize(res.duplicate_file_count, "DUP", "DUPS"),
                            format_bytes(res.reclaimable_bytes)
                        ),
                        pal.orange,
                    )
                }
            } else {
                (pal.dim, "SHA-256 AUDIT".to_string(), pal.muted)
            };

            card_header(
                ui,
                pal,
                Some(dot_col),
                "Archive Duplicate Audit",
                Some((&badge_txt, badge_col)),
            );
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.dup_scanning {
                        if hardware_button(ui, "Cancel", pal, 28.0) {
                            cancel_dup_scan = true;
                        }
                    } else if !self.dup_cleaning
                        && hardware_button(
                            ui,
                            if self.dup_result.is_some() {
                                "Re-Scan Archive"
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
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "2-pass size + SHA-256 audit. Originals stay untouched; duplicates move safely to the Windows Recycle Bin.",
                                )
                                .size(12.0)
                                .color(pal.muted),
                            )
                            .wrap(),
                        );
                    });
                });
            });

            if self.dup_scanning {
                ui.add_space(8.0);
                let p = &self.dup_progress;
                let (frac, left_lbl, right_lbl) = if p.candidates_total > 0 {
                    let f = (p.hashed_files as f32 / p.candidates_total as f32).clamp(0.0, 1.0);
                    (
                        Some(f),
                        format!(
                            "{} ({} / {} size matches)",
                            p.stage, p.hashed_files, p.candidates_total
                        ),
                        format!("{:.0}%", f * 100.0),
                    )
                } else {
                    (
                        None,
                        format!("{} ({} files indexed)", p.stage, format_count(p.scanned_files)),
                        "SCANNING".to_string(),
                    )
                };
                paint_instrument_bar(
                    ui,
                    frac,
                    28.0,
                    pal.accent,
                    pal,
                    Some(&left_lbl),
                    Some(&right_lbl),
                );
            } else if self.dup_cleaning {
                ui.add_space(8.0);
                paint_instrument_bar(
                    ui,
                    None,
                    28.0,
                    pal.orange,
                    pal,
                    Some("Moving verified duplicates to Windows Recycle Bin..."),
                    Some("CLEANING"),
                );
            } else if let Some(res) = &self.dup_result {
                ui.add_space(8.0);
                if res.groups.is_empty() {
                    inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!(
                                "Zero exact duplicates found across {} archived files.",
                                format_count(res.scanned_files)
                            ))
                            .size(12.5)
                            .strong()
                            .color(pal.accent),
                        );
                    });
                } else {
                    // Action strip: Recycle All (with 2-click confirmation)
                    inset_panel(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} duplicate {} ({} extra {}) · {} reclaimable",
                                    res.groups.len(),
                                    pluralize(res.groups.len(), "group", "groups"),
                                    res.duplicate_file_count,
                                    pluralize(res.duplicate_file_count, "file", "files"),
                                    format_bytes(res.reclaimable_bytes)
                                ))
                                .size(12.5)
                                .strong()
                                .color(pal.ink),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.dup_confirm_recycle {
                                    let btn = Button::new(
                                        RichText::new(format!(
                                            "Move {} to Recycle Bin",
                                            res.duplicate_file_count
                                        ))
                                        .size(12.0)
                                        .strong()
                                        .color(pal.accent_ink),
                                    )
                                    .fill(pal.orange)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(9))
                                    .min_size(Vec2::new(0.0, 28.0));
                                    if tactile(ui.add(btn), pal.ink, 9, ui) {
                                        self.dup_confirm_recycle = true;
                                    }
                                } else {
                                    if hardware_button(ui, "Cancel", pal, 28.0) {
                                        self.dup_confirm_recycle = false;
                                    }
                                    let confirm_btn = Button::new(
                                        RichText::new("Confirm Recycle Bin")
                                            .size(12.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(pal.danger)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(9))
                                    .min_size(Vec2::new(0.0, 28.0));
                                    if tactile(ui.add(confirm_btn), pal.ink, 9, ui) {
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
                    });

                    ui.add_space(6.0);
                    let limit = if self.dup_show_all {
                        res.groups.len()
                    } else {
                        6
                    };
                    for grp in res.groups.iter().take(limit) {
                        inset_panel(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let rel_keep = grp
                                .keep
                                .strip_prefix(&res.root)
                                .unwrap_or(&grp.keep)
                                .to_string_lossy();
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if hardware_button(ui, "Recycle", pal, 24.0) {
                                        recycle_job =
                                            Some((grp.duplicates.clone(), grp.wasted_bytes()));
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "{} wasted",
                                            format_bytes(grp.wasted_bytes())
                                        ))
                                        .monospace()
                                        .size(11.5)
                                        .strong()
                                        .color(pal.orange),
                                    );
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        pill_tag(ui, "KEEP", pal.accent, pal);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(rel_keep.as_ref())
                                                    .monospace()
                                                    .size(11.5)
                                                    .strong()
                                                    .color(pal.ink),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(grp.keep.display().to_string());
                                    });
                                });
                            });
                            for dup in &grp.duplicates {
                                ui.add_space(2.0);
                                let rel_dup = dup
                                    .strip_prefix(&res.root)
                                    .unwrap_or(dup)
                                    .to_string_lossy();
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if let Some(dir) = dup.parent() {
                                            let open_btn = ui
                                                .add(
                                                    Button::new(
                                                        RichText::new("Open ↗")
                                                            .size(11.0)
                                                            .color(pal.accent),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(dir.display().to_string());
                                            if open_btn
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                open_folder_in_explorer(dir);
                                            }
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            pill_tag(ui, "DUP", pal.orange, pal);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(rel_dup.as_ref())
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(pal.muted),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(dup.display().to_string());
                                        });
                                    });
                                });
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if res.groups.len() > 6 {
                        let lbl = if self.dup_show_all {
                            "Show top 6 groups".to_string()
                        } else {
                            format!("Show all {} duplicate groups", res.groups.len())
                        };
                        if hardware_button(ui, &lbl, pal, 26.0) {
                            self.dup_show_all = !self.dup_show_all;
                        }
                    }
                }
            }
        });
        if start_dup_scan {
            self.start_duplicate_audit(ctx);
        }
        if cancel_dup_scan {
            self.dup_cancel.store(true, Ordering::Relaxed);
        }
        if let Some((paths, bytes)) = recycle_job {
            self.recycle_duplicate_paths(paths, bytes, ctx);
        }

        ui.add_space(12.0);

        let mut export_csv_now = false;
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_header(
                ui,
                pal,
                None,
                "Transfer History",
                Some((&format!("{} RUNS", self.activities.len()), pal.muted)),
            );
            ui.add_space(8.0);

            if self.activities.is_empty() {
                ui.label(
                    RichText::new("No transfers recorded yet.")
                        .size(13.0)
                        .color(pal.muted),
                );
            } else {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Click any row to open its destination folder.")
                            .size(11.5)
                            .color(pal.dim),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if hardware_button(ui, "Export CSV", pal, 26.0) {
                            export_csv_now = true;
                        }
                    });
                });
                ui.add_space(6.0);
                let limit = if self.show_all_activity {
                    self.activities.len()
                } else {
                    30
                };
                for rec in self.activities.iter().rev().take(limit) {
                    let dest_path = Path::new(&rec.destination);
                    let can_open = !rec.destination.is_empty() && dest_path.is_dir();
                    let row = inset_panel(pal).show(ui, |ui| {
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
                                if can_open {
                                    ui.label(
                                        RichText::new("Open ↗").size(11.5).color(pal.accent),
                                    );
                                    ui.add_space(8.0);
                                }
                                let local_t = rec.timestamp.with_timezone(&Local);
                                ui.label(
                                    RichText::new(local_t.format("%b %d, %H:%M").to_string())
                                        .size(11.5)
                                        .color(pal.dim),
                                );
                            });
                        });
                    });
                    if can_open {
                        let click = ui
                            .interact(
                                row.response.rect,
                                row.response.id.with("act_open"),
                                Sense::click(),
                            )
                            .on_hover_text(&rec.destination);
                        if tactile(click, pal.accent, 12, ui) {
                            open_folder_in_explorer(dest_path);
                        }
                    }
                    ui.add_space(6.0);
                }
                if self.activities.len() > 30 {
                    let lbl = if self.show_all_activity {
                        "Show recent 30 runs".to_string()
                    } else {
                        format!("Show all {} runs", self.activities.len())
                    };
                    if hardware_button(ui, &lbl, pal, 28.0) {
                        self.show_all_activity = !self.show_all_activity;
                    }
                }
            }
        });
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
                        format!("Exported {} runs to CSV", self.activities.len()),
                        false,
                    ),
                    Err(e) => self.notify(ctx, e, true),
                }
            }
        }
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
                                    self.precreate_status_msg = None;
                                    self.notify(
                                        ui.ctx(),
                                        format!(
                                            "Created {n} month {}",
                                            pluralize(n, "folder", "folders")
                                        ),
                                        false,
                                    );
                                    if let Some(src) = self.pc_source_dir.clone() {
                                        self.start_pc_scan(src, ui.ctx(), false);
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
            let redundant = self
                .manifest_raw_lines
                .saturating_sub(self.total_synced_items);
            let health_badge = if redundant > 0 || self.manifest_corrupt_lines > 0 {
                (format!("{redundant} REDUNDANT"), pal.orange)
            } else {
                ("HEALTHY".to_string(), pal.accent)
            };
            card_header(
                ui,
                pal,
                Some(health_badge.1),
                "Sync Memory & Windows App",
                Some((&health_badge.0, health_badge.1)),
            );
            ui.add_space(6.0);

            ui.columns(3, |cols| {
                telemetry_tile(
                    &mut cols[0],
                    "Tracked Items",
                    &format_count(self.total_synced_items),
                    Some("Deduplicated fingerprints"),
                    Some(pal.ink),
                    pal,
                );
                let disk_sub = if redundant > 0 {
                    format!("{} lines ({} compactable)", self.manifest_raw_lines, redundant)
                } else {
                    format!("{} lines · compact", self.manifest_raw_lines)
                };
                telemetry_tile(
                    &mut cols[1],
                    "Manifest Size",
                    &format_bytes(self.manifest_bytes),
                    Some(&disk_sub),
                    Some(if redundant > 0 { pal.orange } else { pal.accent }),
                    pal,
                );
                telemetry_tile(
                    &mut cols[2],
                    "Activity Runs",
                    &format_count(self.activities.len()),
                    Some("Exportable on Activity tab"),
                    Some(pal.ink),
                    pal,
                );
            });

            ui.add_space(10.0);

            ui.horizontal_wrapped(|ui| {
                if hardware_button(ui, "Compact Sync Memory", pal, 32.0) {
                    let _ = self.worker.tx.send(WorkerCommand::CompactManifest);
                }

                if hardware_button(ui, "Open App Data", pal, 32.0) {
                    if std::fs::create_dir_all(&self.data_dir).is_ok() {
                        open_folder_in_explorer(&self.data_dir);
                    } else {
                        self.notify(ui.ctx(), "Cannot open app data folder", true);
                    }
                }

                if hardware_button(ui, "Repair Start Menu Shortcut", pal, 32.0) {
                    match install::install_current_exe() {
                        Ok(_) => {
                            self.install_status_msg = None;
                            self.notify(ui.ctx(), "Start Menu shortcut repaired", false);
                        }
                        Err(e) => self.install_status_msg = Some(format!("Error: {e}")),
                    }
                }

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
            });

            if let Some(msg) = &self.install_status_msg {
                ui.add_space(8.0);
                ui.label(RichText::new(msg).size(12.0).color(pal.danger));
            }
        });
    }

    fn render_progress_card(&self, ui: &mut Ui, p: &TransferProgress, pal: &Palette, is_pc: bool) {
        oled_card(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let accent = if p.stage.starts_with("Freeing") || p.stage == "Moving" {
                pal.orange
            } else {
                pal.accent
            };

            card_header(
                ui,
                pal,
                Some(accent),
                &format!("Live Transfer · {}", p.stage),
                Some((&format!("{} / {}", p.current_index, p.total_items), accent)),
            );
            ui.add_space(4.0);
            let move_pipeline = if is_pc {
                p.stage == "Moving"
            } else {
                self.config.mode == TransferMode::MoveAndFreeSpace
            };
            paint_stage_pipeline(ui, &p.stage, move_pipeline, pal);
            ui.add_space(8.0);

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
                        .monospace()
                        .size(38.0)
                        .strong()
                        .color(pal.ink),
                );
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        solid_pill_tag(ui, &format!("{speed_mbs:.1} MB/s"), accent, pal.accent_ink);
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
                            .color(pal.accent_ink),
                    )
                    .fill(pal.orange)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(10))
                    .min_size(Vec2::new(98.0, 34.0));
                    if tactile(ui.add(stop_btn), pal.ink, 10, ui) {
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
            let speed = if is_pc {
                &self.pc_speed
            } else {
                &self.usb_speed
            };
            speed.paint(ui, pal);
            ui.add_space(4.0);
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
                    if !p.current_folder.is_empty() {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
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
                        });
                    }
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
        pal.card
            .lerp_to_gamma(accent, if pal.dark { 0.09 } else { 0.05 })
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
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                paint_led_dot(
                    ui,
                    if selected { accent } else { pal.dim },
                    selected && pal.dark,
                );
                ui.add_space(4.0);
                ui.label(RichText::new(title).size(14.0).strong().color(pal.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    pill_tag(ui, tag, if selected { accent } else { pal.dim }, pal);
                });
            });
            ui.add_space(1.0);
            ui.label(RichText::new(desc).size(11.5).color(pal.muted));
        })
        .response;

    if !enabled {
        return false;
    }
    let click = ui.interact(resp.rect, ui.id().with(title), Sense::click());
    tactile(click, accent, 14, ui) && !selected
}

fn render_folder_plan_rows(
    ui: &mut Ui,
    folders: &[FolderPlanEntry],
    preview: &mut FolderPreview,
    pal: &Palette,
) {
    const PAGE: usize = 6;
    if folders.len() <= PAGE {
        preview.query.clear();
        preview.expanded = false;
    }
    if folders.len() > 1 {
        ui.horizontal(|ui| {
            if folders.len() > PAGE {
                let response = ui.add(
                    TextEdit::singleline(&mut preview.query)
                        .hint_text("Search folders by month, year or name")
                        .desired_width(260.0),
                );
                if response.changed() {
                    preview.expanded = false;
                }
                if !preview.query.is_empty() && hardware_button(ui, "Clear", pal, 25.0) {
                    preview.query.clear();
                    preview.expanded = false;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if filter_chip(ui, "Largest First", preview.sort_by_size, pal) {
                    preview.sort_by_size = true;
                }
                if filter_chip(ui, "Chronological", !preview.sort_by_size, pal) {
                    preview.sort_by_size = false;
                }
            });
        });
        ui.add_space(4.0);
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
        let is_inspected = preview.inspected.contains(&entry.relative_dir);
        let has_samples = !entry.sample_files.is_empty();
        let mut toggle_inspect = false;
        let mut open_existing = false;

        let row = inset_panel(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format_bytes(entry.total_bytes))
                            .monospace()
                            .size(12.0)
                            .strong()
                            .color(pal.ink),
                    );
                    let mut mix = Vec::new();
                    if entry.photo_count > 0 {
                        mix.push(format!("{}P", entry.photo_count));
                    }
                    if entry.video_count > 0 {
                        mix.push(format!("{}V", entry.video_count));
                    }
                    if entry.file_count > 0 {
                        mix.push(format!("{}F", entry.file_count));
                    }
                    let count_str = if mix.len() > 1 {
                        format!(
                            "{} {} ({})",
                            entry.item_count,
                            pluralize(entry.item_count, "item", "items"),
                            mix.join(" · ")
                        )
                    } else {
                        format!(
                            "{} {}",
                            entry.item_count,
                            pluralize(entry.item_count, "item", "items")
                        )
                    };
                    ui.label(RichText::new(count_str).size(11.5).color(pal.muted));
                    if entry.will_create {
                        solid_pill_tag(ui, "+ NEW", pal.accent, pal.accent_ink);
                    } else {
                        let open_btn = ui
                            .add(
                                Button::new(
                                    RichText::new("Open ↗").size(11.5).strong().color(pal.accent),
                                )
                                .frame(false),
                            )
                            .on_hover_text(entry.full_path.display().to_string());
                        if open_btn
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            open_existing = true;
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if has_samples {
                            let chevron = if is_inspected { "▾" } else { "▸" };
                            let chev_btn = ui
                                .add(
                                    Button::new(
                                        RichText::new(chevron)
                                            .monospace()
                                            .size(12.0)
                                            .color(if is_inspected { pal.accent } else { pal.dim }),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Inspect top files landing in this folder");
                            if chev_btn
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                toggle_inspect = true;
                            }
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(&entry.relative_dir)
                                    .size(12.5)
                                    .strong()
                                    .color(pal.ink),
                            )
                            .truncate(),
                        );
                    });
                });
            });

            // Expandable file inspector showing the top largest files landing in this month folder
            if is_inspected && has_samples {
                ui.add_space(5.0);
                let line_y = ui.cursor().min.y;
                ui.painter().hline(
                    ui.cursor().min.x..=(ui.cursor().min.x + ui.available_width()),
                    line_y,
                    Stroke::new(1.0_f32, pal.border),
                );
                ui.add_space(4.0);
                for (fname, fsize) in &entry.sample_files {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format_bytes(*fsize))
                                    .monospace()
                                    .size(11.0)
                                    .color(pal.muted),
                            );
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(fname).monospace().size(11.0).color(pal.ink),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    });
                }
                if entry.item_count > entry.sample_files.len() {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(
                            RichText::new(format!(
                                "+ {} more {}",
                                entry.item_count - entry.sample_files.len(),
                                pluralize(
                                    entry.item_count - entry.sample_files.len(),
                                    "file",
                                    "files"
                                )
                            ))
                            .size(10.5)
                            .color(pal.dim),
                        );
                    });
                }
            }
        });

        // Subtle proportional neon storage indicator along the bottom edge of each folder card
        let bar_frac = (entry.total_bytes as f32 / max_bytes as f32).clamp(0.04, 1.0);
        let r = row.response.rect;
        let bx0 = r.min.x + 10.0;
        let bx1 = bx0 + (r.width() - 20.0) * bar_frac;
        let by = r.max.y - 1.5;
        let bar_col = if entry.video_count > entry.photo_count {
            pal.orange
        } else {
            pal.accent
        };
        ui.painter().line_segment(
            [Pos2::new(bx0, by), Pos2::new(bx1, by)],
            Stroke::new(2.0_f32, bar_col.gamma_multiply(0.7)),
        );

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
        ui.add_space(3.0);
    }
    if count == 0 {
        ui.label(RichText::new("No matching folders").color(pal.muted));
    } else if count > PAGE {
        let label = if preview.expanded {
            "Show fewer folders".into()
        } else {
            format!("Show all {count} folders")
        };
        if hardware_button(ui, &label, pal, 28.0) {
            preview.expanded = !preview.expanded;
        }
    }
}

/// Renders the Verified Transfer Receipt banner.
/// Returns `(dismissed, copied_receipt)`.
fn render_summary_banner(
    ui: &mut Ui,
    ctx: &egui::Context,
    summary: &TransferSummary,
    expand_issues: &mut bool,
    pal: &Palette,
) -> (bool, bool) {
    let has_issues = summary.failed_count > 0 || summary.delete_failed_count > 0;
    let accent = if summary.cancelled || has_issues {
        pal.orange
    } else {
        pal.accent
    };
    let mut dismissed = false;
    let mut copied_receipt = false;

    oled_card(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = if summary.cancelled {
            "Transfer Stopped Safely"
        } else if has_issues {
            "Completed With Warnings"
        } else {
            "Verified Transfer Receipt"
        };

        let badge = if summary.elapsed_secs > 0.0 || summary.peak_bytes_per_sec > 0.0 {
            let mut parts = Vec::new();
            if summary.elapsed_secs > 0.0 {
                parts.push(format_duration(summary.elapsed_secs));
            }
            if summary.peak_bytes_per_sec >= 1024.0 * 1024.0 {
                parts.push(format!(
                    "PEAK {:.1} MB/s",
                    summary.peak_bytes_per_sec / (1024.0 * 1024.0)
                ));
            }
            Some(parts.join(" · "))
        } else {
            None
        };

        card_header(
            ui,
            pal,
            Some(accent),
            title,
            badge.as_deref().map(|b| (b, accent)),
        );
        ui.add_space(6.0);

        // 3 Hardware Telemetry Receipt Tiles
        ui.columns(3, |cols| {
            let copied_sub = if summary.skipped_count > 0 {
                format!(
                    "{} · {} matched existing",
                    format_bytes(summary.bytes_copied),
                    summary.skipped_count
                )
            } else {
                format_bytes(summary.bytes_copied)
            };
            telemetry_tile(
                &mut cols[0],
                if summary.mode == TransferMode::MoveAndFreeSpace {
                    "Moved & Sorted"
                } else {
                    "Copied & Sorted"
                },
                &format_count(summary.copied_count),
                Some(&copied_sub),
                Some(pal.ink),
                pal,
            );
            telemetry_tile(
                &mut cols[1],
                "SHA-256 Verified",
                &format_count(summary.verified_count),
                Some("100% disk readback"),
                Some(pal.accent),
                pal,
            );
            telemetry_tile(
                &mut cols[2],
                "Space Freed",
                &format_bytes(summary.bytes_freed),
                Some(&format!(
                    "{} {} cleared",
                    format_count(summary.deleted_count),
                    pluralize(summary.deleted_count, "item", "items")
                )),
                Some(if summary.bytes_freed > 0 {
                    pal.orange
                } else {
                    pal.muted
                }),
                pal,
            );
        });

        if !summary.created_folder_names.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("NEW FOLDERS")
                        .size(10.0)
                        .strong()
                        .color(pal.dim),
                );
                for name in summary.created_folder_names.iter().take(4) {
                    pill_tag(ui, name, pal.accent, pal);
                }
                if summary.created_folder_names.len() > 4 {
                    ui.label(
                        RichText::new(format!("+{} more", summary.created_folder_names.len() - 4))
                            .size(11.0)
                            .color(pal.muted),
                    );
                }
            });
        }

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("Saved to {}", summary.destination.display()))
                    .size(11.5)
                    .color(pal.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if hardware_button(ui, "Dismiss", pal, 28.0) {
                    dismissed = true;
                }
                if hardware_button(ui, "Open Archive ↗", pal, 28.0) {
                    open_folder_in_explorer(&summary.destination);
                }
                if hardware_button(ui, "Copy Receipt", pal, 28.0) {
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
                        .color(pal.orange),
                );
            }
            if summary.issues.len() > 5 {
                ui.add_space(4.0);
                let toggle_lbl = if *expand_issues {
                    "Show fewer warnings".to_string()
                } else {
                    format!("Show all {} warnings", summary.issues.len())
                };
                if hardware_button(ui, &toggle_lbl, pal, 24.0) {
                    *expand_issues = !*expand_issues;
                }
            }
        }
    });
    (dismissed, copied_receipt)
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn export_activities_csv(path: &Path, activities: &[ActivityRecord]) -> Result<(), String> {
    let mut out = String::from("timestamp,source,action,items,bytes_moved,bytes_freed,warnings,destination\n");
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

fn common_user_folders() -> &'static [(&'static str, PathBuf)] {
    static CACHED: std::sync::OnceLock<Vec<(&'static str, PathBuf)>> = std::sync::OnceLock::new();
    CACHED.get_or_init(crate::system::known_user_media_folders)
}

fn open_folder_in_explorer(path: &Path) {
    if !path.is_dir() {
        return;
    }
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
    visuals.panel_fill = pal.canvas;
    visuals.text_cursor.blink = false;
    visuals.window_fill = pal.card;
    visuals.extreme_bg_color = pal.well;
    visuals.widgets.noninteractive.bg_fill = pal.card;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.inactive.bg_fill = pal.well;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border_hi);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.ink);
    visuals.widgets.hovered.bg_fill = pal.well;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border_hi);
    visuals.widgets.active.bg_fill = pal.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent_ink);
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| style.spacing.button_padding.x = 8.0);
}

fn load_windows_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let prop_candidates = [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\seguisb.ttf",
    ];
    for path in prop_candidates {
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;
    use egui::{Event, Key, Modifiers, RawInput, Rect};

    fn mock_app() -> (tempfile::TempDir, egui::Context, JustMoveItApp) {
        let tmp = tempfile::tempdir().unwrap();
        let phone = tmp.path().join("phone");
        std::fs::create_dir(&phone).unwrap();
        std::fs::write(phone.join("sample.jpg"), b"sample").unwrap();
        let cfg = AppConfig {
            destination_dir: tmp.path().join("archive"),
            ..Default::default()
        };
        cfg.save(tmp.path()).unwrap();
        let ctx = egui::Context::default();
        let mut app = JustMoveItApp::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            tmp.path().to_owned(),
            Some(phone),
            Tab::UsbSync,
            false,
            None,
        );
        wait_for_scan(&mut app, &ctx);
        (tmp, ctx, app)
    }

    fn wait_for_scan(app: &mut JustMoveItApp, ctx: &egui::Context) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.scanning || app.plan_pending || app.pc_scanning {
            assert!(std::time::Instant::now() < deadline, "scan timed out");
            thread::sleep(Duration::from_millis(5));
            app.poll_events(ctx);
        }
    }

    fn frame(
        app: &mut JustMoveItApp,
        ctx: &egui::Context,
        mut input: RawInput,
    ) -> egui::FullOutput {
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 720.0)));
        ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest())
        })
    }

    #[test]
    fn usb_action_fits_at_launch_size_and_idle_frames_sleep() {
        let (_tmp, ctx, mut app) = mock_app();
        for (dark, mode, filter, action) in [
            (
                true,
                TransferMode::MoveAndFreeSpace,
                AgeFilter::All,
                "Move & Sort",
            ),
            (
                false,
                TransferMode::BackupOnly,
                AgeFilter::Custom,
                "Backup & Sort",
            ),
        ] {
            app.config.mode = mode;
            app.config.dark_mode = dark;
            app.config.age_filter = filter;
            app.config.custom_filter.date_mode = CustomDateMode::DateRange;
            app.config.custom_filter.from_date = "2000-01-01".into();
            app.config.custom_filter.to_date = "2099-12-31".into();
            apply_visuals(&ctx, dark);
            app.recompute_plan();
            assert!(!app.can_transfer());
            wait_for_scan(&mut app, &ctx);
            assert!(app.can_transfer());
            for _ in 0..30 {
                frame(&mut app, &ctx, RawInput::default());
            }
            let output = frame(&mut app, &ctx, RawInput::default());
            assert_eq!(
                output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
                Duration::MAX
            );
            let mut found = false;
            for shape in output.shapes {
                if let egui::Shape::Text(t) = shape.shape {
                    let bounds = t.galley.rect.translate(t.pos.to_vec2());
                    let text = t.galley.text();
                    assert!(bounds.right() <= 900.0, "{text} overflows at {bounds:?}");
                    if text.starts_with(action) {
                        assert!(
                            (bounds.center().x - 450.0).abs() < 8.0,
                            "{text} off center at {bounds:?}"
                        );
                        assert!(bounds.bottom() <= 690.0, "{text} too low at {bounds:?}");
                        found = true;
                    }
                }
            }
            assert!(found, "{action} must be visible");
        }
    }

    #[test]
    fn usb_rejects_superseded_filters_and_invalid_dates() {
        let (_tmp, ctx, mut app) = mock_app();
        let original = app.config.clone();
        app.config.include_photos = false;
        assert!(!same_usb_plan(&original, &app.config));
        app.recompute_plan();
        app.config.include_photos = true;
        app.config.age_filter = AgeFilter::Custom;
        app.config.custom_filter.date_mode = CustomDateMode::BeforeDate;
        app.config.custom_filter.before_date = "2026-02-30".into();
        assert!(!same_usb_plan(&original, &app.config));
        app.recompute_plan();
        wait_for_scan(&mut app, &ctx);
        assert!(!app.can_transfer());
        assert!(app.scan.new_items.is_empty());
    }

    #[test]
    fn folder_search_reaches_beyond_six_and_clears_when_hidden() {
        let (_tmp, ctx, app) = mock_app();
        let mut entries = vec![app.scan.folder_plan[0].clone(); 7];
        entries[6].relative_dir = "Videos/February".into();
        entries[6].will_create = false;
        let mut preview = FolderPreview {
            query: " FEB ".into(),
            expanded: false,
            inspected: HashSet::new(),
            sort_by_size: false,
        };
        let mut render = |folders: &[FolderPlanEntry]| {
            ctx.run(RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_folder_plan_rows(ui, folders, &mut preview, &Palette::for_mode(true));
                });
            })
        };
        let output = render(&entries);
        assert!(output.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Videos/February")
        ));
        assert!(!output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "+ NEW")));
        render(&entries[..6]);
        assert!(preview.query.is_empty());
    }

    #[test]
    fn shortcuts_switch_tabs_cancel_reset_and_refresh_usb() {
        let (_tmp, ctx, mut app) = mock_app();
        let press = |app: &mut JustMoveItApp, key, modifiers| {
            let input = RawInput {
                modifiers,
                events: vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.handle_input(ctx));
        };
        for (tab, _, key) in TABS {
            press(&mut app, key, Modifiers::CTRL);
            assert_eq!(app.tab, tab);
        }
        app.confirm_reset = true;
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.confirm_reset);
        for (key, mods) in [(Key::F5, Modifiers::NONE), (Key::R, Modifiers::CTRL)] {
            press(&mut app, key, mods);
            assert!(app.scanning);
            wait_for_scan(&mut app, &ctx);
        }
    }

    #[test]
    fn dropping_replaces_scans_but_never_an_active_move() {
        let (tmp, ctx, mut app) = mock_app();
        let folder = tmp.path().join("phone");
        let drop_input = || RawInput {
            dropped_files: vec![egui::DroppedFile {
                path: Some(folder.clone()),
                ..Default::default()
            }],
            ..Default::default()
        };
        app.start_pc_scan(tmp.path().join("missing"), &ctx, true);
        let previous = app.pc_cancel.clone();
        frame(&mut app, &ctx, drop_input());
        assert!(previous.load(Ordering::Relaxed));
        assert_eq!(app.tab, Tab::OrganizePc);
        wait_for_scan(&mut app, &ctx);
        assert_eq!(app.pc_plan.as_ref().unwrap().items.len(), 1);
        app.start_pc_scan(tmp.path().join("missing"), &ctx, true);
        wait_for_scan(&mut app, &ctx);
        assert!(app.pc_error.is_some() && app.pc_plan.is_none());
        app.pc_running = true;
        app.tab = Tab::Settings;
        frame(&mut app, &ctx, drop_input());
        assert_eq!(app.tab, Tab::Settings);
        let expires = app.toast.as_ref().unwrap().expires;
        frame(
            &mut app,
            &ctx,
            RawInput {
                time: Some(expires + 0.1),
                ..Default::default()
            },
        );
        assert!(app.toast.is_none());
    }

    #[test]
    fn activity_archive_spectrum_renders_cleanly_and_sleeps_when_idle() {
        let (tmp, ctx, mut app) = mock_app();
        let dec = tmp.path().join("archive/Photos/24_December, 2025");
        let vid = tmp.path().join("archive/Videos/11_November, 2024 (DONE)");
        std::fs::create_dir_all(&dec).unwrap();
        std::fs::create_dir_all(&vid).unwrap();
        std::fs::write(dec.join("IMG_1.HEIC"), vec![0u8; 4096]).unwrap();
        std::fs::write(vid.join("CLIP_1.MOV"), vec![0u8; 16384]).unwrap();

        app.select_tab(Tab::Activity);
        // Kick off background archive snapshot scan & wait for completion
        frame(&mut app, &ctx, RawInput::default());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.archive_scanning || app.archive_snap.is_none() {
            assert!(std::time::Instant::now() < deadline, "archive scan timed out");
            thread::sleep(Duration::from_millis(5));
            app.poll_events(&ctx);
        }
        assert_eq!(app.archive_snap.as_ref().unwrap().months.len(), 2);

        for _ in 0..10 {
            frame(&mut app, &ctx, RawInput::default());
        }
        let output = frame(&mut app, &ctx, RawInput::default());
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            Duration::MAX
        );
        for shape in &output.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                let bounds = t.galley.rect.translate(t.pos.to_vec2());
                assert!(
                    bounds.right() <= 900.0,
                    "{} overflows Activity tab at {:?}",
                    t.galley.text(),
                    bounds
                );
            }
        }
        assert!(output.shapes.iter().any(|s| matches!(
            &s.shape,
            egui::Shape::Text(t) if t.galley.text() == "ARCHIVE STORAGE SPECTRUM"
        )));
    }

    #[test]
    fn activity_csv_export_escapes_commas_and_quotes() {
        let tmp = tempfile::tempdir().unwrap();
        let csv_path = tmp.path().join("out.csv");
        let records = vec![ActivityRecord {
            timestamp: chrono::DateTime::from_timestamp(1_766_664_000, 0).unwrap(),
            source: "Apple \"Pro\", iPhone".into(),
            action: "Moved & freed space".into(),
            item_count: 12,
            bytes_moved: 1024,
            bytes_freed: 1024,
            destination: r"D:\Archive\24_December, 2025".into(),
            warnings: 0,
        }];
        export_activities_csv(&csv_path, &records).unwrap();
        let text = std::fs::read_to_string(&csv_path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("timestamp,source,action,"));
        assert!(lines[1].contains("\"Apple \"\"Pro\"\", iPhone\""));
        assert!(lines[1].contains("\"D:\\Archive\\24_December, 2025\""));
    }
}
