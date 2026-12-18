import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

type Settings = {
  modsPath: string | null;
};

// Tarayıcıda (npm run dev) Tauri API'si yoktur; bu durumda arayüz bilgi mesajı gösterir.
const isTauri = "__TAURI_INTERNALS__" in window;

export default function App() {
  const [modsPath, setModsPath] = useState<string | null>(null);
  const [autoDetected, setAutoDetected] = useState(false);
  const [loading, setLoading] = useState(true);
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauri) {
      setLoading(false);
      return;
    }

    async function init() {
      try {
        const settings = await invoke<Settings>("load_settings");
        if (settings.modsPath) {
          setModsPath(settings.modsPath);
          return;
        }

        // İlk açılış: yaygın kurulum konumlarını otomatik kontrol et
        const detected = await invoke<string | null>("detect_mods_dir");
        if (detected) {
          setModsPath(detected);
          setAutoDetected(true);
          await invoke("save_settings", { settings: { modsPath: detected } });
        }
      } catch (error) {
        setMessage(`Ayarlar yüklenemedi: ${error}`);
      } finally {
        setLoading(false);
      }
    }

    init();
  }, []);

  async function chooseFolder() {
    setMessage(null);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "mods klasörünü seç",
        defaultPath: modsPath ?? undefined,
      });
      if (typeof selected !== "string") return; // kullanıcı iptal etti
      setModsPath(selected);
      setAutoDetected(false);
      await invoke("save_settings", { settings: { modsPath: selected } });
    } catch (error) {
      setMessage(`Klasör seçilemedi: ${error}`);
    }
  }

  return (
    <div className="flex min-h-full flex-col bg-base text-slate-200">
      <header className="flex items-center justify-between border-b border-line px-6 py-4">
        <div className="flex items-center gap-3">
          <span className="h-2.5 w-2.5 rounded-full bg-emerald-400" />
          <h1 className="text-lg font-semibold tracking-tight text-slate-100">
            Mod Syncer
          </h1>
        </div>
        <span className="rounded-md border border-line bg-card px-2 py-0.5 text-xs text-slate-400">
          v0.1.0
        </span>
      </header>

      <main className="flex flex-1 items-center justify-center p-6">
        <section className="w-full max-w-xl rounded-xl border border-line bg-card p-6">
          <div className="flex items-start justify-between gap-4">
            <div>
              <h2 className="text-base font-medium text-slate-100">Klasör Seç</h2>
              <p className="mt-1 text-sm text-slate-400">
                mods klasörünü seçin. Seçim otomatik olarak kaydedilir.
              </p>
            </div>
            <button
              type="button"
              onClick={chooseFolder}
              disabled={!isTauri}
              className="shrink-0 rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {modsPath ? "Değiştir" : "Klasör Seç"}
            </button>
          </div>

          <div className="mt-5">
            {loading ? (
              <div className="rounded-lg border border-line bg-base px-4 py-3 text-sm text-slate-400">
                Klasör kontrol ediliyor...
              </div>
            ) : modsPath ? (
              <div className="rounded-lg border border-line bg-base px-4 py-3">
                <p className="font-mono text-sm break-all text-slate-100">{modsPath}</p>
                {autoDetected && (
                  <p className="mt-1 text-xs text-slate-400">
                    Otomatik bulundu. İsterseniz Değiştir ile değiştirebilirsiniz.
                  </p>
                )}
              </div>
            ) : (
              <div className="rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm text-amber-200">
                Henüz bir klasör seçilmedi. Modları eşitlemek için bir mods
                klasörü seçin.
              </div>
            )}
          </div>

          {!isTauri && (
            <p className="mt-4 text-xs text-slate-400">
              Bu ekran yalnızca masaüstü uygulamasında (npm run tauri dev)
              çalışır.
            </p>
          )}

          {message && <p className="mt-4 text-sm text-red-400">{message}</p>}
        </section>
      </main>
    </div>
  );
}
