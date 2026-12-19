import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";

type Settings = {
  modsPath: string | null;
  manifestUrl: string | null;
  aiEndpoint?: string | null;
  aiModel?: string | null;
  aiApiKey?: string | null;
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
  skippedServerMods: string[];
  modNames: string[];
};

type ChangelogResponse = {
  text: string;
  source: "rules" | "ai";
  note?: string;
};

type CrashSummaryResponse = {
  summary: string;
  suspectMod: string | null;
  advice: string;
  source: "rules" | "ai";
  note?: string;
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

type GeneratedManifest = {
  json: string;
  modCount: number;
  name: string;
  version: string;
  savedPath: string | null;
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
  // Side filtresi: varsayılan açık (sunucuya özel modlar atlanır)
  const [onlyClient, setOnlyClient] = useState(true);
  const [aiEndpoint, setAiEndpoint] = useState("");
  const [aiModel, setAiModel] = useState("");
  const [aiApiKey, setAiApiKey] = useState("");
  const [recentLogs, setRecentLogs] = useState<string[]>([]);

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

  // Karşılaştırma veya eşitleme bitince son logları yenile
  useEffect(() => {
    if (!comparing && !syncing) void refreshLogs();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [comparing, syncing]);

  useEffect(() => {
    if (!isTauri) {
      setLoading(false);
      return;
    }

    async function init() {
      try {
        const settings = await invoke<Settings>("load_settings");
        setManifestUrlInput(settings.manifestUrl ?? "");
        setAiEndpoint(settings.aiEndpoint ?? "");
        setAiModel(settings.aiModel ?? "");
        setAiApiKey(settings.aiApiKey ?? "");
        void refreshLogs();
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
            settings: {
              modsPath: detected,
              manifestUrl: settings.manifestUrl ?? null,
              aiEndpoint: settings.aiEndpoint ?? null,
              aiModel: settings.aiModel ?? null,
              aiApiKey: settings.aiApiKey ?? null,
            },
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

  // Ayarları (tüm alanlar birlikte) kalıcı olarak kaydeder.
  async function persistSettings(next: Partial<Settings>) {
    const payload = {
      modsPath: next.modsPath !== undefined ? next.modsPath : modsPath,
      manifestUrl:
        next.manifestUrl !== undefined ? next.manifestUrl : manifestUrlInput.trim() || null,
      aiEndpoint: next.aiEndpoint !== undefined ? next.aiEndpoint : aiEndpoint.trim() || null,
      aiModel: next.aiModel !== undefined ? next.aiModel : aiModel.trim() || null,
      aiApiKey: next.aiApiKey !== undefined ? next.aiApiKey : aiApiKey.trim() || null,
    };
    await invoke("save_settings", { settings: payload });
  }

  // AI bağlantı ayarlarını kaydeder.
  async function saveAiSettings(endpoint: string, model: string, key: string) {
    setAiEndpoint(endpoint);
    setAiModel(model);
    setAiApiKey(key);
    await persistSettings({ aiEndpoint: endpoint || null, aiModel: model || null, aiApiKey: key || null });
  }

  // sync.log dosyasının son satırlarını yeniler.
  async function refreshLogs() {
    if (!isTauri) return;
    try {
      const lines = await invoke<string[]>("read_recent_logs", { maxLines: 20 });
      setRecentLogs(lines);
    } catch {
      // log okunamazsa arayüzü bozma
    }
  }

  async function openLogFolder() {
    try {
      await invoke("open_log_folder");
    } catch (error) {
      setMessage(`Log klasörü açılamadı: ${error}`);
    }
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
      return invoke<CompareResult>("compare_mods", {
        modsDir: dir,
        manifestPath: source.path,
        onlyClient,
      });
    }
    if (source.kind === "url") {
      return invoke<CompareResult>("compare_mods", {
        modsDir: dir,
        manifestPath: source.cachedPath,
        onlyClient,
      });
    }
    return invoke<CompareResult>("compare_sample", { modsDir: dir, onlyClient });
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
        onlyClient,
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

          <label className="mt-3 flex items-start gap-2 text-sm text-slate-300">
            <input
              type="checkbox"
              checked={onlyClient}
              disabled={!isTauri || comparing || syncing}
              onChange={(event) => {
                setOnlyClient(event.target.checked);
                // Filtre değişince eski karşılaştırma sonucu geçersiz olur
                resetCompare();
              }}
              className="mt-0.5 h-4 w-4 accent-sky-500"
            />
            <span>
              Sadece client/both modları göster
              <span className="mt-0.5 block text-xs text-slate-400">
                Sunucuya özel (side=server) modlar karşılaştırmaya ve eşitlemeye dahil
                edilmez.
              </span>
            </span>
          </label>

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

        <ManifestBuilder modsPath={modsPath} disabled={!isTauri} />

        <section className="w-full rounded-xl border border-line bg-card p-6">
          <div className="flex items-start justify-between gap-4">
            <div>
              <h2 className="text-base font-medium text-slate-100">Kayıtlar</h2>
              <p className="mt-1 text-sm text-slate-400">
                Son işlem ve hatalar: <span className="font-mono text-xs">sync.log</span>{" "}
                (%APPDATA%\com.modsyncer.app)
              </p>
            </div>
            <div className="flex shrink-0 gap-2">
              <button
                type="button"
                onClick={() => void refreshLogs()}
                disabled={!isTauri}
                className="rounded-lg border border-line px-3 py-1.5 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Yenile
              </button>
              <button
                type="button"
                onClick={() => void openLogFolder()}
                disabled={!isTauri}
                className="rounded-lg border border-line bg-base px-3 py-1.5 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
              >
                Log Klasörünü Aç
              </button>
            </div>
          </div>

          <div className="mt-4">
            {recentLogs.length === 0 ? (
              <div className="rounded-lg border border-line bg-base px-4 py-3 text-sm text-slate-400">
                Henüz kayıt yok.
              </div>
            ) : (
              <ul className="max-h-44 space-y-0.5 overflow-y-auto rounded-lg border border-line bg-base px-4 py-3 font-mono text-[11px] leading-relaxed">
                {recentLogs.map((line, index) => (
                  <li
                    key={index}
                    className={
                      line.includes("ERROR")
                        ? "break-all text-red-300"
                        : line.includes("WARN")
                          ? "break-all text-amber-300"
                          : "break-all text-slate-400"
                    }
                  >
                    {line}
                  </li>
                ))}
              </ul>
            )}
          </div>
        </section>

        <AiPanel
          result={compareResult}
          aiEndpoint={aiEndpoint}
          aiModel={aiModel}
          aiApiKey={aiApiKey}
          onSaveAi={saveAiSettings}
          disabled={!isTauri}
        />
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

      {result.skippedServerMods.length > 0 && (
        <div className="mt-3 rounded-lg border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-sm text-amber-200">
          {result.skippedServerMods.length} sunucuya özel mod filtre nedeniyle atlandı:{" "}
          <span className="font-mono break-all text-xs">
            {result.skippedServerMods.join(", ")}
          </span>
        </div>
      )}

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

function AiPanel({
  result,
  aiEndpoint,
  aiModel,
  aiApiKey,
  onSaveAi,
  disabled,
}: {
  result: CompareResult | null;
  aiEndpoint: string;
  aiModel: string;
  aiApiKey: string;
  onSaveAi: (endpoint: string, model: string, key: string) => Promise<void>;
  disabled: boolean;
}) {
  const [changelog, setChangelog] = useState<ChangelogResponse | null>(null);
  const [changelogBusy, setChangelogBusy] = useState(false);
  const [copyLabel, setCopyLabel] = useState("Kopyala");
  const [crashText, setCrashText] = useState("");
  const [crashBusy, setCrashBusy] = useState(false);
  const [crashResult, setCrashResult] = useState<CrashSummaryResponse | null>(null);
  const [crashError, setCrashError] = useState<string | null>(null);
  const [endpoint, setEndpoint] = useState(aiEndpoint);
  const [model, setModel] = useState(aiModel);
  const [apiKey, setApiKey] = useState(aiApiKey);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);

  async function makeChangelog() {
    if (!result) return;
    setChangelogBusy(true);
    try {
      const response = await invoke<ChangelogResponse>("generate_changelog", { result });
      setChangelog(response);
    } catch (error) {
      setChangelog({ text: `Yama notu üretilemedi: ${error}`, source: "rules" });
    } finally {
      setChangelogBusy(false);
    }
  }

  async function copyChangelog() {
    if (!changelog) return;
    try {
      await navigator.clipboard.writeText(changelog.text);
    } catch {
      // Pano API'si reddederse eski yönteme düş
      const area = document.createElement("textarea");
      area.value = changelog.text;
      document.body.appendChild(area);
      area.select();
      document.execCommand("copy");
      document.body.removeChild(area);
    }
    setCopyLabel("Kopyalandı ✓");
    window.setTimeout(() => setCopyLabel("Kopyala"), 1500);
  }

  async function analyzeCrash() {
    if (!crashText.trim()) return;
    setCrashBusy(true);
    setCrashError(null);
    try {
      const response = await invoke<CrashSummaryResponse>("summarize_crash", {
        text: crashText,
        modNames: result?.modNames ?? [],
      });
      setCrashResult(response);
    } catch (error) {
      setCrashResult(null);
      setCrashError(`Analiz yapılamadı: ${error}`);
    } finally {
      setCrashBusy(false);
    }
  }

  async function saveAi() {
    try {
      await onSaveAi(endpoint.trim(), model.trim(), apiKey.trim());
      setSaveMsg("Kaydedildi");
      window.setTimeout(() => setSaveMsg(null), 2000);
    } catch (error) {
      setSaveMsg(`Kaydedilemedi: ${error}`);
    }
  }

  return (
    <section className="w-full rounded-xl border border-line bg-card p-6">
      <div>
        <h2 className="text-base font-medium text-slate-100">AI Log / Yama Notu</h2>
        <p className="mt-1 text-sm text-slate-400">
          Yerel kurallarla çalışır. AI bağlantısı yapılandırılırsa (OpenAI/EVREN uyumlu
          uç nokta) istekler oraya gider; yoksa kurallar kullanılır.
        </p>
      </div>

      {/* Yama notu */}
      <div className="mt-5">
        <div className="flex items-start justify-between gap-4">
          <h3 className="text-sm font-medium text-slate-300">Yama Notu</h3>
          <div className="flex shrink-0 gap-2">
            <button
              type="button"
              onClick={() => void makeChangelog()}
              disabled={disabled || !result || changelogBusy}
              className="rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {changelogBusy ? "Oluşturuluyor..." : "Yama Notu Oluştur"}
            </button>
            <button
              type="button"
              onClick={() => void copyChangelog()}
              disabled={!changelog}
              className="rounded-lg border border-line px-3 py-2 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
            >
              {copyLabel}
            </button>
          </div>
        </div>

        <div className="mt-3">
          {!result ? (
            <div className="rounded-lg border border-line bg-base px-4 py-3 text-sm text-slate-400">
              Önce "Manifest Seç & Kontrol Et" veya "URL'den Kontrol Et" ile değişiklikleri
              hesaplayın.
            </div>
          ) : changelog ? (
            <div>
              <p className="text-xs text-slate-400">
                Kaynak: {changelog.source === "ai" ? "AI" : "yerel kurallar"}
              </p>
              {changelog.note && (
                <p className="mt-1 text-xs text-amber-300">{changelog.note}</p>
              )}
              <pre className="mt-2 max-h-64 overflow-auto rounded-lg border border-line bg-base px-4 py-3 font-mono text-xs whitespace-pre-wrap text-slate-200">
                {changelog.text}
              </pre>
            </div>
          ) : (
            <p className="text-xs text-slate-400">
              "Yama Notu Oluştur" ile mevcut değişikliklerden kopyalanabilir Türkçe bir yama
              notu üretin.
            </p>
          )}
        </div>
      </div>

      {/* Crash / latest.log analizi */}
      <div className="mt-5 border-t border-line pt-5">
        <h3 className="text-sm font-medium text-slate-300">Log / Crash Analizi</h3>
        <p className="mt-1 text-xs text-slate-400">
          latest.log veya crash metnini yapıştırın; muhtemel hatalı mod ve çözüm özetlenir.
        </p>
        <textarea
          value={crashText}
          onChange={(event) => setCrashText(event.target.value)}
          rows={5}
          placeholder="[21:00:00] [main/ERROR] ..."
          disabled={disabled || crashBusy}
          className="mt-2 w-full rounded-lg border border-line bg-base px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
        />
        <div className="mt-2 flex justify-end">
          <button
            type="button"
            onClick={() => void analyzeCrash()}
            disabled={disabled || crashBusy || !crashText.trim()}
            className="rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {crashBusy ? "Analiz ediliyor..." : "Log Analiz Et"}
          </button>
        </div>

        {crashError && (
          <div className="mt-3 rounded-lg border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-300">
            {crashError}
          </div>
        )}

        {crashResult && (
          <div className="mt-3 space-y-2 rounded-lg border border-line bg-base px-4 py-3">
            <p className="text-xs text-slate-400">
              Kaynak: {crashResult.source === "ai" ? "AI" : "yerel kurallar"}
            </p>
            {crashResult.note && <p className="text-xs text-amber-300">{crashResult.note}</p>}
            {crashResult.suspectMod && (
              <p className="text-sm text-slate-100">
                Muhtemel hatalı mod:{" "}
                <span className="font-mono text-sky-300">{crashResult.suspectMod}</span>
              </p>
            )}
            <pre className="max-h-48 overflow-auto font-mono text-xs whitespace-pre-wrap text-slate-300">
              {crashResult.summary}
            </pre>
            {crashResult.advice && (
              <p className="text-sm text-emerald-300">Çözüm: {crashResult.advice}</p>
            )}
          </div>
        )}
      </div>

      {/* AI bağlantısı (isteğe bağlı) */}
      <details className="mt-5 rounded-lg border border-line bg-base px-4 py-3">
        <summary className="cursor-pointer text-sm text-slate-300">
          AI bağlantısı (isteğe bağlı)
        </summary>
        <div className="mt-3 space-y-2">
          <input
            type="url"
            value={endpoint}
            onChange={(event) => setEndpoint(event.target.value)}
            placeholder="https://api.openai.com/v1"
            disabled={disabled}
            className="w-full rounded-lg border border-line bg-card px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
          />
          <input
            type="text"
            value={model}
            onChange={(event) => setModel(event.target.value)}
            placeholder="Model (ör. gpt-4o-mini)"
            disabled={disabled}
            className="w-full rounded-lg border border-line bg-card px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
          />
          <input
            type="password"
            value={apiKey}
            onChange={(event) => setApiKey(event.target.value)}
            placeholder="API anahtarı (yerel sunucularda boş bırakılabilir)"
            disabled={disabled}
            className="w-full rounded-lg border border-line bg-card px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
          />
          <div className="flex items-center justify-end gap-2">
            {saveMsg && <span className="text-xs text-slate-400">{saveMsg}</span>}
            <button
              type="button"
              onClick={() => void saveAi()}
              disabled={disabled}
              className="rounded-lg border border-line px-3 py-1.5 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
            >
              Kaydet
            </button>
          </div>
        </div>
      </details>
    </section>
  );
}

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    document.body.appendChild(area);
    area.select();
    document.execCommand("copy");
    document.body.removeChild(area);
  }
}

function ManifestBuilder({ modsPath, disabled }: { modsPath: string | null; disabled: boolean }) {
  const [name, setName] = useState("Mod Paketi");
  const [version, setVersion] = useState("1.0.0");
  const [minecraftVersion, setMinecraftVersion] = useState("1.21.1");
  const [loader, setLoader] = useState("neoforge");
  const [baseUrl, setBaseUrl] = useState("");
  const [defaultSide, setDefaultSide] = useState("both");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<GeneratedManifest | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  const canRun = !disabled && !!modsPath && !busy;

  async function run(outputPath: string | null) {
    if (!modsPath) return null;
    setBusy(true);
    setError(null);
    setInfo(null);
    try {
      const generated = await invoke<GeneratedManifest>("generate_manifest", {
        modsDir: modsPath,
        outputPath,
        name,
        version,
        minecraftVersion,
        loader,
        baseUrl,
        defaultSide,
        sideOverrides: null,
      });
      setResult(generated);
      return generated;
    } catch (err) {
      setError(`Manifest oluşturulamadı: ${err}`);
      return null;
    } finally {
      setBusy(false);
    }
  }

  async function saveManifest() {
    if (!modsPath) return;
    const base = modsPath.replace(/[\\/]+$/, "");
    const target = await save({
      title: "manifest.json kaydet",
      defaultPath: `${base}/manifest.json`,
      filters: [{ name: "Manifest (JSON)", extensions: ["json"] }],
    });
    if (!target) return;
    const generated = await run(target);
    if (generated) {
      setInfo(`${generated.modCount} mod yazıldı: ${generated.savedPath ?? target}`);
    }
  }

  async function copyManifest() {
    const generated = await run(null);
    if (!generated) return;
    await copyText(generated.json);
    setInfo(`Panoya kopyalandı (${generated.modCount} mod).`);
  }

  return (
    <section className="w-full rounded-xl border border-line bg-card p-6">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h2 className="text-base font-medium text-slate-100">Manifest Oluştur</h2>
          <p className="mt-1 text-sm text-slate-400">
            Seçili mods klasöründeki .jar dosyalarından manifest.json üretir (dosya adı, boyut,
            SHA-256, URL).
          </p>
        </div>
        <div className="flex shrink-0 gap-2">
          <button
            type="button"
            onClick={() => void copyManifest()}
            disabled={!canRun}
            className="rounded-lg border border-line px-3 py-2 text-xs text-slate-300 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
          >
            Kopyala
          </button>
          <button
            type="button"
            onClick={() => void saveManifest()}
            disabled={!canRun}
            className="rounded-lg border border-line bg-base px-4 py-2 text-sm font-medium text-slate-100 transition-colors hover:border-sky-500/60 hover:text-sky-300 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {busy ? "Oluşturuluyor..." : "Manifest Kaydet"}
          </button>
        </div>
      </div>

      {!modsPath ? (
        <p className="mt-4 text-sm text-slate-400">Önce yukarıdan mods klasörünü seçin.</p>
      ) : (
        <>
          <div className="mt-4 grid grid-cols-2 gap-3">
            <label className="text-xs text-slate-400">
              Paket adı
              <input
                type="text"
                value={name}
                onChange={(event) => setName(event.target.value)}
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              />
            </label>
            <label className="text-xs text-slate-400">
              Sürüm
              <input
                type="text"
                value={version}
                onChange={(event) => setVersion(event.target.value)}
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              />
            </label>
            <label className="text-xs text-slate-400">
              Minecraft sürümü
              <input
                type="text"
                value={minecraftVersion}
                onChange={(event) => setMinecraftVersion(event.target.value)}
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              />
            </label>
            <label className="text-xs text-slate-400">
              Loader
              <select
                value={loader}
                onChange={(event) => setLoader(event.target.value)}
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 text-sm text-slate-100 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              >
                <option value="neoforge">neoforge</option>
                <option value="fabric">fabric</option>
                <option value="forge">forge</option>
                <option value="quilt">quilt</option>
              </select>
            </label>
            <label className="col-span-2 text-xs text-slate-400">
              Temel indirme URL'si (baseUrl)
              <input
                type="url"
                value={baseUrl}
                onChange={(event) => setBaseUrl(event.target.value)}
                placeholder="https://ornek.com/mods"
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 font-mono text-sm text-slate-100 placeholder:text-slate-500 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              />
            </label>
            <label className="col-span-2 text-xs text-slate-400">
              Varsayılan side
              <select
                value={defaultSide}
                onChange={(event) => setDefaultSide(event.target.value)}
                disabled={disabled || busy}
                className="mt-1 w-full rounded-lg border border-line bg-base px-3 py-2 text-sm text-slate-100 focus:border-sky-500/60 focus:outline-none disabled:opacity-50"
              >
                <option value="both">both (her ikisi)</option>
                <option value="client">client (yalnızca istemci)</option>
                <option value="server">server (yalnızca sunucu)</option>
              </select>
            </label>
          </div>

          <p className="mt-2 text-xs text-slate-400">
            Varsayılan both iken bilinen client-only modlar (sodium, jei, appleskin...) otomatik
            olarak client işaretlenir.
          </p>

          {error && (
            <div className="mt-3 rounded-lg border border-red-500/40 bg-red-500/10 px-4 py-3 text-sm text-red-300">
              {error}
            </div>
          )}

          {info && (
            <div className="mt-3 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-4 py-3 text-sm break-all text-emerald-300">
              {info}
            </div>
          )}

          {result && (
            <details className="mt-3 rounded-lg border border-line bg-base px-4 py-3">
              <summary className="cursor-pointer text-sm text-slate-300">
                Üretilen manifest ({result.modCount} mod)
              </summary>
              <pre className="mt-2 max-h-56 overflow-auto font-mono text-[11px] whitespace-pre-wrap text-slate-300">
                {result.json.length > 4000 ? `${result.json.slice(0, 4000)}\n...` : result.json}
              </pre>
            </details>
          )}
        </>
      )}
    </section>
  );
}



