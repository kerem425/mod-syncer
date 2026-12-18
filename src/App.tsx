export default function App() {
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
        <section className="w-full max-w-md rounded-xl border border-line bg-card p-8 text-center">
          <h2 className="text-xl font-medium text-slate-100">Adım 1 hazır</h2>
          <p className="mt-2 text-sm text-slate-400">
            Temel iskelet kuruldu. Sonraki adımda mods klasörü seçimi eklenecek.
          </p>
        </section>
      </main>
    </div>
  );
}
