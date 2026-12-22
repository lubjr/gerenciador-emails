//! Life without a window: the tray icon, closing and reopening.
//!
//! Closing the window destroys it, WebView included, and the app goes on
//! with only the icon by the clock (Arq 2: no window, no browser). The icon
//! creates the window again from the configuration.

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, Runtime, WebviewWindowBuilder};

/// The window's label in `tauri.conf.json`.
pub const MAIN_WINDOW: &str = "main";

const OPEN: &str = "abrir";
const QUIT: &str = "sair";

/// Puts the icon by the clock, with "Abrir" and "Sair".
pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, OPEN, "Abrir o Triador", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Sair", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;

    let mut tray = TrayIconBuilder::with_id("triador")
        .tooltip("Triador")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => show_window(app),
            QUIT => {
                tracing::info!("quit from the tray");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Shows the window, creating it again if it was closed, and asks the sync
/// for a round.
pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    crate::sync::window_opened(app);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let Some(config) = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW)
    else {
        tracing::error!("no main window in the configuration");
        return;
    };
    match WebviewWindowBuilder::from_config(app, config).and_then(|builder| builder.build()) {
        Ok(window) => {
            let _ = window.set_focus();
            tracing::info!("window created again from the tray");
        }
        Err(error) => tracing::error!(%error, "could not create the window again"),
    }
}

/// Keeps the app running when the last window closes. Only an exit with a
/// code, such as "Sair" in the tray, ends it.
pub fn on_run_event<R: Runtime>(app: &AppHandle<R>, event: RunEvent) {
    match event {
        RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            api.prevent_exit();
            tracing::info!("window closed; running from the tray");
        }
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == MAIN_WINDOW => {
            tracing::info!("window and webview destroyed");
            crate::sync::window_closed(app);
        }
        _ => {}
    }
}
