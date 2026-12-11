// Company settings dialog (identity and archive):
// name, description, logo, AI services (ai-services.tsx), the Full automation and
// Morning brief switches, Export (portability.tsx) and Archive / Restore, opened from the company switcher. Rust checks and stores
// everything (`rust_org_update_org`, `rust_org_set_logo`: PNG/JPEG/WebP/GIF up
// to 1 MB, copied into the assets folder); this is the form. `OrgMark` is the
// logo (or first letter) shown in the switcher.

import { useEffect, useState } from 'react';
import { Archive, ImagePlus, RotateCcw, Trash2, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { orgErrorMessage, orgLogo, setOrgArchived, setOrgLogo, updateOrg, getAutomation, setAutomation, getBriefSettings, setBriefSettings } from '../../lib/org-api';
import type { BriefSettings } from '../../types/org';
import type { Org } from '../../types/org';
import { AiServices } from './ai-services';
import { ExportCompany } from './portability';
import { Button, ErrorNote, inputCls, inputFull } from './ui';

/** The company's logo, or its first letter on the accent colour. */
export function OrgMark({ org, size = 24 }: { org: Org | undefined; size?: number }) {
  const logo = useOrgData(() => (org ? orgLogo(org.id) : Promise.resolve(null)), [org?.id]);
  if (logo.data) return <img src={logo.data} alt="" width={size} height={size} className="rounded-md object-cover shrink-0" style={{ width: size, height: size }} />;
  return (
    <span className="rounded-md bg-accent text-accent-foreground font-bold flex items-center justify-center shrink-0" style={{ width: size, height: size, fontSize: size / 2 }}>
      {org?.name[0]?.toUpperCase() ?? '?'}
    </span>
  );
}

/** Full automation: accept finished work without stopping in the Inbox. */
function AutomationSwitch({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => getAutomation(orgId), [orgId]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const s = saved.data;
  if (!s) return null;
  const set = (autoAccept: boolean) => {
    setBusy(true);
    setError(null);
    setAutomation(orgId, { autoAccept })
      .then(saved.reload)
      .catch((err) => setError(orgErrorMessage(err)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="space-y-2">
      <div className="flex items-start gap-3">
        <div className="flex-1 space-y-1">
          <p className="text-[12px] text-foreground">Full automation</p>
          <p className="text-[11px] text-muted-foreground">
            Accept finished work automatically: merge it and mark it done, so it doesn't stop in your Inbox.
            Tasks set to “human only”, merge conflicts, and work owned by a person still wait for you.
          </p>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={s.autoAccept}
          aria-label="Accept finished work automatically"
          disabled={busy}
          onClick={() => set(!s.autoAccept)}
          className={`relative mt-0.5 h-5 w-9 shrink-0 rounded-full transition-colors disabled:opacity-50 ${s.autoAccept ? 'bg-accent' : 'bg-border'}`}
        >
          <span
            className={`absolute top-0.5 h-4 w-4 rounded-full bg-background shadow transition-all ${s.autoAccept ? 'left-[18px]' : 'left-0.5'}`}
          />
        </button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

const HOURS = Array.from({ length: 24 }, (_, h) => h);

/** The morning brief: on or off, and the local hour it goes out (Rust checks 0–23). */
function MorningBrief({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => getBriefSettings(orgId), [orgId]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const s = saved.data;
  if (!s) return null;
  const save = (next: BriefSettings) => {
    setBusy(true);
    setError(null);
    setBriefSettings(orgId, next)
      .then(saved.reload)
      .catch((err) => setError(orgErrorMessage(err)))
      .finally(() => setBusy(false));
  };
  return (
    <div className="space-y-2">
      <div className="flex items-start gap-3">
        <div className="flex-1 space-y-1">
          <p className="text-[12px] text-foreground">Morning brief</p>
          <p className="text-[11px] text-muted-foreground">
            Once a day, a notification with your Board pack: decisions waiting, money spent and work done since the last one. It opens your Inbox. Quiet days send nothing.
          </p>
          {s.enabled && (
            <label className="flex items-center gap-2 text-[11px] text-muted-foreground">
              From
              <select className={inputCls} value={s.hour} disabled={busy} onChange={(e) => save({ ...s, hour: Number(e.target.value) })} aria-label="Hour the brief goes out">
                {HOURS.map((h) => <option key={h} value={h}>{`${String(h).padStart(2, '0')}:00`}</option>)}
              </select>
              your time
            </label>
          )}
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={s.enabled}
          aria-label="Send the morning brief"
          disabled={busy}
          onClick={() => save({ ...s, enabled: !s.enabled })}
          className={`relative mt-0.5 h-5 w-9 shrink-0 rounded-full transition-colors disabled:opacity-50 ${s.enabled ? 'bg-accent' : 'bg-border'}`}
        >
          <span className={`absolute top-0.5 h-4 w-4 rounded-full bg-background shadow transition-all ${s.enabled ? 'left-[18px]' : 'left-0.5'}`} />
        </button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

/** Edit the company's name, description and logo. */
export function CompanySettings({ org, onClose }: { org: Org; onClose: () => void }) {
  const [name, setName] = useState(org.name);
  const [description, setDescription] = useState(org.description ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [showAi, setShowAi] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    setSaved(false);
    try {
      await fn();
      setSaved(true);
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const pickLogo = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const path = await open({ multiple: false, title: 'Pick a logo', filters: [{ name: 'Image', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif'] }] });
    if (typeof path === 'string') await act(() => setOrgLogo(org.id, path));
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={onClose}>
      <div className="w-full max-w-md max-h-[90vh] overflow-y-auto rounded-xl border border-border bg-background p-5 space-y-4" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center gap-3">
          <OrgMark org={org} size={40} />
          <h3 className="flex-1 text-[14px] font-semibold text-foreground">Company settings</h3>
          <button aria-label="Close" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
            <X size={15} />
          </button>
        </div>
        <div className="flex gap-2">
          <Button kind="secondary" disabled={busy} onClick={pickLogo}>
            <ImagePlus size={12} /> Choose logo
          </Button>
          <Button kind="ghost" disabled={busy} onClick={() => act(() => setOrgLogo(org.id, null))}>
            <Trash2 size={12} /> Remove logo
          </Button>
        </div>
        <label className="block space-y-1">
          <span className="text-[12px] text-foreground">Name</span>
          <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} maxLength={120} />
        </label>
        <label className="block space-y-1">
          <span className="text-[12px] text-foreground">What the company does</span>
          <textarea className={inputFull} rows={3} value={description} onChange={(e) => setDescription(e.target.value)} />
        </label>
        <p className="text-[11px] text-muted-foreground">
          Task prefix <span className="font-mono">{org.taskPrefix}</span> stays the same, so existing task IDs keep working.
        </p>
        <ErrorNote message={error} />
        <div className="flex items-center justify-end gap-2">
          {saved && <span className="text-[11px] text-success">Saved</span>}
          <Button kind="primary" disabled={busy || !name.trim()} onClick={() => act(() => updateOrg(org.id, { name: name.trim(), description: description.trim() || null }))}>
            Save
          </Button>
        </div>
        <div className="border-t border-border pt-3 space-y-2">
          <button onClick={() => setShowAi((v) => !v)} className="text-[12px] text-accent hover:underline" aria-expanded={showAi}>
            {showAi ? 'Hide AI services' : 'AI services: decision model, fast responses…'}
          </button>
          {showAi && <AiServices orgId={org.id} />}
        </div>
        <div className="border-t border-border pt-3">
          <AutomationSwitch orgId={org.id} />
        </div>
        <div className="border-t border-border pt-3">
          <MorningBrief orgId={org.id} />
        </div>
        <div className="border-t border-border pt-3">
          <ExportCompany org={org} />
        </div>
        <div className="border-t border-border pt-3 flex items-center gap-2">
          <p className="flex-1 text-[11px] text-muted-foreground">
            {org.archivedAt ? 'Archived: nothing new starts. Restore to pick work, routines, channels and flows back up.' : 'Archiving keeps everything, stops runs in flight and starts no new work.'}
          </p>
          {org.archivedAt ? (
            <Button kind="secondary" disabled={busy} onClick={() => act(() => setOrgArchived(org.id, false))}>
              <RotateCcw size={12} /> Restore
            </Button>
          ) : (
            <Button kind="ghost" disabled={busy} onClick={() => confirm(`Archive ${org.name}? Its data stays.`) && act(() => setOrgArchived(org.id, true))}>
              <Archive size={12} /> Archive
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
