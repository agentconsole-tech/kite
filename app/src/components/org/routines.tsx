// Routines (Company → Work → Routines): repeatable work for an agent. A list
// grouped by folder on the left; the selected routine on the right with
// Definition, Schedules, Webhooks, Run now, History and Revisions. Rust syncs variables
// to the `{{placeholders}}`, describes schedules, checks inputs and decides
// overlap and missed firings (org-core routines); this only collects input.

import { useEffect, useMemo, useState } from 'react';
import { Archive, CalendarClock, Copy, KeyRound, Pause, Play, Plus, RotateCcw, Trash2, Webhook } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  addRoutineTrigger,
  createRoutine,
  createWebhook,
  deleteWebhook,
  listWebhooks,
  rotateWebhook,
  setWebhookEnabled,
  deleteRoutineTrigger,
  describeSchedule,
  getRoutine,
  listAgents,
  listProjects,
  listRoutines,
  orgErrorMessage,
  restoreRoutineRevision,
  routineRevisions,
  routineRuns,
  routineVariables,
  runRoutine,
  setRoutineStatus,
  updateRoutine,
  updateRoutineTrigger,
} from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Recurrence, Weekday } from '../../types/agent';
import type { Routine, RoutineDef, RoutineRunStatus, RoutineVariable, SchedulePreview, VariableType, WebhookSecret, WebhookSigning } from '../../types/org';
import { agentName, ago, Button, Empty, ErrorNote, inputCls, inputFull, Pill, TaskStatusPill } from './ui';

const RUN_STATUS: Record<RoutineRunStatus, { label: string; tone: 'success' | 'info' | 'muted' | 'error' }> = {
  task_created: { label: 'Task created', tone: 'success' },
  coalesced: { label: 'Linked to open task', tone: 'info' },
  skipped: { label: 'Skipped', tone: 'muted' },
  failed: { label: 'Failed', tone: 'error' },
};

const OVERLAP: { value: RoutineDef['concurrencyPolicy']; label: string }[] = [
  { value: 'coalesce_if_active', label: 'Link to the open task' },
  { value: 'skip_if_active', label: 'Skip this run' },
  { value: 'always_enqueue', label: 'Create another task' },
];
const MISSED: { value: RoutineDef['catchUpPolicy']; label: string }[] = [
  { value: 'skip_missed', label: 'Run once' },
  { value: 'enqueue_missed_with_cap', label: 'Run each missed time (max 25)' },
];
const TYPES: VariableType[] = ['text', 'textarea', 'number', 'boolean', 'select', 'date'];
const WEEKDAYS: Weekday[] = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

const label = 'block text-[11px] text-muted-foreground mb-1';

/** A blank definition for a new routine. */
function emptyDef(): RoutineDef {
  return {
    title: '',
    description: null,
    assigneeAgentId: null,
    projectId: null,
    goalId: null,
    priority: 'medium',
    concurrencyPolicy: 'coalesce_if_active',
    catchUpPolicy: 'skip_missed',
    variables: [],
    folder: null,
  };
}

/** Just the editable fields of a routine. */
function defOf(r: Routine): RoutineDef {
  const { title, description, assigneeAgentId, projectId, goalId, priority, concurrencyPolicy, catchUpPolicy, variables, folder } = r;
  return { title, description, assigneeAgentId, projectId, goalId, priority, concurrencyPolicy, catchUpPolicy, variables, folder };
}

function useAct() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, act };
}

/** Title, request, agent, policies and variables. Saves as a new revision (or creates). */
function DefinitionEditor({ orgId, routine, onCreated }: { orgId: string; routine: Routine | null; onCreated: (id: string) => void }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const [def, setDef] = useState<RoutineDef>(() => (routine ? defOf(routine) : emptyDef()));
  const { busy, error, act } = useAct();
  const set = (patch: Partial<RoutineDef>) => setDef((d) => ({ ...d, ...patch }));

  // Rust keeps the variable list in step with the placeholders.
  useEffect(() => {
    const t = setTimeout(() => {
      routineVariables(def.title, def.description, def.variables)
        .then((variables) => setDef((d) => (JSON.stringify(d.variables) === JSON.stringify(variables) ? d : { ...d, variables })))
        .catch(() => {});
    }, 250);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [def.title, def.description]);

  const setVar = (i: number, patch: Partial<RoutineVariable>) => set({ variables: def.variables.map((v, j) => (j === i ? { ...v, ...patch } : v)) });
  const save = () =>
    act(async () => {
      if (routine) await updateRoutine(routine.id, def, routine.revision);
      else onCreated((await createRoutine(orgId, def)).id);
    });

  return (
    <div className="space-y-3 max-w-2xl">
      <label className="block">
        <span className={label}>Task title (use {'{{name}}'} for inputs; {'{{date}}'} and {'{{timestamp}}'} are built in)</span>
        <input className={inputFull} value={def.title} onChange={(e) => set({ title: e.target.value })} placeholder="Weekly dependency audit for {{repo}}" />
      </label>
      <label className="block">
        <span className={label}>Request</span>
        <textarea
          className={cn(inputFull, 'min-h-[90px]')}
          value={def.description ?? ''}
          onChange={(e) => set({ description: e.target.value || null })}
          placeholder="What the agent should do each time."
        />
      </label>
      <div className="grid grid-cols-2 gap-3">
        <label className="block">
          <span className={label}>Agent</span>
          <select className={inputFull} value={def.assigneeAgentId ?? ''} onChange={(e) => set({ assigneeAgentId: e.target.value || null })}>
            <option value="">Unassigned (task goes to the backlog)</option>
            {(agents.data ?? [])
              .filter((a) => a.status !== 'terminated')
              .map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
          </select>
        </label>
        <label className="block">
          <span className={label}>Project</span>
          <select className={inputFull} value={def.projectId ?? ''} onChange={(e) => set({ projectId: e.target.value || null })}>
            <option value="">None</option>
            {(projects.data ?? []).map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>
        <label className="block">
          <span className={label}>If the last task is still open</span>
          <select className={inputFull} value={def.concurrencyPolicy} onChange={(e) => set({ concurrencyPolicy: e.target.value as RoutineDef['concurrencyPolicy'] })}>
            {OVERLAP.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
        <label className="block">
          <span className={label}>Times missed while Kite was closed</span>
          <select className={inputFull} value={def.catchUpPolicy} onChange={(e) => set({ catchUpPolicy: e.target.value as RoutineDef['catchUpPolicy'] })}>
            {MISSED.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
        <label className="block">
          <span className={label}>Priority</span>
          <select className={inputFull} value={def.priority} onChange={(e) => set({ priority: e.target.value as RoutineDef['priority'] })}>
            {['critical', 'high', 'medium', 'low'].map((p) => (
              <option key={p} value={p}>
                {p[0].toUpperCase() + p.slice(1)}
              </option>
            ))}
          </select>
        </label>
        <label className="block">
          <span className={label}>Folder</span>
          <input className={inputFull} value={def.folder ?? ''} onChange={(e) => set({ folder: e.target.value || null })} placeholder="e.g. Maintenance" />
        </label>
      </div>
      {def.variables.length > 0 && (
        <div className="space-y-2">
          <p className={label}>Inputs</p>
          {def.variables.map((v, i) => (
            <div key={v.name} className="grid grid-cols-[110px_1fr_110px_1fr_auto] gap-2 items-center">
              <span className="font-mono text-[12px] text-foreground truncate">{v.name}</span>
              <input className={inputFull} value={v.label ?? ''} onChange={(e) => setVar(i, { label: e.target.value || null })} placeholder="Label" />
              <select className={inputFull} value={v.type} onChange={(e) => setVar(i, { type: e.target.value as VariableType })}>
                {TYPES.map((t) => (
                  <option key={t} value={t}>
                    {t}
                  </option>
                ))}
              </select>
              {v.type === 'select' ? (
                <input
                  className={inputFull}
                  value={v.options.join(', ')}
                  onChange={(e) => setVar(i, { options: e.target.value.split(',').map((o) => o.trim()).filter(Boolean) })}
                  placeholder="Options, comma separated"
                />
              ) : (
                <input
                  className={inputFull}
                  value={typeof v.defaultValue === 'string' ? v.defaultValue : v.defaultValue == null ? '' : String(v.defaultValue)}
                  onChange={(e) => setVar(i, { defaultValue: e.target.value || null })}
                  placeholder="Default (used by schedules)"
                />
              )}
              <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
                <input type="checkbox" checked={v.required} onChange={(e) => setVar(i, { required: e.target.checked })} /> Required
              </label>
            </div>
          ))}
        </div>
      )}
      <ErrorNote message={error} />
      <Button kind="primary" disabled={busy || !def.title.trim()} onClick={save}>
        {routine ? `Save (revision ${routine.revision + 1})` : 'Create routine'}
      </Button>
    </div>
  );
}

/** Pick a schedule; Rust describes it and computes its next time. */
function RecurrenceEditor({ onAdd }: { onAdd: (r: Recurrence) => Promise<boolean> }) {
  const [kind, setKind] = useState<Recurrence['kind']>('weekdays');
  const [time, setTime] = useState('09:00');
  const [weekday, setWeekday] = useState<Weekday>('Mon');
  const [hours, setHours] = useState(6);
  const [at, setAt] = useState('');
  const [preview, setPreview] = useState<SchedulePreview | null>(null);
  const [error, setError] = useState<string | null>(null);

  const recurrence = useMemo((): Recurrence | null => {
    const [h, m] = time.split(':').map(Number);
    switch (kind) {
      case 'once':
        return at ? { kind: 'once', at: new Date(at).toISOString() } : null;
      case 'daily':
        return { kind: 'daily', hour: h, minute: m };
      case 'weekdays':
        return { kind: 'weekdays', hour: h, minute: m };
      case 'weekly':
        return { kind: 'weekly', weekday, hour: h, minute: m };
      case 'everyHours':
        return { kind: 'everyHours', hours };
    }
  }, [kind, time, weekday, hours, at]);

  useEffect(() => {
    if (!recurrence) return setPreview(null);
    describeSchedule(recurrence)
      .then((p) => {
        setPreview(p);
        setError(null);
      })
      .catch((e) => {
        setPreview(null);
        setError(orgErrorMessage(e));
      });
  }, [recurrence]);

  return (
    <div className="rounded-lg border border-border p-3 space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <select className={cn(inputCls, 'w-36')} value={kind} onChange={(e) => setKind(e.target.value as Recurrence['kind'])} aria-label="Repeats">
          <option value="weekdays">Weekdays</option>
          <option value="daily">Every day</option>
          <option value="weekly">Weekly</option>
          <option value="everyHours">Every N hours</option>
          <option value="once">Once</option>
        </select>
        {kind === 'weekly' && (
          <select className={cn(inputCls, 'w-24')} value={weekday} onChange={(e) => setWeekday(e.target.value as Weekday)} aria-label="Day">
            {WEEKDAYS.map((d) => (
              <option key={d}>{d}</option>
            ))}
          </select>
        )}
        {kind === 'everyHours' ? (
          <input className={cn(inputCls, 'w-20')} type="number" min={1} max={168} value={hours} onChange={(e) => setHours(Number(e.target.value))} aria-label="Hours" />
        ) : kind === 'once' ? (
          <input className={cn(inputCls, 'w-56')} type="datetime-local" value={at} onChange={(e) => setAt(e.target.value)} aria-label="When" />
        ) : (
          <input className={cn(inputCls, 'w-32')} type="time" value={time} onChange={(e) => setTime(e.target.value)} aria-label="Time" />
        )}
        <Button kind="primary" disabled={!recurrence || !preview?.nextRunAt} onClick={() => recurrence && onAdd(recurrence)}>
          <Plus size={12} /> Add schedule
        </Button>
      </div>
      {preview && (
        <p className="text-[11px] text-muted-foreground">
          {preview.description}
          {preview.nextRunAt ? ` · next ${new Date(preview.nextRunAt).toLocaleString()}` : ' · already passed'}
        </p>
      )}
      <ErrorNote message={error} />
      <p className="text-[11px] text-muted-foreground">Schedules run while Kite is open, in your local time.</p>
    </div>
  );
}

function Schedules({ routine }: { routine: Routine }) {
  const { busy, error, act } = useAct();
  return (
    <div className="space-y-3 max-w-2xl">
      {routine.triggers.length === 0 && <Empty>No schedules yet. Add one below, or use Run now.</Empty>}
      <ul className="space-y-2">
        {routine.triggers.map((t) => (
          <li key={t.id} className="flex items-center gap-3 rounded-lg border border-border px-3 py-2 text-[12px]">
            <CalendarClock size={14} className="text-muted-foreground shrink-0" />
            <div className="flex-1 min-w-0">
              <p className="text-foreground">{t.description}</p>
              <p className="text-[11px] text-muted-foreground">
                {t.enabled && routine.status === 'active' && t.nextRunAt ? `Next ${ago(t.nextRunAt)}` : t.enabled ? 'Not scheduled' : 'Off'}
                {t.lastFiredAt && ` · last ${ago(t.lastFiredAt)}${t.lastResult ? ` (${RUN_STATUS[t.lastResult].label.toLowerCase()})` : ''}`}
              </p>
            </div>
            <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
              <input type="checkbox" disabled={busy} checked={t.enabled} onChange={(e) => act(() => updateRoutineTrigger(t.id, e.target.checked, null))} /> On
            </label>
            <button aria-label="Delete schedule" disabled={busy} onClick={() => act(() => deleteRoutineTrigger(t.id))} className="p-1 rounded hover:bg-surface-hover text-error">
              <Trash2 size={13} />
            </button>
          </li>
        ))}
      </ul>
      <RecurrenceEditor onAdd={(r) => act(() => addRoutineTrigger(routine.id, r))} />
      <ErrorNote message={error} />
    </div>
  );
}

function RunNow({ routine }: { routine: Routine }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const [values, setValues] = useState<Record<string, unknown>>({});
  const [last, setLast] = useState<string | null>(null);
  const { busy, error, act } = useAct();
  return (
    <div className="space-y-3 max-w-xl">
      {routine.variables.map((v) => (
        <label key={v.name} className="block">
          <span className={label}>
            {v.label ?? v.name}
            {v.required ? '' : ' (optional)'}
          </span>
          {v.type === 'select' ? (
            <select className={inputFull} value={String(values[v.name] ?? v.defaultValue ?? '')} onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}>
              <option value="">Choose…</option>
              {v.options.map((o) => (
                <option key={o}>{o}</option>
              ))}
            </select>
          ) : v.type === 'boolean' ? (
            <select className={inputFull} value={String(values[v.name] ?? v.defaultValue ?? '')} onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}>
              <option value="">Choose…</option>
              <option value="true">Yes</option>
              <option value="false">No</option>
            </select>
          ) : v.type === 'textarea' ? (
            <textarea className={cn(inputFull, 'min-h-[64px]')} value={String(values[v.name] ?? '')} onChange={(e) => setValues({ ...values, [v.name]: e.target.value })} />
          ) : (
            <input
              className={inputFull}
              type={v.type === 'date' ? 'date' : v.type === 'number' ? 'number' : 'text'}
              value={String(values[v.name] ?? '')}
              placeholder={v.defaultValue == null ? '' : `Default: ${String(v.defaultValue)}`}
              onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}
            />
          )}
        </label>
      ))}
      <ErrorNote message={error} />
      <div className="flex items-center gap-2">
        <Button
          kind="primary"
          disabled={busy || routine.status === 'archived'}
          onClick={() =>
            act(async () => {
              const run = await runRoutine(routine.id, values);
              setLast(run.taskId ? `${RUN_STATUS[run.status].label}: ${run.taskIdentifier}` : RUN_STATUS[run.status].label);
            })
          }
        >
          <Play size={12} /> Run now
        </Button>
        {last && <span className="text-[12px] text-muted-foreground">{last}</span>}
        {routine.lastRun?.taskId && (
          <button className="text-[12px] text-accent hover:underline" onClick={() => openTask(routine.lastRun!.taskId)}>
            Open {routine.lastRun.taskIdentifier}
          </button>
        )}
      </div>
    </div>
  );
}

function History({ routineId }: { routineId: string }) {
  const runs = useOrgData(() => routineRuns(routineId, 100), [routineId]);
  const openTask = useOrgUiStore((s) => s.openTask);
  if ((runs.data ?? []).length === 0) return <Empty>No runs yet.</Empty>;
  return (
    <table className="w-full text-[12px]">
      <thead>
        <tr className="text-left text-muted-foreground border-b border-border">
          <th className="py-2 font-normal">When</th>
          <th className="py-2 font-normal">From</th>
          <th className="py-2 font-normal">Result</th>
          <th className="py-2 font-normal">Task</th>
          <th className="py-2 font-normal">Note</th>
        </tr>
      </thead>
      <tbody>
        {runs.data!.map((r) => (
          <tr key={r.id} className="border-b border-border/60 align-top">
            <td className="py-2 text-muted-foreground whitespace-nowrap">{ago(r.triggeredAt)}</td>
            <td className="py-2 text-muted-foreground">{r.source === 'schedule' ? 'Schedule' : r.source === 'webhook' ? 'Webhook' : 'Run now'}</td>
            <td className="py-2">
              <Pill icon={CalendarClock} label={RUN_STATUS[r.status].label} tone={RUN_STATUS[r.status].tone} />
            </td>
            <td className="py-2">
              {r.taskId ? (
                <button className="flex items-center gap-2 hover:underline" onClick={() => openTask(r.taskId)}>
                  <span className="font-mono text-muted-foreground">{r.taskIdentifier}</span>
                  {r.taskStatus && <TaskStatusPill status={r.taskStatus} />}
                </button>
              ) : (
                <span className="text-muted-foreground">—</span>
              )}
            </td>
            <td className="py-2 text-muted-foreground">{r.reason ?? ''}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Revisions({ routine }: { routine: Routine }) {
  const revs = useOrgData(() => routineRevisions(routine.id), [routine.id, routine.revision]);
  const { busy, error, act } = useAct();
  return (
    <div className="space-y-2 max-w-2xl">
      <ErrorNote message={error} />
      {(revs.data ?? []).map((r) => (
        <div key={r.id} className="flex items-center gap-3 rounded-lg border border-border px-3 py-2 text-[12px]">
          <span className="font-mono text-muted-foreground">#{r.revision}</span>
          <span className="flex-1 truncate text-foreground">{r.snapshot.title}</span>
          <span className="text-muted-foreground">
            {r.restoredFrom ? `restored from #${r.restoredFrom} · ` : ''}
            {ago(r.createdAt)}
          </span>
          {r.revision !== routine.revision && (
            <Button kind="ghost" disabled={busy} onClick={() => act(() => restoreRoutineRevision(routine.id, r.revision))}>
              <RotateCcw size={12} /> Restore
            </Button>
          )}
        </div>
      ))}
    </div>
  );
}

const SIGNING_LABEL: Record<WebhookSigning, string> = { hmac: 'Signed (HMAC with timestamp)', github: 'GitHub / Sentry signature', bearer: 'Bearer secret' };

/** Webhook triggers: URL, signing, on/off, Rotate (new secret shown once), Delete, last delivery. */
function Webhooks({ routine }: { routine: Routine }) {
  const hooks = useOrgData(() => listWebhooks(routine.id), [routine.id]);
  const { busy, error, act } = useAct();
  const [label, setLabel] = useState('');
  const [signing, setSigning] = useState<WebhookSigning>('hmac');
  const [shown, setShown] = useState<{ id: string; secret: string } | null>(null);
  const show = async (fn: () => Promise<WebhookSecret>) => {
    const box: { out?: WebhookSecret } = {};
    if (await act(async () => (box.out = await fn()))) {
      setShown(box.out ? { id: box.out.view.id, secret: box.out.secret } : null);
      hooks.reload();
    }
  };
  const copy = (t: string) => navigator.clipboard?.writeText(t).catch(() => {});
  return (
    <div className="space-y-3 max-w-2xl">
      <p className="text-[11px] text-muted-foreground">
        A webhook runs this routine when a signed POST arrives; its JSON <code>variables</code> fill the routine's {'{{variables}}'} and the rest is added to the task as data. Kite listens on this Mac only (127.0.0.1); for outside services, put a tunnel in front of the URL. From scripts, <code>kite routine run</code> works too.
      </p>
      {(hooks.data ?? []).length === 0 && <Empty>No webhooks yet.</Empty>}
      <ul className="space-y-2">
        {(hooks.data ?? []).map((h) => (
          <li key={h.id} className="rounded-lg border border-border px-3 py-2 text-[12px] space-y-1.5">
            <div className="flex items-center gap-2">
              <Webhook size={14} className="text-muted-foreground shrink-0" />
              <span className="flex-1 text-foreground">{h.label} · <span className="text-muted-foreground">{SIGNING_LABEL[h.signing]}</span></span>
              <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
                <input type="checkbox" disabled={busy} checked={h.enabled} onChange={(e) => act(() => setWebhookEnabled(h.id, e.target.checked)).then(hooks.reload)} /> On
              </label>
              <button aria-label="Rotate secret" title="New secret; the old one stops working" disabled={busy} onClick={() => show(() => rotateWebhook(h.id))} className="p-1 rounded hover:bg-surface-hover">
                <KeyRound size={13} />
              </button>
              <button aria-label="Delete webhook" disabled={busy} onClick={() => confirm(`Delete the webhook ${h.label}? Its URL stops working.`) && act(() => deleteWebhook(h.id)).then(hooks.reload)} className="p-1 rounded hover:bg-surface-hover text-error">
                <Trash2 size={13} />
              </button>
            </div>
            {h.url ? (
              <div className="flex items-center gap-1.5">
                <code className="flex-1 truncate rounded bg-background px-2 py-1 text-[11px]">{h.url}</code>
                <button aria-label="Copy URL" onClick={() => copy(h.url!)} className="p-1 rounded hover:bg-surface-hover"><Copy size={12} /></button>
              </div>
            ) : (
              <p className="text-[11px] text-warning">The listener isn't running, so this URL doesn't answer yet. Restart Kite; see Settings → Diagnostics.</p>
            )}
            <p className="text-[11px] text-muted-foreground">{h.how}</p>
            {shown?.id === h.id && (
              <div className="rounded-md border border-warning/30 bg-warning/10 px-2 py-1.5 space-y-1">
                <p className="text-[11px] text-foreground">Secret (shown once; copy it now):</p>
                <div className="flex items-center gap-1.5">
                  <code className="flex-1 truncate text-[11px]">{shown.secret}</code>
                  <button aria-label="Copy secret" onClick={() => copy(shown.secret)} className="p-1 rounded hover:bg-surface-hover"><Copy size={12} /></button>
                </div>
              </div>
            )}
            <p className="text-[11px] text-muted-foreground">{h.lastDeliveryAt ? `Last delivery ${ago(h.lastDeliveryAt)}: ${h.lastDeliveryStatus}` : 'Nothing received yet'}</p>
          </li>
        ))}
      </ul>
      <div className="flex items-center gap-2">
        <input className={cn(inputCls, 'flex-1')} value={label} onChange={(e) => setLabel(e.target.value)} placeholder="Name, e.g. Stripe refunds" />
        <select className={inputCls} value={signing} onChange={(e) => setSigning(e.target.value as WebhookSigning)}>
          {(Object.keys(SIGNING_LABEL) as WebhookSigning[]).map((k) => (
            <option key={k} value={k}>{SIGNING_LABEL[k]}</option>
          ))}
        </select>
        <Button kind="primary" disabled={busy || !label.trim()} onClick={() => show(() => createWebhook(routine.id, label, signing)).then(() => setLabel(''))}>
          <Plus size={12} /> Add webhook
        </Button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

const TABS = ['Definition', 'Schedules', 'Webhooks', 'Run now', 'History', 'Revisions'] as const;

function RoutineDetail({ routineId }: { routineId: string }) {
  const routine = useOrgData(() => getRoutine(routineId), [routineId]);
  const [tab, setTab] = useState<(typeof TABS)[number]>('Run now');
  const { busy, error, act } = useAct();
  const r = routine.data;
  if (!r) return <ErrorNote message={routine.error} />;
  return (
    <div className="space-y-4">
      <div className="flex items-start gap-3">
        <div className="flex-1 min-w-0">
          <h2 className="text-[15px] font-semibold text-foreground truncate">{r.title}</h2>
          <p className="text-[11px] text-muted-foreground">
            {r.status === 'active' ? (r.nextRunAt ? `Next run ${ago(r.nextRunAt)}` : 'No schedule') : r.status === 'paused' ? 'Paused: schedules are off' : 'Archived'}
            {` · revision ${r.revision}`}
          </p>
        </div>
        {r.status === 'active' && (
          <Button disabled={busy} onClick={() => act(() => setRoutineStatus(r.id, 'paused'))}>
            <Pause size={12} /> Pause
          </Button>
        )}
        {r.status !== 'active' && (
          <Button disabled={busy} onClick={() => act(() => setRoutineStatus(r.id, 'active'))}>
            <Play size={12} /> {r.status === 'archived' ? 'Restore' : 'Resume'}
          </Button>
        )}
        {r.status !== 'archived' && (
          <Button kind="ghost" disabled={busy} onClick={() => act(() => setRoutineStatus(r.id, 'archived'))}>
            <Archive size={12} /> Archive
          </Button>
        )}
      </div>
      <ErrorNote message={error} />
      <nav className="flex gap-1 border-b border-border">
        {TABS.map((t) => (
          <button
            key={t}
            onClick={() => setTab(t)}
            className={cn('px-3 py-1.5 text-[12px] -mb-px border-b-2', tab === t ? 'border-accent text-foreground' : 'border-transparent text-muted-foreground hover:text-foreground')}
          >
            {t}
          </button>
        ))}
      </nav>
      {tab === 'Definition' && <DefinitionEditor key={`${r.id}:${r.revision}`} orgId={r.orgId} routine={r} onCreated={() => {}} />}
      {tab === 'Schedules' && <Schedules routine={r} />}
      {tab === 'Webhooks' && <Webhooks routine={r} />}
      {tab === 'Run now' && <RunNow key={r.id} routine={r} />}
      {tab === 'History' && <History routineId={r.id} />}
      {tab === 'Revisions' && <Revisions routine={r} />}
    </div>
  );
}

/** Work → Routines for one org. */
export function RoutinesSection({ orgId }: { orgId: string }) {
  const [showArchived, setShowArchived] = useState(false);
  const routines = useOrgData(() => listRoutines(orgId, showArchived), [orgId, showArchived]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [selected, setSelected] = useState<string | 'new' | null>(null);
  const list = routines.data ?? [];
  const current = selected ?? list[0]?.id ?? 'new';
  // Folder order comes from Rust (by folder, then title).
  const groups = list.reduce<{ folder: string; items: Routine[] }[]>((acc, r) => {
    const folder = r.folder ?? 'No folder';
    const last = acc[acc.length - 1];
    if (last && last.folder === folder) last.items.push(r);
    else acc.push({ folder, items: [r] });
    return acc;
  }, []);

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center gap-3 px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground flex-1">Routines</h1>
        <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
          <input type="checkbox" checked={showArchived} onChange={(e) => setShowArchived(e.target.checked)} /> Archived
        </label>
        <Button kind="primary" onClick={() => setSelected('new')}>
          <Plus size={12} /> New routine
        </Button>
      </header>
      <div className="flex flex-1 min-h-0">
        <aside className="w-80 border-r border-border overflow-y-auto shrink-0">
          <ErrorNote message={routines.error} />
          {list.length === 0 && <Empty>No routines yet. A routine turns repeat work (a weekly audit, a nightly check) into a task on a schedule.</Empty>}
          {groups.map((g) => (
            <div key={g.folder}>
              <p className="px-4 pt-3 pb-1 text-[11px] uppercase tracking-wider text-muted-foreground">{g.folder}</p>
              {g.items.map((r) => (
                <button
                  key={r.id}
                  onClick={() => setSelected(r.id)}
                  className={cn('w-full text-left px-4 py-2.5 border-b border-border/40 hover:bg-surface-hover', current === r.id && 'bg-accent-subtle')}
                >
                  <span className="flex items-center gap-2">
                    <span className="text-[12px] text-foreground truncate flex-1">{r.title}</span>
                    {r.status !== 'active' && <span className="text-[11px] uppercase text-muted-foreground">{r.status}</span>}
                  </span>
                  <span className="block text-[11px] text-muted-foreground truncate">
                    {agentName(r.assigneeAgentId, agents.data)} · {r.triggers.find((t) => t.enabled)?.description ?? 'Run now only'}
                    {r.lastRun && ` · last ${ago(r.lastRun.triggeredAt)}`}
                  </span>
                </button>
              ))}
            </div>
          ))}
        </aside>
        <main className="flex-1 overflow-y-auto px-6 py-5">
          {current === 'new' ? (
            <div className="space-y-4">
              <h2 className="text-[15px] font-semibold text-foreground">New routine</h2>
              <DefinitionEditor key="new" orgId={orgId} routine={null} onCreated={(id) => setSelected(id)} />
            </div>
          ) : (
            <RoutineDetail key={current} routineId={current} />
          )}
        </main>
      </div>
    </div>
  );
}
