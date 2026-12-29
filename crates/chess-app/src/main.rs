mod analysis;
mod app;
mod board;
mod engine_worker;
mod input;
mod menu;
mod screens;

use anyhow::Result;
use tracing_subscriber::EnvFilter;

use crate::app::ChessApp;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("info,chess_core=debug,chess_engine=debug,chess_data=debug,chess_audio=debug,chess_app=debug")
    });

    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn main() -> Result<()> {
    init_tracing();
    tracing::info!("Starting Rust Chess Desktop");

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Chess Desktop")
            .with_app_id("rust-chess-desktop")
            .with_inner_size([1180.0, 820.0])
            .with_min_inner_size([920.0, 660.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Rust Chess Desktop",
        native_options,
        Box::new(|cc| Ok(Box::new(ChessApp::new(cc)))),
    )
    .map_err(|err| anyhow::anyhow!("eframe failed: {err}"))?;

    Ok(())
}
