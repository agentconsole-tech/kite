// Work → Goals (tree, status, Plan this) and the Inbox's plan review. Rust validates
// plans, keeps revisions and creates the tasks; this draws them. An edit is always
// sent whole with the revision it started from, so nothing overwrites a newer plan.

import { useEffect, useState } from 'react';
import { ArrowDown, ArrowUp, Network, Plus, Target, Trash2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { createGoal, decidePlan, editPlan, goalRows, listAgents, orgErrorMessage, planGoal, planScene, requestPlanChanges, updateGoal } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Agent, Approval, GoalLevel, GoalRow, GoalStatus, Plan, PlanItem, ScenePreview } from '../../types/org';
import { actorName, ago, Button, Empty, ErrorNote, formatMoney, inputCls, inputFull } from './ui';
import { StaticDiagram } from './diagram';
import { LinkedDiagrams } from './diagram-links';
import { DocumentViewer } from './documents';
import { cn } from '../../lib/cn';

const STATUSES: GoalStatus[] = ['planned', 'active', 'achieved', 'cancelled'];
const LEVELS: GoalLevel[] = ['company', 'team', 'agent', 'task'];
const cap = (s: string) => s[0].toUpperCase() + s.slice(1);

/** The org's goals as a tree: add, change status, turn one into a plan. */
export function GoalsSection({ orgId }: { orgId: string }) {
  const rows = useOrgData(() => goalRows(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const { openTask, setSection } = useOrgUiStore();
  const [title, setTitle] = useState('');
  const [level, setLevel] = useState<GoalLevel>('company');
  const [parent, setParent] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [diagramsFor, setDiagramsFor] = useState<string | null>(null);
  const [diagramDoc, setDiagramDoc] = useState<string | null>(null);
  const [draft, setDraft] = useState({ title: '', owner: '', due: '', description: '' });
  const startEdit = (g: GoalRow) => {
    setEditing(g.id);
    setDraft({ title: g.title, owner: g.ownerAgentId ?? '', due: g.dueDate ? g.dueDate.slice(0, 10) : '', description: g.description ?? '' });
  };
  const saveEdit = (id: string) =>
    run(updateGoal(id, { title: draft.title.trim(), ownerAgentId: draft.owner || null, dueDate: draft.due || null, description: draft.description.trim() || null }), () => setEditing(null));
  const run = (p: Promise<unknown>, then?: () => void) =>
    p
      .then(() => {
        setError(null);
        then?.();
        rows.reload();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  const list = rows.data ?? [];
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Goals</h1>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-4xl">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            run(createGoal({ orgId, title: title.trim(), level, parentId: parent || undefined }), () => setTitle(''));
          }}
          className="flex items-center gap-2"
        >
          <input className={inputFull} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="New goal, like Launch the paid plan" aria-label="Goal title" />
          <select className={cn(inputCls, 'w-28')} value={level} onChange={(e) => setLevel(e.target.value as GoalLevel)} aria-label="Level">
            {LEVELS.map((l) => (
              <option key={l} value={l}>{cap(l)}</option>
            ))}
          </select>
          <select className={cn(inputCls, 'w-40')} value={parent} onChange={(e) => setParent(e.target.value)} aria-label="Parent goal">
            <option value="">No parent</option>
            {list.map((g) => (
              <option key={g.id} value={g.id}>{g.title}</option>
            ))}
          </select>
          <Button kind="primary" type="submit" disabled={!title.trim()}>
            <Plus size={13} /> Add
          </Button>
        </form>
        <ErrorNote message={error ?? rows.error} />
        {rows.data && list.length === 0 && <Empty>No goals yet. Add one, then press Plan this and your lead agent proposes the tasks.</Empty>}
        {list.map((g) => (
          <div key={g.id} style={{ marginLeft: g.depth * 20 }} className="border-b border-border/60 py-2.5 text-[12px]">
            <div className="flex items-center gap-3">
              <Target size={14} className="text-muted-foreground shrink-0" />
              <div className="flex-1 min-w-0">
                <p className="text-[13px] text-foreground truncate">{g.title}</p>
                <p className="text-muted-foreground truncate">
                  {cap(g.level)}
                  {g.ownerName ? ` · ${g.ownerName}` : ''}
                  {g.dueDate ? ` · due ${g.dueDate.slice(0, 10)}` : ''} · {g.openTasks} open · {g.doneTasks} done
                </p>
              </div>
              <select className={cn(inputCls, 'w-28 py-1 text-[11px]')} value={g.status} onChange={(e) => run(updateGoal(g.id, { status: e.target.value as GoalStatus }))} aria-label={`Status of ${g.title}`}>
                {STATUSES.map((s) => (
                  <option key={s} value={s}>{cap(s)}</option>
                ))}
              </select>
              <Button kind="ghost" onClick={() => startEdit(g)}>Edit</Button>
              <Button kind="ghost" aria-expanded={diagramsFor === g.id} onClick={() => setDiagramsFor(diagramsFor === g.id ? null : g.id)}>
                <Network size={12} /> Diagrams
              </Button>
              {g.planningTask ? (
                g.planningTask.awaitingApproval ? (
                  <Button onClick={() => setSection('inbox')}>Review plan</Button>
                ) : (
                  <Button kind="ghost" onClick={() => openTask(g.planningTask!.taskId)}>Planning · {g.planningTask.identifier}</Button>
                )
              ) : (
                <Button disabled={g.status === 'achieved' || g.status === 'cancelled'} onClick={() => run(planGoal(g.id))}>Plan this</Button>
              )}
            </div>
            {editing === g.id && (
              <div className="mt-2 ml-6 space-y-2 rounded-lg border border-border p-2.5">
                <input className={inputFull} value={draft.title} onChange={(e) => setDraft({ ...draft, title: e.target.value })} aria-label="Goal title" />
                <div className="flex flex-wrap items-center gap-2">
                  <select className={cn(inputCls, 'w-40')} value={draft.owner} onChange={(e) => setDraft({ ...draft, owner: e.target.value })} aria-label="Goal owner">
                    <option value="">No owner</option>
                    {(agents.data ?? []).filter((a) => a.status !== 'terminated').map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
                  </select>
                  <input type="date" className={cn(inputCls, 'w-40')} value={draft.due} onChange={(e) => setDraft({ ...draft, due: e.target.value })} aria-label="Goal due date" />
                  <Button disabled={!draft.title.trim()} onClick={() => saveEdit(g.id)}>Save</Button>
                  <Button kind="ghost" onClick={() => setEditing(null)}>Cancel</Button>
                </div>
                <textarea className={cn(inputFull, 'min-h-[56px]')} value={draft.description} onChange={(e) => setDraft({ ...draft, description: e.target.value })} placeholder="Description" aria-label="Goal description" />
              </div>
            )}
            {diagramsFor === g.id && (
              <div className="mt-2 ml-6">
                <LinkedDiagrams orgId={orgId} entityType="goal" entityId={g.id} onOpen={setDiagramDoc} bare showEmpty />
              </div>
            )}
          </div>
        ))}
      </div>
      {diagramDoc && <DocumentViewer documentId={diagramDoc} onClose={() => setDiagramDoc(null)} />}
    </div>
  );
}

/** Review a plan in the Inbox: edit it, ask for changes, approve or reject. */
export function PlanDetail({ a, agents, onDone }: { a: Approval; agents: Agent[] | null; onDone: () => void }) {
  const plan = a.payload as unknown as Plan;
  const [items, setItems] = useState<PlanItem[]>(plan.items);
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [diagram, setDiagram] = useState<ScenePreview | null>(null);
  const [diagramOpen, setDiagramOpen] = useState(false);
  const { openTask } = useOrgUiStore();
  // A newer revision replaces what's shown, even mid-edit: approving stale work is the risk.
  useEffect(() => setItems(plan.items), [plan.revision]); // eslint-disable-line react-hooks/exhaustive-deps
  const edited = JSON.stringify(items) !== JSON.stringify(plan.items);
  const able = (agents ?? []).filter((x) => x.status !== 'terminated' && x.status !== 'pending_approval');

  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await fn();
      setError(null);
      onDone();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const change = (i: number, patch: Partial<PlanItem>) => setItems((list) => list.map((it, n) => (n === i ? { ...it, ...patch } : it)));
  // Moving or removing renumbers: dependencies follow, and any that would point forward are dropped.
  const reorder = (mapping: (number | null)[], next: PlanItem[]) =>
    setItems(next.map((it, i) => ({ ...it, dependsOn: it.dependsOn.map((d) => mapping[d]).filter((d): d is number => d !== null && d < i) })));
  const remove = (i: number) => reorder(items.map((_, n) => (n === i ? null : n > i ? n - 1 : n)), items.filter((_, n) => n !== i));
  const move = (i: number, to: number) => {
    const next = [...items];
    [next[i], next[to]] = [next[to], next[i]];
    reorder(items.map((_, n) => (n === i ? to : n === to ? i : n)), next);
  };

  return (
    <div className="p-5 space-y-4 text-[12px]">
      <div className="space-y-1">
        <p className="text-[11px] text-muted-foreground">{ago(a.updatedAt)} · from {actorName(a.requestedBy, agents)} · revision {plan.revision}</p>
        <h2 className="text-[15px] font-semibold text-foreground">Plan · {plan.goalTitle}</h2>
        {plan.summary && <p className="text-muted-foreground whitespace-pre-wrap">{plan.summary}</p>}
        {plan.sprintId && (
          <p className="text-[11px] text-info">
            Approving adds these tasks to {plan.sprintName ?? 'the sprint'}.
          </p>
        )}
        <div className="flex items-center gap-3">
          {a.taskId && <button className="text-[11px] text-accent hover:underline" onClick={() => openTask(a.taskId)}>Open the planning task</button>}
          <Button
            kind="ghost"
            onClick={async () => {
              try {
                const scene = await planScene(items.map((it) => ({ title: it.title, dependsOn: it.dependsOn })));
                setDiagram(scene);
                setDiagramOpen(true);
              } catch (e) {
                setError(orgErrorMessage(e));
              }
            }}
          >
            View as diagram
          </Button>
        </div>
      </div>
      <ol className="space-y-2">
        {items.map((it, i) => (
          <li key={i} className="rounded-lg border border-border p-2.5 space-y-1.5">
            <div className="flex items-center gap-2">
              <span className="w-5 text-right tabular-nums text-muted-foreground">{i + 1}</span>
              <input className={inputFull} value={it.title} onChange={(e) => change(i, { title: e.target.value })} aria-label={`Task ${i + 1} title`} />
              <select className={cn(inputCls, 'w-36')} value={it.assigneeAgentId} onChange={(e) => change(i, { assigneeAgentId: e.target.value })} aria-label={`Task ${i + 1} assignee`}>
                {!able.some((x) => x.id === it.assigneeAgentId) && <option value={it.assigneeAgentId}>Can't take work</option>}
                {able.map((x) => (
                  <option key={x.id} value={x.id}>{x.name}</option>
                ))}
              </select>
              <span className="w-14 text-right text-muted-foreground">{it.estimate ? formatMoney(it.estimate) : '—'}</span>
              <button aria-label={`Move task ${i + 1} up`} disabled={i === 0} onClick={() => move(i, i - 1)} className="p-1 text-muted-foreground hover:text-foreground disabled:opacity-30"><ArrowUp size={12} /></button>
              <button aria-label={`Move task ${i + 1} down`} disabled={i === items.length - 1} onClick={() => move(i, i + 1)} className="p-1 text-muted-foreground hover:text-foreground disabled:opacity-30"><ArrowDown size={12} /></button>
              <button aria-label={`Remove task ${i + 1}`} onClick={() => remove(i)} className="p-1 text-muted-foreground hover:text-error"><Trash2 size={12} /></button>
            </div>
            {it.description && <p className="pl-7 text-muted-foreground whitespace-pre-wrap">{it.description}</p>}
            {it.dependsOn.length > 0 && <p className="pl-7 text-[11px] text-muted-foreground">Waits for {it.dependsOn.map((d) => d + 1).join(', ')}</p>}
          </li>
        ))}
      </ol>
      {plan.mapChanges && (
        <div className="space-y-1">
          <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Adds to the Map</p>
          <div className="flex flex-wrap items-center gap-1.5">
            {plan.mapChanges.addNodes.map((n) => <span key={n.label} className="rounded-md border border-dashed border-success/70 px-2 py-0.5 text-foreground">+ {n.label} <span className="text-muted-foreground">{n.kind}</span></span>)}
            {plan.mapChanges.addEdges.map((e) => <span key={`${e.from}>${e.to}`} className="text-muted-foreground">{e.from} → <span className="text-success">{e.to}</span></span>)}
          </div>
        </div>
      )}
      {plan.totalEstimate > 0 && <p className="text-muted-foreground">Estimated total {formatMoney(plan.totalEstimate)}</p>}
      <ErrorNote message={error} />
      <textarea className={cn(inputFull, 'min-h-[52px]')} value={note} onChange={(e) => setNote(e.target.value)} placeholder="What should change, or why you're rejecting it" aria-label="Note" />
      <div className="flex flex-wrap gap-2">
        {edited ? (
          <>
            <Button kind="primary" disabled={busy} onClick={() => act(() => editPlan(a.id, items, plan.revision))}>Save edits</Button>
            <Button kind="ghost" disabled={busy} onClick={() => setItems(plan.items)}>Undo edits</Button>
          </>
        ) : (
          <Button kind="primary" disabled={busy} onClick={() => act(() => decidePlan(a.id, true, plan.revision, note.trim() || undefined))}>Approve and start</Button>
        )}
        <Button disabled={busy || !note.trim()} onClick={() => act(() => requestPlanChanges(a.id, note))}>Ask for changes</Button>
        <Button kind="ghost" disabled={busy} onClick={() => act(() => decidePlan(a.id, false, plan.revision, note.trim() || undefined))}>Reject</Button>
      </div>

      {diagramOpen && diagram && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6" onClick={() => setDiagramOpen(false)}>
          <div className="flex max-h-[85vh] w-full max-w-5xl flex-col rounded-xl border border-border bg-background shadow-2xl" onClick={(e) => e.stopPropagation()}>
            <header className="flex items-center gap-2 border-b border-border px-4 py-3">
              <Target size={14} className="text-muted-foreground" />
              <span className="text-sm font-medium text-foreground">Plan · {plan.goalTitle}</span>
              <span className="text-[11px] text-muted-foreground">{diagram.nodes} tasks · {diagram.edges} waits</span>
              <button onClick={() => setDiagramOpen(false)} className="ml-auto p-1 text-muted-foreground hover:text-foreground" aria-label="Close diagram">×</button>
            </header>
            <div className="flex-1 overflow-auto bg-white p-6">
              <StaticDiagram svg={diagram.svg} alt="Plan" />
            </div>
            {diagram.outline && <p className="border-t border-border px-4 py-2 text-[11px] text-muted-foreground">{diagram.outline}</p>}
          </div>
        </div>
      )}
    </div>
  );
}
