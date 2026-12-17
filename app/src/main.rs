//! Tauri shell: commands, tray, startup and updater.

// Sem janela de console no Windows na versão de produção.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Ponto de inicialização: se o Tauri não sobe, não há o que fazer
    // além de encerrar com a mensagem do erro.
    #[allow(clippy::expect_used)]
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("failed to start the Tauri application");
}

#[cfg(test)]
mod tests {
    #[test]
    fn crate_compiles() {}
}
