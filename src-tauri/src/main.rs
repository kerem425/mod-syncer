// Sürüm derlemelerinde konsol penceresini gizle
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("Mod Syncer başlatılırken hata oluştu");
}
