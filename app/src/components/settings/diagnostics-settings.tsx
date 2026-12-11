// Settings → Diagnostics: log files, a redacted log bundle, and the company
// engine's health, data folder and backups (`components/org/health.tsx`).

import { useState } from 'react';
import { FileText, FolderOpen, Loader2 } from 'lucide-react';
import { createLogBundle, logsDir } from '../../lib/logs-api';
import { useToastStore } from '../../stores/toast-store';
import { EngineHealth } from '../org/health';

async function reveal(path: string) {
  const { revealItemInDir } = await import('@tauri-apps/plugin-opener');
  await revealItemInDir(path);
}

export function DiagnosticsSettingsSection() {
  const [busy, setBusy] = useState(false);
  const [bundlePath, setBundlePath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const showToast = useToastStore((s) => s.show);

  const handleOpenFolder = async () => {
    setError(null);
    try {
      await reveal(await logsDir());
    } catch (e) {
      setError(String(e));
    }
  };

  const handleBundle = async () => {
    setBusy(true);
    setError(null);
    try {
      const path = await createLogBundle();
      setBundlePath(path);
      await reveal(path);
      showToast({ kind: 'success', title: 'Log bundle saved', body: 'Secrets were removed. Attach the file wherever you need it.' });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div>
      <h2 className="text-[15px] font-semibold text-foreground mb-1">Diagnostics</h2>
      <p className="text-[12px] text-muted-foreground mb-6 leading-relaxed">
        Kite keeps 7 days of logs on this Mac. Tokens, keys and passwords are removed before anything is written.
        Nothing is sent anywhere unless you share it.
      </p>

      <div className="space-y-4">
        <div className="flex items-center justify-between py-3 px-4 rounded-xl border border-border bg-surface/50">
          <div>
            <p className="text-[12px] text-foreground">Log files</p>
            <p className="text-[11px] text-muted-foreground/60">One file per day, JSON lines</p>
          </div>
          <button
            onClick={handleOpenFolder}
            className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-border text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover transition-colors"
          >
            <FolderOpen size={11} />
            Open folder
          </button>
        </div>

        <div className="flex items-center justify-between py-3 px-4 rounded-xl border border-border bg-surface/50">
          <div className="min-w-0">
            <p className="text-[12px] text-foreground">Log bundle for support</p>
            <p className="text-[11px] text-muted-foreground/60 truncate" title={bundlePath ?? undefined}>
              {bundlePath ? `Saved: ${bundlePath.split('/').pop()}` : 'Newest 5 MB of logs with version and OS, redacted'}
            </p>
          </div>
          <button
            onClick={handleBundle}
            disabled={busy}
            className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-border text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover transition-colors disabled:opacity-50 shrink-0"
          >
            {busy ? <Loader2 size={11} className="animate-spin" /> : <FileText size={11} />}
            {busy ? 'Creating…' : 'Create bundle'}
          </button>
        </div>

        {error && <p className="text-[11px] text-error">{error}</p>}
      </div>

      <div className="mt-8">
        <EngineHealth />
      </div>
    </div>
  );
}
