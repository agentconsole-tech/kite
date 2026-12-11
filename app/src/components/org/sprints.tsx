// Work → Sprints: the company's time-boxed commitments. The list shows the
// active sprint first, then planned and closed ones. A sprint's page plans work
// from the backlog, shows its board and burndown, and closes with carry-over.
// Rust computes every count, spend and point (`SprintProgress`); this file draws.

import { useMemo, useState } from 'react';
import {
  ArrowLeft,
  CalendarRange,
  Check,
  CircleSlash,
  Flag,
  Loader2,
  Pencil,
  Play,
  Plus,
  Sparkles,
  Trash2,
  X,
  type LucideIcon,
} from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  addTasksToSprint,
  cancelSprint,
  completeSprint,
  createSprint,
  deleteSprint,
  listGoals,
  listSprints,
  orgErrorMessage,
  planSprint,
  removeTasksFromSprint,
  startSprint,
  taskView,
  updateSprint,
} from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Sprint, SprintProgress, SprintStatus, TaskGroup, TaskStatus, TaskViewRow } from '../../types/org';
import { ago, Button, Card, Empty, ErrorNote, formatMoney, inputFull, TASK_STATUS, TaskStatusPill } from './ui';

/** `2026-12-05` for a local calendar day. */
function isoDay(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** A local day from the ISO text Rust sends. */
function day(s: string): Date {
  return new Date(`${s}T12:00:00`);
}

/** `Dec 5` for a date string. */
function shortDay(s: string): string {
  return day(s).toLocaleDateString([], { month: 'short', day: 'numeric' });
}

/** `Dec 1 – Dec 14` for a sprint. */
function range(s: Sprint): string {
  return `${shortDay(s.startsOn)} – ${shortDay(s.endsOn)}`;
}

/** The default window for a new sprint: today through thirteen days later. */
function defaultWindow(): { startsOn: string; endsOn: string } {
  const start = new Date();
  const end = new Date();
  end.setDate(end.getDate() + 13);
  return { startsOn: isoDay(start), endsOn: isoDay(end) };
}

const STATUS_STYLE: Record<SprintStatus, { label: string; className: string; icon: LucideIcon }> = {
  planned: { label: 'Planned', className: 'border-border bg-surface text-muted-foreground', icon: CalendarRange },
  active: { label: 'Active', className: 'border-info/40 bg-info/10 text-info', icon: Play },
  completed: { label: 'Completed', className: 'border-success/40 bg-success/10 text-success', icon: Check },
  cancelled: { label: 'Cancelled', className: 'border-border bg-surface text-muted-foreground/70', icon: CircleSlash },
};

/** The status chip a sprint carries. */
function SprintStatusPill({ status }: { status: SprintStatus }) {
  const s = STATUS_STYLE[status];
  return (
    <span className={cn('inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium', s.className)}>
      <s.icon size={10} aria-hidden /> {s.label}
    </span>
  );
}

/** A simple labelled meter: done share or spend against its cap. */
function Meter({ value, max, tone = 'accent', label }: { value: number; max: number; tone?: 'accent' | 'warning'; label: string }) {
  const pct = max > 0 ? Math.min(100, Math.max(0, Math.round((value / max) * 100))) : 0;
  return (
    <div className="h-1.5 overflow-hidden rounded-full bg-surface-active" role="meter" aria-label={label} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
      <div className={cn('h-full', tone === 'warning' ? 'bg-warning' : 'bg-accent')} style={{ width: `${pct}%` }} />
    </div>
  );
}

/** The three numbers a sprint is judged on. */
function ProgressStrip({ progress }: { progress: SprintProgress }) {
  const c = progress.counts;
  const cells: { label: string; value: number | string; tone?: string }[] = [
    { label: 'Committed', value: c.total },
    { label: 'Done', value: c.done, tone: 'text-success' },
    { label: 'In review', value: c.inReview, tone: 'text-info' },
    { label: 'In progress', value: c.inProgress, tone: 'text-accent' },
    { label: 'Blocked', value: c.blocked, tone: 'text-error' },
    { label: 'Open', value: Math.max(0, c.total - c.done - c.cancelled) },
  ];
  return (
    <div className="grid grid-cols-3 gap-2 sm:grid-cols-6">
      {cells.map((cell) => (
        <div key={cell.label} className="rounded-lg border border-border bg-surface/50 px-3 py-2">
          <p className="text-[11px] uppercase tracking-[0.06em] text-muted-foreground">{cell.label}</p>
          <p className={cn('text-[17px] font-semibold tabular-nums text-foreground', cell.tone)}>{cell.value}</p>
        </div>
      ))}
    </div>
  );
}

/** The real and ideal lines; Rust sends the points. */
function Burndown({ progress }: { progress: SprintProgress }) {
  const points = progress.burndown;
  if (points.length < 2) return null;
  const total = Math.max(1, progress.counts.total);
  const w = 320;
  const h = 84;
  const x = (i: number) => (i / (points.length - 1)) * w;
  const y = (n: number) => h - (n / total) * h;
  const line = (key: 'remaining' | 'ideal') =>
    points.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(i).toFixed(1)},${y(p[key]).toFixed(1)}`).join(' ');
  return (
    <svg
      viewBox={`0 0 ${w} ${h}`}
      className="h-24 w-full"
      role="img"
      aria-label={`Burndown: ${progress.counts.total} committed, ${progress.counts.done} done. ${progress.burndown.map((p) => `${shortDay(p.date)}: ${p.remaining} open`).join(', ')}`}
    >
      <line x1="0" y1={h} x2={w} y2={h} className="stroke-border" strokeWidth="1" />
      <path d={line('ideal')} fill="none" className="stroke-border-bright" strokeWidth="1" strokeDasharray="3 3" />
      <path d={line('remaining')} fill="none" className="stroke-accent" strokeWidth="2" />
    </svg>
  );
}

/** A compact task row for planning panes. */
function PlannedRow({ row, action }: { row: TaskViewRow; action: React.ReactNode }) {
  return (
    <li className="flex items-center gap-2 border-b border-border/40 px-2 py-1.5 last:border-0">
      <span className="font-mono text-[11px] text-muted-foreground">{row.identifier}</span>
      <span className="min-w-0 flex-1 truncate text-[12px] text-foreground" title={row.title}>{row.title}</span>
      <TaskStatusPill status={row.status} />
      <span className="shrink-0">{action}</span>
    </li>
  );
}

/** The board for one sprint, always by status and always with finished work. */
function SprintBoard({ orgId, sprintId }: { orgId: string; sprintId: string }) {
  const view = useOrgData(
    () => taskView(orgId, { sprintId, layout: 'board', includeFinished: true }),
    [orgId, sprintId],
  );
  const openTask = useOrgUiStore((s) => s.openTask);
  const groups: TaskGroup[] = view.data?.groups ?? [];
  if (view.error) return <ErrorNote message={view.error} />;
  if (!view.data) return <p className="p-3 text-[11px] text-muted-foreground">Loading…</p>;
  return (
    <div className="flex min-w-max items-start gap-3 overflow-x-auto p-1">
      {groups.map((g) => {
        const S = TASK_STATUS[g.key as TaskStatus];
        if (!S) return null;
        return (
          <section key={g.key} className="w-[220px] shrink-0">
            <header className="mb-1.5 flex items-center gap-1.5 px-0.5">
              <S.icon size={11} aria-hidden className="text-muted-foreground" />
              <span className="text-[11px] font-medium text-foreground">{S.label}</span>
              <span className="text-[11px] tabular-nums text-muted-foreground">{g.rows.length}</span>
              <span className="ml-1 h-px flex-1 bg-border/50" aria-hidden />
            </header>
            <div className="space-y-1.5">
              {g.rows.length === 0 && <p className="rounded-lg border border-dashed border-border/60 py-3 text-center text-[11px] text-muted-foreground">Nothing here</p>}
              {g.rows.map((t) => (
                <button
                  key={t.id}
                  onClick={() => openTask(t.id)}
                  className="w-full rounded-lg border border-border bg-surface/60 p-2 text-left transition-colors hover:border-border-bright hover:bg-surface"
                >
                  <p className="line-clamp-2 text-[11.5px] leading-snug text-foreground">{t.title}</p>
                  <p className="mt-1 flex items-center gap-1.5 text-[10px] text-muted-foreground">
                    <span className="font-mono">{t.identifier}</span>
                    <span aria-hidden>·</span>
                    <span className="truncate">{t.assigneeName}</span>
                    {(t.priority === 'critical' || t.priority === 'high') && <Flag size={9} className={t.priority === 'critical' ? 'text-error' : 'text-warning'} aria-label={`${t.priority} priority`} />}
                  </p>
                </button>
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

/** Two panes: what is committed, and the open backlog it can pull from. */
function PlanPanes({ orgId, sprintId }: { orgId: string; sprintId: string }) {
  const [search, setSearch] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const committed = useOrgData(
    () => taskView(orgId, { sprintId, layout: 'list', includeFinished: true }),
    [orgId, sprintId],
  );
  const backlog = useOrgData(
    () => taskView(orgId, { sprintId: null, layout: 'list', search: search || null }),
    [orgId, sprintId, search],
  );
  const committedRows = (committed.data?.groups ?? []).flatMap((g) => g.rows);
  const backlogRows = (backlog.data?.groups ?? [])
    .flatMap((g) => g.rows)
    .filter((r) => r.status !== 'done' && r.status !== 'cancelled');
  const toggle = (id: string) => setSelected((s) => (s.includes(id) ? s.filter((x) => x !== id) : [...s, id]));
  const add = async () => {
    if (selected.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      await addTasksToSprint(sprintId, selected);
      setSelected([]);
      committed.reload();
      backlog.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const remove = async (id: string) => {
    setBusy(true);
    setError(null);
    try {
      await removeTasksFromSprint(orgId, [id]);
      committed.reload();
      backlog.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="space-y-2">
      <ErrorNote message={error ?? committed.error ?? backlog.error} />
      <div className="grid gap-3 lg:grid-cols-2">
        <Card title={`In this sprint · ${committedRows.length}`}>
          {committedRows.length === 0 ? (
            <p className="py-4 text-center text-[11px] text-muted-foreground">Nothing committed yet. Add work from the backlog.</p>
          ) : (
            <ul className="-mx-2">
              {committedRows.map((t) => (
                <PlannedRow
                  key={t.id}
                  row={t}
                  action={
                    <Button kind="ghost" className="h-6 px-1.5 text-[11px]" disabled={busy} onClick={() => remove(t.id)} aria-label={`Remove ${t.identifier} from the sprint`}>
                      <X size={11} />
                    </Button>
                  }
                />
              ))}
            </ul>
          )}
        </Card>
        <Card
          title="Backlog"
          action={
            <div className="flex items-center gap-1.5">
              <input
                className="h-6 w-32 rounded-md border border-border bg-background px-2 text-[11px] text-foreground placeholder:text-muted-foreground/50 focus:border-accent/50 focus:outline-none"
                placeholder="Search work"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                aria-label="Search backlog"
              />
              <Button kind="primary" className="h-6 px-2 text-[11px]" disabled={busy || selected.length === 0} onClick={add}>
                {busy ? <Loader2 size={10} className="animate-spin" /> : <Plus size={10} />} Add {selected.length || ''}
              </Button>
            </div>
          }
        >
          {backlogRows.length === 0 ? (
            <p className="py-4 text-center text-[11px] text-muted-foreground">No open work outside a sprint.</p>
          ) : (
            <ul className="-mx-2 max-h-[320px] overflow-y-auto">
              {backlogRows.map((t) => (
                <PlannedRow
                  key={t.id}
                  row={t}
                  action={
                    <input
                      type="checkbox"
                      className="h-3.5 w-3.5 accent-accent"
                      checked={selected.includes(t.id)}
                      onChange={() => toggle(t.id)}
                      aria-label={`Add ${t.identifier} to the sprint`}
                    />
                  }
                />
              ))}
            </ul>
          )}
        </Card>
      </div>
    </div>
  );
}

/** Create or edit one sprint. Rust validates every field. */
function SprintForm({ orgId, sprint, onClose, onSaved }: { orgId: string; sprint?: Sprint; onClose: () => void; onSaved: () => void }) {
  const goals = useOrgData(() => listGoals(orgId), [orgId]);
  const [name, setName] = useState(sprint?.name ?? '');
  const [goal, setGoal] = useState(sprint?.goal ?? '');
  const [goalId, setGoalId] = useState(sprint?.goalId ?? '');
  const [dates, setDates] = useState(() => (sprint ? { startsOn: sprint.startsOn, endsOn: sprint.endsOn } : defaultWindow()));
  const [cap, setCap] = useState(sprint?.spendCap ? String(sprint.spendCap / 1_000_000) : '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const spendCap = cap.trim() === '' ? null : Math.round(Number(cap) * 1_000_000);
    if (spendCap !== null && (!Number.isFinite(spendCap) || spendCap <= 0)) {
      setError('A spend cap has to be more than zero, or leave it empty.');
      setBusy(false);
      return;
    }
    if (sprint && !name.trim()) {
      setError('A sprint needs a name.');
      setBusy(false);
      return;
    }
    try {
      if (sprint) {
        await updateSprint(sprint.id, {
          name: name.trim() || undefined,
          goal: goal.trim() ? goal.trim() : null,
          goalId: goalId || null,
          startsOn: dates.startsOn,
          endsOn: dates.endsOn,
          spendCap,
        });
      } else {
        await createSprint({
          orgId,
          name: name.trim(),
          goal: goal.trim() || null,
          goalId: goalId || null,
          startsOn: dates.startsOn,
          endsOn: dates.endsOn,
          spendCap,
        });
      }
      onSaved();
      onClose();
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={onClose}>
      <form
        onSubmit={save}
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-md space-y-3 rounded-xl border border-border bg-surface p-4 shadow-2xl"
        role="dialog"
        aria-modal="true"
        aria-label={sprint ? 'Edit sprint' : 'New sprint'}
      >
        <div className="flex items-center justify-between">
          <h2 className="text-[13px] font-semibold text-foreground">{sprint ? 'Edit sprint' : 'New sprint'}</h2>
          <button type="button" onClick={onClose} aria-label="Close" className="rounded p-1 text-muted-foreground hover:bg-surface-hover hover:text-foreground">
            <X size={13} />
          </button>
        </div>
        <label className="block space-y-1 text-[11px] text-muted-foreground">
          Name
          <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="Sprint 4" autoFocus />
        </label>
        <label className="block space-y-1 text-[11px] text-muted-foreground">
          Goal
          <textarea
            className={cn(inputFull, 'min-h-[58px] resize-y')}
            value={goal}
            onChange={(e) => setGoal(e.target.value)}
            placeholder="What is this sprint for? A sentence is enough."
          />
        </label>
        {(goals.data ?? []).length > 0 && (
          <label className="block space-y-1 text-[11px] text-muted-foreground">
            Goal it serves
            <select className={inputFull} value={goalId} onChange={(e) => setGoalId(e.target.value)}>
              <option value="">No linked goal</option>
              {(goals.data ?? []).map((g) => (
                <option key={g.id} value={g.id}>{g.title}</option>
              ))}
            </select>
          </label>
        )}
        <div className="grid grid-cols-2 gap-2">
          <label className="block space-y-1 text-[11px] text-muted-foreground">
            First day
            <input
              type="date"
              className={inputFull}
              value={dates.startsOn}
              disabled={sprint?.status === 'active'}
              onChange={(e) => setDates((w) => ({ ...w, startsOn: e.target.value }))}
            />
          </label>
          <label className="block space-y-1 text-[11px] text-muted-foreground">
            Last day
            <input type="date" className={inputFull} value={dates.endsOn} onChange={(e) => setDates((w) => ({ ...w, endsOn: e.target.value }))} />
          </label>
        </div>
        <label className="block space-y-1 text-[11px] text-muted-foreground">
          Spend cap (USD, optional)
          <input type="number" min="0" step="0.01" className={inputFull} value={cap} onChange={(e) => setCap(e.target.value)} placeholder="No cap" />
        </label>
        <ErrorNote message={error} />
        <p className="text-[11px] leading-relaxed text-muted-foreground">A sprint is a promise, not a switch: committing work never starts it. Agents keep working as they do now.</p>
        <div className="flex justify-end gap-2">
          <Button kind="ghost" type="button" onClick={onClose}>Cancel</Button>
          <Button kind="primary" type="submit" disabled={busy}>{busy ? <Loader2 size={12} className="animate-spin" /> : null} {sprint ? 'Save' : 'Create sprint'}</Button>
        </div>
      </form>
    </div>
  );
}

/** Confirm closing a sprint, with the carry-over choice. */
function CompleteDialog({ progress, planned, onClose, onDone }: { progress: SprintProgress; planned: SprintProgress[]; onClose: () => void; onDone: () => void }) {
  const [target, setTarget] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const open = Math.max(0, progress.counts.total - progress.counts.done - progress.counts.cancelled);
  const complete = async () => {
    setBusy(true);
    setError(null);
    try {
      await completeSprint(progress.sprint.id, target || null);
      onDone();
      onClose();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={onClose}>
      <div onClick={(e) => e.stopPropagation()} className="w-full max-w-sm space-y-3 rounded-xl border border-border bg-surface p-4 shadow-2xl" role="dialog" aria-modal="true" aria-label="Complete sprint">
        <h2 className="text-[13px] font-semibold text-foreground">Complete {progress.sprint.name}?</h2>
        <p className="text-[11.5px] leading-relaxed text-muted-foreground">
          {progress.counts.done} done · {open} open · {formatMoney(progress.spend)} spent. Done work stays with the sprint as its history.
        </p>
        {open > 0 && (
          <label className="block space-y-1 text-[11px] text-muted-foreground">
            Move the {open} open {open === 1 ? 'task' : 'tasks'} to
            <select className={inputFull} value={target} onChange={(e) => setTarget(e.target.value)}>
              <option value="">No sprint (back to the backlog)</option>
              {planned.map((p) => <option key={p.sprint.id} value={p.sprint.id}>{p.sprint.name}</option>)}
            </select>
          </label>
        )}
        <ErrorNote message={error} />
        <div className="flex justify-end gap-2">
          <Button kind="ghost" onClick={onClose}>Keep running</Button>
          <Button kind="primary" onClick={complete} disabled={busy}>{busy ? <Loader2 size={12} className="animate-spin" /> : null} Complete sprint</Button>
        </div>
      </div>
    </div>
  );
}

/** One sprint's page: plan, board, burndown and the close action. */
function SprintDetail({ progress, planned, orgId, onBack, reload }: { progress: SprintProgress; planned: SprintProgress[]; orgId: string; onBack: () => void; reload: () => void }) {
  const [tab, setTab] = useState<'board' | 'plan'>(() => (progress.sprint.status === 'planned' ? 'plan' : 'board'));
  const [editing, setEditing] = useState(false);
  const [completing, setCompleting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const openTask = useOrgUiStore((ui) => ui.openTask);
  const s = progress.sprint;
  const open = Math.max(0, progress.counts.total - progress.counts.done - progress.counts.cancelled);
  const planWithAgent = async () => {
    setBusy(true);
    setError(null);
    try {
      const task = await planSprint(s.id);
      reload();
      openTask(task.id);
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const run = async (f: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await f();
      reload();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const cancel = async () => {
    if (!window.confirm(`Cancel ${s.name}? Its open tasks leave the sprint and stay where they are.`)) return;
    await run(() => cancelSprint(s.id));
  };
  const remove = async () => {
    if (!window.confirm(`Delete ${s.name}? It never ran, so only the record is lost.`)) return;
    if (await run(() => deleteSprint(s.id))) onBack();
  };
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-start gap-3 border-b border-border p-4">
        <button onClick={onBack} className="mt-0.5 rounded p-1 text-muted-foreground hover:bg-surface-hover hover:text-foreground" aria-label="Back to sprints">
          <ArrowLeft size={15} />
        </button>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="truncate text-[15px] font-semibold text-foreground">{s.name}</h2>
            <SprintStatusPill status={s.status} />
            {progress.ended && <span className="rounded-full border border-warning/40 bg-warning/10 px-2 py-0.5 text-[11px] text-warning">Ended — review</span>}
          </div>
          <p className="mt-0.5 text-[11px] text-muted-foreground">{range(s)} · {progress.daysLeft >= 0 ? `${progress.daysLeft} day${progress.daysLeft === 1 ? '' : 's'} left` : `${-progress.daysLeft} days past`} · {progress.percentDone}% done</p>
          {s.goal && <p className="mt-1.5 max-w-2xl text-[12px] leading-relaxed text-foreground">{s.goal}</p>}
        </div>
        <div className="flex items-center gap-1.5">
          {(s.status === 'planned' || s.status === 'active') && (
            <Button
              kind="secondary"
              className="h-7"
              disabled={busy || !s.goalId}
              title={s.goalId ? "Ask the goal's agent to plan this sprint" : 'Link a goal to this sprint first'}
              onClick={planWithAgent}
            >
              <Sparkles size={11} /> Plan with agent
            </Button>
          )}
          {s.status === 'planned' && (
            <Button
              kind="primary"
              className="h-7"
              disabled={busy || progress.counts.total === 0}
              title={progress.counts.total === 0 ? 'Add a task before starting' : 'Start this sprint'}
              onClick={() => run(() => startSprint(s.id))}
            >
              <Play size={11} /> Start
            </Button>
          )}
          {s.status === 'active' && <Button kind="primary" className="h-7" disabled={busy} onClick={() => setCompleting(true)}><Check size={11} /> Complete</Button>}
          {(s.status === 'planned' || s.status === 'active') && (
            <>
              <Button kind="ghost" className="h-7" onClick={() => setEditing(true)} aria-label="Edit sprint"><Pencil size={11} /></Button>
              <Button kind="ghost" className="h-7" onClick={cancel} aria-label="Cancel sprint"><CircleSlash size={11} /></Button>
            </>
          )}
          {(s.status === 'planned' || s.status === 'cancelled') && <Button kind="ghost" className="h-7" onClick={remove} aria-label="Delete sprint"><Trash2 size={11} /></Button>}
        </div>
      </div>
      <div className="flex-1 space-y-3 overflow-y-auto p-4">
        <ErrorNote message={error} />
        <ProgressStrip progress={progress} />
        <div className="grid gap-3 lg:grid-cols-[1fr_240px]">
          <Card title="Burndown">
            {s.status === 'completed' ? (
              <p className="py-3 text-center text-[11px] text-muted-foreground">This sprint is closed. The Result below is the final record.</p>
            ) : progress.burndown.length > 0 ? (
              <Burndown progress={progress} />
            ) : (
              <p className="py-3 text-center text-[11px] text-muted-foreground">No committed work yet.</p>
            )}
          </Card>
          <Card title="Spend">
            <p className="text-[18px] font-semibold tabular-nums text-foreground">{formatMoney(progress.spend)}</p>
            <p className="text-[11px] text-muted-foreground">{s.spendCap ? `of ${formatMoney(s.spendCap)} cap` : 'No cap'}</p>
            {s.spendCap ? <div className="mt-2"><Meter value={progress.spend} max={s.spendCap} tone={progress.spend > s.spendCap ? 'warning' : 'accent'} label="Sprint spend against its cap" /></div> : null}
          </Card>
        </div>
        <div className="flex items-center gap-1">
          {(['board', 'plan'] as const)
            .filter((t) => t === 'board' || s.status === 'planned' || s.status === 'active')
            .map((t) => (
            <button
              key={t}
              onClick={() => setTab(t)}
              aria-pressed={tab === t}
              className={cn('h-7 rounded-lg px-3 text-[11px] capitalize transition-colors', tab === t ? 'bg-accent-subtle text-accent' : 'text-muted-foreground hover:text-foreground')}
            >
              {t === 'plan' ? 'Plan & backlog' : 'Board'}
            </button>
          ))}
          <span className="ml-auto text-[11px] text-muted-foreground">{open} open</span>
        </div>
        {tab === 'board' ? <SprintBoard orgId={orgId} sprintId={s.id} /> : <PlanPanes orgId={orgId} sprintId={s.id} />}
        {s.status === 'completed' && (
          <Card title="Result">
            <p className="text-[12px] text-foreground">
              {s.resultDone ?? 0} of {s.resultTotal ?? 0} done · {s.resultCarried ?? 0} carried · {formatMoney(s.resultSpend ?? 0)} spent
            </p>
          </Card>
        )}
        {s.status === 'completed' && (
          <p className="text-[11px] text-muted-foreground">Closed {ago(s.completedAt)}.</p>
        )}
      </div>
      {editing && <SprintForm orgId={orgId} sprint={s} onClose={() => setEditing(false)} onSaved={reload} />}
      {completing && <CompleteDialog progress={progress} planned={planned} onClose={() => setCompleting(false)} onDone={reload} />}
    </div>
  );
}

/** The list of sprints, with the active one first. */
function SprintList({ list, reload, onOpen, onNew }: { list: SprintProgress[]; reload: () => void; onOpen: (id: string) => void; onNew: () => void }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const active = list.find((p) => p.sprint.status === 'active');
  const planned = list.filter((p) => p.sprint.status === 'planned');
  const closed = list.filter((p) => p.sprint.status === 'completed' || p.sprint.status === 'cancelled');
  const start = async (id: string) => {
    setBusy(id);
    setError(null);
    try {
      await startSprint(id);
      reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const remove = async (id: string, name: string) => {
    if (!window.confirm(`Delete ${name}? It never ran, so only the record is lost.`)) return;
    setBusy(id);
    setError(null);
    try {
      await deleteSprint(id);
      reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className="space-y-3 p-4">
      <div className="flex items-center justify-between">
        <p className="text-[11px] text-muted-foreground">A sprint is a promise for a fixed window. Agents still work the same way.</p>
        <Button kind="primary" onClick={onNew}><Plus size={12} /> New sprint</Button>
      </div>
      <ErrorNote message={error} />
      {active ? (
        <button onClick={() => onOpen(active.sprint.id)} className="block w-full rounded-xl border border-info/30 bg-info/5 p-4 text-left transition-colors hover:bg-info/10">
          <div className="flex flex-wrap items-center gap-2">
            <SprintStatusPill status="active" />
            <h2 className="text-[15px] font-semibold text-foreground">{active.sprint.name}</h2>
            {active.ended && <span className="rounded-full border border-warning/40 bg-warning/10 px-2 py-0.5 text-[11px] text-warning">Ended — review</span>}
            <span className="ml-auto text-[11px] text-muted-foreground">{range(active.sprint)}</span>
          </div>
          {active.sprint.goal && <p className="mt-1 text-[12px] text-foreground">{active.sprint.goal}</p>}
          <div className="mt-3 flex flex-wrap items-center gap-4 text-[11px] text-muted-foreground">
            <span><span className="font-medium text-foreground">{active.counts.done}</span> of {active.counts.total} done</span>
            <span>{formatMoney(active.spend)}{active.sprint.spendCap ? ` of ${formatMoney(active.sprint.spendCap)}` : ''}</span>
            <span>{active.counts.blocked} blocked</span>
            <span className="ml-auto">{active.daysLeft >= 0 ? `${active.daysLeft} day${active.daysLeft === 1 ? '' : 's'} left` : `${-active.daysLeft} days past`}</span>
          </div>
          <div className="mt-2"><Meter value={active.percentDone} max={100} label="Sprint progress" /></div>
        </button>
      ) : (
        <div className="rounded-xl border border-dashed border-border bg-surface/30 px-4 py-6">
          <Empty>No active sprint. Start one when you know what the next window is for.</Empty>
        </div>
      )}

      <Card title={`Planned · ${planned.length}`}>
        {planned.length === 0 ? (
          <p className="py-2 text-[11px] text-muted-foreground">Nothing planned. A new sprint can wait until this one closes.</p>
        ) : (
          <ul className="divide-y divide-border/40">
            {planned.map((p) => (
              <li key={p.sprint.id} className="flex flex-wrap items-center gap-2 py-2">
                <button onClick={() => onOpen(p.sprint.id)} className="min-w-0 flex-1 text-left">
                  <p className="truncate text-[12.5px] font-medium text-foreground">{p.sprint.name}</p>
                  <p className="text-[11px] text-muted-foreground">{range(p.sprint)} · {p.counts.total} {p.counts.total === 1 ? 'task' : 'tasks'}{p.sprint.goal ? ` · ${p.sprint.goal}` : ''}</p>
                </button>
                <Button kind="secondary" className="h-7" disabled={busy === p.sprint.id} onClick={() => onOpen(p.sprint.id)}>Plan</Button>
                <Button kind="primary" className="h-7" disabled={busy === p.sprint.id || p.counts.total === 0} onClick={() => start(p.sprint.id)} title={p.counts.total === 0 ? 'Add a task first' : 'Start this sprint'}>
                  {busy === p.sprint.id ? <Loader2 size={11} className="animate-spin" /> : <Play size={11} />} Start
                </Button>
                <Button kind="ghost" className="h-7" onClick={() => remove(p.sprint.id, p.sprint.name)} aria-label={`Delete ${p.sprint.name}`}><Trash2 size={11} /></Button>
              </li>
            ))}
          </ul>
        )}
      </Card>

      <Card title={`Closed · ${closed.length}`}>
        {closed.length === 0 ? (
          <p className="py-2 text-[11px] text-muted-foreground">Nothing has closed yet.</p>
        ) : (
          <ul className="divide-y divide-border/40">
            {closed.slice(0, 12).map((p) => (
              <li key={p.sprint.id} className="flex items-center gap-2 py-2">
                <button onClick={() => onOpen(p.sprint.id)} className="min-w-0 flex-1 text-left">
                  <p className="flex items-center gap-1.5 text-[12px] text-foreground">
                    <span className="truncate">{p.sprint.name}</span>
                    <SprintStatusPill status={p.sprint.status} />
                  </p>
                  <p className="text-[11px] text-muted-foreground">
                    {p.sprint.status === 'cancelled'
                      ? `${range(p.sprint)} · cancelled`
                      : `${range(p.sprint)} · ${p.sprint.resultDone ?? p.counts.done} of ${p.sprint.resultTotal ?? p.counts.total} done${
                          p.sprint.resultCarried ? ` · ${p.sprint.resultCarried} carried` : ''
                        }${p.sprint.resultSpend ? ` · ${formatMoney(p.sprint.resultSpend)}` : ''}`}
                  </p>
                </button>
                <span className="text-[11px] text-muted-foreground">{ago(p.sprint.completedAt ?? p.sprint.cancelledAt)}</span>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}

/** Work → Sprints: one section, a list and a sprint's page. */
export function SprintsSection({ orgId }: { orgId: string }) {
  const selectedSprintId = useOrgUiStore((s) => s.selectedSprintId);
  const openSprint = useOrgUiStore((s) => s.openSprint);
  const sprints = useOrgData(() => listSprints(orgId), [orgId]);
  const [creating, setCreating] = useState(false);
  const list = sprints.data ?? [];
  const selected = useMemo(() => list.find((p) => p.sprint.id === selectedSprintId), [list, selectedSprintId]);
  const planned = list.filter((p) => p.sprint.status === 'planned');
  return (
    <div className="flex h-full min-h-0 flex-col">
      <ErrorNote message={sprints.error} />
      {selectedSprintId ? (
        selected ? (
          <SprintDetail
            key={selected.sprint.id}
            progress={selected}
            planned={planned}
            orgId={orgId}
            onBack={() => openSprint(null)}
            reload={sprints.reload}
          />
        ) : (
          <div className="p-6">
            <p className="text-[12px] text-muted-foreground">That sprint isn't here anymore.</p>
            <Button kind="secondary" className="mt-2" onClick={() => openSprint(null)}>Back to sprints</Button>
          </div>
        )
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <SprintList list={list} reload={sprints.reload} onOpen={openSprint} onNew={() => setCreating(true)} />
        </div>
      )}
      {creating && <SprintForm orgId={orgId} onClose={() => setCreating(false)} onSaved={sprints.reload} />}
    </div>
  );
}
