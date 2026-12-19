//! manifest.json şeması ve SHA-256 tabanlı mods/ karşılaştırma (diff) motoru.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// manifest.json dosyasının şeması.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub minecraft_version: String,
    pub loader: String,
    pub mods: Vec<ManifestMod>,
}

/// Manifest içindeki tek bir mod kaydı.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestMod {
    pub file_name: String,
    pub sha256: String,
    pub size: u64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
}

/// Diff listelerindeki tek bir satır.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffEntry {
    pub file_name: String,
    pub sha256: String,
    pub size: u64,
}

/// Karşılaştırma sonucu: dört liste.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diff {
    /// Manifest'te var, yerelde yok.
    pub added: Vec<DiffEntry>,
    /// Dosya adı aynı ama SHA-256 farklı.
    pub updated: Vec<DiffEntry>,
    /// Yerelde var, manifest'te yok.
    pub removed: Vec<DiffEntry>,
    /// SHA-256 birebir eşit.
    pub unchanged: Vec<DiffEntry>,
}

/// Komutlardan dönen sonuç: manifest bilgisi + diff.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareResult {
    pub name: String,
    pub version: String,
    pub minecraft_version: String,
    pub loader: String,
    pub diff: Diff,
    /// Side filtresi nedeniyle atlanan sunucuya özel modlar.
    #[serde(default)]
    pub skipped_server_mods: Vec<String>,
    /// Manifest'teki tüm mod dosya adları (AI log analizi için).
    #[serde(default)]
    pub mod_names: Vec<String>,
}

impl CompareResult {
    pub fn new(manifest: Manifest, diff: Diff, skipped_server_mods: Vec<String>) -> Self {
        let mod_names = manifest.mods.iter().map(|m| m.file_name.clone()).collect();
        Self {
            name: manifest.name,
            version: manifest.version,
            minecraft_version: manifest.minecraft_version,
            loader: manifest.loader,
            diff,
            skipped_server_mods,
            mod_names,
        }
    }
}

/// Modun `side` alanı: "client" | "server" | "both" (boş/eksikse "both").
pub fn mod_side(item: &ManifestMod) -> String {
    match item.side.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
        Some(side) if side == "client" || side == "server" || side == "both" => side,
        _ => "both".to_string(),
    }
}

/// `include_server_only` false ise `side = "server"` modları manifest'ten çıkarır.
/// (manifest kopyası, atlanan dosya adları) döner.
pub fn filter_manifest_for_side(
    manifest: &Manifest,
    include_server_only: bool,
) -> (Manifest, Vec<String>) {
    let mut filtered = manifest.clone();
    if include_server_only {
        return (filtered, Vec::new());
    }

    let mut skipped = Vec::new();
    filtered.mods.retain(|item| {
        if mod_side(item) == "server" {
            skipped.push(item.file_name.clone());
            false
        } else {
            true
        }
    });
    (filtered, skipped)
}

/// Proje kökündeki örnek manifest (derlemeye gömülür, her zaman erişilebilir).
pub const SAMPLE_MANIFEST: &str = include_str!("../../manifest.sample.json");

/// JSON metnini manifest'e çevirir.
/// Başta UTF-8 BOM varsa atılır (bazı editörler BOM ekleyerek kaydeder).
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).map_err(|e| format!("manifest.json okunamadı: {e}"))
}

/// Diskteki manifest dosyasını okur.
pub fn read_manifest(path: &Path) -> Result<Manifest, String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("manifest dosyası açılamadı ({}): {e}", path.display()))?;
    parse_manifest(&text)
}

/// Manifest indirme boyutu üst sınırı (2 MB).
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
/// Manifest indirme zaman aşımı (saniye).
pub const MANIFEST_TIMEOUT_SECS: u64 = 30;

/// Manifest URL'si yalnızca http:// veya https:// olabilir.
pub fn validate_manifest_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Manifest URL'si boş olamaz.".to_string());
    }
    let lower = trimmed.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Manifest URL'si http:// veya https:// ile başlamalı.".to_string());
    }
    Ok(trimmed.to_string())
}

/// Boyut sınırı aşıldığında dönen ortak hata.
fn too_large_error() -> String {
    format!("Manifest çok büyük (sınır: {} KB).", MAX_MANIFEST_BYTES / 1024)
}

/// URL'den manifest indirir: zaman aşımı, HTTP durum kontrolü, boyut sınırı ve BOM toleranslı parse.
/// Başarılıysa (parse edilmiş manifest, ham JSON metni) döner.
pub async fn fetch_manifest_from_url(url: &str) -> Result<(Manifest, String), String> {
    let url = validate_manifest_url(url)?;

    let client = reqwest::Client::builder()
        .user_agent(concat!("ModSyncer/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(MANIFEST_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("HTTP istemcisi oluşturulamadı: {e}"))?;

    let response = client.get(&url).send().await.map_err(|e| {
        if e.is_timeout() {
            format!("Manifest indirilemedi: zaman aşımı ({MANIFEST_TIMEOUT_SECS} sn)")
        } else {
            format!("Manifest indirilemedi: {e}")
        }
    })?;

    let status = response.status();
    if !status.is_success() {
        return Err(format!("Manifest indirilemedi: HTTP {}", status.as_u16()));
    }

    if let Some(length) = response.content_length() {
        if length > MAX_MANIFEST_BYTES as u64 {
            return Err(too_large_error());
        }
    }

    let mut body: Vec<u8> = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Manifest indirilirken hata: {e}"))?;
        if body.len() + chunk.len() > MAX_MANIFEST_BYTES {
            return Err(too_large_error());
        }
        body.extend_from_slice(&chunk);
    }

    let text = String::from_utf8(body).map_err(|_| "Manifest içeriği UTF-8 değil.".to_string())?;
    let manifest = parse_manifest(&text)?;
    Ok((manifest, text))
}

/// Bir dosyanın SHA-256 değerini küçük harfli hex olarak hesaplar (parça parça okur).
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("dosya açılamadı ({}): {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];

    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| format!("dosya okunamadı ({}): {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

/// Klasördeki sadece .jar dosyalarını tarar ve SHA-256'larını hesaplar.
fn scan_local_mods(mods_dir: &Path) -> Result<Vec<DiffEntry>, String> {
    let entries = fs::read_dir(mods_dir)
        .map_err(|e| format!("mods klasörü okunamadı ({}): {e}", mods_dir.display()))?;

    let mut mods = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("klasör girdisi okunamadı: {e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_jar = path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("jar"))
            .unwrap_or(false);
        if !is_jar {
            continue;
        }

        let size = entry
            .metadata()
            .map_err(|e| format!("dosya bilgisi okunamadı ({}): {e}", path.display()))?
            .len();

        mods.push(DiffEntry {
            file_name: entry.file_name().to_string_lossy().to_string(),
            sha256: sha256_file(&path)?,
            size,
        });
    }
    Ok(mods)
}

/// Yerel mods klasörünü manifest ile karşılaştırır.
pub fn compare_mods(mods_dir: &Path, manifest: &Manifest) -> Result<Diff, String> {
    let mut local: HashMap<String, DiffEntry> = scan_local_mods(mods_dir)?
        .into_iter()
        .map(|entry| (entry.file_name.to_lowercase(), entry))
        .collect();

    let mut diff = Diff::default();

    for manifest_mod in &manifest.mods {
        let expected = DiffEntry {
            file_name: manifest_mod.file_name.clone(),
            sha256: manifest_mod.sha256.trim().to_lowercase(),
            size: manifest_mod.size,
        };

        match local.remove(&manifest_mod.file_name.to_lowercase()) {
            // Manifest'te var, yerelde yok
            None => diff.added.push(expected),
            // Yerelde var: hash aynıysa güncel, değilse güncellenecek
            Some(local_entry) => {
                if local_entry.sha256 == expected.sha256 {
                    diff.unchanged.push(expected);
                } else {
                    diff.updated.push(expected);
                }
            }
        }
    }

    // Manifest'te olmayan yerel dosyalar kaldırılacak
    diff.removed = local.into_values().collect();

    for list in [
        &mut diff.added,
        &mut diff.updated,
        &mut diff.removed,
        &mut diff.unchanged,
    ] {
        list.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));
    }

    Ok(diff)
}

/// Yalnızca istemcide anlamı olan, yaygın bilinen modlar (side tahmini için sezgisel).
pub const KNOWN_CLIENT_ONLY: &[&str] = &[
    "sodium",
    "iris",
    "jei",
    "appleskin",
    "mousetweaks",
    "mouse-tweaks",
    "journeymap",
    "entityculling",
    "immediatelyfast",
    "particlerain",
    "sound-physics",
    "notenoughanimations",
    "chat_heads",
    "armorposer",
    "locatorbar",
];

/// Side değerini `client` | `server` | `both` olarak normalize eder (bilinmeyen → `both`).
pub fn normalize_side(side: &str) -> String {
    match side.trim().to_ascii_lowercase().as_str() {
        "client" => "client".to_string(),
        "server" => "server".to_string(),
        _ => "both".to_string(),
    }
}

/// `{base_url}/{file_name}` birleştirir (sondaki `/` tekrarlanmaz).
pub fn join_url(base_url: &str, file_name: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return file_name.to_string();
    }
    format!("{base}/{file_name}")
}

/// Dosya için side belirler: `side_overrides` > bilinen client-only listesi > `default_side`.
pub fn resolve_side(
    file_name: &str,
    default_side: &str,
    side_overrides: Option<&HashMap<String, String>>,
) -> String {
    let key = file_name.to_lowercase();

    if let Some(map) = side_overrides {
        if let Some((_, value)) = map
            .iter()
            .find(|(name, _)| name.to_lowercase() == key)
        {
            return normalize_side(value);
        }
    }

    let base = normalize_side(default_side);
    if base == "both" {
        for known in KNOWN_CLIENT_ONLY {
            if key.contains(known) {
                return "client".to_string();
            }
        }
    }
    base
}

/// Seçili `mods/` klasöründeki `.jar` dosyalarından manifest üretir:
/// dosya adı, boyut, SHA-256 ve `{base_url}/{fileName}` URL'si; listeler ada göre sıralıdır.
pub fn generate_manifest(
    mods_dir: &Path,
    name: &str,
    version: &str,
    minecraft_version: &str,
    loader: &str,
    base_url: &str,
    default_side: &str,
    side_overrides: Option<&HashMap<String, String>>,
) -> Result<Manifest, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Paket adı boş olamaz.".to_string());
    }
    let loader = loader.trim();
    if loader.is_empty() {
        return Err("Loader boş olamaz.".to_string());
    }

    let mut entries = scan_local_mods(mods_dir)?;
    entries.sort_by(|a, b| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()));

    let mods = entries
        .into_iter()
        .map(|entry| ManifestMod {
            url: join_url(base_url, &entry.file_name),
            side: Some(resolve_side(&entry.file_name, default_side, side_overrides)),
            file_name: entry.file_name,
            sha256: entry.sha256,
            size: entry.size,
        })
        .collect();

    Ok(Manifest {
        name: name.to_string(),
        version: version.trim().to_string(),
        minecraft_version: minecraft_version.trim().to_string(),
        loader: loader.to_string(),
        mods,
    })
}

/// Manifest'i okunaklı (pretty) JSON metnine çevirir.
pub fn manifest_to_json(manifest: &Manifest) -> Result<String, String> {
    let mut text = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("manifest JSON'a çevrilemedi: {e}"))?;
    text.push('\n');
    Ok(text)
}

/// Manifest'i diske yazar ve yazılan JSON metnini döndürür (üst klasör gerekirse oluşturulur).
pub fn write_manifest(path: &Path, manifest: &Manifest) -> Result<String, String> {
    let json = manifest_to_json(manifest)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("klasör oluşturulamadı ({}): {e}", parent.display()))?;
        }
    }
    fs::write(path, &json)
        .map_err(|e| format!("manifest yazılamadı ({}): {e}", path.display()))?;
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mod-syncer-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Test klasörüne dosya yazar ve beklenen DiffEntry'yi döndürür.
    fn write_file(dir: &Path, name: &str, content: &[u8]) -> DiffEntry {
        let path = dir.join(name);
        fs::write(&path, content).unwrap();
        DiffEntry {
            file_name: name.to_string(),
            sha256: sha256_file(&path).unwrap(),
            size: content.len() as u64,
        }
    }

    fn manifest_mod(file_name: &str, sha256: &str, size: u64) -> ManifestMod {
        ManifestMod {
            file_name: file_name.to_string(),
            sha256: sha256.to_string(),
            size,
            url: "https://example.com/mods/x.jar".to_string(),
            side: None,
        }
    }

    fn manifest(mods: Vec<ManifestMod>) -> Manifest {
        Manifest {
            name: "Test Paketi".to_string(),
            version: "1.0.0".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: "neoforge".to_string(),
            mods,
        }
    }

    fn names(entries: &[DiffEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.file_name.as_str()).collect()
    }

    /// added, updated ve removed boşsa yerel klasör manifest ile uyumludur.
    fn is_clean(diff: &Diff) -> bool {
        diff.added.is_empty() && diff.updated.is_empty() && diff.removed.is_empty()
    }

    #[test]
    fn dort_liste_dogru_siniflandirilir() {
        let dir = temp_dir("siniflandir");
        let ayni = write_file(&dir, "mod-a.jar", b"ayni icerik");
        write_file(&dir, "mod-b.jar", b"eski icerik");
        write_file(&dir, "yerelde-fazla.jar", b"manifestte yok");
        fs::write(dir.join("notlar.txt"), b"jar degil").unwrap();

        let manifest = manifest(vec![
            manifest_mod("mod-a.jar", &ayni.sha256, ayni.size),
            manifest_mod("mod-b.jar", &"0".repeat(64), 11),
            manifest_mod("mod-c.jar", &"f".repeat(64), 42),
        ]);

        let diff = compare_mods(&dir, &manifest).unwrap();

        assert_eq!(names(&diff.added), vec!["mod-c.jar"]);
        assert_eq!(names(&diff.updated), vec!["mod-b.jar"]);
        assert_eq!(names(&diff.removed), vec!["yerelde-fazla.jar"]);
        assert_eq!(names(&diff.unchanged), vec!["mod-a.jar"]);
        assert!(!is_clean(&diff));

        // Sadece .jar dosyaları dikkate alınır
        assert!(!names(&diff.removed).contains(&"notlar.txt"));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn her_sey_esitse_temiz_raporlanir() {
        let dir = temp_dir("temiz");
        let a = write_file(&dir, "mod-a.jar", b"bir");
        let b = write_file(&dir, "mod-b.jar", b"iki");

        let manifest = manifest(vec![
            manifest_mod("mod-a.jar", &a.sha256, a.size),
            manifest_mod("mod-b.jar", &b.sha256, b.size),
        ]);

        let diff = compare_mods(&dir, &manifest).unwrap();

        assert!(is_clean(&diff));
        assert_eq!(names(&diff.unchanged), vec!["mod-a.jar", "mod-b.jar"]);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bos_klasorde_hepsi_eklenecek_olarak_doner() {
        let dir = temp_dir("bos");
        let manifest = manifest(vec![
            manifest_mod("mod-b.jar", &"a".repeat(64), 2),
            manifest_mod("mod-a.jar", &"b".repeat(64), 1),
        ]);

        let diff = compare_mods(&dir, &manifest).unwrap();

        assert_eq!(names(&diff.added), vec!["mod-a.jar", "mod-b.jar"]);
        assert!(diff.updated.is_empty() && diff.removed.is_empty() && diff.unchanged.is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dosya_adi_buyuk_kucuk_harf_duyarsiz_eslesir() {
        let dir = temp_dir("harf");
        let yerel = write_file(&dir, "Sodium-1.0.jar", b"icerik");

        let manifest = manifest(vec![manifest_mod("sodium-1.0.jar", &yerel.sha256, yerel.size)]);
        let diff = compare_mods(&dir, &manifest).unwrap();

        assert_eq!(names(&diff.unchanged), vec!["sodium-1.0.jar"]);
        assert!(is_clean(&diff));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn olmayan_klasor_hata_dondurur() {
        let dir = temp_dir("yok").join("alt-klasor-yok");
        let result = compare_mods(&dir, &manifest(vec![]));
        assert!(result.is_err());
    }

    #[test]
    fn ornek_manifest_gecerli_ve_beklenen_alanlari_tasir() {
        let sample = parse_manifest(SAMPLE_MANIFEST).unwrap();

        assert!(!sample.name.is_empty());
        assert!(!sample.version.is_empty());
        assert_eq!(sample.minecraft_version, "1.21.1");
        assert_eq!(sample.loader, "neoforge");
        assert_eq!(sample.mods.len(), 5);
        for m in &sample.mods {
            assert_eq!(m.sha256.len(), 64, "{} sha256 64 karakter olmalı", m.file_name);
            assert!(!m.url.is_empty());
        }
        // side alanı opsiyonel
        assert!(sample.mods.iter().any(|m| m.side.is_some()));
        assert!(sample.mods.iter().any(|m| m.side.is_none()));
    }

    #[test]
    fn gecersiz_json_hata_dondurur() {
        assert!(parse_manifest("{ bozuk json }").is_err());
    }

    #[test]
    fn bomlu_json_da_okunur() {
        let with_bom = format!("\u{feff}{SAMPLE_MANIFEST}");
        let sample = parse_manifest(&with_bom).unwrap();
        assert_eq!(sample.mods.len(), 5);
    }

    #[test]
    fn side_filtresi_sunucuya_ozel_modlari_atar() {
        let make = |name: &str, side: Option<&str>| ManifestMod {
            file_name: name.to_string(),
            sha256: "a".repeat(64),
            size: 1,
            url: "https://example.com/x.jar".to_string(),
            side: side.map(|s| s.to_string()),
        };
        let manifest = Manifest {
            name: "Test".to_string(),
            version: "1.0.0".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: "neoforge".to_string(),
            mods: vec![
                make("client-mod.jar", Some("client")),
                make("server-mod.jar", Some("server")),
                make("both-mod.jar", Some("both")),
                make("side-yok.jar", None),
                make("server-buyuk.JAR", Some(" SERVER ")),
            ],
        };

        // Varsayılan: client/both (sunucuya özel modlar atlanır)
        let (filtered, skipped) = filter_manifest_for_side(&manifest, false);
        let names: Vec<&str> = filtered.mods.iter().map(|m| m.file_name.as_str()).collect();
        assert_eq!(names, vec!["client-mod.jar", "both-mod.jar", "side-yok.jar"]);
        assert_eq!(skipped, vec!["server-mod.jar", "server-buyuk.JAR"]);

        // Tümü dahil edilirse hiçbir şey atlanmaz
        let (all, skipped_none) = filter_manifest_for_side(&manifest, true);
        assert_eq!(all.mods.len(), 5);
        assert!(skipped_none.is_empty());
    }

    #[test]
    fn bos_klasorden_bos_manifest_uretilir() {
        let dir = temp_dir("gen-bos");
        let manifest = generate_manifest(
            &dir,
            "Bos Paket",
            "1.0.0",
            "1.21.1",
            "neoforge",
            "https://example.com/mods",
            "both",
            None,
        )
        .unwrap();

        assert_eq!(manifest.name, "Bos Paket");
        assert_eq!(manifest.version, "1.0.0");
        assert_eq!(manifest.minecraft_version, "1.21.1");
        assert_eq!(manifest.loader, "neoforge");
        assert!(manifest.mods.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn klasorden_manifest_uretir_siralar_hash_ve_url_dogru() {
        let dir = temp_dir("gen-dolu");
        let a = write_file(&dir, "zeta-mod.jar", b"zeta icerik");
        let b = write_file(&dir, "Alpha-Mod.jar", b"alpha icerigi");
        fs::write(dir.join("notlar.txt"), b"jar degil").unwrap();
        fs::create_dir_all(dir.join("alt-klasor.jar")).unwrap(); // klasör: atlanmalı

        let manifest = generate_manifest(
            &dir,
            "  Deneme Paketi  ",
            " 2.3.0 ",
            "1.21.1",
            " fabric ",
            "https://ornek.com/mods/", // sondaki / tekrarlanmamalı
            "both",
            None,
        )
        .unwrap();

        assert_eq!(manifest.name, "Deneme Paketi");
        assert_eq!(manifest.version, "2.3.0");
        assert_eq!(manifest.loader, "fabric");
        // Ada göre (küçük harf duyarsız) sıralı, sadece .jar dosyaları
        let names: Vec<&str> = manifest.mods.iter().map(|m| m.file_name.as_str()).collect();
        assert_eq!(names, vec!["Alpha-Mod.jar", "zeta-mod.jar"]);

        let zeta = manifest.mods.iter().find(|m| m.file_name == "zeta-mod.jar").unwrap();
        assert_eq!(zeta.sha256, a.sha256);
        assert_eq!(zeta.size, a.size);
        assert_eq!(zeta.url, "https://ornek.com/mods/zeta-mod.jar");
        assert_eq!(zeta.side.as_deref(), Some("both"));

        let alpha = manifest.mods.iter().find(|m| m.file_name == "Alpha-Mod.jar").unwrap();
        assert_eq!(alpha.sha256, b.sha256);
        assert_eq!(alpha.url, "https://ornek.com/mods/Alpha-Mod.jar");

        // JSON gidiş-dönüşü: üretilen JSON tekrar parse edilebilmeli
        let json = manifest_to_json(&manifest).unwrap();
        let parsed = parse_manifest(&json).unwrap();
        assert_eq!(parsed.mods.len(), 2);
        assert_eq!(parsed.name, "Deneme Paketi");
        assert!(json.contains("\"minecraftVersion\": \"1.21.1\""));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn url_birlestirme_ve_base_url_bos() {
        assert_eq!(join_url("https://a.com/mods", "x.jar"), "https://a.com/mods/x.jar");
        assert_eq!(join_url("https://a.com/mods/", "x.jar"), "https://a.com/mods/x.jar");
        assert_eq!(join_url("https://a.com/mods///", "x.jar"), "https://a.com/mods/x.jar");
        assert_eq!(join_url("  https://a.com/mods  ", "x.jar"), "https://a.com/mods/x.jar");
        assert_eq!(join_url("", "x.jar"), "x.jar");
    }

    #[test]
    fn side_varsayilani_override_ve_bilinen_modlar() {
        assert_eq!(normalize_side("CLIENT"), "client");
        assert_eq!(normalize_side(" server "), "server");
        assert_eq!(normalize_side("bilinmeyen"), "both");
        assert_eq!(normalize_side(""), "both");

        // Varsayılan both: bilinen client-only mod otomatik client olur
        assert_eq!(resolve_side("sodium-neoforge-0.8.12.jar", "both", None), "client");
        assert_eq!(resolve_side("create-1.21.1-6.0.10.jar", "both", None), "both");
        // Varsayılan server seçildiyse bilinen liste devreye girmez
        assert_eq!(resolve_side("sodium-neoforge-0.8.12.jar", "server", None), "server");

        // Override her şeyi ezer (dosya adı büyük/küçük harf duyarsız)
        let mut overrides = HashMap::new();
        overrides.insert("SODIUM-NEOFORGE-0.8.12.JAR".to_string(), "server".to_string());
        overrides.insert("create-1.21.1-6.0.10.jar".to_string(), "client".to_string());
        assert_eq!(
            resolve_side("sodium-neoforge-0.8.12.jar", "both", Some(&overrides)),
            "server"
        );
        assert_eq!(
            resolve_side("create-1.21.1-6.0.10.jar", "both", Some(&overrides)),
            "client"
        );
    }

    #[test]
    fn manifest_yazilir_ve_tekrar_okunur() {
        let dir = temp_dir("gen-yaz");
        write_file(&dir, "mod-a.jar", b"a");
        let manifest = generate_manifest(
            &dir,
            "Yazma Testi",
            "1.0.0",
            "1.21.1",
            "neoforge",
            "https://ornek.com/m",
            "both",
            None,
        )
        .unwrap();

        let target = dir.join("cikti").join("manifest.json");
        let json = write_manifest(&target, &manifest).unwrap();
        assert!(target.exists());
        assert_eq!(fs::read_to_string(&target).unwrap(), json);
        let read = read_manifest(&target).unwrap();
        assert_eq!(read.mods.len(), 1);
        assert_eq!(read.mods[0].file_name, "mod-a.jar");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gecersiz_girdiler_reddedilir() {
        let dir = temp_dir("gen-hata");
        let base = |name: &str, loader: &str| {
            generate_manifest(&dir, name, "1.0.0", "1.21.1", loader, "https://a.com", "both", None)
        };
        assert!(base("  ", "neoforge").unwrap_err().contains("Paket adı"));
        assert!(base("Paket", "  ").unwrap_err().contains("Loader"));

        let missing = dir.join("olmayan");
        assert!(generate_manifest(
            &missing,
            "Paket",
            "1.0.0",
            "1.21.1",
            "neoforge",
            "https://a.com",
            "both",
            None
        )
        .is_err());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mod_side_varsayilani_both() {
        let mut item = ManifestMod {
            file_name: "x.jar".to_string(),
            sha256: "a".repeat(64),
            size: 1,
            url: String::new(),
            side: None,
        };
        assert_eq!(mod_side(&item), "both");
        item.side = Some("Client".to_string());
        assert_eq!(mod_side(&item), "client");
        item.side = Some("bilinmeyen".to_string());
        assert_eq!(mod_side(&item), "both");
    }

    #[test]
    fn manifest_url_dogrulamasi() {
        assert_eq!(
            validate_manifest_url("  https://ornek.com/manifest.json  ").unwrap(),
            "https://ornek.com/manifest.json"
        );
        assert!(validate_manifest_url("http://127.0.0.1:8080/m.json").is_ok());
        assert!(validate_manifest_url("").is_err());
        assert!(validate_manifest_url("file:///C:/manifest.json").is_err());
        assert!(validate_manifest_url("ftp://ornek.com/m.json").is_err());
    }

    /// Tek istek cevaplayan küçük HTTP sunucusu (testler için).
    fn start_http_server(status_line: &'static str, body: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let header = format!(
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            stream.flush().unwrap();
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn url_den_manifest_indirilir_bom_atilir() {
        let body = format!("\u{feff}{SAMPLE_MANIFEST}").into_bytes();
        let (base, server) = start_http_server("200 OK", body);

        let result = tauri::async_runtime::block_on(fetch_manifest_from_url(&format!(
            "{base}/manifest.json"
        )));
        server.join().unwrap();

        let (manifest, raw) = result.unwrap();
        assert_eq!(manifest.mods.len(), 5);
        assert_eq!(manifest.name, "Örnek Mod Paketi");
        assert!(raw.contains("\"mods\""));
    }

    #[test]
    fn url_den_http_hatasi_doner() {
        let (base, server) = start_http_server("404 Not Found", b"yok".to_vec());

        let result = tauri::async_runtime::block_on(fetch_manifest_from_url(&format!(
            "{base}/manifest.json"
        )));
        server.join().unwrap();

        let error = result.unwrap_err();
        assert!(error.contains("404"), "beklenmeyen hata: {error}");
    }

    #[test]
    fn url_den_gecersiz_json_hata_doner() {
        let (base, server) = start_http_server("200 OK", b"{ bozuk".to_vec());

        let result = tauri::async_runtime::block_on(fetch_manifest_from_url(&format!(
            "{base}/manifest.json"
        )));
        server.join().unwrap();

        assert!(result.unwrap_err().contains("manifest.json okunamadı"));
    }
}
