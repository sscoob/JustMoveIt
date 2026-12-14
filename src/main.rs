#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use justmoveit::config::default_data_dir;
use justmoveit::icon::build_window_icon;
use justmoveit::install;
use justmoveit::ui::{JustMoveItApp, Tab};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let mut data_dir = default_data_dir();
    let mut mock_device_dir: Option<PathBuf> = None;
    let mut initial_pc_source: Option<PathBuf> = None;
    let mut initial_tab = Tab::UsbSync;
    let mut auto_start_wifi = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--version" | "-v" => {
                println!("JustMoveIt {}", install::APP_VERSION);
                return;
            }
            "--install" => match install::install_current_exe() {
                Ok(msg) => {
                    println!("{msg}");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Install failed: {e}");
                    std::process::exit(1);
                }
            },
            "--uninstall" => match install::uninstall_app() {
                Ok(msg) => {
                    println!("{msg}");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("Uninstall failed: {e}");
                    std::process::exit(1);
                }
            },
            "--data-dir" => {
                if let Some(val) = args.get(i + 1) {
                    data_dir = PathBuf::from(val);
                    i += 1;
                }
            }
            "--mock-device" => {
                if let Some(val) = args.get(i + 1) {
                    mock_device_dir = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            "--pc-source" => {
                if let Some(val) = args.get(i + 1) {
                    initial_pc_source = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            "--tab" => {
                if let Some(val) = args.get(i + 1) {
                    initial_tab = match val.to_ascii_lowercase().as_str() {
                        "wifi" | "files" => Tab::WifiFiles,
                        "organize" | "pc" => Tab::OrganizePc,
                        "activity" => Tab::Activity,
                        "settings" => Tab::Settings,
                        _ => Tab::UsbSync,
                    };
                    i += 1;
                }
            }
            "--start-wifi" => {
                auto_start_wifi = true;
            }
            _ => {}
        }
        i += 1;
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("JustMoveIt")
            .with_inner_size([840.0, 670.0])
            .with_min_inner_size([700.0, 560.0])
            .with_icon(build_window_icon()),
        ..Default::default()
    };

    let _ = eframe::run_native(
        "JustMoveIt",
        options,
        Box::new(move |cc| {
            Ok(Box::new(JustMoveItApp::new(
                cc,
                data_dir,
                mock_device_dir,
                initial_tab,
                auto_start_wifi,
                initial_pc_source,
            )))
        }),
    );
}
