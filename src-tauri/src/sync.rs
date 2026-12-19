//! mods eşitleme: güvenli indirme (.part + SHA-256 + atomik rename), onaylı silme ve iptal.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::manifest::{self, Manifest, ManifestMod};

/// İlerleme event'inin adı (frontend `listen` ile dinler).
pub const PROGRESS_EVENT: &str = "sync-progress";

/// İptal bayrağı: `cancel_sync` komutu true yapar, indirme döngüsü kontrol eder.
pub static CANCEL: AtomicBool = AtomicBool::new(false);
/// Aynı anda tek eşitleme çalışmasını engeller.
pub static RUNNING: AtomicBool = AtomicBool::new(false);

/// Eşitleme çalışırken `Drop` ile RUNNING bayrağını geri bırakır.
pub struct RunGuard;

impl RunGuard {
    pub fn acquire() -> Result<Self, String> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            return Err("Zaten devam eden bir eşitleme var. Önce onu bitirin veya iptal edin.".to_string());
        }
        CANCEL.store(false, Ordering::SeqCst);
        Ok(RunGuard)
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Frontend'e yayınlanan ilerleme bilgisi.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    /// "download" | "verify" | "delete" | "done"
    pub stage: &'static str,
    pub file_name: String,
    /// 1 tabanlı sıra numarası
    pub index: usize,
    pub total_files: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

/// Tek dosya hatası (tekrar denenebilir).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFailure {
    pub file_name: String,
    pub error: String,
}

/// Eşitleme sonucu özeti.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub downloaded: usize,
    pub deleted: usize,
    /// Kullanıcı iptal ettiyse true (indirilenler yerinde kalır, .part temizlenir).
    pub cancelled: bool,
    /// Onay verilmediği için silinmeyen `removed` dosya sayısı.
    pub skipped_removed: usize,
    /// Bu çalıştırmada başarıyla indirilen dosyalar.
    pub completed: Vec<String>,
    /// Hata alan dosyalar ve hata mesajları.
    pub failed: Vec<SyncFailure>,
    /// İptal nedeniyle denenmeyen dosyalar.
    pub remaining: Vec<String>,
}

/// Dosya adı güvenli mi: tek normal bileşen ve .jar uzantılı olmalı (path traversal engeli).
pub fn is_safe_file_name(name: &str) -> bool {
    if !name.to_lowercase().ends_with(".jar") {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// 0-100 arası yüzde (toplam 0 ise 0).
pub fn percent_of(done: u64, total: u64) -> u8 {
    if total == 0 {
        0
    } else {
        ((done.min(total) * 100) / total) as u8
    }
}

/// Klasörde kalmış eski `.part` artıklarını (önceki çökme/iptal) sessizce temizler.
pub fn cleanup_part_files(mods_dir: &Path) -> usize {
    let mut removed = 0;
    if let Ok(entries) = fs::read_dir(mods_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let is_part = path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("part"))
                .unwrap_or(false);
            if is_part && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

/// Tek dosya indirmesinin sonucu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileOutcome {
    Done,
    Cancelled,
}

/// Bir dosyanın ilerleme event'lerini hesaplamak için sabit bağlam.
#[derive(Clone, Copy)]
struct JobBase {
    index: usize,
    total_files: usize,
    bytes_before: u64,
    total_bytes: u64,
}

impl JobBase {
    fn event(&self, stage: &'static str, file_name: &str, extra_bytes: u64) -> SyncProgress {
        let downloaded_bytes = self.bytes_before + extra_bytes;
        SyncProgress {
            stage,
            file_name: file_name.to_string(),
            index: self.index,
            total_files: self.total_files,
            downloaded_bytes,
            total_bytes: self.total_bytes,
            percent: percent_of(downloaded_bytes, self.total_bytes),
        }
    }
}

/// Tek bir modu indirir: `.part` dosyasına yazar, SHA-256 doğrular, asıl ada taşır.
/// Hata veya iptal halinde `.part` dosyasını siler.
async fn download_mod_file<F>(
    client: &reqwest::Client,
    item: &ManifestMod,
    mods_dir: &Path,
    cancel: &AtomicBool,
    job: JobBase,
    progress: &F,
) -> Result<(FileOutcome, u64), String>
where
    F: Fn(SyncProgress) + Send + Sync,
{
    let dest = mods_dir.join(&item.file_name);
    let part = mods_dir.join(format!("{}.part", item.file_name));

    progress(job.event("download", &item.file_name, 0));

    let result = async {
        let response = client
            .get(&item.url)
            .send()
            .await
            .map_err(|e| format!("{} indirilemedi: {e}", item.file_name))?;
        if !response.status().is_success() {
            return Err(format!(
                "{} indirilemedi: HTTP {}",
                item.file_name,
                response.status().as_u16()
            ));
        }

        let mut file = File::create(&part)
            .map_err(|e| format!("{} için .part dosyası oluşturulamadı: {e}", item.file_name))?;
        let mut hasher = Sha256::new();
        let mut stream = response.bytes_stream();
        let mut received: u64 = 0;
        let mut last_emit = Instant::now();

        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::SeqCst) {
                return Ok((FileOutcome::Cancelled, received));
            }
            let chunk = chunk.map_err(|e| format!("{} indirilirken hata: {e}", item.file_name))?;
            file.write_all(&chunk)
                .map_err(|e| format!("{} yazılamadı: {e}", item.file_name))?;
            hasher.update(&chunk);
            received += chunk.len() as u64;
            if last_emit.elapsed() >= Duration::from_millis(120) {
                progress(job.event("download", &item.file_name, received));
                last_emit = Instant::now();
            }
        }
        drop(file);

        // Doğrulama aşaması
        progress(job.event("verify", &item.file_name, received));
        let actual = format!("{:x}", hasher.finalize());
        let expected = item.sha256.trim().to_lowercase();
        if actual != expected {
            return Err(format!(
                "{}: SHA-256 doğrulaması başarısız, .part dosyası silindi",
                item.file_name
            ));
        }

        // Atomik taşıma: aynı klasör içinde rename, Windows'ta mevcut .jar'ın üzerine yazar
        fs::rename(&part, &dest)
            .map_err(|e| format!("{} yerine taşınamadı: {e}", item.file_name))?;

        Ok((FileOutcome::Done, received))
    }
    .await;

    match result {
        Ok((FileOutcome::Cancelled, received)) => {
            let _ = fs::remove_file(&part);
            Ok((FileOutcome::Cancelled, received))
        }
        Ok((outcome, received)) => Ok((outcome, received)),
        Err(error) => {
            let _ = fs::remove_file(&part);
            Err(error)
        }
    }
}

/// Diff'e göre eşitleme yapar:
/// 1. `added` + `updated` modları indirir (`.part` → SHA-256 → atomik rename),
/// 2. tüm indirmeler başarılıysa ve `delete_removed` onaylıysa `removed` modları siler.
///
/// Tüm indirmeler bitmeden hiçbir dosya silinmez; iptal/hata halinde `.part` artığı kalmaz.
pub async fn sync_mods_core<F>(
    mods_dir: &Path,
    manifest: &Manifest,
    delete_removed: bool,
    cancel: &AtomicBool,
    progress: &F,
) -> Result<SyncSummary, String>
where
    F: Fn(SyncProgress) + Send + Sync,
{
    // Önceki çalışmadan kalmış .part artıkları temizlenir
    cleanup_part_files(mods_dir);

    let diff = manifest::compare_mods(mods_dir, manifest)?;

    // İndirilecekler: added + updated; URL/SHA bilgisi manifest kaydından gelir
    let by_name: HashMap<String, &ManifestMod> = manifest
        .mods
        .iter()
        .map(|item| (item.file_name.to_lowercase(), item))
        .collect();

    let mut tasks: Vec<&ManifestMod> = Vec::new();
    for entry in diff.added.iter().chain(diff.updated.iter()) {
        let item = by_name
            .get(&entry.file_name.to_lowercase())
            .ok_or_else(|| format!("{} için manifest kaydı bulunamadı", entry.file_name))?;
        if !is_safe_file_name(&item.file_name) {
            return Err(format!("Geçersiz dosya adı: {}", item.file_name));
        }
        if item.url.trim().is_empty() {
            return Err(format!("{} için manifest'te url boş", item.file_name));
        }
        tasks.push(*item);
    }

    let total_files = tasks.len();
    let total_bytes: u64 = tasks.iter().map(|item| item.size).sum();

    let client = reqwest::Client::builder()
        .user_agent(concat!("ModSyncer/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP istemcisi oluşturulamadı: {e}"))?;

    let mut downloaded_bytes: u64 = 0;
    let mut completed: Vec<String> = Vec::new();
    let mut failed: Vec<SyncFailure> = Vec::new();
    let mut remaining: Vec<String> = Vec::new();
    let mut cancelled = false;

    for (i, item) in tasks.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            remaining.extend(tasks[i..].iter().map(|t| t.file_name.clone()));
            break;
        }

        let job = JobBase {
            index: i + 1,
            total_files,
            bytes_before: downloaded_bytes,
            total_bytes,
        };

        // Tek dosya hatası tüm işlemi durdurmaz; diğer dosyalar denenmeye devam eder
        match download_mod_file(&client, item, mods_dir, cancel, job, progress).await {
            Ok((FileOutcome::Done, received)) => {
                downloaded_bytes += received;
                completed.push(item.file_name.clone());
            }
            Ok((FileOutcome::Cancelled, _)) => {
                cancelled = true;
                remaining.extend(tasks[i..].iter().map(|t| t.file_name.clone()));
                break;
            }
            Err(error) => {
                failed.push(SyncFailure {
                    file_name: item.file_name.clone(),
                    error,
                });
            }
        }
    }

    let downloaded_count = completed.len();

    // Silme aşaması: yalnızca kullanıcı onayladıysa ve hiçbir indirme başarısız/iptal olmadıysa
    let mut deleted = 0usize;
    let mut skipped_removed = 0usize;
    let deletions_allowed = failed.is_empty() && !cancelled;

    if !diff.removed.is_empty() {
        if delete_removed && deletions_allowed {
            let total = diff.removed.len();
            for (i, entry) in diff.removed.iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    cancelled = true;
                    break;
                }
                if !is_safe_file_name(&entry.file_name) {
                    return Err(format!("Geçersiz dosya adı: {}", entry.file_name));
                }

                progress(SyncProgress {
                    stage: "delete",
                    file_name: entry.file_name.clone(),
                    index: i + 1,
                    total_files: total,
                    downloaded_bytes: total_bytes,
                    total_bytes,
                    percent: 100,
                });

                let path = mods_dir.join(&entry.file_name);
                fs::remove_file(&path)
                    .map_err(|e| format!("{} silinemedi: {e}", entry.file_name))?;
                deleted += 1;
            }
        } else if !delete_removed {
            skipped_removed = diff.removed.len();
        }
    }

    if !cancelled {
        progress(SyncProgress {
            stage: "done",
            file_name: String::new(),
            index: total_files,
            total_files,
            downloaded_bytes: total_bytes,
            total_bytes,
            percent: 100,
        });
    }

    Ok(SyncSummary {
        downloaded: downloaded_count,
        deleted,
        cancelled,
        skipped_removed,
        completed,
        failed,
        remaining,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::thread;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mod-syncer-sync-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash_bytes(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(data);
        format!("{:x}", hasher.finalize())
    }

    fn manifest_mod(file_name: &str, sha256: &str, size: u64, url: &str) -> ManifestMod {
        ManifestMod {
            file_name: file_name.to_string(),
            sha256: sha256.to_string(),
            size,
            url: url.to_string(),
            side: None,
        }
    }

    fn test_manifest(mods: Vec<ManifestMod>) -> Manifest {
        Manifest {
            name: "Test Paketi".to_string(),
            version: "1.0.0".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: "neoforge".to_string(),
            mods,
        }
    }

    /// Basit tek kullanımlık HTTP sunucusu: sırayla verilen gövdeleri döner.
    fn start_server(bodies: Vec<Vec<u8>>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn dosya_adi_dogrulamasi() {
        assert!(is_safe_file_name("mod.jar"));
        assert!(is_safe_file_name("Create-1.21.1.JAR"));
        assert!(!is_safe_file_name("../kacak.jar"));
        assert!(!is_safe_file_name("alt/mod.jar"));
        assert!(!is_safe_file_name("alt\\mod.jar"));
        assert!(!is_safe_file_name("mod.txt"));
        assert!(!is_safe_file_name(""));
    }

    #[test]
    fn yuzde_hesabi() {
        assert_eq!(percent_of(0, 0), 0);
        assert_eq!(percent_of(0, 200), 0);
        assert_eq!(percent_of(50, 200), 25);
        assert_eq!(percent_of(200, 200), 100);
        assert_eq!(percent_of(999, 200), 100); // aşım 100'ü geçmez
    }

    #[test]
    fn esitleme_indirir_dogrular_ve_siler() {
        let dir = temp_dir("e2e");
        // yerel durum: mod-b eski sürüm, fazla.jar manifest'te yok, eski bir .part artığı var
        fs::write(dir.join("mod-b.jar"), b"eski surum").unwrap();
        fs::write(dir.join("fazla.jar"), b"silinecek").unwrap();
        fs::write(dir.join("yarim.jar.part"), b"artik").unwrap();

        let yeni_a = b"mod a icerigi (yeni)".to_vec();
        let yeni_b = b"mod b icerigi (guncel)".to_vec();
        let (base, server) = start_server(vec![yeni_a.clone(), yeni_b.clone()]);

        let manifest = test_manifest(vec![
            manifest_mod(
                "mod-a.jar",
                &hash_bytes(&yeni_a),
                yeni_a.len() as u64,
                &format!("{base}/mod-a.jar"),
            ),
            manifest_mod(
                "mod-b.jar",
                &hash_bytes(&yeni_b),
                yeni_b.len() as u64,
                &format!("{base}/mod-b.jar"),
            ),
        ]);

        let events: Mutex<Vec<SyncProgress>> = Mutex::new(Vec::new());
        let cancel = AtomicBool::new(false);
        let summary = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            true,
            &cancel,
            &|p: SyncProgress| events.lock().unwrap().push(p),
        ))
        .unwrap();
        server.join().unwrap();

        assert_eq!(summary.downloaded, 2);
        assert_eq!(summary.deleted, 1);
        assert!(!summary.cancelled);
        assert_eq!(summary.skipped_removed, 0);
        assert_eq!(summary.completed, vec!["mod-a.jar", "mod-b.jar"]);
        assert!(summary.failed.is_empty());
        assert!(summary.remaining.is_empty());
        assert_eq!(fs::read(dir.join("mod-a.jar")).unwrap(), yeni_a);
        assert_eq!(fs::read(dir.join("mod-b.jar")).unwrap(), yeni_b);
        assert!(!dir.join("fazla.jar").exists());
        assert!(!dir.join("yarim.jar.part").exists(), "eski .part temizlenmeli");
        assert!(!dir.join("mod-a.jar.part").exists());
        assert!(!dir.join("mod-b.jar.part").exists());

        let events = events.lock().unwrap();
        let stages: Vec<&str> = events.iter().map(|e| e.stage).collect();
        assert!(stages.contains(&"download"));
        assert!(stages.contains(&"verify"));
        assert!(stages.contains(&"delete"));
        assert_eq!(*stages.last().unwrap(), "done");
        assert_eq!(events.last().unwrap().percent, 100);
        assert!(events
            .iter()
            .any(|e| e.stage == "verify" && e.file_name == "mod-a.jar"));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sha256_uyusmazsa_part_silinir_ve_hedef_olusmaz() {
        let dir = temp_dir("uyusmaz");
        let served = b"bozuk icerik".to_vec();
        let (base, server) = start_server(vec![served.clone()]);

        let manifest = test_manifest(vec![manifest_mod(
            "mod-a.jar",
            &hash_bytes(b"beklenen icerik"),
            served.len() as u64,
            &format!("{base}/mod-a.jar"),
        )]);

        let cancel = AtomicBool::new(false);
        let summary = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            true,
            &cancel,
            &|_: SyncProgress| {},
        ))
        .unwrap();
        server.join().unwrap();

        // Tek dosya hatası artık işlemi durdurmaz; failed listesinde raporlanır
        assert_eq!(summary.downloaded, 0);
        assert!(summary.completed.is_empty());
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(summary.failed[0].file_name, "mod-a.jar");
        assert!(
            summary.failed[0].error.contains("SHA-256"),
            "beklenmeyen hata: {}",
            summary.failed[0].error
        );
        assert!(!dir.join("mod-a.jar").exists());
        assert!(!dir.join("mod-a.jar.part").exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn iptal_edilince_indirme_yapilmaz() {
        let dir = temp_dir("iptal");
        let manifest = test_manifest(vec![manifest_mod(
            "mod-a.jar",
            &hash_bytes(b"x"),
            1,
            "http://127.0.0.1:1/mod-a.jar",
        )]);

        let cancel = AtomicBool::new(true); // baştan iptal
        let summary = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            true,
            &cancel,
            &|_: SyncProgress| {},
        ))
        .unwrap();

        assert!(summary.cancelled);
        assert_eq!(summary.downloaded, 0);
        assert_eq!(summary.deleted, 0);
        assert_eq!(summary.remaining, vec!["mod-a.jar"]);
        assert!(!dir.join("mod-a.jar").exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tek_dosya_hatasi_digerlerini_engellemez_ve_silmeyi_durdurur() {
        let dir = temp_dir("kismi-hata");
        // Manifest'te olmayan yerel dosya: hata olduğu için silinmemeli
        fs::write(dir.join("fazla.jar"), b"dokunma").unwrap();

        let served = b"basarili mod icerigi".to_vec();
        let (base, server) = start_server(vec![served.clone()]);

        let manifest = test_manifest(vec![
            manifest_mod(
                "a-bozuk.jar",
                &hash_bytes(b"x"),
                10,
                "http://127.0.0.1:1/ulasilamaz.jar", // bağlantı reddedilir
            ),
            manifest_mod(
                "b-iyi.jar",
                &hash_bytes(&served),
                served.len() as u64,
                &format!("{base}/b-iyi.jar"),
            ),
        ]);

        let cancel = AtomicBool::new(false);
        let summary = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            true, // silme onayı var ama hata nedeniyle silinmemeli
            &cancel,
            &|_: SyncProgress| {},
        ))
        .unwrap();
        server.join().unwrap();

        assert_eq!(summary.downloaded, 1);
        assert_eq!(summary.completed, vec!["b-iyi.jar"]);
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(summary.failed[0].file_name, "a-bozuk.jar");
        assert!(!summary.cancelled);
        // Hata varken kaldırılacaklara dokunulmaz
        assert_eq!(summary.deleted, 0);
        assert!(dir.join("fazla.jar").exists());

        assert_eq!(fs::read(dir.join("b-iyi.jar")).unwrap(), served);
        assert!(!dir.join("a-bozuk.jar").exists());
        assert!(!dir.join("a-bozuk.jar.part").exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn onay_verilmezse_kaldirilacaklar_silinmez() {
        let dir = temp_dir("onay-yok");
        fs::write(dir.join("fazla.jar"), b"dokunma").unwrap();

        let manifest = test_manifest(vec![]);
        let cancel = AtomicBool::new(false);
        let summary = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            false, // silme onayı yok
            &cancel,
            &|_: SyncProgress| {},
        ))
        .unwrap();

        assert_eq!(summary.skipped_removed, 1);
        assert_eq!(summary.deleted, 0);
        assert!(dir.join("fazla.jar").exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tehlikeli_dosya_adi_reddedilir() {
        let dir = temp_dir("tehlikeli");
        let manifest = test_manifest(vec![manifest_mod(
            "../kacak.jar",
            &hash_bytes(b"x"),
            1,
            "http://127.0.0.1:1/x.jar",
        )]);

        let cancel = AtomicBool::new(false);
        let result = tauri::async_runtime::block_on(sync_mods_core(
            &dir,
            &manifest,
            false,
            &cancel,
            &|_: SyncProgress| {},
        ));

        assert!(result.is_err());

        fs::remove_dir_all(&dir).unwrap();
    }
}

