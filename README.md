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
npm run tauri build   # kurulum paketi üretir
```

## Tema

| Öğe    | Renk      |
| ------ | --------- |
| Zemin  | `#0B0F17` |
| Kart   | `#121826` |
| Sınır  | `#1F2937` |

Renkler `src/index.css` içindeki `@theme` bloğunda `--color-base`, `--color-card`, `--color-line` olarak tanımlıdır.

## Ayarlar

Seçilen `mods/` yolu `%APPDATA%\com.modsyncer.app\settings.json` dosyasında saklanır.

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

## Durum

- [x] Adım 1: Temel iskelet + koyu tema
- [x] Adım 2: `mods/` klasörü seçimi + kalıcı kayıt
- [x] Adım 3: `manifest.json` şeması + SHA-256 diff motoru
- [x] Adım 4: Güvenli indirme/silme, ilerleme ve iptal
