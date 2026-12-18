// Sürüm derlemelerinde konsol penceresini gizle
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod manifest;
mod sync;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use manifest::CompareResult;

/// Uygulama ayarları: config klasöründeki settings.json içinde tutulur.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    #[serde(default)]
    mods_path: Option<String>,
}

fn settings_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

#[tauri::command]
fn load_settings(app: AppHandle) -> Result<Settings, String> {
    let file = settings_file(&app)?;
    if !file.exists() {
        return Ok(Settings::default());
    }
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    let file = settings_file(&app)?;
    let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    fs::write(&file, text).map_err(|e| e.to_string())
}

/// Yaygın kurulum konumlarını sırayla kontrol eder, ilk bulunanı döndürür.
#[tauri::command]
fn detect_mods_dir(app: AppHandle) -> Option<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(roaming) = app.path().data_dir() {
        candidates.push(roaming.join(".minecraft").join("mods"));
        candidates.push(roaming.join(".minecraft"));
    }
    if let Ok(home) = app.path().home_dir() {
        candidates.push(home.join(".minecraft").join("mods"));
    }

    candidates
        .into_iter()
        .find(|path| path.is_dir())
        .map(|path| path.to_string_lossy().to_string())
}

/// Seçilen manifest.json ile mods klasörünü karşılaştırır (hiçbir dosya değiştirilmez).
/// Hash hesaplama ağır bir iş olduğu için ayrı bir thread'de çalışır, arayüz donmaz.
#[tauri::command]
async fn compare_mods(mods_dir: String, manifest_path: String) -> Result<CompareResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manifest = manifest::read_manifest(Path::new(&manifest_path))?;
        let diff = manifest::compare_mods(Path::new(&mods_dir), &manifest)?;
        Ok(CompareResult::new(manifest, diff))
    })
    .await
    .map_err(|e| format!("karşılaştırma iptal edildi: {e}"))?
}

/// Projeye gömülü örnek manifest ile karşılaştırır (deneme amaçlı).
#[tauri::command]
async fn compare_sample(mods_dir: String) -> Result<CompareResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manifest = manifest::parse_manifest(manifest::SAMPLE_MANIFEST)?;
        let diff = manifest::compare_mods(Path::new(&mods_dir), &manifest)?;
        Ok(CompareResult::new(manifest, diff))
    })
    .await
    .map_err(|e| format!("karşılaştırma iptal edildi: {e}"))?
}

/// Diff'e göre mods klasörünü eşitler: `added`/`updated` indirilir, `removed` yalnızca
/// `delete_removed` onaylıysa silinir. İlerleme `sync-progress` event'i ile yayınlanır.
/// `manifest_path: None` ise projeye gömülü örnek manifest kullanılır.
#[tauri::command]
async fn sync_mods(
    app: AppHandle,
    mods_dir: String,
    manifest_path: Option<String>,
    delete_removed: bool,
) -> Result<sync::SyncSummary, String> {
    let manifest = match manifest_path {
        Some(path) => manifest::read_manifest(Path::new(&path))?,
        None => manifest::parse_manifest(manifest::SAMPLE_MANIFEST)?,
    };

    // Aynı anda tek eşitleme; düşünce RUNNING bayrağı geri bırakılır
    let _guard = sync::RunGuard::acquire()?;

    let emitter = app.clone();
    let progress = move |update: sync::SyncProgress| {
        let _ = emitter.emit(sync::PROGRESS_EVENT, update);
    };

    sync::sync_mods_core(
        Path::new(&mods_dir),
        &manifest,
        delete_removed,
        &sync::CANCEL,
        &progress,
    )
    .await
}

/// Devam eden eşitlemeyi iptal eder (indirme döngüsü en kısa sürede durur, .part silinir).
#[tauri::command]
fn cancel_sync() {
    sync::CANCEL.store(true, Ordering::SeqCst);
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            load_settings,
            save_settings,
            detect_mods_dir,
            compare_mods,
            compare_sample,
            sync_mods,
            cancel_sync
        ])
        .run(tauri::generate_context!())
        .expect("Mod Syncer başlatılırken hata oluştu");
}
