// Company export and import. Rust builds the
// package, checks it and words the preview (`rust_org_export_company`,
// `rust_org_preview_import`, `rust_org_import_company`); this picks files,
// shows the plan (create / rename / skip per item, what's left to set up)
// and runs the import the Board saw.

import { useEffect, useState } from 'react';
import { Download, FileUp, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { exportCompany, importCompany, orgErrorMessage, previewImport } from '../../lib/org-api';
import type { ImportPlan, ImportTarget, Org } from '../../types/org';
import { Button, ErrorNote, inputFull } from './ui';

const ACTION_CLS: Record<string, string> = { create: 'text-success', rename: 'text-warning', skip: 'text-muted-foreground' };

/** Export button for Company settings: save dialog, then the written counts. */
export function ExportCompany({ org }: { org: Org }) {
  const [done, setDone] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = async () => {
    setError(null);
    setDone(null);
    try {
      const { save } = await import('@tauri-apps/plugin-dialog');
      const slug = org.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'company';
      const path = await save({ defaultPath: `${slug}.kite.json`, filters: [{ name: 'Kite company', extensions: ['json'] }] });
      if (!path) return;
      const s = await exportCompany(org.id, path);
      setDone(`Exported ${s.agents} agents, ${s.goals} goals, ${s.projects} projects, ${s.routines} routines, ${s.skills} skills.`);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <div className="space-y-1">
      <Button kind="secondary" onClick={run}>
        <Download size={12} /> Export company…
      </Button>
      <p className="text-[11px] text-muted-foreground">Setup only: agents, goals, projects, routines and skills. No tasks, history, secret values or sign-ins.</p>
      {done && <p className="text-[11px] text-success">{done}</p>}
      <ErrorNote message={error} />
    </div>
  );
}

/** Import dialog: pick a package, choose where it goes, read the preview, import. `onImported` switches to the company. */
export function ImportCompanyDialog({ current, onClose, onImported }: { current: Org | undefined; onClose: () => void; onImported: (orgId: string) => void }) {
  const [path, setPath] = useState<string | null>(null);
  const [into, setInto] = useState<'new' | 'existing'>('new');
  const [name, setName] = useState('');
  const [onConflict, setOnConflict] = useState<'rename' | 'skip'>('rename');
  const [plan, setPlan] = useState<ImportPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notes, setNotes] = useState<string[] | null>(null);

  const target: ImportTarget = into === 'existing' && current ? { kind: 'existing', orgId: current.id, onConflict } : { kind: 'new', name: name.trim() || null };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  useEffect(() => {
    if (!path) return;
    let live = true;
    setError(null);
    previewImport(path, target)
      .then((p) => live && setPlan(p))
      .catch((e) => {
        if (!live) return;
        setPlan(null);
        setError(orgErrorMessage(e));
      });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, into, onConflict, name]);

  const pick = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const p = await open({ multiple: false, title: 'Pick a Kite company package', filters: [{ name: 'Kite company', extensions: ['json'] }] });
    if (typeof p === 'string') setPath(p);
  };
  const run = async () => {
    if (!path) return;
    setBusy(true);
    setError(null);
    try {
      const report = await importCompany(path, target);
      onImported(report.orgId);
      // Stay open only when there's something to read.
      if (report.notes.length) setNotes(report.notes);
      else onClose();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 bg-black/40 flex items-center justify-center p-4" onClick={onClose}>
      <div className="w-full max-w-xl max-h-[85vh] overflow-y-auto rounded-xl border border-border bg-background p-5 space-y-4" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center gap-3">
          <h3 className="flex-1 text-[14px] font-semibold text-foreground">Import a company</h3>
          <button aria-label="Close" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
            <X size={15} />
          </button>
        </div>
        <div className="flex items-center gap-2">
          <Button kind="secondary" onClick={pick}>
            <FileUp size={12} /> {path ? 'Pick another file' : 'Pick a package…'}
          </Button>
          {path && <span className="text-[11px] text-muted-foreground font-mono truncate">{path.split('/').pop()}</span>}
        </div>
        <div className="flex flex-wrap gap-2 text-[12px]">
          {(['new', 'existing'] as const).map((k) => (
            <button key={k} disabled={k === 'existing' && !current} onClick={() => setInto(k)} className={cn('px-3 py-1 rounded-md border', into === k ? 'border-accent text-accent' : 'border-border text-muted-foreground')}>
              {k === 'new' ? 'As a new company' : `Into ${current?.name ?? 'this company'}`}
            </button>
          ))}
        </div>
        {into === 'new' ? (
          <input className={inputFull} placeholder={plan?.companyName ?? 'Name (the package’s name if empty)'} value={name} onChange={(e) => setName(e.target.value)} />
        ) : (
          <div className="flex gap-2 text-[12px] items-center">
            <span className="text-muted-foreground">Names already used:</span>
            {(['rename', 'skip'] as const).map((k) => (
              <button key={k} onClick={() => setOnConflict(k)} className={cn('px-3 py-1 rounded-md border', onConflict === k ? 'border-accent text-accent' : 'border-border text-muted-foreground')}>
                {k === 'rename' ? 'Add a copy' : 'Keep mine'}
              </button>
            ))}
          </div>
        )}
        {plan && (
          <div className="space-y-3 text-[12px]">
            <p className="text-foreground">
              {plan.companyName}
              {plan.exportedAt && <span className="text-muted-foreground"> · exported {new Date(plan.exportedAt).toLocaleDateString()}</span>}
              {plan.conflicts > 0 && <span className="text-warning"> · {plan.conflicts} name{plan.conflicts === 1 ? '' : 's'} already used</span>}
            </p>
            <ul className="rounded-lg border border-border divide-y divide-border">
              {plan.items.map((i) => (
                <li key={`${i.kind}:${i.key}`} className="flex items-center gap-2 px-3 py-1.5">
                  <span className="w-14 shrink-0 text-muted-foreground">{i.kind}</span>
                  <span className="flex-1 min-w-0 truncate text-foreground">
                    {i.name}
                    {i.note && <span className="text-muted-foreground"> · {i.note}</span>}
                  </span>
                  <span className={cn('shrink-0 text-[11px]', ACTION_CLS[i.action])}>{i.action === 'rename' ? `as ${i.to}` : i.action === 'skip' ? 'keep yours' : 'new'}</span>
                </li>
              ))}
            </ul>
            {(plan.secretsNeeded.length > 0 || plan.appsNeeded.length > 0 || plan.reposNeeded.length > 0) && (
              <div className="space-y-1">
                <p className="text-foreground">Set up afterwards</p>
                {plan.secretsNeeded.length > 0 && <p className="text-muted-foreground">Secrets: {plan.secretsNeeded.join(', ')}</p>}
                {plan.appsNeeded.length > 0 && <p className="text-muted-foreground">Apps: {plan.appsNeeded.join(', ')}</p>}
                {plan.reposNeeded.length > 0 && <p className="text-muted-foreground">Repositories for: {plan.reposNeeded.join(', ')}</p>}
              </div>
            )}
            {plan.notes.map((n) => (
              <p key={n} className="text-[11px] text-muted-foreground">
                {n}
              </p>
            ))}
          </div>
        )}
        {notes && (
          <div className="rounded-lg border border-warning/40 p-3 text-[12px] space-y-1">
            <p className="text-foreground">Imported, with notes:</p>
            {notes.map((n) => (
              <p key={n} className="text-muted-foreground">
                {n}
              </p>
            ))}
          </div>
        )}
        <ErrorNote message={error} />
        <div className="flex justify-end gap-2">
          <Button kind="ghost" onClick={onClose}>
            {notes ? 'Close' : 'Cancel'}
          </Button>
          {!notes && (
            <Button kind="primary" disabled={busy || !plan} onClick={run}>
              Import
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
