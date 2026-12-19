# Mod Syncer

Minecraft `mods/` klasörünü `manifest.json` ile eşitleyen, koyu temalı masaüstü uygulaması.

Launcher girişi/kimlik doğrulama yoktur; sadece kullanıcının seçtiği `mods/` klasörü ile çalışır.

## Teknoloji

- Tauri v2 (Rust)
- React 19 + TypeScript
- Vite 8
- Tailwind CSS v4

## Geliştirme

```bash
npm install
npm run tauri dev     # masaüstü uygulamasını başlatır
npm run dev           # sadece arayüz (http://localhost:1420)
npm run build         # arayüzü dist/ klasörüne derler
npm run tauri build   # NSIS (.exe) + MSI kurulum paketi üretir
```

Paketler `src-tauri/target/release/bundle/` altında oluşur:

- `nsis/Mod Syncer_0.1.0_x64-setup.exe` (kullanıcı bazlı kurulum, Türkçe/İngilizce)
- `msi/Mod Syncer_0.1.0_x64_en-US.msi`

## Tema

| Öğe    | Renk      |
| ------ | --------- |
| Zemin  | `#0B0F17` |
| Kart   | `#121826` |
| Sınır  | `#1F2937` |

Renkler `src/index.css` içindeki `@theme` bloğunda `--color-base`, `--color-card`, `--color-line` olarak tanımlıdır.

## Ayarlar

`%APPDATA%\com.modsyncer.app\settings.json` dosyasında saklanır:

```json
{
  "modsPath": "C:\\Users\\...\\AppData\\Roaming\\.minecraft\\mods",
  "manifestUrl": "https://ornek.com/manifest.json"
}
```

- `manifestUrl`: arayüzdeki URL girişinden **URL'den Kontrol Et** başarılı olunca kaydedilir.
- URL'den çekilen ham manifest `manifest-cache.json` dosyasına yazılır; karşılaştırma ve
  eşitleme bu önbelleği kullanır, her eşitleme sonunda URL tazelenir.

İlk açılışta şu konumlar sırayla kontrol edilir ve bulunan ilk klasör önerilir:

1. `%APPDATA%\.minecraft\mods`
2. `%APPDATA%\.minecraft`
3. `%USERPROFILE%\.minecraft\mods`

## Manifest şeması

```json
{
  "name": "Örnek Mod Paketi",
  "version": "1.0.0",
  "minecraftVersion": "1.21.1",
  "loader": "neoforge",
  "mods": [
    {
      "fileName": "ornek-mod-1.0.0.jar",
      "sha256": "64 haneli küçük harf hex",
      "size": 123456,
      "url": "https://example.com/mods/ornek-mod-1.0.0.jar",
      "side": "client"
    }
  ]
}
```

- `side` opsiyoneldir (`client`, `server`, `both`).
- Proje kökündeki `manifest.sample.json` deneme amaçlı örnek manifesttir; uygulamaya gömülür
  ve arayüzdeki **Örnek manifest ile dene** butonu onu kullanır.

## Karşılaştırma (diff)

`src-tauri/src/manifest.rs` içindeki `compare_mods(mods_dir, manifest)` fonksiyonu:

1. `mods/` klasöründeki sadece `.jar` dosyalarının SHA-256 değerini hesaplar.
2. Sonucu dört listeye ayırır:
   - `added`: manifest'te var, yerelde yok
   - `updated`: dosya adı aynı, SHA-256 farklı
   - `removed`: yerelde var, manifest'te yok
   - `unchanged`: SHA-256 birebir eşit

Dosya adı karşılaştırması büyük/küçük harf duyarsızdır (Windows). Bu adımda hiçbir dosya
indirilmez veya silinmez; sadece rapor üretilir.

Birim testleri: `cd src-tauri; cargo test`

## Eşitleme

`src-tauri/src/sync.rs` içindeki `sync_mods` akışı:

1. Klasörde kalmış eski `.part` dosyaları temizlenir.
2. `added` + `updated` modlar URL'lerinden `.part` uzantısıyla indirilir (streaming).
3. İndirme bitince SHA-256 hesaplanır; manifest ile uyuşmazsa `.part` silinir ve hata döner.
4. Doğrulanan dosya asıl `.jar` adına atomik olarak taşınır (`rename`).
5. **Tüm indirmeler başarılı olduktan sonra** ve kullanıcı onayladıysa (`deleteRemoved`) `removed` modlar silinir.
   Onay verilmezse bu dosyalara dokunulmaz.
6. İptal (`cancel_sync`) indirme döngüsünü durdurur; yarım kalan `.part` silinir.

İlerleme `sync-progress` event'i ile yayınlanır:

```json
{
  "stage": "download | verify | delete | done",
  "fileName": "ornek-mod.jar",
  "index": 1,
  "totalFiles": 3,
  "downloadedBytes": 524288,
  "totalBytes": 2097152,
  "percent": 25
}
```

Dosya adları yalnızca `.jar` uzantılı tek dosya adı olabilir (path traversal engeli).

## Uzak manifest

`fetch_manifest_from_url(url)` komutu:

- URL yalnızca `http://` veya `https://` olabilir.
- 10 sn bağlanma + 30 sn toplam zaman aşımı.
- HTTP 2xx dışı durumlarda hata döner.
- 2 MB üstü yanıtlar reddedilir.
- JSON UTF-8 olarak çözülür, baştaki BOM atılır.

## Hata / iptal sonrası

Eşitleme tek dosya hatasında durmaz; diğer dosyalara devam eder. Özet dört listeyi içerir:

- `completed`: bu çalıştırmada indirilen dosyalar
- `failed`: indirilemeyenler ve hata mesajları
- `remaining`: iptal nedeniyle denenmeyenler
- Kaldırılacak modlar yalnızca **hiç hata yoksa ve iptal olmadıysa** silinir.

`failed` veya `remaining` boş değilse arayüz **Kalanları Tekrar Dene** butonu gösterir; bu buton
aynı eşitlemeyi yeniden çalıştırır (hash'i tutan dosyalar `unchanged` olduğu için tekrar inmez).

## Side filtresi

Manifest'teki `side` alanı (`client` | `server` | `both`, boşsa `both`) kullanılarak
**"Sadece client/both modları göster"** seçeneği (varsayılan açık) sunucuya özel modları
karşılaştırma ve eşitlemeden çıkarır; atlanan dosyalar arayüzde uyarı olarak listelenir.

## İşlem günlüğü

İşlem/hata kayıtları `%APPDATA%\com.modsyncer.app\sync.log` dosyasına yazılır:

- Biçim: `[YYYY-MM-DD HH:MM:SS UTC] SEVIYE mesaj` (`INFO` / `WARN` / `ERROR`)
- 512 KB sınırı: aşılınca dosya `sync.log.1`'e döndürülür (tek yedek + yeni dosya)
- Arayüzdeki **Kayıtlar** kartı son satırları gösterir; **Log Klasörünü Aç** klasörü açar

## AI Log / Yama Notu

`src-tauri/src/ai.rs` iki yetenek sunar; ikisi de API anahtarı olmadan **yerel kurallarla** çalışır:

- **Yama Notu**: mevcut diff'ten kopyalanabilir Türkçe özet (eklenecek/güncellenecek/kaldırılacak)
  + uyarılar (kütüphane gibi görünen modların silinmesi, aynı modun iki sürümü, atlanan sunucu modları)
- **Log / Crash Analizi**: yapıştırılan `latest.log`/crash metninden muhtemel hatalı mod
  (dosya adı kelime eşleşmesi) ve çözüm önerisi (OutOfMemory, eksik bağımlılık, duplicate, vb.)

İsteğe bağlı AI bağlantısı: **AI bağlantısı** bölümünden OpenAI/EVREN uyumlu bir uç nokta girilirse
(`/v1/chat/completions`), istekler oraya gider; istek başarısız olursa otomatik olarak yerel
kurallara düşülür ve uyarı notu gösterilir.

## Manifest oluşturucu

**Manifest Oluştur** bölümü, seçili `mods/` klasöründeki `.jar` dosyalarından manifest üretir:

- Paket adı, sürüm, Minecraft sürümü, loader, `baseUrl` ve varsayılan `side` alanları girilir.
- Her mod için `fileName`, `size`, `sha256` ve `{baseUrl}/{fileName}` URL'si yazılır; liste
  ada göre (küçük harf duyarsız) sıralanır, `.jar` dışındaki dosyalar ve alt klasörler atlanır.
- `side`: `sideOverrides` haritası (dosya adı → client/server/both) en yüksek önceliğe sahiptir;
  varsayılan `both` iken bilinen istemci modları (`sodium`, `jei`, `appleskin`, …) otomatik
  `client` işaretlenir.
- **Manifest Kaydet** (kaydetme dialog'u) veya **Kopyala** (JSON'u panoya) aksiyonları.

Komut: `generate_manifest(mods_dir, output_path?, name, version, minecraft_version, loader, base_url, default_side?, side_overrides?)`

## Durum

- [x] Adım 1: Temel iskelet + koyu tema
- [x] Adım 2: `mods/` klasörü seçimi + kalıcı kayıt
- [x] Adım 3: `manifest.json` şeması + SHA-256 diff motoru
- [x] Adım 4: Güvenli indirme/silme, ilerleme ve iptal
- [x] Adım 5: URL'den manifest, tekrar deneme akışı, release paketleme
- [x] Adım 6: AI log/yama notu yardımcısı, side filtresi, sync.log
- [x] Adım 7: mods klasöründen otomatik manifest oluşturucu
