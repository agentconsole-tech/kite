// Settings → Diagnostics: the company engine's health, storage and backups
// (checks: doctor, server-service, configuration,
// backup). Rust runs every check, sizes the data folder, writes and verifies
// backups (`rust_org_doctor`, `rust_org_storage`, `rust_org_backup`,
// `rust_org_verify_backup`); this shows the results and picks folders.

import { useState } from 'react';
import { CheckCircle2, AlertTriangle, XCircle, RefreshCw, HardDriveDownload, FolderOpen, ShieldCheck, Loader2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { backupKite, orgDoctor, orgErrorMessage, orgStorage, verifyBackup } from '../../lib/org-api';
import type { BackupCheck, BackupReport, DoctorCheck } from '../../types/org';

const ICON = { ok: CheckCircle2, warn: AlertTriangle, fail: XCircle } as const;
const CLS = { ok: 'text-success', warn: 'text-warning', fail: 'text-error' } as const;
const WORD = { ok: 'All good', warn: 'Worth a look', fail: 'Needs attention' } as const;

async function reveal(path: string) {
  const { revealItemInDir } = await import('@tauri-apps/plugin-opener');
  await revealItemInDir(path);
}

function CheckRow({ c }: { c: DoctorCheck }) {
  const Icon = ICON[c.status];
  return (
    <li className="flex items-start gap-2.5 px-4 py-2.5">
      <Icon size={13} className={cn('mt-0.5 shrink-0', CLS[c.status])} />
      <div className="min-w-0">
        <p className="text-[12px] text-foreground">{c.label}</p>
        <p className="text-[11px] text-muted-foreground break-words">{c.detail}</p>
        {c.fix && <p className="text-[11px] text-muted-foreground/70">→ {c.fix}</p>}
      </div>
    </li>
  );
}

function CheckLine({ f }: { f: BackupCheck }) {
  return (
    <li className="flex items-center gap-2 text-[11px]">
      {f.restorable ? <CheckCircle2 size={11} className="text-success" /> : <XCircle size={11} className="text-error" />}
      <span className="flex-1 min-w-0 truncate font-mono text-muted-foreground" title={f.path}>
        {f.path.split('/').slice(-2).join('/')}
      </span>
      <span className="text-muted-foreground">{f.size}</span>
      {!f.restorable && <span className="text-error truncate max-w-[40%]">{f.integrity}</span>}
    </li>
  );
}

/** Engine health, data folder and backups for the Diagnostics settings page. */
export function EngineHealth() {
  const doctor = useOrgData(() => orgDoctor(), []);
  const storage = useOrgData(() => orgStorage(), []);
  const [busy, setBusy] = useState<'backup' | 'verify' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [backup, setBackup] = useState<BackupReport | null>(null);
  const [checked, setChecked] = useState<BackupCheck | null>(null);

  const run = async (kind: 'backup' | 'verify', fn: () => Promise<void>) => {
    setBusy(kind);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const makeBackup = () =>
    run('backup', async () => {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const dir = await open({ directory: true, title: 'Where should the backup go?' });
      if (typeof dir !== 'string') return;
      setBackup(await backupKite(dir));
      storage.reload();
    });
  const checkBackup = () =>
    run('verify', async () => {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const file = await open({ multiple: false, title: 'Pick a company database backup (org.sqlite3)', filters: [{ name: 'SQLite', extensions: ['sqlite3', 'sqlite', 'db'] }] });
      if (typeof file !== 'string') return;
      setChecked(await verifyBackup(file));
    });

  const report = doctor.data;
  return (
    <div className="space-y-6">
      <section>
        <div className="flex items-center gap-2 mb-2">
          <h3 className="flex-1 text-[13px] font-semibold text-foreground">Company engine</h3>
          {report && <span className={cn('text-[11px]', CLS[report.status])}>{WORD[report.status]}</span>}
          <button onClick={doctor.reload} className="p-1 rounded hover:bg-surface-hover text-muted-foreground" title="Check again" aria-label="Check again">
            <RefreshCw size={12} />
          </button>
        </div>
        {doctor.error && <p className="text-[11px] text-error">{doctor.error}</p>}
        {report && (
          <ul className="rounded-xl border border-border bg-surface/50 divide-y divide-border">
            {report.checks.map((c) => (
              <CheckRow key={c.id} c={c} />
            ))}
          </ul>
        )}
      </section>

      <section>
        <h3 className="text-[13px] font-semibold text-foreground mb-2">Data folder</h3>
        {storage.data && (
          <div className="rounded-xl border border-border bg-surface/50 p-4 space-y-2">
            <div className="flex items-center gap-2">
              <span className="flex-1 min-w-0 truncate font-mono text-[11px] text-muted-foreground" title={storage.data.dataDir}>
                {storage.data.dataDir}
              </span>
              <span className="text-[11px] text-foreground">{storage.data.size}</span>
              <button onClick={() => reveal(storage.data!.dataDir)} className="p-1 rounded hover:bg-surface-hover text-muted-foreground" title="Show in Finder" aria-label="Show in Finder">
                <FolderOpen size={12} />
              </button>
            </div>
            <ul className="space-y-0.5">
              {storage.data.items.slice(0, 8).map((i) => (
                <li key={i.path} className="flex text-[11px]">
                  <span className="flex-1 text-muted-foreground">
                    {i.name}
                    {i.isDir ? '/' : ''}
                  </span>
                  <span className="text-muted-foreground">{i.size}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>

      <section>
        <h3 className="text-[13px] font-semibold text-foreground mb-1">Backups</h3>
        <p className="text-[11px] text-muted-foreground mb-3 leading-relaxed">
          A backup copies every Kite database while Kite keeps running, into a new folder you pick (outside Kite's data folder). Each copy is then restored into a throwaway file and checked. Kite never restores over your live data; to go back, quit Kite and swap the folder in yourself.
        </p>
        <div className="flex flex-wrap gap-2">
          <button onClick={makeBackup} disabled={busy !== null} className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-border text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover disabled:opacity-50">
            {busy === 'backup' ? <Loader2 size={11} className="animate-spin" /> : <HardDriveDownload size={11} />} Back up now…
          </button>
          <button onClick={checkBackup} disabled={busy !== null} className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-border text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover disabled:opacity-50">
            {busy === 'verify' ? <Loader2 size={11} className="animate-spin" /> : <ShieldCheck size={11} />} Check a backup…
          </button>
        </div>
        {error && <p className="mt-2 text-[11px] text-error">{error}</p>}
        {backup && (
          <div className="mt-3 rounded-xl border border-border p-3 space-y-1.5">
            <p className={cn('text-[12px]', backup.ok ? 'text-success' : 'text-error')}>
              {backup.ok ? `Backed up ${backup.files.length} databases (${backup.size}), all checked` : 'Backed up, but some copies failed their check'}
            </p>
            <ul className="space-y-0.5">
              {backup.files.map((f) => (
                <CheckLine key={f.path} f={f} />
              ))}
            </ul>
            <button onClick={() => reveal(backup.folder)} className="text-[11px] text-accent hover:underline">
              Show in Finder
            </button>
          </div>
        )}
        {checked && (
          <div className="mt-3 rounded-xl border border-border p-3 space-y-1">
            <p className={cn('text-[12px]', checked.restorable ? 'text-success' : 'text-error')}>
              {checked.restorable ? `Restorable · schema v${checked.schemaVersion} · ${checked.size}` : `Not restorable: ${checked.integrity}`}
            </p>
            {checked.counts.length > 0 && <p className="text-[11px] text-muted-foreground">{checked.counts.map(([t, n]) => `${n} ${t}`).join(' · ')}</p>}
          </div>
        )}
      </section>
    </div>
  );
}
