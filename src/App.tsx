import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

type Settings = {
  modsPath: string | null;
  manifestUrl: string | null;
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

type SyncStage = "download" | "verify" | "delete" | "done";

type SyncProgress = {
  stage: SyncStage;
  fileName: string;
  index: number;
  totalFiles: number;
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
};

type SyncFailure = {
  fileName: string;
  error: string;
};

type SyncSummary = {
  downloaded: number;
  deleted: number;
  cancelled: boolean;
  skippedRemoved: number;
  completed: string[];
  failed: SyncFailure[];
  remaining: string[];
};

type FetchedManifest = {
  name: string;
  version: string;
  minecraftVersion: string;
  loader: string;
  modCount: number;
  cachedPath: string;
};

// Karşılaştırma/eşitlemenin hangi manifest ile yapıldığını hatırlar
type ManifestSource =
  | { kind: "file"; path: string }
  | { kind: "sample" }
  | { kind: "url"; url: string; cachedPath: string };

// Tarayıcıda (npm run dev) Tauri API'si yoktur; bu durumda arayüz bilgi mesajı gösterir.
const isTauri = "__TAURI_INTERNALS__" in window;

export default function App() {
  const [modsPath, setModsPath] = useState<string | null>(null);
  const [autoDetected, setAutoDetected] = useState(false);
  const [loading, setLoading] = useState(true);
  const [message, setMessage] = useState<string | null>(null);
  const [manifestUrlInput, setManifestUrlInput] = useState("");
  const [compareResult, setCompareResult] = useState<CompareResult | null>(null);
  const [comparing, setComparing] = useState(false);
  const [compareError, setCompareError] = useState<string | null>(null);
  const [manifestSource, setManifestSource] = useState<ManifestSource | null>(null);
  const [deleteRemoved, setDeleteRemoved] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [progress, setProgress] = useState<SyncProgress | null>(null);
  const [syncSummary, setSyncSummary] = useState<SyncSummary | null>(null);
  const [syncError, setSyncError] = useState<string | null>(null);

  // Rust tarafından yayınlanan ilerleme event'lerini dinle
  useEffect(() => {
    if (!isTauri) return;
    const unlisten = listen<SyncProgress>("sync-progress", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlisten.then((off) => off());
    };
  }, []);

  useEffect(() => {
    if (!isTauri) {
      setLoading(false);
      return;
    }

    async function init() {
      try {
        const settings = await invoke<Settings>("load_settings");
        setManifestUrlInput(settings.manifestUrl ?? "");
        if (settings.modsPath) {
          setModsPath(settings.modsPath);
          return;
        }

        // İlk açılış: yaygın kurulum konumlarını otomatik kontrol et
        const detected = await invoke<string | null>("detect_mods_dir");
        if (detected) {
          setModsPath(detected);
          setAutoDetected(true);
          await invoke("save_settings", {
            settings: { modsPath: detected, manifestUrl: settings.manifestUrl ?? null },
          });
        }
      } catch (error) {
        setMessage(`Ayarlar yüklenemedi: ${error}`);
      } finally {
        setLoading(false);
      }
    }

    init();
  }, []);

  // Ayarları (modsPath + manifestUrl birlikte) kalıcı olarak kaydeder.
  async function persistSettings(next: { modsPath?: string | null; manifestUrl?: string | null }) {
    const path = next.modsPath !== undefined ? next.modsPath : modsPath;
    const url =
      next.manifestUrl !== undefined ? next.manifestUrl : manifestUrlInput.trim() || null;
    await invoke("save_settings", { settings: { modsPath: path, manifestUrl: url } });
  }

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
      // Klasör değişince eski karşılaştırma/eşitleme sonuçları geçersiz olur
      resetCompare();
      await persistSettings({ modsPath: selected });
    } catch (error) {
      setMessage(`Klasör seçilemedi: ${error}`);
    }
  }

  function resetCompare() {
    setCompareResult(null);
    setCompareError(null);
    setSyncSummary(null);
    setSyncError(null);
    setProgress(null);
  }

  // URL kaynaklı manifesti tazeler: indirir, doğrular, önbellek yolunu günceller.
  async function resolveSource(source: ManifestSource): Promise<ManifestSource> {
    if (source.kind !== "url") return source;
    const fetched = await invoke<FetchedManifest>("fetch_manifest_from_url", {
      url: source.url,
    });
    return { kind: "url", url: source.url, cachedPath: fetched.cachedPath };
  }

  async function runCompare(source: ManifestSource, dir: string) {
    if (source.kind === "file") {
      return invoke<CompareResult>("compare_mods", { modsDir: dir, manifestPath: source.path });
    }
    if (source.kind === "url") {
      return invoke<CompareResult>("compare_mods", {
        modsDir: dir,
        manifestPath: source.cachedPath,
      });
    }
    return invoke<CompareResult>("compare_sample", { modsDir: dir });
  }

  async function compareWithManifest() {
    if (!modsPath) return;
    setCompareError(null);
    setSyncSummary(null);
    setSyncError(null);
    setComparing(true);
    try {
      const selected = await open({
        multiple: false,
        title: "manifest.json seç",
        filters: [{ name: "Manifest (JSON)", extensions: ["json"] }],
        defaultPath: modsPath,
      });
      if (typeof selected !== "string") return; // kullanıcı iptal etti
      const source: ManifestSource = { kind: "file", path: selected };
      const result = await runCompare(source, modsPath);
      setManifestSource(source);
      setCompareResult(result);
    } catch (error) {
      setCompareResult(null);
      setCompareError(`Karşılaştırma yapılamadı: ${error}`);
    } finally {
      setComparing(false);
    }
  }

  async function compareWithUrl() {
    const url = manifestUrlInput.trim();
    if (!modsPath || !url) return;
    setCompareError(null);
    setSyncSummary(null);
    setSyncError(null);
    setComparing(true);
    try {
      const source = await resolveSource({ kind: "url", url, cachedPath: "" });
      const result = await runCompare(source, modsPath);
      setManifestSource(source);
      setCompareResult(result);
      // Başarılıysa URL'yi ayarlara kaydet
      await persistSettings({ manifestUrl: url });
    } catch (error) {
      setCompareResult(null);
      setCompareError(`URL'den kontrol edilemedi: ${error}`);
    } finally {
      setComparing(false);
    }
  }

  async function compareWithSample() {
    if (!modsPath) return;
    setCompareError(null);
    setSyncSummary(null);
    setSyncError(null);
    setComparing(true);
    try {
      const source: ManifestSource = { kind: "sample" };
      const result = await runCompare(source, modsPath);
      setManifestSource(source);
      setCompareResult(result);
    } catch (error) {
      setCompareResult(null);
      setCompareError(`Karşılaştırma yapılamadı: ${error}`);
    } finally {
      setComparing(false);
    }
  }

  async function startSync() {
    if (!modsPath || !manifestSource) return;
    const dir = modsPath;
    const source = manifestSource;

    setSyncing(true);
    setSyncError(null);
    setSyncSummary(null);
    setProgress(null);

    try {
      const summary = await invoke<SyncSummary>("sync_mods", {
        modsDir: dir,
        manifestPath:
          source.kind === "sample" ? null : source.kind === "file" ? source.path : source.cachedPath,
        deleteRemoved,
      });
      setSyncSummary(summary);
    } catch (error) {
      setSyncError(`Eşitleme başarısız: ${error}`);
    } finally {
      setSyncing(false);
      setProgress(null);
    }

    // İşlem bitince diff'i otomatik yenile (URL kaynaklıysa manifest tazelenir)
    try {
      const freshSource = await resolveSource(source);
      if (freshSource !== source) setManifestSource(freshSource);
      const result = await runCompare(freshSource, dir);
      setCompareResult(result);
    } catch (error) {
      setCompareError(`Karşılaştırma yapılamadı: ${error}`);
    }
  }

  async function cancelSync() {
    try {
      await invoke("cancel_sync");
    } catch (error) {
      setSyncError(`İptal edilemedi: ${error}`);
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
                Eşitle ile eksik/güncellenecek modlar indirilir.
              </p>
            </div>
            <div className="flex shrink-0 flex-col gap-2">
              <button
                type="button"
                onClick={compareWithManifest}
                disabled={!isTauri || !modsPath || comparing || syncing}
                className="rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Manifest Seç & Kontrol Et
              </button>
              <button
                type="button"
                onClick={compareWithSample}
                disabled={!isTauri || !modsPath || comparing || syncing}
                className="rounded-lg border border-line px-4 py-1.5 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Örnek manifest ile dene
              </button>
            </div>
          </div>

          <div className="mt-4 flex gap-2">
            <input
              type="url"
              value={manifestUrlInput}
              onChange={(event) => setManifestUrlInput(event.target.value)}
              placeholder="https://ornek.com/manifest.json"
              disabled={!isTauri || comparing || syncing}
              className="min-w-0 flex-1 rounded-lg border border-line bg-base px-3 py-2 font-mono text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
            />
            <button
              type="button"
              onClick={compareWithUrl}
              disabled={!isTauri || !modsPath || comparing || syncing || !manifestUrlInput.trim()}
              className="shrink-0 rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
            >
              URL'den Kontrol Et
            </button>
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

          {compareResult && !comparing && (
            <SyncPanel
              result={compareResult}
              syncing={syncing}
              progress={progress}
              summary={syncSummary}
              error={syncError}
              deleteRemoved={deleteRemoved}
              onToggleDelete={setDeleteRemoved}
              onSync={startSync}
              onCancel={cancelSync}
              disabled={!isTauri}
            />
          )}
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

function progressLabel(p: SyncProgress) {
  switch (p.stage) {
    case "done":
      return "Tamamlandı";
    case "verify":
      return `Doğrulanıyor: ${p.fileName}`;
    case "delete":
      return `Siliniyor: ${p.fileName} (${p.index}/${p.totalFiles})`;
    default:
      return `İndiriliyor: ${p.fileName} (${p.index}/${p.totalFiles})`;
  }
}

function SyncPanel({
  result,
  syncing,
  progress,
  summary,
  error,
  deleteRemoved,
  onToggleDelete,
  onSync,
  onCancel,
  disabled,
}: {
  result: CompareResult;
  syncing: boolean;
  progress: SyncProgress | null;
  summary: SyncSummary | null;
  error: string | null;
  deleteRemoved: boolean;
  onToggleDelete: (value: boolean) => void;
  onSync: () => void;
  onCancel: () => void;
  disabled: boolean;
}) {
  const { diff } = result;
  const downloadCount = diff.added.length + diff.updated.length;
  const hasRemoved = diff.removed.length > 0;
  const hasWork = downloadCount + diff.removed.length > 0;
  // Başarısız veya denenmeyen dosya varsa "Kalanları Tekrar Dene" gösterilir
  const hasRemainder =
    (summary?.failed.length ?? 0) + (summary?.remaining.length ?? 0) > 0;

  // Yapılacak iş yoksa, özet/hata da yoksa paneli gösterme
  if (!hasWork && !summary && !error) return null;

  return (
    <div className="mt-5 border-t border-line pt-5">
      {!syncing && hasWork && !hasRemainder && (
        <div className="flex items-center justify-between gap-4">
          <div>
            {hasRemoved ? (
              <label className="flex items-start gap-2 text-sm text-slate-300">
                <input
                  type="checkbox"
                  checked={deleteRemoved}
                  onChange={(event) => onToggleDelete(event.target.checked)}
                  className="mt-0.5 h-4 w-4 accent-red-500"
                />
                <span>
                  Kaldırılacak modları da sil ({diff.removed.length})
                  <span className="mt-0.5 block text-xs text-slate-400">
                    İşaretlemezseniz bu dosyalara dokunulmaz.
                  </span>
                </span>
              </label>
            ) : (
              <p className="text-sm text-slate-300">{downloadCount} mod indirilecek.</p>
            )}
          </div>
          <button
            type="button"
            onClick={onSync}
            disabled={disabled}
            className="shrink-0 rounded-lg bg-sky-500 px-5 py-2 text-sm font-semibold text-slate-950 transition-colors hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          >
            Eşitle
          </button>
        </div>
      )}

      {syncing && (
        <div>
          <div className="flex items-center justify-between gap-4">
            <p className="min-w-0 break-all text-sm text-slate-200">
              {progress ? progressLabel(progress) : "Hazırlanıyor..."}
            </p>
            <button
              type="button"
              onClick={onCancel}
              className="shrink-0 rounded-lg border border-red-500/50 px-4 py-1.5 text-sm text-red-300 transition-colors hover:border-red-400 hover:text-red-200"
            >
              İptal
            </button>
          </div>

          <div className="mt-3 h-1.5 w-full overflow-hidden rounded-full bg-line">
            <div
              className="h-full rounded-full bg-sky-500 transition-[width] duration-150"
              style={{ width: `${Math.min(100, Math.max(0, progress?.percent ?? 0))}%` }}
            />
          </div>

          {progress && (
            <p className="mt-2 text-xs text-slate-400">
              {formatSize(progress.downloadedBytes)} / {formatSize(progress.totalBytes)} · %
              {progress.percent}
              {progress.totalFiles > 0 && progress.stage !== "done"
                ? ` · ${progress.index}/${progress.totalFiles} dosya`
                : ""}
            </p>
          )}
        </div>
      )}

      {!syncing && error && (
        <div className="rounded-lg border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-300">
          {error}
        </div>
      )}

      {!syncing && !error && summary && (
        <div className="space-y-3">
          <div
            className={
              summary.cancelled || summary.failed.length > 0
                ? "rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm text-amber-200"
                : "rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-4 py-3 text-sm text-emerald-300"
            }
          >
            {summary.cancelled
              ? "İptal edildi. "
              : summary.failed.length > 0
                ? "Eşitleme tamamlandı ancak bazı dosyalar indirilemedi. "
                : "Eşitleme tamamlandı. "}
            {summary.downloaded} mod indirildi, {summary.deleted} mod silindi.
            {summary.skippedRemoved > 0 && (
              <span className="mt-1 block text-xs text-slate-300">
                {summary.skippedRemoved} kaldırılacak mod silinmedi (onay verilmedi).
              </span>
            )}
            {summary.failed.length > 0 && deleteRemoved && diff.removed.length > 0 && (
              <span className="mt-1 block text-xs text-slate-300">
                Hatalar nedeniyle kaldırılacak modlara dokunulmadı.
              </span>
            )}
          </div>

          {summary.completed.length > 0 && (
            <SummaryFileList
              title="Bu çalıştırmada tamamlananlar"
              symbol="✓"
              symbolClass="text-emerald-400"
              items={summary.completed.map((name) => ({ fileName: name }))}
            />
          )}

          {summary.failed.length > 0 && (
            <SummaryFileList
              title="İndirilemeyenler"
              symbol="✗"
              symbolClass="text-red-400"
              items={summary.failed}
            />
          )}

          {summary.remaining.length > 0 && (
            <SummaryFileList
              title="Denenmeyenler (iptal)"
              symbol="…"
              symbolClass="text-amber-400"
              items={summary.remaining.map((name) => ({ fileName: name }))}
            />
          )}

          {hasRemainder && (
            <div className="flex items-center justify-between gap-4">
              <p className="text-xs text-slate-400">
                Kalan dosyalar tekrar denenir; tamamlananlar atlanır.
              </p>
              <button
                type="button"
                onClick={onSync}
                disabled={disabled}
                className="shrink-0 rounded-lg bg-sky-500 px-5 py-2 text-sm font-semibold text-slate-950 transition-colors hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Kalanları Tekrar Dene
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function SummaryFileList({
  title,
  symbol,
  symbolClass,
  items,
}: {
  title: string;
  symbol: string;
  symbolClass: string;
  items: { fileName: string; error?: string }[];
}) {
  return (
    <div>
      <h3 className="text-sm font-medium text-slate-300">
        {title} <span className="text-slate-500">({items.length})</span>
      </h3>
      <ul className="mt-2 max-h-48 space-y-1 overflow-y-auto rounded-lg border border-line bg-base px-4 py-3">
        {items.map((item) => (
          <li key={item.fileName} className="text-sm">
            <div className="flex items-baseline gap-2">
              <span className={`w-3 shrink-0 font-mono ${symbolClass}`}>{symbol}</span>
              <span className="font-mono break-all text-slate-200">{item.fileName}</span>
            </div>
            {item.error && (
              <p className="mt-0.5 pl-5 text-xs break-all text-red-300">{item.error}</p>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

