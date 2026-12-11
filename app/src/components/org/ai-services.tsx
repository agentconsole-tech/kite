// Company settings → AI services (decision models, fast responses): turn on
// the decision model (it picks who answers an "ask anyone" line,
// `rust_org_ask`; the Ask bar is Brain now and no longer sends one) and the experimental fast responses (a one-line
// acknowledgement in a conversation), choose their models, run each test, and
// read the recent calls. Rust decides what's allowed and records every call
// (`rust_org_ai_settings`, `rust_org_test_decision_model`, `rust_org_ai_history`, …).

import { useEffect, useState } from 'react';
import { FlaskConical, Save } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { aiHistory, aiSettings, listFlags, orgErrorMessage, setAiSettings, testDecisionModel, testFastResponse } from '../../lib/org-api';
import type { AiSettings, AiInvocation } from '../../types/org';
import { ago, Button, ErrorNote, inputFull } from './ui';

const STATUS_CLS = { ok: 'text-success', failed: 'text-error', skipped: 'text-muted-foreground' } as const;

function History({ rows }: { rows: AiInvocation[] }) {
  if (rows.length === 0) return <p className="text-[11px] text-muted-foreground">No calls yet.</p>;
  return (
    <ul className="space-y-1 max-h-40 overflow-y-auto">
      {rows.map((r) => (
        <li key={r.id} className="text-[11px]">
          <span className={STATUS_CLS[r.status]}>{r.status}</span>
          <span className="text-muted-foreground">
            {' '}
            · {r.feature} · {r.model ?? 'default model'} · {r.durationMs} ms · {ago(r.createdAt)}
          </span>
          {(r.outcome || r.error) && <p className={cn('truncate', r.error ? 'text-error' : 'text-foreground')}>{r.error ?? r.outcome}</p>}
        </li>
      ))}
    </ul>
  );
}

/** The AI services form for one company. */
export function AiServices({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => aiSettings(orgId), [orgId]);
  const decisions = useOrgData(() => aiHistory(orgId, 'decision'), [orgId]);
  const fast = useOrgData(() => aiHistory(orgId, 'fast'), [orgId]);
  const flags = useOrgData(() => listFlags(), []);
  const [form, setForm] = useState<AiSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (saved.data) setForm(saved.data);
  }, [saved.data]);
  if (!form) return <ErrorNote message={saved.error} />;
  const fastFlag = flags.data?.some((f) => f.id === 'experimental.fast-responses' && f.enabled) ?? false;
  const dirty = JSON.stringify(form) !== JSON.stringify(saved.data);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
      decisions.reload();
      fast.reload();
    }
  };
  const set = (patch: Partial<AiSettings>) => setForm({ ...form, ...patch });

  return (
    <div className="space-y-4 text-[12px]">
      <section className="space-y-2">
        <label className="flex items-center gap-2 text-foreground">
          <input type="checkbox" checked={form.decisionEnabled} onChange={(e) => set({ decisionEnabled: e.target.checked })} /> Decision model
        </label>
        <p className="text-[11px] text-muted-foreground">A quick model for small choices. It picks who answers an "ask anyone" line sent to the company (the Ask bar is Brain now, so the app itself no longer sends one); if it fails, the lead answers. Uses your agent CLI's sign-in.</p>
        <div className="flex gap-2">
          <input className={cn(inputFull, 'w-40')} placeholder="model (e.g. haiku)" value={form.decisionModel ?? ''} onChange={(e) => set({ decisionModel: e.target.value || null })} />
          <label className="flex items-center gap-1.5 text-muted-foreground">
            <input type="checkbox" checked={form.decisionBackground} onChange={(e) => set({ decisionBackground: e.target.checked })} /> Allow background use
          </label>
        </div>
        <Button kind="ghost" disabled={busy || dirty || !saved.data?.decisionEnabled} onClick={() => act(() => testDecisionModel(orgId))} title={dirty ? 'Save first' : undefined}>
          <FlaskConical size={12} /> Test
        </Button>
        <History rows={decisions.data ?? []} />
      </section>

      <section className="space-y-2 border-t border-border pt-3">
        <label className="flex items-center gap-2 text-foreground">
          <input type="checkbox" checked={form.fastEnabled} onChange={(e) => set({ fastEnabled: e.target.checked })} /> Fast responses <span className="text-[11px] uppercase tracking-wide text-muted-foreground">experimental</span>
        </label>
        <p className="text-[11px] text-muted-foreground">
          When you message an agent, a one-line acknowledgement appears while it works. It's a receipt, not an answer, and the agent never sees it.
          {!fastFlag && ' Also turn on "Fast responses" in Settings → Experimental.'}
        </p>
        <input className={cn(inputFull, 'w-40')} placeholder="model (e.g. haiku)" value={form.fastModel ?? ''} onChange={(e) => set({ fastModel: e.target.value || null })} />
        <Button kind="ghost" disabled={busy || dirty || !saved.data?.fastEnabled || !fastFlag} onClick={() => act(() => testFastResponse(orgId))}>
          <FlaskConical size={12} /> Test
        </Button>
        <History rows={fast.data ?? []} />
      </section>

      <ErrorNote message={error} />
      <Button kind="primary" disabled={busy || !dirty} onClick={() => act(() => setAiSettings(orgId, form).then(saved.reload))}>
        <Save size={12} /> Save
      </Button>
    </div>
  );
}
