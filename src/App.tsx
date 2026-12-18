import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

type Settings = {
  modsPath: string | null;
};

type DiffEntry = {
  fileName: string;
  sha256: string;
  size: number;
};

type Diff = {
  added: DiffEntry[];
  updated: DiffEntry[];
  removed: DiffEntry[];
  unchanged: DiffEntry[];
};

type CompareResult = {
  name: string;
  version: string;
  minecraftVersion: string;
  loader: string;
  diff: Diff;
};

// Tarayıcıda (npm run dev) Tauri API'si yoktur; bu durumda arayüz bilgi mesajı gösterir.
const isTauri = "__TAURI_INTERNALS__" in window;

export default function App() {
  const [modsPath, setModsPath] = useState<string | null>(null);
  const [autoDetected, setAutoDetected] = useState(false);
  const [loading, setLoading] = useState(true);
  const [message, setMessage] = useState<string | null>(null);
  const [compareResult, setCompareResult] = useState<CompareResult | null>(null);
  const [comparing, setComparing] = useState(false);
  const [compareError, setCompareError] = useState<string | null>(null);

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
      // Klasör değişince eski karşılaştırma sonucu geçersiz olur
      setCompareResult(null);
      setCompareError(null);
      await invoke("save_settings", { settings: { modsPath: selected } });
    } catch (error) {
      setMessage(`Klasör seçilemedi: ${error}`);
    }
  }

  async function compareWithManifest() {
    if (!modsPath) return;
    setCompareError(null);
    setComparing(true);
    try {
      const selected = await open({
        multiple: false,
        title: "manifest.json seç",
        filters: [{ name: "Manifest (JSON)", extensions: ["json"] }],
        defaultPath: modsPath,
      });
      if (typeof selected !== "string") return; // kullanıcı iptal etti
      const result = await invoke<CompareResult>("compare_mods", {
        modsDir: modsPath,
        manifestPath: selected,
      });
      setCompareResult(result);
    } catch (error) {
      setCompareResult(null);
      setCompareError(`Karşılaştırma yapılamadı: ${error}`);
    } finally {
      setComparing(false);
    }
  }

  async function compareWithSample() {
    if (!modsPath) return;
    setCompareError(null);
    setComparing(true);
    try {
      const result = await invoke<CompareResult>("compare_sample", { modsDir: modsPath });
      setCompareResult(result);
    } catch (error) {
      setCompareResult(null);
      setCompareError(`Karşılaştırma yapılamadı: ${error}`);
    } finally {
      setComparing(false);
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

      <main className="flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-xl flex-col gap-4 p-6">
        <section className="w-full rounded-xl border border-line bg-card p-6">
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

        <section className="w-full rounded-xl border border-line bg-card p-6">
          <div className="flex items-start justify-between gap-4">
            <div>
              <h2 className="text-base font-medium text-slate-100">
                Durum / Değişiklikler
              </h2>
              <p className="mt-1 text-sm text-slate-400">
                manifest.json ile mods klasörünü SHA-256 üzerinden karşılaştırır.
                Bu adımda hiçbir dosya indirilmez veya silinmez.
              </p>
            </div>
            <div className="flex shrink-0 flex-col gap-2">
              <button
                type="button"
                onClick={compareWithManifest}
                disabled={!isTauri || !modsPath || comparing}
                className="rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Manifest Seç & Kontrol Et
              </button>
              <button
                type="button"
                onClick={compareWithSample}
                disabled={!isTauri || !modsPath || comparing}
                className="rounded-lg border border-line px-4 py-1.5 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Örnek manifest ile dene
              </button>
            </div>
          </div>

          <div className="mt-5">
            {comparing ? (
              <div className="rounded-lg border border-line bg-base px-4 py-3 text-sm text-slate-400">
                Modlar karşılaştırılıyor, SHA-256 hesaplanıyor...
              </div>
            ) : compareError ? (
              <div className="rounded-lg border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-300">
                {compareError}
              </div>
            ) : compareResult ? (
              <CompareView result={compareResult} />
            ) : (
              <div className="rounded-lg border border-line bg-base px-4 py-3 text-sm text-slate-400">
                {modsPath
                  ? "Henüz kontrol edilmedi. Manifest seçip karşılaştırmayı başlatın."
                  : "Önce yukarıdan mods klasörünü seçin."}
              </div>
            )}
          </div>
        </section>
        </div>
      </main>
    </div>
  );
}

function CompareView({ result }: { result: CompareResult }) {
  const { diff } = result;
  const clean =
    diff.added.length === 0 && diff.updated.length === 0 && diff.removed.length === 0;

  return (
    <div>
      <p className="text-xs text-slate-400">
        {result.name} · v{result.version} · {result.minecraftVersion} · {result.loader}
      </p>

      {clean ? (
        <div className="mt-3 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-4 py-3 text-sm text-emerald-300">
          Tüm modlar güncel, oyuna girebilirsin.
        </div>
      ) : (
        <p className="mt-3 text-xs text-slate-400">
          {diff.added.length} eklenecek · {diff.updated.length} güncellenecek ·{" "}
          {diff.removed.length} kaldırılacak · {diff.unchanged.length} güncel
        </p>
      )}

      <div className="mt-3 space-y-4">
        <DiffList
          title="Eklenecek"
          symbol="+"
          symbolClass="text-emerald-400"
          entries={diff.added}
        />
        <DiffList
          title="Güncellenecek"
          symbol="~"
          symbolClass="text-sky-400"
          entries={diff.updated}
        />
        <DiffList
          title="Kaldırılacak"
          symbol="-"
          symbolClass="text-red-400"
          entries={diff.removed}
        />
        {diff.unchanged.length > 0 && (
          <details className="rounded-lg border border-line bg-base px-4 py-3">
            <summary className="cursor-pointer text-sm text-slate-300">
              Güncel ({diff.unchanged.length})
            </summary>
            <ul className="mt-2 space-y-1">
              {diff.unchanged.map((entry) => (
                <li key={entry.fileName} className="flex items-baseline gap-2 text-sm">
                  <span className="w-3 shrink-0 font-mono text-slate-500">✓</span>
                  <span className="font-mono break-all text-slate-400">{entry.fileName}</span>
                  <span className="ml-auto shrink-0 text-xs text-slate-500">
                    {formatSize(entry.size)}
                  </span>
                </li>
              ))}
            </ul>
          </details>
        )}
      </div>
    </div>
  );
}

function DiffList({
  title,
  symbol,
  symbolClass,
  entries,
}: {
  title: string;
  symbol: string;
  symbolClass: string;
  entries: DiffEntry[];
}) {
  if (entries.length === 0) return null;

  return (
    <div>
      <h3 className="text-sm font-medium text-slate-300">
        {title} <span className="text-slate-500">({entries.length})</span>
      </h3>
      <ul className="mt-2 max-h-64 space-y-1 overflow-y-auto rounded-lg border border-line bg-base px-4 py-3">
        {entries.map((entry) => (
          <li key={entry.fileName} className="flex items-baseline gap-2 text-sm">
            <span className={`w-3 shrink-0 font-mono ${symbolClass}`}>{symbol}</span>
            <span className="font-mono break-all text-slate-200">{entry.fileName}</span>
            <span className="ml-auto shrink-0 text-xs text-slate-500">
              {formatSize(entry.size)}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function formatSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

