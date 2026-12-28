mod activity;
mod components;
mod organize_pc;
pub mod qr;
mod settings;
mod usb_sync;
pub mod widgets;
mod wifi_files;

use crate::archive::{
    scan_archive_duplicates, scan_archive_snapshot, ArchiveSnapshot, DuplicateAuditProgress,
    DuplicateAuditResult,
};
use crate::config::AppConfig;
use crate::engine::{WorkerCommand, WorkerEvent, WorkerHandle};
use crate::install;
use crate::manifest::{
    filter_entries_for_archive, verify_archive_entries, ArchiveVerifyProgress, ArchiveVerifyResult,
    SyncManifest,
};
use crate::model::{
    format_bytes, format_eta, ActivityRecord, AgeFilter, DeviceItem, DeviceState, MediaKind,
    ScanProgress, ScanResult, TransferProgress, TransferSummary,
};
use crate::organizer::{
    execute_local_organize, scan_local_folder_with_progress, LocalOrganizePlan,
};
use crate::system::{move_files_to_recycle_bin, TaskbarProgress, WindowsChrome};
use crate::wifi_drop::{ReceivedFile, WifiDropServer, WifiEvent};
use components::{
    apply_visuals, format_count, load_windows_fonts, open_folder_in_explorer, pluralize,
    FolderPreview,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use widgets::{
    hairline_divider, paint_icon_in, paint_logo_mark, paint_status_dot, semibold, Icon, Palette,
    Throughput, SEMIBOLD_FAMILY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    UsbSync,
    WifiFiles,
    OrganizePc,
    Activity,
    Settings,
}

const TABS: [(Tab, &str, Icon, egui::Key); 5] = [
    (Tab::UsbSync, "USB Sync", Icon::Phone, egui::Key::Num1),
    (Tab::WifiFiles, "Wi-Fi Files", Icon::Wifi, egui::Key::Num2),
    (Tab::OrganizePc, "Organize PC", Icon::Folder, egui::Key::Num3),
    (Tab::Activity, "Activity", Icon::Activity, egui::Key::Num4),
    (Tab::Settings, "Settings", Icon::Settings, egui::Key::Num5),
];

struct Toast {
    message: String,
    expires: f64,
    warning: bool,
}

pub(super) fn same_archive_settings(a: &AppConfig, b: &AppConfig) -> bool {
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

pub(super) struct SelectedUsbStats {
    pub count: usize,
    pub total_bytes: u64,
    pub photo_count: usize,
    pub video_count: usize,
    pub file_count: usize,
    pub sidecar_count: usize,
    pub photo_bytes: u64,
    pub video_bytes: u64,
    pub file_bytes: u64,
}

enum VerifyEvent {
    Progress(ArchiveVerifyProgress),
    Finished(ArchiveVerifyResult),
}

pub struct JustMoveItApp {
    pub(super) data_dir: PathBuf,
    pub(super) config: AppConfig,
    pub(super) tab: Tab,
    pub(super) worker: WorkerHandle,
    pub(super) scanning: bool,
    pub(super) scan_progress: ScanProgress,
    pub(super) scan: ScanResult,
    pub(super) scan_error: Option<String>,
    pub(super) selected_device_id: Option<String>,
    pub(super) transferring: bool,
    pub(super) progress: Option<TransferProgress>,
    pub(super) last_summary: Option<TransferSummary>,
    pub(super) plan_pending: bool,
    usb_preview: FolderPreview,
    usb_speed: Throughput,
    pub(super) total_synced_items: usize,
    pub(super) total_copied_bytes: u64,
    pub(super) total_freed_bytes: u64,
    pub(super) manifest_bytes: u64,
    pub(super) manifest_raw_lines: usize,
    pub(super) manifest_corrupt_lines: usize,
    pub(super) activities: Vec<ActivityRecord>,
    pub(super) activity_dest_exists: Vec<bool>,
    pub(super) wifi_server: Option<WifiDropServer>,
    pub(super) wifi_received: Vec<ReceivedFile>,
    pub(super) wifi_error: Option<String>,
    // Organize PC Folder state
    pub(super) pc_source_dir: Option<PathBuf>,
    pub(super) pc_config: Option<AppConfig>,
    pc_preview: FolderPreview,
    pc_speed: Throughput,
    pub(super) pc_scanning: bool,
    pub(super) pc_scan_progress: ScanProgress,
    pub(super) pc_plan: Option<LocalOrganizePlan>,
    pub(super) pc_error: Option<String>,
    pub(super) pc_running: bool,
    pub(super) pc_progress: Option<TransferProgress>,
    pub(super) pc_summary: Option<TransferSummary>,
    pub(super) pc_cancel: Arc<AtomicBool>,
    pc_rx: Option<Receiver<LocalOrgEvent>>,
    // Settings & Activity UI state
    pub(super) confirm_reset: bool,
    pub(super) show_all_activity: bool,
    pub(super) expand_summary_issues: bool,
    pub(super) install_status_msg: Option<String>,
    pub(super) precreate_status_msg: Option<String>,
    toast: Option<Toast>,
    scroll_to_top: bool,
    resized_window: Option<(f32, f32)>,
    // Native Windows 11 DWM titlebar + Taskbar progress controller
    chrome: WindowsChrome,
    last_window_title: String,
    // Archive Storage Spectrum snapshot
    pub(super) archive_snap: Option<ArchiveSnapshot>,
    pub(super) archive_scanning: bool,
    archive_rx: Option<Receiver<ArchiveSnapshot>>,
    // Archive Integrity Verification state
    pub(super) verify_running: bool,
    pub(super) verify_full_sha: bool,
    pub(super) verify_progress: ArchiveVerifyProgress,
    pub(super) verify_result: Option<ArchiveVerifyResult>,
    pub(super) verify_cancel: Arc<AtomicBool>,
    verify_rx: Option<Receiver<VerifyEvent>>,
    // Archive Duplicate Audit & safe Recycle Bin cleanup state
    pub(super) dup_scanning: bool,
    pub(super) dup_cleaning: bool,
    pub(super) dup_progress: DuplicateAuditProgress,
    pub(super) dup_result: Option<DuplicateAuditResult>,
    pub(super) dup_confirm_recycle: bool,
    pub(super) dup_confirm_group: Option<usize>,
    pub(super) dup_show_all: bool,
    pub(super) dup_cancel: Arc<AtomicBool>,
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
        let (config, config_warning) = AppConfig::load_with_warning(&data_dir);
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
            activity_dest_exists: Vec::new(),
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
            verify_running: false,
            verify_full_sha: false,
            verify_progress: ArchiveVerifyProgress::default(),
            verify_result: None,
            verify_cancel: Arc::new(AtomicBool::new(false)),
            verify_rx: None,
            dup_scanning: false,
            dup_cleaning: false,
            dup_progress: DuplicateAuditProgress::default(),
            dup_result: None,
            dup_confirm_recycle: false,
            dup_confirm_group: None,
            dup_show_all: false,
            dup_cancel: Arc::new(AtomicBool::new(false)),
            dup_rx: None,
        };

        if let Some(warn) = config_warning {
            app.notify(&cc.egui_ctx, warn, true);
        }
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

    pub(super) fn refresh_archive_snapshot(&mut self, ctx: &egui::Context) {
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

    pub(super) fn start_archive_verify(&mut self, ctx: &egui::Context) {
        if self.verify_running {
            return;
        }
        self.verify_cancel.store(true, Ordering::Relaxed);
        self.verify_cancel = Arc::new(AtomicBool::new(false));
        self.verify_running = true;
        self.verify_result = None;
        self.verify_progress = ArchiveVerifyProgress {
            checked: 0,
            total: self.total_synced_items,
            current_file: "Loading manifest...".to_string(),
            full_sha256: self.verify_full_sha,
        };
        let data_dir = self.data_dir.clone();
        let dest_dir = self.config.destination_dir.clone();
        let full_sha = self.verify_full_sha;
        let cancel = Arc::clone(&self.verify_cancel);
        let (tx, rx) = mpsc::channel();
        self.verify_rx = Some(rx);
        let ctx_c = ctx.clone();
        thread::spawn(move || {
            let all_entries = SyncManifest::load(&data_dir).entries();
            let (entries, other_skipped) = filter_entries_for_archive(&all_entries, &dest_dir);
            let tx_p = tx.clone();
            let ctx_p = ctx_c.clone();
            let mut res = verify_archive_entries(&entries, full_sha, &cancel, &mut |p| {
                let _ = tx_p.send(VerifyEvent::Progress(p));
                ctx_p.request_repaint();
            });
            res.archive_root = dest_dir;
            res.other_archive_skipped = other_skipped;
            let _ = tx.send(VerifyEvent::Finished(res));
            ctx_c.request_repaint();
        });
    }

    pub(super) fn start_duplicate_audit(&mut self, ctx: &egui::Context) {
        if self.dup_scanning || self.dup_cleaning {
            return;
        }
        self.dup_cancel.store(true, Ordering::Relaxed);
        self.dup_cancel = Arc::new(AtomicBool::new(false));
        self.dup_scanning = true;
        self.dup_confirm_recycle = false;
        self.dup_confirm_group = None;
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

    pub(super) fn recycle_duplicate_paths(
        &mut self,
        paths: Vec<PathBuf>,
        expected_bytes: u64,
        ctx: &egui::Context,
    ) {
        if self.dup_scanning || self.dup_cleaning || paths.is_empty() {
            return;
        }
        self.dup_cleaning = true;
        self.dup_confirm_recycle = false;
        self.dup_confirm_group = None;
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

    pub(super) fn save_config(&mut self, ctx: &egui::Context) {
        if let Err(e) = self.config.save(&self.data_dir) {
            self.notify(ctx, format!("Could not save settings: {e}"), true);
        }
        if let Some(srv) = &self.wifi_server {
            srv.update_target(
                self.config.destination_dir.clone(),
                self.config.folder_layout,
                self.config.archive_start_year,
            );
        }
    }

    pub(super) fn notify(&mut self, ctx: &egui::Context, message: impl Into<String>, warning: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            expires: ctx.input(|i| i.time) + 2.8,
            warning,
        });
    }

    pub(super) fn select_tab(&mut self, tab: Tab) {
        self.confirm_reset = false;
        self.dup_confirm_recycle = false;
        self.dup_confirm_group = None;
        self.tab = tab;
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        ctx.input_mut(|i| {
            if (self.confirm_reset
                || self.dup_confirm_recycle
                || self.dup_confirm_group.is_some())
                && i.consume_key(Modifiers::NONE, Key::Escape)
            {
                self.confirm_reset = false;
                self.dup_confirm_recycle = false;
                self.dup_confirm_group = None;
            }
            if !i.modifiers.alt && !i.modifiers.shift {
                for (tab, _, _, key) in TABS {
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
        let screen = ctx.screen_rect().shrink(16.0);
        if hovering {
            let (color, text) = if self.pc_running {
                (pal.caution, "Wait for Organize PC to finish")
            } else {
                (pal.accent, "Drop a folder to scan in Organize PC")
            };
            p.rect_filled(screen, 14, pal.accent_soft);
            p.rect_stroke(screen, 14, Stroke::new(1.5_f32, color), StrokeKind::Inside);
            let galley = p.layout_no_wrap(
                text.into(),
                FontId::new(16.0, FontFamily::Name(SEMIBOLD_FAMILY.into())),
                pal.accent_ink,
            );
            let rect = Rect::from_center_size(screen.center(), galley.size());
            p.rect_filled(rect.expand(16.0), 12, color);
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
                pal.caution
            } else {
                pal.accent
            };
            let galley = p.layout_no_wrap(
                toast.message.clone(),
                FontId::proportional(12.5),
                pal.ink,
            );
            let rect = egui::Align2::RIGHT_BOTTOM
                .anchor_size(screen.right_bottom(), galley.size() + Vec2::new(42.0, 20.0));
            p.rect_filled(rect, 10, pal.surface);
            p.rect_stroke(
                rect,
                10,
                Stroke::new(1.0_f32, pal.border_hi),
                StrokeKind::Inside,
            );
            p.circle_filled(rect.left_center() + Vec2::new(15.0, 0.0), 3.6, color);
            p.galley(rect.min + Vec2::new(28.0, 10.0), galley, pal.ink);
        }
    }

    pub(super) fn trigger_scan(&mut self) {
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

    pub(super) fn recompute_plan(&mut self) {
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

    pub(super) fn is_usb_item_selected(&self, item: &DeviceItem) -> bool {
        if self.usb_preview.excluded_folders.is_empty() {
            return true;
        }
        self.scan
            .planned_folder_by_id
            .get(&item.object_id)
            .is_none_or(|rel| !self.usb_preview.excluded_folders.contains(rel))
    }

    pub(super) fn selected_usb_stats(&self) -> SelectedUsbStats {
        if self.usb_preview.excluded_folders.is_empty() {
            return SelectedUsbStats {
                count: self.scan.new_items.len(),
                total_bytes: self.scan.total_new_bytes,
                photo_count: self.scan.photo_count,
                video_count: self.scan.video_count,
                file_count: self.scan.file_count,
                sidecar_count: self.scan.sidecar_count,
                photo_bytes: self.scan.photo_bytes,
                video_bytes: self.scan.video_bytes,
                file_bytes: self.scan.file_bytes,
            };
        }
        let mut s = SelectedUsbStats {
            count: 0,
            total_bytes: 0,
            photo_count: 0,
            video_count: 0,
            file_count: 0,
            sidecar_count: 0,
            photo_bytes: 0,
            video_bytes: 0,
            file_bytes: 0,
        };
        for item in &self.scan.new_items {
            if !self.is_usb_item_selected(item) {
                continue;
            }
            s.count += 1;
            s.total_bytes = s.total_bytes.saturating_add(item.size);
            match item.kind {
                MediaKind::Photo => {
                    s.photo_count += 1;
                    s.photo_bytes = s.photo_bytes.saturating_add(item.size);
                }
                MediaKind::Video => {
                    s.video_count += 1;
                    s.video_bytes = s.video_bytes.saturating_add(item.size);
                }
                MediaKind::Sidecar => {
                    s.sidecar_count += 1;
                    s.photo_bytes = s.photo_bytes.saturating_add(item.size);
                }
                MediaKind::File => {
                    s.file_count += 1;
                    s.file_bytes = s.file_bytes.saturating_add(item.size);
                }
            }
        }
        s
    }

    pub(super) fn selected_usb_items(&self) -> Vec<DeviceItem> {
        if self.usb_preview.excluded_folders.is_empty() {
            return self.scan.new_items.clone();
        }
        self.scan
            .new_items
            .iter()
            .filter(|item| self.is_usb_item_selected(item))
            .cloned()
            .collect()
    }

    pub(super) fn can_transfer(&self) -> bool {
        !self.transferring
            && !self.scanning
            && !self.plan_pending
            && self.scan_error.is_none()
            && self
                .scan
                .device
                .as_ref()
                .is_some_and(|d| d.state == DeviceState::Ready)
            && self.selected_usb_stats().count > 0
            && (self.config.age_filter != AgeFilter::Custom
                || self.config.custom_filter.validation_error().is_none())
    }

    pub(super) fn start_transfer(&mut self) {
        if !self.can_transfer() {
            return;
        }
        let Some(dev) = self.scan.device.clone() else {
            return;
        };
        let items = self.selected_usb_items();
        if items.is_empty() {
            return;
        }
        let total_bytes: u64 = items.iter().map(|i| i.size).sum();
        self.transferring = true;
        self.scroll_to_top = true;
        self.usb_speed = Throughput::default();
        self.last_summary = None;
        self.progress = Some(TransferProgress {
            current_index: 0,
            total_items: items.len(),
            bytes_done: 0,
            total_bytes,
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
                items,
                config: self.config.clone(),
            })
            .is_err()
        {
            self.transferring = false;
            self.progress = None;
            self.scan_error = Some("USB service unavailable. Restart JustMoveIt.".into());
        }
    }

    pub(super) fn toggle_wifi_server(&mut self, ctx: &egui::Context) {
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

    pub(super) fn start_pc_scan(
        &mut self,
        folder: PathBuf,
        ctx: &egui::Context,
        clear_summary: bool,
    ) {
        if self.pc_running {
            return;
        }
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

    pub(super) fn start_pc_organize(&mut self, move_files: bool, ctx: &egui::Context) {
        if self.pc_running || self.pc_scanning || self.pc_error.is_some() {
            return;
        }
        let Some(mut plan) = self.pc_plan.take() else {
            return;
        };
        if !self.pc_preview.excluded_folders.is_empty() {
            let excl = &self.pc_preview.excluded_folders;
            plan.items.retain(|i| !excl.contains(&i.planned_rel_dir));
            plan.total_bytes = plan.items.iter().map(|i| i.device_item.size).sum();
        }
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
        let mut events = Vec::new();
        while let Ok(evt) = self.worker.rx.try_recv() {
            events.push(evt);
        }
        for evt in events {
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
                    self.usb_preview.prune_excluded(&res.folder_plan);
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
                        self.save_config(ctx);
                    }
                    self.last_summary = Some(summary);
                    self.archive_snap = None;
                    self.verify_result = None;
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
                WorkerEvent::ManifestReset(res) => match res {
                    Ok(()) => {
                        self.verify_result = None;
                        self.notify(ctx, "Sync memory reset cleanly", false);
                    }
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
                    // Cache destination directory existence once on stats update (zero per-frame FS stat!)
                    self.activity_dest_exists = activities
                        .iter()
                        .map(|r| !r.destination.is_empty() && Path::new(&r.destination).is_dir())
                        .collect();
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
                        self.pc_preview.prune_excluded(&plan.folder_plan);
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

        let mut verify_events = Vec::new();
        if let Some(rx) = &self.verify_rx {
            while let Ok(evt) = rx.try_recv() {
                verify_events.push(evt);
            }
        }
        for evt in verify_events {
            match evt {
                VerifyEvent::Progress(p) => self.verify_progress = p,
                VerifyEvent::Finished(res) => {
                    self.verify_running = false;
                    self.verify_rx = None;
                    if res.cancelled {
                        self.notify(ctx, "Archive verification cancelled", true);
                    } else {
                        self.verify_result = Some(res);
                    }
                }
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
                                format_count(recycled),
                                pluralize(recycled, "duplicate", "duplicates"),
                                format_bytes(freed_bytes)
                            )
                        } else {
                            format!(
                                "Moved {} {} to Recycle Bin",
                                format_count(recycled),
                                pluralize(recycled, "duplicate", "duplicates")
                            )
                        };
                        self.notify(ctx, msg, false);
                    } else {
                        self.notify(
                            ctx,
                            format!(
                                "Recycled {}, {} failed ({})",
                                format_count(recycled),
                                format_count(errors.len()),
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
                    let pct =
                        ((p.bytes_done as f64 / p.total_bytes as f64) * 100.0).clamp(0.0, 100.0);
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
                    let pct = ((p.current_index as f64 / p.total_items as f64) * 100.0)
                        .clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.current_index as u64, p.total_items as u64),
                        format!("JustMoveIt · {pct:.0}%"),
                    )
                }
                _ => (
                    TaskbarProgress::Indeterminate,
                    "JustMoveIt · Transferring...".to_string(),
                ),
            }
        } else if self.pc_running {
            match &self.pc_progress {
                Some(p) if p.total_bytes > 0 => {
                    let pct =
                        ((p.bytes_done as f64 / p.total_bytes as f64) * 100.0).clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.bytes_done, p.total_bytes),
                        format!("JustMoveIt · Organizing {pct:.0}%"),
                    )
                }
                Some(p) if p.total_items > 0 => {
                    let pct = ((p.current_index as f64 / p.total_items as f64) * 100.0)
                        .clamp(0.0, 100.0);
                    (
                        TaskbarProgress::Normal(p.current_index as u64, p.total_items as u64),
                        format!("JustMoveIt · Organizing {pct:.0}%"),
                    )
                }
                _ => (
                    TaskbarProgress::Indeterminate,
                    "JustMoveIt · Organizing...".to_string(),
                ),
            }
        } else if self.scanning
            || self.pc_scanning
            || self.dup_scanning
            || self.dup_cleaning
            || self.verify_running
        {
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
                self.config.window_width = Some(w.clamp(780.0, 2400.0).round());
                self.config.window_height = Some(h.clamp(580.0, 1600.0).round());
                let _ = self.config.save(&self.data_dir);
            }
        }
        self.worker.cancel_flag.store(true, Ordering::Relaxed);
        self.pc_cancel.store(true, Ordering::Relaxed);
        self.dup_cancel.store(true, Ordering::Relaxed);
        self.verify_cancel.store(true, Ordering::Relaxed);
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
        if sz.x >= 780.0 && sz.y >= 580.0 {
            let initial = self.config.initial_window_size();
            if (sz.x - initial[0]).abs() >= 4.0 || (sz.y - initial[1]).abs() >= 4.0 {
                self.resized_window = Some((sz.x, sz.y));
            }
        }
        let pal = Palette::for_mode(self.config.dark_mode);
        let compact_rail = sz.x < 850.0;
        let rail_w = if compact_rail { 62.0 } else { 210.0 };

        // Left Navigation Rail
        egui::SidePanel::left("nav_rail")
            .exact_width(rail_w)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal.sidebar)
                    .inner_margin(Margin::symmetric(if compact_rail { 10 } else { 14 }, 16)),
            )
            .show(ctx, |ui| {
                let panel_rect = ui.max_rect();
                let sep_x = panel_rect.max.x + if compact_rail { 9.5 } else { 13.5 };
                ui.painter().vline(
                    sep_x,
                    (panel_rect.min.y - 16.0)..=(panel_rect.max.y + 16.0),
                    Stroke::new(1.0_f32, pal.border),
                );

                // Brand header
                ui.horizontal(|ui| {
                    if compact_rail {
                        ui.add_space(7.0);
                    }
                    paint_logo_mark(ui, 26.0, &pal);
                    if !compact_rail {
                        ui.add_space(6.0);
                        ui.label(semibold("JustMoveIt", 15.0, pal.ink));
                    }
                });

                ui.add_space(22.0);

                // Primary navigation items
                for (index, (tab, label, icon, _)) in TABS.into_iter().enumerate() {
                    let active = self.tab == tab;
                    let live_dot = (tab == Tab::UsbSync
                        && self
                            .scan
                            .device
                            .as_ref()
                            .is_some_and(|d| d.state == DeviceState::Ready))
                        || (tab == Tab::WifiFiles && self.wifi_server.is_some());

                    let item_h = 36.0;
                    let item_w = ui.available_width();
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(item_w, item_h), Sense::click());
                    let hovered = resp.hovered();
                    let p = ui.painter();

                    if active {
                        // Crisp white pill + 1px hairline in Light mode; elevated surface in Dark mode
                        let fill = if pal.dark {
                            pal.surface_hover
                        } else {
                            Color32::WHITE
                        };
                        p.rect_filled(rect, CornerRadius::same(8), fill);
                        if !pal.dark {
                            p.rect_stroke(
                                rect,
                                CornerRadius::same(8),
                                Stroke::new(1.0_f32, pal.border),
                                StrokeKind::Inside,
                            );
                        }
                        let ind = Rect::from_min_max(
                            Pos2::new(rect.min.x + 1.5, rect.min.y + 8.0),
                            Pos2::new(rect.min.x + 4.0, rect.max.y - 8.0),
                        );
                        p.rect_filled(ind, CornerRadius::same(2), pal.accent);
                    } else if hovered {
                        let hover_fill = if pal.dark {
                            pal.surface_hover.gamma_multiply(0.65)
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 145)
                        };
                        p.rect_filled(rect, CornerRadius::same(8), hover_fill);
                    }

                    let icon_col = if active {
                        pal.accent
                    } else if hovered {
                        pal.ink
                    } else {
                        pal.muted
                    };
                    let text_col = if active || hovered { pal.ink } else { pal.muted };

                    if compact_rail {
                        let ir = Rect::from_center_size(rect.center(), Vec2::splat(17.0));
                        paint_icon_in(p, ir, icon, icon_col);
                        if live_dot {
                            p.circle_filled(
                                Pos2::new(rect.max.x - 9.0, rect.min.y + 9.0),
                                3.0,
                                pal.accent,
                            );
                        }
                    } else {
                        let ir = Rect::from_center_size(
                            Pos2::new(rect.min.x + 21.0, rect.center().y),
                            Vec2::splat(16.0),
                        );
                        paint_icon_in(p, ir, icon, icon_col);

                        let font = if active {
                            FontId::new(13.0, FontFamily::Name(SEMIBOLD_FAMILY.into()))
                        } else {
                            FontId::proportional(13.0)
                        };
                        let galley = p.layout_no_wrap(label.to_string(), font, text_col);
                        p.galley(
                            Pos2::new(rect.min.x + 37.0, rect.center().y - galley.size().y * 0.5),
                            galley,
                            text_col,
                        );

                        if live_dot {
                            p.circle_filled(
                                Pos2::new(rect.max.x - 12.0, rect.center().y),
                                3.2,
                                pal.accent,
                            );
                        }
                    }

                    let tip = if compact_rail {
                        format!("{label} (Ctrl+{})", index + 1)
                    } else {
                        format!("Ctrl+{}", index + 1)
                    };
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.select_tab(tab);
                    }
                    ui.add_space(3.0);
                }

                // Persistent Footer anchored cleanly at bottom of sidebar
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let row_h = 32.0;
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_h),
                        Sense::click(),
                    );
                    let p = ui.painter();
                    if resp.hovered() {
                        let hover_fill = if pal.dark {
                            pal.surface_hover
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 160)
                        };
                        p.rect_filled(rect, CornerRadius::same(8), hover_fill);
                    }
                    let theme_icon = if self.config.dark_mode {
                        Icon::Sun
                    } else {
                        Icon::Moon
                    };
                    let theme_lbl = if self.config.dark_mode {
                        "Light mode"
                    } else {
                        "Dark mode"
                    };
                    if compact_rail {
                        paint_icon_in(
                            p,
                            Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
                            theme_icon,
                            pal.muted,
                        );
                    } else {
                        paint_icon_in(
                            p,
                            Rect::from_center_size(
                                Pos2::new(rect.min.x + 17.0, rect.center().y),
                                Vec2::splat(15.0),
                            ),
                            theme_icon,
                            pal.muted,
                        );
                        let g = p.layout_no_wrap(
                            theme_lbl.to_string(),
                            FontId::proportional(12.5),
                            pal.muted,
                        );
                        p.galley(
                            Pos2::new(rect.min.x + 33.0, rect.center().y - g.size().y * 0.5),
                            g,
                            pal.muted,
                        );
                        let vg = p.layout_no_wrap(
                            format!("v{}", install::APP_VERSION),
                            FontId::monospace(10.0),
                            pal.dim,
                        );
                        p.galley(
                            Pos2::new(
                                rect.max.x - vg.size().x - 6.0,
                                rect.center().y - vg.size().y * 0.5,
                            ),
                            vg,
                            pal.dim,
                        );
                    }
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("Switch to {theme_lbl}"))
                        .clicked()
                    {
                        self.config.dark_mode = !self.config.dark_mode;
                        apply_visuals(ctx, self.config.dark_mode);
                        self.save_config(ctx);
                    }

                    let (status_dot, status_txt) = if self.transferring {
                        (pal.accent, "Transferring...")
                    } else if self.scanning {
                        (pal.accent, "Scanning USB...")
                    } else if let Some(d) = &self.scan.device {
                        if d.state == DeviceState::Ready {
                            (pal.accent, d.name.as_str())
                        } else {
                            (pal.caution, "iPhone locked")
                        }
                    } else {
                        (pal.dim, "No iPhone")
                    };

                    if compact_rail {
                        // Compact status dot preserved on narrow windows with full hover tooltip
                        ui.add_space(6.0);
                        let (sr, sresp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::hover(),
                        );
                        ui.painter().circle_filled(sr.center(), 4.0, status_dot);
                        let mut tip = status_txt.to_string();
                        if let Some(free) = self.scan.dest_free_bytes {
                            tip.push_str(&format!("\n{} free on archive", format_bytes(free)));
                        }
                        sresp.on_hover_text(tip);
                    } else {
                        ui.add_space(6.0);
                        hairline_divider(ui, &pal);
                        ui.add_space(8.0);

                        if let Some(free) = self.scan.dest_free_bytes {
                            let (ar, aresp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 24.0),
                                Sense::click(),
                            );
                            if aresp.hovered() {
                                let hf = if pal.dark {
                                    pal.surface_hover
                                } else {
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 160)
                                };
                                ui.painter().rect_filled(ar, CornerRadius::same(6), hf);
                            }
                            let g = ui.painter().layout_no_wrap(
                                format!("{} free on archive", format_bytes(free)),
                                FontId::monospace(10.5),
                                pal.muted,
                            );
                            ui.painter().galley(
                                Pos2::new(ar.min.x + 6.0, ar.center().y - g.size().y * 0.5),
                                g,
                                pal.muted,
                            );
                            if aresp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!(
                                    "Open {}",
                                    self.config.destination_dir.display()
                                ))
                                .clicked()
                            {
                                open_folder_in_explorer(&self.config.destination_dir);
                            }
                        }

                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            paint_status_dot(ui, status_dot);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(status_txt).size(11.5).color(pal.muted),
                                )
                                .truncate(),
                            );
                        });
                    }
                });
            });

        // Main Workspace Canvas
        let pad_x = if sz.x >= 1200.0 { 28 } else { 20 };
        let pad_y = if sz.x >= 1200.0 { 22 } else { 14 };
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal.canvas)
                    .inner_margin(Margin::symmetric(pad_x, pad_y)),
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
                            ui.label(
                                RichText::new("Settings are locked during an active USB transfer.")
                                    .size(12.5)
                                    .color(pal.caution),
                            );
                            ui.add_space(8.0);
                            ui.disable();
                        }
                        self.render_settings(ui, ctx, &pal);
                    }
                });
            });
        self.paint_overlays(ctx, &pal);
    }
}

#[cfg(test)]
mod tests {
    use super::components::{export_activities_csv, render_folder_plan_rows};
    use super::*;
    use crate::model::{CustomDateMode, FolderPlanEntry, TransferMode};
    use eframe::App;
    use egui::{Event, Key, Modifiers, RawInput, Rect};
    use std::collections::HashSet;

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

    fn frame_size(
        app: &mut JustMoveItApp,
        ctx: &egui::Context,
        mut input: RawInput,
        size: Vec2,
    ) -> egui::FullOutput {
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
        ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest())
        })
    }

    fn frame(app: &mut JustMoveItApp, ctx: &egui::Context, input: RawInput) -> egui::FullOutput {
        frame_size(app, ctx, input, Vec2::new(1060.0, 700.0))
    }

    #[test]
    fn usb_action_fits_at_launch_size_and_wide_split_and_idle_frames_sleep() {
        let (_tmp, ctx, mut app) = mock_app();
        for (dark, mode, filter, action, win_size) in [
            (
                true,
                TransferMode::MoveAndFreeSpace,
                AgeFilter::All,
                "Move & Sort",
                Vec2::new(1060.0, 700.0),
            ),
            (
                false,
                TransferMode::BackupOnly,
                AgeFilter::Custom,
                "Backup & Sort",
                Vec2::new(1060.0, 700.0),
            ),
            (
                true,
                TransferMode::MoveAndFreeSpace,
                AgeFilter::All,
                "Move & Sort",
                Vec2::new(1600.0, 920.0),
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
            for _ in 0..10 {
                frame_size(&mut app, &ctx, RawInput::default(), win_size);
            }
            let output = frame_size(&mut app, &ctx, RawInput::default(), win_size);
            assert_eq!(
                output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
                Duration::MAX
            );
            let mut found = false;
            for shape in output.shapes {
                if let egui::Shape::Text(t) = shape.shape {
                    let bounds = t.galley.rect.translate(t.pos.to_vec2());
                    let text = t.galley.text();
                    assert!(
                        bounds.right() <= win_size.x + 1.0,
                        "{text} overflows {:?} at {bounds:?}",
                        win_size
                    );
                    if text.starts_with(action) {
                        assert!(
                            bounds.bottom() <= win_size.y - 16.0,
                            "{text} too low at {bounds:?}"
                        );
                        found = true;
                    }
                }
            }
            assert!(found, "{action} must be visible at {:?}", win_size);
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
            excluded_folders: HashSet::new(),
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
            .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "New")));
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
        for (tab, _, _, key) in TABS {
            press(&mut app, key, Modifiers::CTRL);
            assert_eq!(app.tab, tab);
        }
        app.confirm_reset = true;
        app.dup_confirm_group = Some(2);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(!app.confirm_reset);
        assert!(app.dup_confirm_group.is_none());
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
                    bounds.right() <= 1061.0,
                    "{} overflows Activity tab at {:?}",
                    t.galley.text(),
                    bounds
                );
            }
        }
        assert!(output.shapes.iter().any(|s| matches!(
            &s.shape,
            egui::Shape::Text(t) if t.galley.text() == "Archive Storage Spectrum"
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

    #[test]
    fn usb_selective_folder_skip_updates_selection_and_cta_state() {
        let (_tmp, _ctx, mut app) = mock_app();
        assert_eq!(app.scan.folder_plan.len(), 1);
        assert!(app.can_transfer());
        assert_eq!(app.selected_usb_items().len(), 1);
        assert_eq!(app.selected_usb_stats().count, 1);

        let rel = app.scan.folder_plan[0].relative_dir.clone();
        app.usb_preview.excluded_folders.insert(rel);
        assert_eq!(app.selected_usb_items().len(), 0);
        assert_eq!(app.selected_usb_stats().count, 0);
        assert_eq!(app.selected_usb_stats().total_bytes, 0);
        assert!(!app.can_transfer());

        app.usb_preview.excluded_folders.clear();
        assert!(app.can_transfer());
        assert_eq!(app.selected_usb_items().len(), 1);
    }
}
