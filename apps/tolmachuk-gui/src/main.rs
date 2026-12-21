//! Tolmachuk settings window.
//!
//! Deliberately thin: it edits the same TOML file the daemon reads and talks
//! to a running daemon over the control socket. No audio or models live here,
//! so the toolkit (egui/eframe today) can be replaced without touching the
//! engine, and the same binary works on Linux, Windows and macOS.

mod app;
mod langs;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let config_path = parse_args();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Tolmachuk")
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Tolmachuk",
        options,
        Box::new(move |cc| Ok(Box::new(app::TolmachukApp::new(cc, config_path)))),
    )
}

/// `tolmachuk-gui [-c|--config PATH]`
fn parse_args() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--config" => {
                if let Some(p) = args.next() {
                    return PathBuf::from(p);
                }
            }
            "-h" | "--help" => {
                println!("usage: tolmachuk-gui [-c|--config PATH]");
                std::process::exit(0);
            }
            _ => {}
        }
    }
    tolmachuk_core::config::Config::default_path()
}
