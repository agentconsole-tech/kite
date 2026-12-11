// Work → Flows: chains of HTTP requests with contracts, run by hand or on a schedule. Rust checks,
// sends and judges them; this page edits them and shows how they went. Runs keep only names,
// statuses, timings and what failed, so there's no answer body here to show.

import { useState } from 'react';
import { Activity, Pencil, Play, Plus, Trash2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { createFlow, deleteFlow, flowRuns, listFlows, listSecrets, mapView, orgErrorMessage, runFlow, updateFlow } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Recurrence } from '../../types/agent';
import type { FieldCheck, Flow, FlowAuth, FlowInput, FlowStep, MapNode } from '../../types/org';
import { ago, Button, Empty, ErrorNote, inputCls, inputFull } from './ui';
import { cn } from '../../lib/cn';

const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'];
const SCHEDULES: { label: string; value: Recurrence | null }[] = [
  { label: 'Only when I run it', value: null },
  { label: 'Every hour', value: { kind: 'everyHours', hours: 1 } },
  { label: 'Every 6 hours', value: { kind: 'everyHours', hours: 6 } },
  { label: 'Every day at 9:00', value: { kind: 'daily', hour: 9, minute: 0 } },
];
const STATUS_WORD: Record<Flow['status'], { word: string; cls: string }> = {
  never: { word: 'Not run yet', cls: 'text-muted-foreground' },
  passed: { word: 'Passing', cls: 'text-success' },
  failed: { word: 'Failing', cls: 'text-error' },
};

const blankStep = (): FlowStep => ({ name: '', method: 'GET', url: '', headers: [], body: null, auth: { kind: 'none' }, extract: [], expect: { status: null, maxMs: null, fields: [] } });

/** `path: type` per line, or `path = json` to require an exact value. */
const fieldsText = (f: FieldCheck[]) => f.map((c) => (c.rule.kind === 'equals' ? `${c.path} = ${JSON.stringify(c.rule.value)}` : `${c.path}: ${c.rule.kind}`)).join('\n');
function parseFields(text: string): FieldCheck[] {
  return text.split('\n').map((l) => l.trim()).filter(Boolean).map((l) => {
    const eq = l.indexOf(' = ');
    if (eq > 0) {
      const raw = l.slice(eq + 3).trim();
      let value: unknown = raw;
      try {
        value = JSON.parse(raw);
      } catch {
        // A bare word is compared as text.
      }
      return { path: l.slice(0, eq).trim(), rule: { kind: 'equals', value } };
    }
    const [path, kind] = l.split(':').map((s) => s.trim());
    return { path, rule: { kind: (kind || 'exists').toLowerCase() } } as FieldCheck;
  });
}

function StepEditor({ step, index, secrets, routes, onChange, onRemove }: { step: FlowStep; index: number; secrets: string[]; routes: { method: string; path: string }[]; onChange: (s: FlowStep) => void; onRemove: () => void }) {
  const [base, setBase] = useState('');
  const [fields, setFields] = useState(fieldsText(step.expect.fields));
  const set = (p: Partial<FlowStep>) => onChange({ ...step, ...p });
  const setAuthKind = (kind: string) => {
    const secret = secrets[0] ?? '';
    const auth: FlowAuth = kind === 'bearer' ? { kind, secret } : kind === 'basic' ? { kind, username: '', secret } : kind === 'apiKey' ? { kind, header: 'x-api-key', secret } : { kind: 'none' };
    set({ auth });
  };
  return (
    <div className="border border-border rounded-md p-3 space-y-2 text-[12px]">
      <div className="flex items-center gap-2">
        <span className="text-muted-foreground w-5">{index + 1}.</span>
        <input className={inputFull} value={step.name} onChange={(e) => set({ name: e.target.value })} placeholder="Step name, like Log in" aria-label="Step name" />
        <Button kind="ghost" className="px-2 py-1" aria-label={`Remove step ${index + 1}`} onClick={onRemove}><Trash2 size={12} /></Button>
      </div>
      <div className="flex items-center gap-2">
        <select className={cn(inputCls, 'w-24')} value={step.method} onChange={(e) => set({ method: e.target.value })} aria-label="Method">
          {METHODS.map((m) => <option key={m}>{m}</option>)}
        </select>
        <input className={cn(inputFull, 'font-mono')} value={step.url} onChange={(e) => set({ url: e.target.value })} placeholder="https://api.example.com/users/{{id}}" aria-label="URL" />
      </div>
      {routes.length > 0 && (
        <div className="flex items-center gap-2">
          <input className={cn(inputCls, 'w-64 font-mono')} value={base} onChange={(e) => setBase(e.target.value)} placeholder="https://your-api.example.com" aria-label="Base URL for a route" />
          <select className={inputFull} value="" onChange={(e) => {
            const r = routes[Number(e.target.value)];
            if (r) set({ method: r.method === 'ANY' ? 'GET' : r.method, url: `${base.replace(/\/$/, '')}${r.path}`, name: step.name || `${r.method} ${r.path}` });
          }} aria-label="Use a route from the Map">
            <option value="">Use a route from the Map…</option>
            {routes.map((r, i) => <option key={`${r.method} ${r.path}`} value={i}>{r.method} {r.path}</option>)}
          </select>
        </div>
      )}
      <div className="flex items-center gap-2">
        <select className={cn(inputCls, 'w-32')} value={step.auth.kind} onChange={(e) => setAuthKind(e.target.value)} aria-label="Sign-in">
          <option value="none">No sign-in</option>
          <option value="bearer">Bearer token</option>
          <option value="basic">Basic</option>
          <option value="apiKey">API key</option>
        </select>
        {step.auth.kind === 'basic' && <input className={cn(inputCls, 'w-32')} value={step.auth.username} onChange={(e) => set({ auth: { ...(step.auth as Extract<FlowAuth, { kind: 'basic' }>), username: e.target.value } })} placeholder="Username" aria-label="Username" />}
        {step.auth.kind === 'apiKey' && <input className={cn(inputCls, 'w-32 font-mono')} value={step.auth.header} onChange={(e) => set({ auth: { ...(step.auth as Extract<FlowAuth, { kind: 'apiKey' }>), header: e.target.value } })} aria-label="Header name" />}
        {step.auth.kind !== 'none' && (
          <select className={inputFull} value={step.auth.secret} onChange={(e) => set({ auth: { ...step.auth, secret: e.target.value } as FlowAuth })} aria-label="Secret">
            {secrets.length === 0 && <option value="">Add one in Org → Secrets first</option>}
            {secrets.map((s) => <option key={s}>{s}</option>)}
          </select>
        )}
      </div>
      {!['GET', 'HEAD', 'OPTIONS'].includes(step.method) && <textarea className={cn(inputFull, 'font-mono')} rows={2} value={step.body ?? ''} onChange={(e) => set({ body: e.target.value || null })} placeholder="Body" aria-label="Body" />}
      <div className="grid grid-cols-2 gap-2">
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">A good answer has (one per line: <code>id: string</code>, <code>state = "ok"</code>)</span>
          <textarea className={cn(inputFull, 'font-mono')} rows={2} value={fields} onChange={(e) => { setFields(e.target.value); set({ expect: { ...step.expect, fields: parseFields(e.target.value) } }); }} aria-label="Fields to check" />
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Keep for later steps (one per line: <code>id = data.id</code>)</span>
          <textarea className={cn(inputFull, 'font-mono')} rows={2} defaultValue={step.extract.map((e) => `${e.var} = ${e.path}`).join('\n')} onChange={(e) => set({ extract: e.target.value.split('\n').map((l) => l.split('=').map((s) => s.trim())).filter((p) => p[0] && p[1]).map(([v, path]) => ({ var: v, path })) })} aria-label="Values to keep" />
        </label>
      </div>
      <div className="flex items-center gap-3">
        <label className="flex items-center gap-1.5 text-muted-foreground">Status
          <input className={cn(inputCls, 'w-20')} type="number" value={step.expect.status ?? ''} onChange={(e) => set({ expect: { ...step.expect, status: e.target.value ? Number(e.target.value) : null } })} placeholder="2xx" aria-label="Expected status" />
        </label>
        <label className="flex items-center gap-1.5 text-muted-foreground">Within
          <input className={cn(inputCls, 'w-24')} type="number" value={step.expect.maxMs ?? ''} onChange={(e) => set({ expect: { ...step.expect, maxMs: e.target.value ? Number(e.target.value) : null } })} placeholder="any" aria-label="Time limit in milliseconds" /> ms
        </label>
      </div>
    </div>
  );
}

function FlowForm({ orgId, flow, onDone }: { orgId: string; flow: Flow | null; onDone: () => void }) {
  const secrets = useOrgData(() => listSecrets(orgId), [orgId]);
  const map = useOrgData(() => mapView(orgId), [orgId]);
  const [name, setName] = useState(flow?.name ?? '');
  const [steps, setSteps] = useState<FlowStep[]>(flow?.steps ?? [blankStep()]);
  const [schedule, setSchedule] = useState(() => Math.max(0, SCHEDULES.findIndex((s) => JSON.stringify(s.value) === JSON.stringify(flow?.recurrence ?? null))));
  const [allowWrites, setAllowWrites] = useState(flow?.allowWrites ?? false);
  const key = (repo: string | null, node: string | null) => (repo && node ? `${repo}#${node}` : '');
  const [fromKey, setFromKey] = useState(key(flow?.repoPath ?? null, flow?.fromNode ?? null));
  const [toKey, setToKey] = useState(key(flow?.repoPath ?? null, flow?.toNode ?? null));
  const [error, setError] = useState<string | null>(null);
  const nodes: MapNode[] = map.data?.nodes ?? [];
  const to = nodes.find((n) => n.key === toKey);
  const from = nodes.find((n) => n.key === fromKey);
  const save = () => {
    const input: FlowInput = { name, kind: flow?.kind ?? 'check', repoPath: to?.repoPath ?? null, fromNode: to && from?.repoPath === to.repoPath ? from.id : null, toNode: to?.id ?? null, steps, recurrence: SCHEDULES[schedule].value, allowWrites };
    (flow ? updateFlow(flow.id, input) : createFlow(orgId, input)).then(onDone).catch((e) => setError(orgErrorMessage(e)));
  };
  return (
    <div className="space-y-3 border border-border rounded-md p-4 text-[12px]">
      <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="Name, like Sign-in works" aria-label="Flow name" />
      <div className="flex items-center gap-2">
        <select className={inputFull} value={fromKey} onChange={(e) => setFromKey(e.target.value)} aria-label="From">
          <option value="">From nothing on the Map</option>
          {nodes.map((n) => <option key={n.key} value={n.key}>{n.label}</option>)}
        </select>
        <span className="text-muted-foreground">→</span>
        <select className={inputFull} value={toKey} onChange={(e) => setToKey(e.target.value)} aria-label="Checks">
          <option value="">Checks nothing on the Map</option>
          {nodes.map((n) => <option key={n.key} value={n.key}>{n.label}</option>)}
        </select>
      </div>
      {steps.map((s, i) => (
        <StepEditor key={i} step={s} index={i} secrets={(secrets.data ?? []).map((x) => x.name)} routes={to?.routes ?? []} onChange={(n) => setSteps(steps.map((x, j) => (j === i ? n : x)))} onRemove={() => setSteps(steps.filter((_, j) => j !== i))} />
      ))}
      <Button kind="ghost" onClick={() => setSteps([...steps, blankStep()])}><Plus size={12} /> Add a step</Button>
      <div className="flex items-center gap-3">
        <select className={cn(inputCls, 'w-48')} value={schedule} onChange={(e) => setSchedule(Number(e.target.value))} aria-label="Schedule">
          {SCHEDULES.map((s, i) => <option key={s.label} value={i}>{s.label}</option>)}
        </select>
        <label className="flex items-center gap-1.5 text-muted-foreground">
          <input type="checkbox" checked={allowWrites} onChange={(e) => setAllowWrites(e.target.checked)} /> May write on a schedule
        </label>
        <span className="flex-1" />
        <Button kind="primary" onClick={save} disabled={!name.trim()}>Save</Button>
        <Button kind="ghost" onClick={onDone}>Cancel</Button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

function RunHistory({ id }: { id: string }) {
  const runs = useOrgData(() => flowRuns(id), [id]);
  if (runs.data && runs.data.length === 0) return <p className="text-[11px] text-muted-foreground">No runs yet.</p>;
  return (
    <ul className="space-y-2 pt-1 text-[11px]">
      {(runs.data ?? []).map((r) => (
        <li key={r.id}>
          <p className={r.passed ? 'text-muted-foreground' : 'text-error'}>{ago(r.createdAt)} · {r.trigger === 'schedule' ? 'on schedule' : 'by hand'} · {r.passed ? 'passed' : 'failed'}</p>
          {r.steps.map((s, i) => (
            <p key={i} className="text-muted-foreground pl-3">
              {s.name || `Step ${i + 1}`}: {s.status ?? 'no answer'}{s.status != null ? ` in ${s.ms} ms` : ''}{s.failures.length > 0 ? ` · ${s.failures.join('; ')}` : ''}
            </p>
          ))}
        </li>
      ))}
    </ul>
  );
}

/** Work → Flows: list, run, edit, history. */
export function FlowsSection({ orgId }: { orgId: string }) {
  const flows = useOrgData(() => listFlows(orgId), [orgId]);
  const openTask = useOrgUiStore((s) => s.openTask);
  const [editing, setEditing] = useState<Flow | 'new' | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [running, setRunning] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = (id: string) => {
    setRunning(id);
    runFlow(id)
      .then(() => {
        setError(null);
        setOpen(id);
        flows.reload();
      })
      .catch((e) => setError(orgErrorMessage(e)))
      .finally(() => setRunning(null));
  };
  const list = flows.data ?? [];
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground flex-1">Flows</h1>
        <Button kind="primary" onClick={() => setEditing('new')}><Plus size={13} /> New flow</Button>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-3 max-w-4xl">
        <ErrorNote message={error ?? flows.error} />
        {editing && <FlowForm orgId={orgId} flow={editing === 'new' ? null : editing} onDone={() => { setEditing(null); flows.reload(); }} />}
        {flows.data && list.length === 0 && !editing && <Empty>A flow is a chain of requests with a contract: log in, use the token, check the answer. Run it by hand or on a schedule. It runs no agent, so it costs nothing.</Empty>}
        {list.map((f) => (
          <div key={f.id} className="border-b border-border/60 py-2.5 text-[12px]">
            <div className="flex items-center gap-3">
              <Activity size={14} className="text-muted-foreground shrink-0" />
              <button className="flex-1 min-w-0 text-left" onClick={() => setOpen(open === f.id ? null : f.id)}>
                <p className="text-[13px] text-foreground truncate">{f.name}</p>
                <p className="text-[11px] text-muted-foreground truncate">
                  {f.steps.length} step{f.steps.length === 1 ? '' : 's'}{f.kind === 'vendor' ? ' · vendor status' : ''} · {f.nextRunAt ? 'on a schedule' : 'by hand'}{f.lastRunAt ? ` · last run ${ago(f.lastRunAt)}` : ''}
                </p>
              </button>
              <span className={STATUS_WORD[f.status].cls}>{STATUS_WORD[f.status].word}{f.failuresInARow > 1 ? ` (${f.failuresInARow} in a row)` : ''}</span>
              {f.openTaskId && <Button kind="ghost" className="px-2 py-1" onClick={() => openTask(f.openTaskId)}>Task</Button>}
              <Button kind="ghost" className="px-2 py-1" aria-label={`Run ${f.name}`} disabled={running === f.id} onClick={() => run(f.id)}><Play size={12} /></Button>
              <Button kind="ghost" className="px-2 py-1" aria-label={`Edit ${f.name}`} onClick={() => setEditing(f)}><Pencil size={12} /></Button>
              <Button kind="ghost" className="px-2 py-1" aria-label={`Delete ${f.name}`} onClick={() => deleteFlow(f.id).then(flows.reload).catch((e) => setError(orgErrorMessage(e)))}><Trash2 size={12} /></Button>
            </div>
            {open === f.id && <RunHistory id={f.id} />}
          </div>
        ))}
      </div>
    </div>
  );
}
