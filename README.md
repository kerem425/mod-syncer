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

## Durum

- [x] Adım 1: Temel iskelet + koyu tema
- [x] Adım 2: `mods/` klasörü seçimi + kalıcı kayıt
- [ ] Adım 3: `manifest.json` karşılaştırma ve eşitleme
