// Sürüm derlemelerinde konsol penceresini gizle
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod manifest;
mod sync;
mod sync_log;

use std::collections::HashMap;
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
    #[serde(default)]
    manifest_url: Option<String>,
    /// OpenAI/EVREN uyumlu uç nokta (ör. https://api.openai.com/v1). Boşsa AI kullanılmaz.
    #[serde(default)]
    ai_endpoint: Option<String>,
    #[serde(default)]
    ai_model: Option<String>,
    #[serde(default)]
    ai_api_key: Option<String>,
}

fn settings_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

/// `sync.log` dosyasına tek satır ekler (config klasöründe, döngüsel).
fn append_log(app: &AppHandle, level: &str, message: &str) {
    if let Ok(dir) = app.path().app_config_dir() {
        sync_log::append_line(&sync_log::log_file(&dir), level, message);
    }
}

/// Ayarlarda AI uç noktası varsa AI yapılandırmasını oluşturur.
fn ai_config(settings: &Settings) -> Option<ai::AiConfig> {
    let endpoint = settings
        .ai_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let model = settings
        .ai_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("gpt-4o-mini");
    Some(ai::AiConfig {
        endpoint: endpoint.to_string(),
        model: model.to_string(),
        api_key: settings.ai_api_key.clone(),
    })
}

/// URL'den çekilen manifestin önbellek dosyası (karşılaştırma ve eşitleme bunu okur).
fn manifest_cache_file(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("manifest-cache.json"))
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

/// CompareResult'ı log satırına özetler.
fn log_compare_result(app: &AppHandle, result: &Result<CompareResult, String>) {
    match result {
        Ok(r) => {
            let skipped = if r.skipped_server_mods.is_empty() {
                String::new()
            } else {
                format!(", {} sunucu modu atlandı", r.skipped_server_mods.len())
            };
            append_log(
                app,
                "INFO",
                &format!(
                    "Karşılaştırma ({}): {} eklenecek, {} güncellenecek, {} kaldırılacak, {} güncel{}",
                    r.name,
                    r.diff.added.len(),
                    r.diff.updated.len(),
                    r.diff.removed.len(),
                    r.diff.unchanged.len(),
                    skipped
                ),
            );
        }
        Err(error) => append_log(app, "ERROR", &format!("Karşılaştırma hatası: {error}")),
    }
}

/// Seçilen manifest.json ile mods klasörünü karşılaştırır (hiçbir dosya değiştirilmez).
/// `only_client` true ise `side = "server"` modlar filtrelenir.
/// Hash hesaplama ağır bir iş olduğu için ayrı bir thread'de çalışır, arayüz donmaz.
#[tauri::command]
async fn compare_mods(
    app: AppHandle,
    mods_dir: String,
    manifest_path: String,
    only_client: bool,
) -> Result<CompareResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let manifest = manifest::read_manifest(Path::new(&manifest_path))?;
        let (filtered, skipped) = manifest::filter_manifest_for_side(&manifest, !only_client);
        let diff = manifest::compare_mods(Path::new(&mods_dir), &filtered)?;
        Ok(CompareResult::new(manifest, diff, skipped))
    })
    .await
    .map_err(|e| format!("karşılaştırma iptal edildi: {e}"))?;

    log_compare_result(&app, &result);
    result
}

/// Projeye gömülü örnek manifest ile karşılaştırır (deneme amaçlı).
#[tauri::command]
async fn compare_sample(
    app: AppHandle,
    mods_dir: String,
    only_client: bool,
) -> Result<CompareResult, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let manifest = manifest::parse_manifest(manifest::SAMPLE_MANIFEST)?;
        let (filtered, skipped) = manifest::filter_manifest_for_side(&manifest, !only_client);
        let diff = manifest::compare_mods(Path::new(&mods_dir), &filtered)?;
        Ok(CompareResult::new(manifest, diff, skipped))
    })
    .await
    .map_err(|e| format!("karşılaştırma iptal edildi: {e}"))?;

    log_compare_result(&app, &result);
    result
}

/// Diff'e göre mods klasörünü eşitler: `added`/`updated` indirilir, `removed` yalnızca
/// `delete_removed` onaylıysa silinir. `only_client` true ise `side = "server"` modlar atlanır.
/// İlerleme `sync-progress` event'i ile yayınlanır.
/// `manifest_path: None` ise projeye gömülü örnek manifest kullanılır.
#[tauri::command]
async fn sync_mods(
    app: AppHandle,
    mods_dir: String,
    manifest_path: Option<String>,
    delete_removed: bool,
    only_client: bool,
) -> Result<sync::SyncSummary, String> {
    let manifest = match manifest_path {
        Some(path) => manifest::read_manifest(Path::new(&path))?,
        None => manifest::parse_manifest(manifest::SAMPLE_MANIFEST)?,
    };
    let (filtered, skipped_server) = manifest::filter_manifest_for_side(&manifest, !only_client);

    // Aynı anda tek eşitleme; düşünce RUNNING bayrağı geri bırakılır
    let _guard = sync::RunGuard::acquire()?;

    append_log(
        &app,
        "INFO",
        &format!(
            "Eşitleme başladı: {} (silme onayı: {}, sunucu modu atlanan: {})",
            mods_dir,
            delete_removed,
            skipped_server.len()
        ),
    );

    let emitter = app.clone();
    let progress = move |update: sync::SyncProgress| {
        let _ = emitter.emit(sync::PROGRESS_EVENT, update);
    };

    let result = sync::sync_mods_core(
        Path::new(&mods_dir),
        &filtered,
        delete_removed,
        &sync::CANCEL,
        &progress,
    )
    .await;

    match &result {
        Ok(summary) => {
            append_log(
                &app,
                "INFO",
                &format!(
                    "Eşitleme bitti: {} indirildi, {} silindi, iptal: {}, atlanan silme: {}, başarısız: {}, denenmeyen: {}",
                    summary.downloaded,
                    summary.deleted,
                    summary.cancelled,
                    summary.skipped_removed,
                    summary.failed.len(),
                    summary.remaining.len()
                ),
            );
            for failure in &summary.failed {
                append_log(
                    &app,
                    "ERROR",
                    &format!("İndirilemedi: {} — {}", failure.file_name, failure.error),
                );
            }
        }
        Err(error) => append_log(&app, "ERROR", &format!("Eşitleme hatası: {error}")),
    }

    result
}

/// Devam eden eşitlemeyi iptal eder (indirme döngüsü en kısa sürede durur, .part silinir).
#[tauri::command]
fn cancel_sync() {
    sync::CANCEL.store(true, Ordering::SeqCst);
}

/// `sync.log` dosyasının son satırlarını döndürür (en fazla 500).
#[tauri::command]
fn read_recent_logs(app: AppHandle, max_lines: Option<usize>) -> Result<Vec<String>, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let limit = max_lines.unwrap_or(50).min(500);
    Ok(sync_log::read_recent(&sync_log::log_file(&dir), limit))
}

/// Log dosyasının bulunduğu klasörü dosya yöneticisinde açar.
#[tauri::command]
fn open_log_folder(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let opener = "xdg-open";

    std::process::Command::new(opener)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("Log klasörü açılamadı: {e}"))?;
    Ok(())
}

/// Mevcut diff'ten Türkçe yama notu üretir (AI yapılandırılmışsa AI'ya sorar,
/// aksi halde/hata halinde yerel kurallar kullanılır).
#[tauri::command]
async fn generate_changelog(
    app: AppHandle,
    result: CompareResult,
) -> Result<ai::ChangelogResponse, String> {
    let settings = load_settings(app.clone()).unwrap_or_default();
    let response = ai::changelog(ai_config(&settings), &result).await;

    append_log(
        &app,
        "INFO",
        &format!(
            "Yama notu üretildi (kaynak: {}, eklenecek: {})",
            response.source,
            result.diff.added.len()
        ),
    );
    if let Some(note) = &response.note {
        append_log(&app, "WARN", note);
    }
    Ok(response)
}

/// `latest.log` / crash metnini özetler: muhtemel hatalı mod ve çözüm önerisi.
#[tauri::command]
async fn summarize_crash(
    app: AppHandle,
    text: String,
    mod_names: Vec<String>,
) -> Result<ai::CrashSummaryResponse, String> {
    let settings = load_settings(app.clone()).unwrap_or_default();
    let response = ai::crash_summary(ai_config(&settings), &text, &mod_names).await;

    append_log(
        &app,
        "INFO",
        &format!(
            "Log analizi yapıldı (kaynak: {}, muhtemel mod: {})",
            response.source,
            response.suspect_mod.as_deref().unwrap_or("bilinmiyor")
        ),
    );
    if let Some(note) = &response.note {
        append_log(&app, "WARN", note);
    }
    Ok(response)
}

/// Manifest oluşturucu sonucu.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct GeneratedManifest {
    /// Üretilen manifest JSON metni (kopyalamak için).
    json: String,
    mod_count: usize,
    name: String,
    version: String,
    /// `output_path` verildiyse dosyanın yazıldığı yol.
    saved_path: Option<String>,
}

/// `mods/` klasöründeki .jar dosyalarından manifest üretir.
/// `output_path` verilirse diske yazar; verilmezse sadece JSON metni döner.
#[tauri::command]
async fn generate_manifest(
    app: AppHandle,
    mods_dir: String,
    output_path: Option<String>,
    name: String,
    version: String,
    minecraft_version: String,
    loader: String,
    base_url: String,
    default_side: Option<String>,
    side_overrides: Option<HashMap<String, String>>,
) -> Result<GeneratedManifest, String> {
    let side = default_side.unwrap_or_else(|| "both".to_string());
    let output = output_path.filter(|p| !p.trim().is_empty());

    let result = tauri::async_runtime::spawn_blocking(move || {
        let manifest = manifest::generate_manifest(
            Path::new(&mods_dir),
            &name,
            &version,
            &minecraft_version,
            &loader,
            &base_url,
            &side,
            side_overrides.as_ref(),
        )?;

        let json = manifest::manifest_to_json(&manifest)?;
        let saved_path = match &output {
            Some(path) => {
                manifest::write_manifest(Path::new(path), &manifest)?;
                Some(path.clone())
            }
            None => None,
        };

        Ok(GeneratedManifest {
            json,
            mod_count: manifest.mods.len(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            saved_path,
        })
    })
    .await
    .map_err(|e| format!("manifest oluşturma iptal edildi: {e}"))?;

    match &result {
        Ok(generated) => append_log(
            &app,
            "INFO",
            &format!(
                "Manifest oluşturuldu: {} v{} ({} mod{})",
                generated.name,
                generated.version,
                generated.mod_count,
                generated
                    .saved_path
                    .as_deref()
                    .map(|p| format!(", kaydedildi: {p}"))
                    .unwrap_or_default()
            ),
        ),
        Err(error) => append_log(&app, "ERROR", &format!("Manifest oluşturma hatası: {error}")),
    }

    result
}

/// URL'den çekilen manifest bilgisi.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchedManifest {
    name: String,
    version: String,
    minecraft_version: String,
    loader: String,
    mod_count: usize,
    /// Çekilen ham JSON'un kaydedildiği dosya (compare_mods / sync_mods bunu kullanır).
    cached_path: String,
}

/// Manifest'i uzak URL'den indirir: zaman aşımı, HTTP durum kontrolü, boyut sınırı ve
/// BOM toleranslı JSON parse. Başarılıysa ham içerik önbelleğe yazılır.
#[tauri::command]
async fn fetch_manifest_from_url(app: AppHandle, url: String) -> Result<FetchedManifest, String> {
    let (manifest, raw) = manifest::fetch_manifest_from_url(&url).await?;

    let cache_file = manifest_cache_file(&app)?;
    fs::write(&cache_file, raw).map_err(|e| format!("manifest önbelleğe yazılamadı: {e}"))?;

    Ok(FetchedManifest {
        name: manifest.name,
        version: manifest.version,
        minecraft_version: manifest.minecraft_version,
        loader: manifest.loader,
        mod_count: manifest.mods.len(),
        cached_path: cache_file.to_string_lossy().to_string(),
    })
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
            cancel_sync,
            fetch_manifest_from_url,
            read_recent_logs,
            open_log_folder,
            generate_changelog,
            summarize_crash,
            generate_manifest
        ])
        .run(tauri::generate_context!())
        .expect("Mod Syncer başlatılırken hata oluştu");
}
