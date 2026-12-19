//! Basit, boyut sınırlı işlem/hata günlüğü: `%APPDATA%\com.modsyncer.app\sync.log`.
//! Sınır aşılınca dosya `sync.log.1` olarak döndürülür (tek yedek + yeni dosya).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Günlük dosyasının adı (config klasörü içinde).
pub const LOG_FILE_NAME: &str = "sync.log";
/// Bir dosya için üst sınır: 512 KB.
pub const MAX_LOG_BYTES: u64 = 512 * 1024;

/// "2026-12-19 21:02:29 UTC" biçiminde zaman damgası (harici crate yok).
pub fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Unix gün sayısını (1970-01-01'den beri) (yıl, ay, gün) olarak çevirir.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as i64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Günlük dosyasını (config klasöründe) döndürür.
pub fn log_file(config_dir: &Path) -> PathBuf {
    config_dir.join(LOG_FILE_NAME)
}

/// Dosyanın mevcut boyutu `threshold` değerini aştıysa içeriği `sync.log.1`'e taşır
/// ve yeni (boş) dosyayla devam edilir.
fn rotate_if_needed(path: &Path, threshold: u64) {
    let too_big = fs::metadata(path).map(|m| m.len() > threshold).unwrap_or(false);
    if !too_big {
        return;
    }
    let backup = path.with_file_name(format!(
        "{}.1",
        path.file_name().and_then(|n| n.to_str()).unwrap_or(LOG_FILE_NAME)
    ));
    let _ = fs::remove_file(&backup);
    let _ = fs::rename(path, &backup);
}

/// Belirtilen sınırla tek satır ekler (testler için ayrılmış iç fonksiyon).
/// Yeni satır eklendiğinde sınır aşılacaksa dosya önce döndürülür.
pub fn append_line_with_limit(path: &Path, level: &str, message: &str, max_bytes: u64) {
    let clean = message.replace('\n', " ").replace('\r', " ");
    let line = format!("[{}] {:<5} {}\n", timestamp(), level, clean);

    let remaining = max_bytes.saturating_sub(line.len() as u64);
    rotate_if_needed(path, remaining);

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Günlüğe tek satır yazar (INFO / WARN / ERROR).
pub fn append_line(path: &Path, level: &str, message: &str) {
    append_line_with_limit(path, level, message, MAX_LOG_BYTES);
}

/// Son `max_lines` satırı döndürür (dosya yoksa boş liste).
pub fn read_recent(path: &Path, max_lines: usize) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].iter().map(|line| line.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mod-syncer-log-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn zaman_damgasi_bicimi_dogru() {
        // 2024-02-29 = 19782. gün (artık yıl kontrolü)
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        // 1970-01-01 = 0
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        let ts = timestamp();
        assert!(ts.len() == 23, "beklenmeyen damga: {ts}");
        assert!(ts.ends_with(" UTC"));
    }

    #[test]
    fn satirlar_yazilir_ve_okunur() {
        let dir = temp_dir("yaz");
        let file = log_file(&dir);
        append_line(&file, "INFO", "eşitleme başladı");
        append_line(&file, "ERROR", "mod-a.jar indirilemedi\nikinci satır");

        let lines = read_recent(&file, 10);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("INFO"));
        assert!(lines[0].contains("eşitleme başladı"));
        assert!(lines[1].contains("ERROR"));
        // Yeni satır karakteri tek satırda birleştirilir
        assert!(lines[1].contains("ikinci satır"));
        assert_eq!(read_recent(&file, 1).len(), 1);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sinir_asilinca_dosya_dondurulur() {
        let dir = temp_dir("donme");
        let file = log_file(&dir);
        let backup = dir.join("sync.log.1");

        // Küçük sınırla: 2. yazımda rotation tetiklenir (satır ~46 bayt, sınır 60)
        append_line_with_limit(&file, "INFO", "birinci kayit", 60);
        append_line_with_limit(&file, "INFO", "ikinci kayit", 60);

        assert!(backup.exists(), "yedek dosya oluşmalı");
        let current = fs::read_to_string(&file).unwrap();
        assert!(current.contains("ikinci kayit"));
        assert!(!current.contains("birinci kayit"));
        let old = fs::read_to_string(&backup).unwrap();
        assert!(old.contains("birinci kayit"));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn olmayan_dosyada_bos_liste_doner() {
        let dir = temp_dir("yok");
        assert!(read_recent(&log_file(&dir), 5).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
