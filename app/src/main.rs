//! Tauri shell: commands, tray, startup and updater.

// Sem janela de console no Windows na versão de produção.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logging;
mod tray;

use tauri::Manager;

fn main() {
    // Ponto de inicialização: se o Tauri não sobe, não há o que fazer
    // além de encerrar com a mensagem do erro.
    #[allow(clippy::expect_used)]
    tauri::Builder::default()
        .setup(|app| {
            let dir = app.path().app_log_dir()?;
            let guard = logging::init(&dir).map_err(|error| error as Box<dyn std::error::Error>)?;
            // The guard lives as long as the app, so the last lines reach the file.
            app.manage(guard);
            logging::install_panic_hook();
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "app started");
            tray::install(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start the Tauri application")
        .run(tray::on_run_event);
}
