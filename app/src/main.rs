//! Tauri shell: commands, tray, startup and updater.

// Sem janela de console no Windows na versão de produção.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The sync starts only on Windows, where the credential store is: other
// systems build the shell and run the tests, so its parts go unused there.
#[cfg_attr(not(windows), allow(dead_code))]
mod config;
mod logging;
mod status;
#[cfg_attr(not(windows), allow(dead_code))]
mod sync;
mod tray;

use tauri::Manager;

fn main() {
    // Ponto de inicialização: se o Tauri não sobe, não há o que fazer
    // além de encerrar com a mensagem do erro.
    #[allow(clippy::expect_used)]
    let builder = tauri::Builder::default();
    // First, so a second launch only shows the window of the first.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        tracing::info!("second launch; showing the running app");
        tray::show_window(app);
    }));
    builder
        .invoke_handler(tauri::generate_handler![sync::sync_status])
        .setup(|app| {
            let dir = app.path().app_log_dir()?;
            let guard = logging::init(&dir).map_err(|error| error as Box<dyn std::error::Error>)?;
            // The guard lives as long as the app, so the last lines reach the file.
            app.manage(guard);
            logging::install_panic_hook();
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "app started");
            tray::install(app.handle())?;
            let window_open = app.get_webview_window(tray::MAIN_WINDOW).is_some();
            sync::start(app.handle(), window_open);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to start the Tauri application")
        .run(tray::on_run_event);
}
