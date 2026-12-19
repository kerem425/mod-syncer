//! Hafif AI katmanı:
//! - Kural tabanlı Türkçe yama notu (API anahtarı olmadan da çalışır)
//! - Kural tabanlı crash/latest.log özeti (muhtemel hatalı mod + çözüm)
//! - İsteğe bağlı OpenAI/EVREN uyumlu `/chat/completions` çağrısı (hata olursa kural fallback'i)

use std::collections::HashMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use crate::manifest::CompareResult;

/// OpenAI/EVREN uyumlu uç nokta yapılandırması.
#[derive(Debug, Clone)]
pub struct AiConfig {
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangelogResponse {
    pub text: String,
    /// "rules" | "ai"
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashSummaryResponse {
    pub summary: String,
    pub suspect_mod: Option<String>,
    pub advice: String,
    /// "rules" | "ai"
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// AI isteği için zaman aşımı (saniye).
const AI_TIMEOUT_SECS: u64 = 45;
/// AI'ya gönderilecek log metninin en fazla karakteri.
const MAX_CRASH_CHARS: usize = 6000;

/// "." öncesi dosya adı (uzantısız, küçük harf).
fn stem(file_name: &str) -> String {
    let lower = file_name.to_lowercase();
    match lower.rfind('.') {
        Some(idx) => lower[..idx].to_string(),
        None => lower,
    }
}

/// Dosya adını kelimelere ayırır (küçük harf, boş olmayanlar).
fn tokens(file_name: &str) -> Vec<String> {
    stem(file_name)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Modun "ana anahtarı": dosya adının ilk ayırıcıya kadarki kısmı (ör. `sodium`).
fn mod_key(file_name: &str) -> String {
    stem(file_name)
        .split(|c: char| c == '-' || c == '_' || c == '+')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Kütüphane modu gibi görünen dosya adları (bağımlılık uyarısı için sezgisel).
fn looks_like_library(file_name: &str) -> bool {
    tokens(file_name).iter().any(|t| {
        matches!(
            t.as_str(),
            "lib" | "library" | "core" | "config" | "framework" | "api" | "kotlinforforge"
        ) || t.ends_with("core")
            || t.ends_with("lib")
            || t.starts_with("lib")
    })
}

/// Kural tabanlı Türkçe yama notu (AI olmadan çalışır).
pub fn rules_changelog(result: &CompareResult) -> String {
    let diff = &result.diff;
    let added = &diff.added;
    let updated = &diff.updated;
    let removed = &diff.removed;

    let mut out = String::new();
    out.push_str(&format!("## Yama Notu — {} v{}\n", result.name, result.version));
    out.push_str(&format!(
        "Minecraft {} · {}\n\n",
        result.minecraft_version, result.loader
    ));

    if added.is_empty() && updated.is_empty() && removed.is_empty() {
        out.push_str("Tüm modlar güncel; yama uygulamaya gerek yok. İyi oyunlar!\n");
    } else {
        out.push_str(&format!(
            "Özet: {} eklenecek, {} güncellenecek, {} kaldırılacak, {} zaten güncel.\n",
            added.len(),
            updated.len(),
            removed.len(),
            diff.unchanged.len()
        ));
    }

    let mut section = |title: &str, entries: &[crate::manifest::DiffEntry]| {
        if entries.is_empty() {
            return;
        }
        out.push_str(&format!("\n### {} ({})\n", title, entries.len()));
        for entry in entries {
            out.push_str(&format!("- {}\n", entry.file_name));
        }
    };
    section("Eklenecek modlar", added);
    section("Güncellenecek modlar", updated);
    section("Kaldırılacak modlar", removed);

    // Uyarılar
    let mut warnings: Vec<String> = Vec::new();

    if !removed.is_empty() {
        warnings.push(format!(
            "{} mod kaldırılacak; bu dosyalar başka modların bağımlılığı olabilir.",
            removed.len()
        ));
    }

    let library_removed: Vec<&str> = removed
        .iter()
        .filter(|e| looks_like_library(&e.file_name))
        .map(|e| e.file_name.as_str())
        .collect();
    if !library_removed.is_empty() {
        warnings.push(format!(
            "Kütüphane gibi görünen modlar kaldırılıyor: {}. Bağımlı modlar bozulabilir.",
            library_removed.join(", ")
        ));
    }

    // Aynı modun birden fazla sürümü (çakışma sezgisi)
    let mut by_key: HashMap<String, Vec<String>> = HashMap::new();
    for entry in diff
        .unchanged
        .iter()
        .chain(updated.iter())
        .chain(removed.iter())
    {
        by_key
            .entry(mod_key(&entry.file_name))
            .or_default()
            .push(entry.file_name.clone());
    }
    for (key, files) in &by_key {
        if files.len() > 1 && !key.is_empty() {
            warnings.push(format!(
                "Çakışma olabilir: `{}` için birden fazla dosya var ({}).",
                key,
                files.join(", ")
            ));
        }
    }

    if !result.skipped_server_mods.is_empty() {
        warnings.push(format!(
            "{} sunucuya özel mod (side=server) filtre nedeniyle atlandı: {}",
            result.skipped_server_mods.len(),
            result.skipped_server_mods.join(", ")
        ));
    }

    if !warnings.is_empty() {
        out.push_str("\n### Uyarılar\n");
        for warning in warnings {
            out.push_str(&format!("- {}\n", warning));
        }
    }

    out
}

/// Metinde `word` kelimesi geçiyor mu (küçük harf, kelime sınırına yakın basit arama).
fn count_word(haystack_lower: &str, word: &str) -> usize {
    if word.len() < 4 {
        return 0;
    }
    haystack_lower.matches(word).count()
}

/// Crash metnine en çok benzeyen mod dosyasını tahmin eder (kelime eşleşmesi).
pub fn guess_suspect_mod(text_lower: &str, mod_names: &[String]) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for file_name in mod_names {
        let mut score = 0usize;
        for token in tokens(file_name) {
            // "mod", "jar", "neoforge", "forge", "fabric" gibi genel kelimeleri atla
            if matches!(
                token.as_str(),
                "mod" | "jar" | "neoforge" | "forge" | "fabric" | "mc" | "client" | "server"
            ) {
                continue;
            }
            score += count_word(text_lower, &token);
        }
        if score > 0 {
            if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, file_name.clone()));
            }
        }
    }
    best.map(|(_, name)| name)
}

/// Metne bakarak çözüm önerisi üretir (kural tabanlı).
pub fn guess_advice(text_lower: &str) -> String {
    let has = |needle: &str| text_lower.contains(needle);

    if has("duplicate mod") || has("duplicate") {
        "Aynı modun iki sürümü yüklü olabilir: mods klasöründeki tekrar eden jar'ları silin."
            .to_string()
    } else if has("outofmemoryerror") || has("java heap space") {
        "Java belleği yetersiz görünüyor: launcher ayarlarından ayrılan RAM'i artırın."
            .to_string()
    } else if has("requires") || has("missing") || has("dependency") {
        "Bir mod eksik bağımlılık istiyor: logdaki 'requires/missing' satırında adı geçen modu indirip mods klasörüne ekleyin."
            .to_string()
    } else if has("noclassdeffounderror") || has("classnotfoundexception") {
        "Bir sınıf bulunamadı: ilgili mod Minecraft/loader sürümüyle uyumsuz olabilir; doğru sürümle değiştirin."
            .to_string()
    } else if has("modloadingexception") || has("incompatible") || has("mod loading") {
        "Mod yükleme hatası: modlar arasında sürüm uyumsuzluğu olabilir; en son eklenen/güncellenen modu kaldırıp deneyin."
            .to_string()
    } else if has("opengl") || has("glfw") || has("graphics") {
        "Ekran kartı/sürücü kaynaklı olabilir: sürücüyü güncelleyin veya oyunu doğrudan OpenGL ile başlatın."
            .to_string()
    } else {
        "Log'da belirgin bir kalıp bulunamadı; 'Caused by' ve 'Exception' satırlarını kontrol edin."
            .to_string()
    }
}

/// Metinden en önemli (hata içeren) satırları çıkarır.
fn important_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if lower.contains("exception")
            || lower.contains("caused by")
            || lower.contains("error")
            || lower.contains("fatal")
        {
            let short: String = trimmed.chars().take(200).collect();
            lines.push(short);
            if lines.len() >= 3 {
                break;
            }
        }
    }
    if lines.is_empty() {
        text.lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .take(2)
            .map(|l| l.chars().take(200).collect())
            .for_each(|l| lines.push(l));
    }
    lines
}

/// Kural tabanlı crash/latest.log özeti (AI olmadan çalışır).
pub fn rules_crash_summary(text: &str, mod_names: &[String]) -> CrashSummaryResponse {
    let text_lower = text.to_lowercase();
    let suspect_mod = guess_suspect_mod(&text_lower, mod_names);
    let advice = guess_advice(&text_lower);
    let lines = important_lines(text);

    let mut summary = String::new();
    if let Some(name) = &suspect_mod {
        summary.push_str(&format!("Muhtemel hatalı mod: {name}\n"));
    }
    if lines.is_empty() {
        summary.push_str("Log metni boş görünüyor.");
    } else {
        summary.push_str("Öne çıkan satırlar:\n");
        for line in lines {
            summary.push_str(&format!("- {line}\n"));
        }
    }

    CrashSummaryResponse {
        summary: summary.trim_end().to_string(),
        suspect_mod,
        advice,
        source: "rules".to_string(),
        note: None,
    }
}

/// OpenAI/EVREN uyumlu sohbet uç noktası adresini tamamlar.
pub fn chat_completions_url(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Serbest AI yanıtının içinden ilk JSON nesnesini çıkarır (kod bloğu içinde olabilir).
fn extract_json_object(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&text[start..=end]).ok()
}

/// OpenAI/EVREN uyumlu `/chat/completions` uç noktasına istek atar.
pub async fn ask_ai(cfg: &AiConfig, system: &str, user: &str) -> Result<String, String> {
    if cfg.endpoint.trim().is_empty() {
        return Err("AI uç noktası boş.".to_string());
    }

    let url = chat_completions_url(&cfg.endpoint);
    let client = reqwest::Client::builder()
        .user_agent(concat!("ModSyncer/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(AI_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("HTTP istemcisi oluşturulamadı: {e}"))?;

    let body = json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "temperature": 0.2
    });

    let mut request = client.post(&url).json(&body);
    if let Some(key) = cfg.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        request = request.header("Authorization", format!("Bearer {key}"));
    }

    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            format!("AI isteği zaman aşımına uğradı ({AI_TIMEOUT_SECS} sn)")
        } else {
            format!("AI isteği başarısız: {e}")
        }
    })?;

    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("AI yanıtı okunamadı: {e}"))?;
    if !status.is_success() {
        let snippet: String = text.chars().take(200).collect();
        return Err(format!("AI isteği başarısız: HTTP {} — {snippet}", status.as_u16()));
    }

    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("AI yanıtı JSON değil: {e}"))?;
    let content = value["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| "AI yanıtında içerik bulunamadı.".to_string())?
        .trim();
    if content.is_empty() {
        return Err("AI boş yanıt döndürdü.".to_string());
    }
    Ok(content.to_string())
}

/// Yama notu üretir: AI yapılandırılmışsa ona sorar, aksi halde/hata halinde kurallar çalışır.
pub async fn changelog(cfg: Option<AiConfig>, result: &CompareResult) -> ChangelogResponse {
    let fallback = rules_changelog(result);

    if let Some(cfg) = cfg {
        let system =
            "Sen bir Minecraft mod paketi yöneticisinin yardımcısısın. Yanıtlarını her zaman Türkçe ver.";
        let user = format!(
            "Aşağıdaki mod paketi eşitleme raporundan oyunculara yönelik kısa, madde işaretli Türkçe bir yama notu yaz. Teknik dosya adlarını koru, uyarıları belirt.\n\n{fallback}"
        );
        match ask_ai(&cfg, system, &user).await {
            Ok(text) => {
                return ChangelogResponse {
                    text,
                    source: "ai".to_string(),
                    note: None,
                }
            }
            Err(error) => {
                return ChangelogResponse {
                    text: fallback,
                    source: "rules".to_string(),
                    note: Some(format!("AI'ya ulaşılamadı, yerel kurallar kullanıldı: {error}")),
                }
            }
        }
    }

    ChangelogResponse {
        text: fallback,
        source: "rules".to_string(),
        note: None,
    }
}

/// Crash/latest.log metnini özetler: AI yapılandırılmışsa JSON döndürmesini ister,
/// aksi halde/hata halinde kural tabanlı sonuç döner.
pub async fn crash_summary(
    cfg: Option<AiConfig>,
    text: &str,
    mod_names: &[String],
) -> CrashSummaryResponse {
    let rules = rules_crash_summary(text, mod_names);

    if let Some(cfg) = cfg {
        let clipped: String = text.chars().take(MAX_CRASH_CHARS).collect();
        let system =
            "Sen Minecraft mod sorunlarında deneyimli bir yardımcısın. Her zaman Türkçe yanıt ver.";
        let user = format!(
            "Aşağıdaki Minecraft hata logunu incele. Yalnızca şu JSON'u döndür: {{\"summary\":\"kısa Türkçe özet\",\"suspectMod\":\"muhtemel hatalı mod dosyası ya da boş\",\"advice\":\"çözüm önerisi\"}}.\n\nLog:\n{clipped}"
        );

        match ask_ai(&cfg, system, &user).await {
            Ok(answer) => {
                if let Some(value) = extract_json_object(&answer) {
                    let summary = value["summary"].as_str().unwrap_or("").trim().to_string();
                    let suspect = value["suspectMod"]
                        .as_str()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let advice = value["advice"].as_str().unwrap_or("").trim().to_string();
                    if !summary.is_empty() {
                        return CrashSummaryResponse {
                            summary,
                            suspect_mod: suspect.or(rules.suspect_mod),
                            advice: if advice.is_empty() { rules.advice } else { advice },
                            source: "ai".to_string(),
                            note: None,
                        };
                    }
                }
                // JSON dönmediyse serbest metni özet olarak kullan
                return CrashSummaryResponse {
                    summary: answer,
                    suspect_mod: rules.suspect_mod,
                    advice: rules.advice,
                    source: "ai".to_string(),
                    note: None,
                };
            }
            Err(error) => {
                return CrashSummaryResponse {
                    note: Some(format!("AI'ya ulaşılamadı, yerel kurallar kullanıldı: {error}")),
                    ..rules
                }
            }
        }
    }

    rules
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Diff, DiffEntry};

    fn entry(name: &str) -> DiffEntry {
        DiffEntry {
            file_name: name.to_string(),
            sha256: "a".repeat(64),
            size: 10,
        }
    }

    fn sample_result() -> CompareResult {
        CompareResult {
            name: "Örnek Paket".to_string(),
            version: "2.0.0".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: "neoforge".to_string(),
            diff: Diff {
                added: vec![entry("yeni-mod.jar")],
                updated: vec![entry("sodium-1.21.1-1.0.jar")],
                removed: vec![entry("cloth-config-15.0.140-neoforge.jar"), entry("fazla.jar")],
                unchanged: vec![entry("sodium-1.21.1-2.0.jar"), entry("jei-neoforge.jar")],
            },
            skipped_server_mods: vec!["server-only.jar".to_string()],
            mod_names: vec![
                "sodium-1.21.1-1.0.jar".to_string(),
                "jei-neoforge.jar".to_string(),
            ],
        }
    }

    #[test]
    fn yama_notu_bolumleri_ve_uyarilari_icerir() {
        let text = rules_changelog(&sample_result());

        assert!(text.contains("## Yama Notu — Örnek Paket v2.0.0"));
        assert!(text.contains("Minecraft 1.21.1 · neoforge"));
        assert!(text.contains("### Eklenecek modlar (1)"));
        assert!(text.contains("- yeni-mod.jar"));
        assert!(text.contains("### Güncellenecek modlar (1)"));
        assert!(text.contains("### Kaldırılacak modlar (2)"));
        // Kütüphane sezgisi: cloth-config siliniyor
        assert!(text.contains("Kütüphane gibi görünen modlar kaldırılıyor"));
        assert!(text.contains("cloth-config-15.0.140-neoforge.jar"));
        // Aynı modun iki sürümü (sodium): çakışma uyarısı
        assert!(text.contains("Çakışma olabilir"));
        // Atlanan sunucu modu uyarısı
        assert!(text.contains("sunucuya özel mod"));
        assert!(text.contains("server-only.jar"));
    }

    #[test]
    fn her_sey_guncelse_yama_notu_kisa_olur() {
        let result = CompareResult {
            name: "Temiz Paket".to_string(),
            version: "1.0.0".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: "neoforge".to_string(),
            diff: Diff {
                unchanged: vec![entry("a.jar")],
                ..Default::default()
            },
            skipped_server_mods: Vec::new(),
            mod_names: vec!["a.jar".to_string()],
        };

        let text = rules_changelog(&result);
        assert!(text.contains("Tüm modlar güncel"));
        assert!(!text.contains("### Uyarılar"));
    }

    #[test]
    fn crash_analizi_modu_ve_cozumu_bulur() {
        let crash = r#"
[21:00:00] [main/ERROR] [neoforge/]: Mod loading error has occurred
java.lang.RuntimeException: Mod sodium-1.21.1-2.0.jar requires jei version 19 or newer
    at net.neoforged.fml.ModLoader.load(ModLoader.java:10)
Caused by: net.neoforged.fml.ModLoadingException: Missing dependency
"#;
        let mods = vec![
            "sodium-1.21.1-2.0.jar".to_string(),
            "jei-neoforge.jar".to_string(),
        ];
        let result = rules_crash_summary(crash, &mods);

        assert_eq!(result.source, "rules");
        assert_eq!(result.suspect_mod.as_deref(), Some("sodium-1.21.1-2.0.jar"));
        assert!(result.advice.contains("eksik bağımlılık"), "öneri: {}", result.advice);
        assert!(result.summary.contains("Muhtemel hatalı mod"));
        assert!(result.summary.contains("requires jei"));
    }

    #[test]
    fn crash_analizi_bellek_hatasini_taninir() {
        let crash = "java.lang.OutOfMemoryError: Java heap space\nat net.minecraft.Client.run()";
        let result = rules_crash_summary(crash, &[]);
        assert!(result.advice.to_lowercase().contains("ram"), "öneri: {}", result.advice);
        assert!(result.suspect_mod.is_none());
    }

    #[test]
    fn bos_crash_metni_guvenli() {
        let result = rules_crash_summary("   ", &[]);
        assert!(result.summary.contains("boş"));
        assert!(result.suspect_mod.is_none());
    }

    #[test]
    fn kutuphane_ve_mod_anahtari_sezgileri() {
        assert!(looks_like_library("cloth-config-15.0.140-neoforge.jar"));
        assert!(looks_like_library("CreativeCore_NEOFORGE_v2.jar"));
        assert!(looks_like_library("library-mod.jar"));
        assert!(!looks_like_library("sodium-neoforge-0.8.12.jar"));
        assert!(!looks_like_library("create-1.21.1-6.0.10.jar"));

        assert_eq!(mod_key("sodium-1.21.1-2.0.jar"), "sodium");
        assert_eq!(mod_key("Create_Stuff_Additions.jar"), "create");
    }

    #[test]
    fn sohbet_uc_noktasi_tamamlanir() {
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://localhost:11434/v1/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:1234"),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
    }

    #[test]
    fn json_nesnesi_kod_blogundan_cikarilir() {
        let answer = "İşte sonuç:\n```json\n{\"summary\":\"özet\",\"advice\":\"çözüm\"}\n```";
        let value = extract_json_object(answer).unwrap();
        assert_eq!(value["summary"], "özet");
        assert!(extract_json_object("JSON yok").is_none());
    }
}

