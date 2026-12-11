// Task page, chat first (Conductor-style): the conversation with the agent
// fills the main column (the brief as the first message, agent / Board / system
// messages, settled requests inline, a "working" line while a run is live), and
// the composer sits at the bottom with what needs you just above it (open
// questions, recovery, the result to accept / send back / discard). A side panel
// (toggle, remembered) holds the rest in tabs: Details (properties, status
// moves, tree controls, Email, title/description, dependencies, materials,
// diagrams), Changes (worktree, services) and Runs. Every task opens here
// (`openTask`); Back returns to where it was opened from.

import { ServicesCard } from './services';
import { FeedbackButtons } from './feedback';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowLeft, Code2, Flag, Folder, GitMerge, Loader2, Mail, PanelRight, Send, Star, Trash2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { usePasteImages } from '../../hooks/use-paste-images';
import {
  navLinks,
  setTaskRead,
  toggleStar,
  goalAncestry,
  taskCases,
  acceptResult,
  discardResult,
  getTask,
  listAgents,
  listComments,
  listTasks,
  listProjects,
  listSprints,
  addBlocker,
  removeBlocker,
  deleteComment,
  dependencyMap,
  diagramLinks,
  listRuns,
  openBlockers,
  orgErrorMessage,
  sendBack,
  taskInteractions,
  taskRecovery,
  taskResult,
  transitionTask,
  updateTask,
  startEmail,
  taskFeedback,
} from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import { useToastStore } from '../../stores/toast-store';
import { attachPastedImages } from '../../lib/clipboard-images';
import { openEditorProjectWindow, openEditorWindow } from '../../lib/editor-api';
import type { Comment, Interaction, TaskPriority, TaskStatus } from '../../types/org';
import { InteractionCard } from './interaction-card';
import { TaskComposer } from './composer';
import { DocumentViewer, TaskMaterials } from './documents';
import { WorktreeCard } from './worktree';
import { SessionReset, TreeControl } from './tree-control';
import { actorName, ago, Avatar, Button, ErrorNote, formatMoney, inputCls, inputFull, NotFound, Pill, RunStatusPill, TaskStatusPill } from './ui';

/** Board shortcuts per status; Rust rejects anything the status machine forbids. */
const MOVES: Partial<Record<TaskStatus, { to: TaskStatus; label: string }[]>> = {
  backlog: [{ to: 'todo', label: 'Move to To do' }],
  blocked: [
    { to: 'todo', label: 'Unblock' },
    { to: 'cancelled', label: 'Cancel' },
  ],
  todo: [
    { to: 'blocked', label: 'Mark blocked' },
    { to: 'cancelled', label: 'Cancel' },
  ],
  in_progress: [
    { to: 'in_review', label: 'Request review' },
    { to: 'cancelled', label: 'Cancel' },
  ],
  done: [{ to: 'todo', label: 'Reopen' }],
};

/** Priority chip tone: critical and high stand out; medium and low stay quiet. */
const PRIORITY_TONE: Record<TaskPriority, 'error' | 'warning' | 'muted'> = {
  critical: 'error',
  high: 'warning',
  medium: 'muted',
  low: 'muted',
};

const SIDE_KEY = 'kite.task.side';
/** The side panel's remembered state ('open' | 'closed'); unreadable storage counts as open. */
function readSide(): string | null {
  try {
    return localStorage.getItem(SIDE_KEY);
  } catch {
    return null;
  }
}
/** Remember the side panel's state; a failure only loses the preference. */
function writeSide(v: 'open' | 'closed') {
  try {
    localStorage.setItem(SIDE_KEY, v);
  } catch {
    // Remembering is a convenience.
  }
}

/** The result waiting for review, pinned above the composer: accept (and merge), discard, or send back with a note. */
function ResultCard({ taskId, onError }: { taskId: string; onError: (m: string | null) => void }) {
  const result = useOrgData(() => taskResult(taskId), [taskId]);
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState(false);
  const r = result.data;
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    onError(null);
    try {
      await fn();
    } catch (e) {
      onError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="rounded-2xl border border-accent/30 bg-accent/5 px-4 py-3 shadow-sm" aria-label="Result">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span className="inline-flex h-7 w-7 items-center justify-center rounded-full bg-accent/15 text-accent">
          <GitMerge size={14} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-[13px] font-medium text-foreground">Ready for your review</p>
          {r?.diff ? (
            <p className="text-[12px] text-muted-foreground">
              {r.diff.filesChanged} file{r.diff.filesChanged === 1 ? '' : 's'} changed ·{' '}
              <span className="text-success">+{r.diff.insertions}</span> <span className="text-error">−{r.diff.deletions}</span>
            </p>
          ) : (
            <p className="text-[12px] text-muted-foreground">No code changes (or no repository).</p>
          )}
        </div>
        <Button kind="danger" disabled={busy} onClick={() => confirm('Throw this work away and cancel the task?') && act(() => discardResult(taskId))}>
          <Trash2 size={13} /> Discard
        </Button>
        <Button kind="primary" disabled={busy} onClick={() => act(() => acceptResult(taskId))}>
          <GitMerge size={13} /> {r?.diff ? 'Accept & merge' : 'Accept'}
        </Button>
      </div>
      {r?.branchDir && <p className="mt-2 truncate font-mono text-[11px] text-muted-foreground" title={r.branchDir}>{r.branchDir}</p>}
      <div className="mt-2 flex gap-2">
        <input className={inputFull} value={note} onChange={(e) => setNote(e.target.value)} placeholder="What should change? (sends it back to the agent)" aria-label="What should change" />
        <Button disabled={busy || !note.trim()} onClick={() => act(() => sendBack(taskId, note.trim()).then(() => setNote('')))}>
          <Send size={13} /> Send back
        </Button>
      </div>
    </section>
  );
}

/** One task on the full-page Task section: details, result, discussion and runs. Close returns to where it was opened from. */
export function TaskPanel({ taskId, orgId }: { taskId: string; orgId: string }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const task = useOrgData(() => getTask(taskId), [taskId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const comments = useOrgData(() => listComments(taskId), [taskId]);
  const votes = useOrgData(() => taskFeedback(taskId), [taskId]);
  const chain = useOrgData(() => { const g = task.data?.goalId; return g ? goalAncestry(g) : Promise.resolve([]); }, [taskId, task.data?.goalId]);
  const cases = useOrgData(() => taskCases(taskId), [taskId]);
  const openCase = useOrgUiStore((u) => u.openCase);
  const blockers = useOrgData(() => openBlockers(taskId), [taskId]);
  const diagrams = useOrgData(() => diagramLinks(orgId, 'task', taskId), [orgId, taskId]);
  const tasks = useOrgData(() => listTasks({ orgId, limit: 100 }), [orgId]);
  const [blocker, setBlocker] = useState('');
  const [depDoc, setDepDoc] = useState<string | null>(null);
  const [depBusy, setDepBusy] = useState(false);
  const runs = useOrgData(() => listRuns(orgId, { taskId, limit: 20 }), [taskId]);
  const recovery = useOrgData(() => taskRecovery(taskId), [taskId]);
  const requests = useOrgData(() => taskInteractions(taskId), [taskId]);
  const nav = useOrgData(() => navLinks(orgId), [orgId]);
  const starred = (nav.data?.starred ?? []).some((l) => l.kind === 'task' && l.id === taskId);
  // Looking at a task reads it (personal Inbox state, no Ledger row); new comments while it's open stay read.
  useEffect(() => {
    setTaskRead(taskId, true).catch(() => {});
  }, [taskId, comments.data?.length]);
  const [error, setError] = useState<string | null>(null);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const sprints = useOrgData(() => listSprints(orgId), [orgId]);
  const [editTitle, setEditTitle] = useState('');
  const [editDescription, setEditDescription] = useState('');
  const t = task.data;
  // Side panel open/closed and its tab are remembered on this Mac.
  const [sideOpen, setSideOpen] = useState(() => readSide() !== 'closed');
  const toggleSide = () =>
    setSideOpen((v) => {
      writeSide(v ? 'closed' : 'open');
      return !v;
    });
  const [sideTab, setSideTab] = useState<'details' | 'changes' | 'runs'>('details');
  // The chat follows new messages while you're at (or near) the bottom, and starts at the bottom.
  const scroller = useRef<HTMLDivElement>(null);
  const seen = useRef<string | null>(null);
  const threadSize = (comments.data?.length ?? 0) + (requests.data?.length ?? 0);
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const first = seen.current !== taskId;
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 160;
    if (first || near) el.scrollTop = el.scrollHeight;
    if (comments.data) seen.current = taskId;
  }, [taskId, threadSize, comments.data, !!t]);
  useEffect(() => {
    if (t) {
      setEditTitle(t.title);
      setEditDescription(t.description ?? '');
    }
  }, [t?.id, t?.title, t?.description]);

  const run = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };

  // A screenshot pasted while this task is open attaches to it, wherever the
  // focus is: no saving to a folder first. Text pastes are left alone.
  usePasteImages(async (files) => {
    setError(null);
    try {
      const made = await attachPastedImages(taskId, files);
      useToastStore.getState().show({
        kind: 'success',
        title: made.length === 1 ? 'Screenshot attached' : `${made.length} screenshots attached`,
        body: made.map((a) => a.fileName).join(', '),
      });
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  });

  if (!t)
    return (
      <div className="mx-auto w-full max-w-[780px]">
        <NotFound what="task" error={task.error} loading={!task.error} onBack={() => openTask(null)} />
      </div>
    );
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated');
  const projectName = t.projectId ? (projects.data ?? []).find((p) => p.id === t.projectId)?.name : undefined;
  const openEditor = () => {
    setError(null);
    const opening = t.worktreePath
      ? openEditorWindow(t.id).catch((e) => {
          // The worktree may have been merged or discarded; the project's
          // repository is still useful.
          if (t.projectId) return openEditorProjectWindow(t.projectId);
          throw e;
        })
      : t.projectId
        ? openEditorProjectWindow(t.projectId)
        : null;
    opening?.catch((e) => setError(orgErrorMessage(e)));
  };
  const open = (requests.data ?? []).filter((r) => r.status === 'pending');
  const answeredByReply = open.some((r) => r.supersedeOnBoardComment);
  // Settled requests sit in the discussion at the time they were asked.
  const thread: ({ at: string; comment: Comment } | { at: string; request: Interaction })[] = [
    ...(comments.data ?? []).map((c) => ({ at: c.createdAt, comment: c })),
    ...(requests.data ?? []).filter((r) => r.status !== 'pending').map((r) => ({ at: r.createdAt, request: r })),
  ].sort((a, b) => a.at.localeCompare(b.at));

  const assignee = t.assigneeAgentId ? (agents.data ?? []).find((a) => a.id === t.assigneeAgentId) : undefined;
  const working = (runs.data ?? []).some((r) => r.status === 'running' || r.status === 'queued');
  const totalCost = (runs.data ?? []).reduce((sum, r) => sum + (r.cost ?? 0), 0);
  const creator = actorName(t.createdBy, agents.data);
  const moves = MOVES[t.status] ?? [];

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      {/* Top bar: back, identity, status, and the page's tools. */}
      <header className="flex h-12 shrink-0 items-center gap-2 border-b border-border px-3">
        <button aria-label="Back" title="Back" onClick={() => openTask(null)} className="rounded-md p-1.5 text-muted-foreground hover:bg-surface-hover hover:text-foreground">
          <ArrowLeft size={15} />
        </button>
        <span className="shrink-0 font-mono text-[11px] text-muted-foreground">{t.identifier}</span>
        <h1 className="min-w-0 truncate text-[13px] font-semibold text-foreground" title={t.title}>{t.title}</h1>
        <div className="flex shrink-0 items-center gap-1.5">
          <TaskStatusPill status={t.status} />
          <Pill icon={Flag} label={t.priority[0].toUpperCase() + t.priority.slice(1)} tone={PRIORITY_TONE[t.priority]} />
          {projectName && <span className="hidden md:inline-flex"><Pill icon={Folder} label={projectName} tone="muted" /></span>}
        </div>
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {assignee && (
            <span className="mr-1 hidden items-center gap-1.5 rounded-full border border-border px-2 py-0.5 text-[11px] text-foreground lg:inline-flex" title={`Assigned to ${assignee.name}`}>
              <Avatar name={assignee.name} size={16} />
              {assignee.name}
              {working && <Loader2 size={11} className="animate-spin text-info" aria-label="Working" />}
            </span>
          )}
          <Button
            kind="ghost"
            className="h-7 px-2 text-[11px]"
            title={
              t.worktreePath
                ? 'Open this task in Kite Code'
                : t.projectId
                  ? 'Open the project repository directly (no worktree)'
                  : 'This task has no worktree or project repository yet'
            }
            disabled={!t.worktreePath && !t.projectId}
            onClick={openEditor}
          >
            <Code2 size={13} /> <span className="hidden sm:inline">Open editor</span>
          </Button>
          <button
            aria-label={starred ? 'Unstar task' : 'Star task'}
            title={starred ? 'Unstar' : 'Star (shows in the sidebar)'}
            onClick={() => toggleStar(orgId, 'task', t.id).then(() => nav.reload()).catch((e) => setError(orgErrorMessage(e)))}
            className="rounded-md p-1.5 hover:bg-surface-hover"
          >
            <Star size={15} className={starred ? 'fill-warning text-warning' : 'text-muted-foreground'} />
          </button>
          <button
            aria-label={sideOpen ? 'Hide details' : 'Show details'}
            aria-pressed={sideOpen}
            title={sideOpen ? 'Hide details' : 'Show details'}
            onClick={() => toggleSide()}
            className={cn('rounded-md p-1.5 hover:bg-surface-hover', sideOpen ? 'text-foreground' : 'text-muted-foreground')}
          >
            <PanelRight size={15} />
          </button>
        </div>
      </header>

      <div className="relative flex min-h-0 flex-1">
        {/* The chat: the main, big column. */}
        <main className="flex min-w-0 flex-1 flex-col">
          <div ref={scroller} className="min-h-0 flex-1 overflow-y-auto">
            <div className="mx-auto w-full max-w-[780px] space-y-5 px-6 py-6">
              {/* The brief opens the conversation. */}
              <article className="rounded-2xl border border-border bg-surface/60 px-5 py-4">
                <div className="flex items-center gap-2 text-[11px] text-muted-foreground">
                  <Avatar name={creator} size={20} />
                  <span className="font-medium text-foreground">{creator}</span>
                  <span>· brief · {ago(t.createdAt)}</span>
                </div>
                <h2 className="mt-2 text-[15px] font-semibold leading-snug text-foreground">{t.title}</h2>
                {t.description ? (
                  <p className="mt-1.5 whitespace-pre-wrap break-words text-[13px] leading-relaxed text-foreground/90">{t.description}</p>
                ) : (
                  <p className="mt-1.5 text-[12px] text-muted-foreground">No description. Add one under Details, or just tell the agent below.</p>
                )}
                {((chain.data ?? []).length > 0 || (cases.data ?? []).length > 0) && (
                  <div className="mt-3 space-y-1 border-t border-border/60 pt-2.5 text-[11px] text-muted-foreground">
                    {(chain.data ?? []).length > 0 && <p>Why: {chain.data!.map((g) => g.title).join(' → ')}</p>}
                    {(cases.data ?? []).length > 0 && (
                      <p>
                        Case:{' '}
                        {cases.data!.map((c) => (
                          <button key={c.id} className="mr-2 text-foreground hover:underline" onClick={() => openCase(c.id)}>
                            {c.identifier} {c.title}
                          </button>
                        ))}
                      </p>
                    )}
                  </div>
                )}
              </article>

              {thread.length === 0 && !working && (
                <p className="py-6 text-center text-[12px] text-muted-foreground">No messages yet. Tell the agent what you want below and it picks the task up.</p>
              )}

              {thread.map((item) => {
                if ('request' in item)
                  return (
                    <div key={item.request.id} className="pl-9">
                      <InteractionCard i={item.request} compact onChanged={requests.reload} />
                    </div>
                  );
                const c = item.comment;
                const who = actorName(c.author, agents.data);
                if (c.author.type === 'system')
                  return (
                    <div key={c.id} className="flex items-center gap-3 text-[11px] text-muted-foreground" role="note">
                      <span className="h-px flex-1 bg-border" />
                      <span className="max-w-[80%] whitespace-pre-wrap text-center">{c.body} · {ago(c.createdAt)}</span>
                      <span className="h-px flex-1 bg-border" />
                    </div>
                  );
                if (c.author.type === 'board')
                  return (
                    <div key={c.id} className="group flex flex-col items-end">
                      <div className="max-w-[80%] whitespace-pre-wrap break-words rounded-2xl rounded-br-md border border-accent/20 bg-accent/10 px-4 py-2.5 text-[13px] leading-relaxed text-foreground">
                        {c.body}
                      </div>
                      <div className="mt-1 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                        <span>{ago(c.createdAt)}</span>
                        <button
                          aria-label="Delete comment"
                          title="Delete your comment"
                          onClick={async () => {
                            try {
                              await deleteComment(c.id);
                              comments.reload();
                            } catch (e) {
                              setError(orgErrorMessage(e));
                            }
                          }}
                          className="rounded p-0.5 opacity-0 transition hover:bg-surface-hover hover:text-error focus:opacity-100 group-hover:opacity-100"
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    </div>
                  );
                return (
                  <div key={c.id} className="flex gap-3">
                    <Avatar name={who} size={26} />
                    <div className="min-w-0 flex-1">
                      <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                        <span className="font-medium text-foreground">{who}</span> · {ago(c.createdAt)}
                        <FeedbackButtons commentId={c.id} current={votes.data?.find(([id]) => id === c.id)?.[1] ?? null} onChanged={votes.reload} />
                      </p>
                      <div className="mt-1 whitespace-pre-wrap break-words text-[13px] leading-relaxed text-foreground">{c.body}</div>
                    </div>
                  </div>
                );
              })}

              {working && (
                <div className="flex items-center gap-3 text-[12px] text-muted-foreground" role="status">
                  <Avatar name={assignee?.name ?? 'Agent'} size={26} />
                  <span className="inline-flex items-center gap-2 rounded-2xl border border-border bg-surface/60 px-3 py-2">
                    <span className="flex gap-1" aria-hidden>
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-muted-foreground [animation-delay:-0.3s]" />
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-muted-foreground [animation-delay:-0.15s]" />
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-muted-foreground" />
                    </span>
                    {assignee?.name ?? 'The agent'} is working…
                  </span>
                </div>
              )}
            </div>
          </div>

          {/* What needs you sits on top of the composer. */}
          <div className="shrink-0 border-t border-border/60 bg-background/95 backdrop-blur">
            <div className="mx-auto w-full max-w-[780px] space-y-2.5 px-6 pb-4 pt-3">
              <ErrorNote message={error} />
              {recovery.data && (
                <div className={cn('rounded-xl border px-4 py-2.5 text-[12px]', recovery.data.status === 'needs_board' ? 'border-error/30 bg-error/10' : 'border-info/30 bg-info/10')}>
                  <p className="font-medium text-foreground">
                    {recovery.data.status === 'needs_board'
                      ? 'Needs your attention (see Inbox)'
                      : recovery.data.status === 'waiting_quota'
                        ? `Waiting for the usage limit to reset${recovery.data.nextAttemptAt ? ` (${new Date(recovery.data.nextAttemptAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })})` : ''}`
                        : `Retrying ${recovery.data.nextAttemptAt ? ago(recovery.data.nextAttemptAt) : 'soon'} · attempt ${recovery.data.attempts} of ${recovery.data.maxAttempts}`}
                  </p>
                  <p className="text-muted-foreground">{recovery.data.explanation}</p>
                </div>
              )}
              {open.length > 0 && (
                <div className="max-h-[40vh] space-y-2 overflow-y-auto">
                  <p className="text-[11px] font-semibold uppercase tracking-wider text-warning">Waiting for you</p>
                  {open.map((r) => (
                    <InteractionCard key={r.id} i={r} compact onChanged={requests.reload} />
                  ))}
                </div>
              )}
              {t.status === 'in_review' && <ResultCard taskId={t.id} onError={setError} />}
              <TaskComposer
                key={t.id}
                taskId={t.id}
                placeholder={answeredByReply ? 'Reply here to answer the question above' : `Message ${assignee?.name ?? 'the agent'}…`}
              />
            </div>
          </div>
        </main>

        {/* Side panel: everything that isn't the conversation. Overlays on narrow windows. */}
        {sideOpen && (
          <aside className="absolute inset-y-0 right-0 z-20 flex w-[340px] flex-col border-l border-border bg-background shadow-xl lg:static lg:z-auto lg:shadow-none" aria-label="Task details">
            <nav className="flex h-10 shrink-0 items-center gap-1 border-b border-border px-2" role="tablist" aria-label="Task details tabs">
              {(
                [
                  ['details', 'Details'],
                  ['changes', 'Changes'],
                  ['runs', `Runs${(runs.data ?? []).length ? ` · ${runs.data!.length}` : ''}`],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  role="tab"
                  aria-selected={sideTab === id}
                  onClick={() => setSideTab(id)}
                  className={cn(
                    'rounded-md px-2.5 py-1 text-[12px] transition',
                    sideTab === id ? 'bg-surface-hover font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {label}
                </button>
              ))}
              <button aria-label="Hide details" onClick={() => toggleSide()} className="ml-auto rounded-md p-1 text-muted-foreground hover:bg-surface-hover lg:hidden">
                <X size={14} />
              </button>
            </nav>

            <div className="min-h-0 flex-1 overflow-y-auto">
              {sideTab === 'details' && (
                <div className="space-y-5 p-4">
                  <dl className="space-y-1">
                    <PropRow label="Assignee">
                      <select className={propSelect} value={t.assigneeAgentId ?? ''} onChange={(e) => run(() => updateTask(t.id, { assigneeAgentId: e.target.value || null }))}>
                        <option value="">Unassigned</option>
                        {live.map((a) => (
                          <option key={a.id} value={a.id}>
                            {a.name}
                            {a.status === 'paused' ? ' (paused)' : ''}
                          </option>
                        ))}
                      </select>
                    </PropRow>
                    <PropRow label="Priority">
                      <select className={propSelect} value={t.priority} onChange={(e) => run(() => updateTask(t.id, { priority: e.target.value as never }))}>
                        {['critical', 'high', 'medium', 'low'].map((p) => (
                          <option key={p} value={p}>
                            {p[0].toUpperCase() + p.slice(1)}
                          </option>
                        ))}
                      </select>
                    </PropRow>
                    <PropRow label="Project">
                      <select className={propSelect} value={t.projectId ?? ''} onChange={(e) => run(() => updateTask(t.id, { projectId: e.target.value || null }))}>
                        <option value="">No project</option>
                        {(projects.data ?? []).map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                      </select>
                    </PropRow>
                    <PropRow label="Sprint">
                      <select className={propSelect} value={t.sprintId ?? ''} onChange={(e) => run(() => updateTask(t.id, { sprintId: e.target.value || null }))}>
                        <option value="">No sprint</option>
                        {(sprints.data ?? []).map((sp) => (
                          <option
                            key={sp.sprint.id}
                            value={sp.sprint.id}
                            disabled={sp.sprint.status !== 'planned' && sp.sprint.status !== 'active' && sp.sprint.id !== t.sprintId}
                          >
                            {sp.sprint.name}
                            {sp.sprint.status === 'completed' ? ' (completed)' : sp.sprint.status === 'cancelled' ? ' (cancelled)' : ''}
                          </option>
                        ))}
                      </select>
                    </PropRow>
                    <PropRow label="Review">
                      <select className={propSelect} value={t.reviewPolicy ?? 'anyone'} onChange={(e) => run(() => updateTask(t.id, { reviewPolicy: e.target.value as never }))}>
                        <option value="anyone">Anyone can sign off</option>
                        <option value="not_creator">Not the creator</option>
                        <option value="human_only">Board only</option>
                      </select>
                    </PropRow>
                    <BillingCode key={t.id + (t.billingCode ?? '')} code={t.billingCode} onSave={(billingCode) => run(() => updateTask(t.id, { billingCode }))} />
                    <PropRow label="Updated">
                      <span className="px-2 text-[12px] text-muted-foreground">{ago(t.updatedAt)}</span>
                    </PropRow>
                  </dl>

                  {(moves.length > 0 || t.status !== 'done') && (
                    <SideSection title="Actions">
                      <div className="flex flex-wrap items-start gap-1.5">
                        {moves.map((m) => (
                          <Button key={m.to} kind="secondary" className="px-2.5 py-1 text-[12px]" onClick={() => run(() => transitionTask(t.id, m.to, t.statusVersion))}>
                            {m.label}
                          </Button>
                        ))}
                        {t.status !== 'done' && (
                          <>
                            <TreeControl taskId={t.id} status={t.status} />
                            <EmailFromTask taskId={t.id} onDone={() => {}} />
                            {(runs.data?.length ?? 0) > 0 && <SessionReset taskId={t.id} />}
                          </>
                        )}
                      </div>
                    </SideSection>
                  )}

                  <SideSection title="Title & description">
                    <div className="space-y-2">
                      <input className={inputFull} value={editTitle} onChange={(e) => setEditTitle(e.target.value)} aria-label="Task title" />
                      <textarea className={cn(inputFull, 'min-h-[88px]')} value={editDescription} onChange={(e) => setEditDescription(e.target.value)} placeholder="Description" aria-label="Task description" />
                      <Button
                        kind="secondary"
                        className="px-2.5 py-1 text-[12px]"
                        disabled={!editTitle.trim() || (editTitle === t.title && editDescription === (t.description ?? ''))}
                        onClick={() => run(() => updateTask(t.id, { title: editTitle.trim(), description: editDescription.trim() || null }))}
                      >
                        Save
                      </Button>
                    </div>
                  </SideSection>

                  <SideSection
                    title="Dependencies"
                    action={
                      <Button
                        kind="ghost"
                        className="h-6 px-2 text-[11px]"
                        disabled={depBusy}
                        onClick={async () => {
                          setDepBusy(true);
                          try {
                            const doc = await dependencyMap(orgId, taskId);
                            setDepDoc(doc.id);
                            blockers.reload();
                          } catch (e) {
                            setError(orgErrorMessage(e));
                          } finally {
                            setDepBusy(false);
                          }
                        }}
                      >
                        {depBusy ? 'Drawing…' : 'Map'}
                      </Button>
                    }
                  >
                    <div className="space-y-2 text-[12px]">
                      {(blockers.data ?? []).length === 0 ? (
                        <p className="text-muted-foreground">Nothing blocks this task.</p>
                      ) : (
                        <ul className="space-y-1">
                          {blockers.data!.map((b) => (
                            <li key={b.id} className="flex items-center gap-2">
                              <button onClick={() => openTask(b.id)} className="flex min-w-0 items-center gap-2 text-[12px] hover:underline">
                                <span className="font-mono text-muted-foreground">{b.identifier}</span> <span className="truncate">{b.title}</span> <TaskStatusPill status={b.status} />
                              </button>
                              <button
                                aria-label={`Remove dependency on ${b.identifier}`}
                                className="ml-auto rounded p-0.5 text-muted-foreground hover:bg-surface-hover hover:text-error"
                                onClick={async () => {
                                  try {
                                    await removeBlocker(taskId, b.id);
                                    blockers.reload();
                                  } catch (e) {
                                    setError(orgErrorMessage(e));
                                  }
                                }}
                              >
                                <X size={12} />
                              </button>
                            </li>
                          ))}
                        </ul>
                      )}
                      <div className="flex items-center gap-2">
                        <select className={cn(inputCls, 'min-w-0 flex-1')} value={blocker} onChange={(e) => setBlocker(e.target.value)} aria-label="Add a task this one waits for">
                          <option value="">Add a task this waits for…</option>
                          {(tasks.data?.tasks ?? [])
                            .filter((x) => x.id !== taskId && !(blockers.data ?? []).some((b) => b.id === x.id))
                            .map((x) => <option key={x.id} value={x.id}>{x.identifier} · {x.title}</option>)}
                        </select>
                        <Button
                          disabled={!blocker}
                          onClick={async () => {
                            try {
                              await addBlocker(taskId, blocker);
                              setBlocker('');
                              blockers.reload();
                            } catch (e) {
                              setError(orgErrorMessage(e));
                            }
                          }}
                        >
                          Add
                        </Button>
                      </div>
                    </div>
                  </SideSection>

                  <TaskMaterials taskId={t.id} />
                  {(diagrams.data ?? []).length > 0 && (
                    <SideSection title="Shown in diagrams">
                      <ul className="space-y-1 text-[12px]">
                        {(diagrams.data ?? []).map((d) => (
                          <li key={d.documentId}>
                            <button onClick={() => setDepDoc(d.documentId)} className="text-accent hover:underline">
                              {d.title || d.key}
                            </button>
                          </li>
                        ))}
                      </ul>
                    </SideSection>
                  )}
                </div>
              )}

              {sideTab === 'changes' && (
                <div className="space-y-4 p-4">
                  {t.worktreePath ? <WorktreeCard taskId={t.id} /> : <p className="text-[12px] text-muted-foreground">No worktree yet. The agent's changes appear here once it starts working in the repository.</p>}
                  <ServicesCard taskId={t.id} hasWorktree={!!t.worktreePath} />
                </div>
              )}

              {sideTab === 'runs' && (
                <div className="p-4">
                  {(runs.data ?? []).length === 0 ? (
                    <p className="text-[12px] text-muted-foreground">No runs yet.</p>
                  ) : (
                    <>
                      <p className="mb-2 text-[11px] text-muted-foreground">
                        {runs.data!.length} run{runs.data!.length === 1 ? '' : 's'} · <span className="tabular-nums text-foreground">{formatMoney(totalCost)}</span>
                      </p>
                      <ul className="divide-y divide-border rounded-xl border border-border">
                        {runs.data!.map((r) => (
                          <li key={r.id} className="flex items-center gap-2 px-3 py-2 text-[12px]">
                            <RunStatusPill status={r.status} />
                            <span className="text-muted-foreground">{ago(r.createdAt)}</span>
                            {r.error && <span className="max-w-[90px] truncate text-error" title={r.error}>{r.error}</span>}
                            <button
                              disabled={!r.chatId}
                              onClick={() => r.chatId && useAgentUiStore.getState().openChat(r.chatId)}
                              className="ml-auto text-[11px] text-accent hover:underline disabled:text-muted-foreground disabled:no-underline"
                            >
                              Open
                            </button>
                            <span className="tabular-nums text-foreground">{formatMoney(r.cost)}</span>
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                </div>
              )}
            </div>
          </aside>
        )}
      </div>
      {depDoc && <DocumentViewer documentId={depDoc} onClose={() => setDepDoc(null)} />}
    </div>
  );
}

/** Borderless select for a side-panel property row (fills on hover/focus, like Linear's properties). */
const propSelect =
  'w-full min-w-0 cursor-pointer rounded-md bg-transparent px-2 py-1 text-[12px] text-foreground hover:bg-surface-hover focus:bg-surface-hover focus:outline-none';

/** One property row in the side panel: a fixed label column and its control. */
function PropRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-[84px_1fr] items-center gap-2">
      <dt className="text-[12px] text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </div>
  );
}

/** A titled block in the side panel. */
function SideSection({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="space-y-2 border-t border-border/60 pt-4">
      <header className="flex items-center justify-between">
        <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">{title}</h3>
        {action}
      </header>
      {children}
    </section>
  );
}

/** Task billing code: saved on blur or Enter; costs of this task and of subtasks made later carry it. */
function BillingCode({ code, onSave }: { code: string | null; onSave: (code: string | null) => void }) {
  const [value, setValue] = useState(code ?? '');
  const save = () => {
    if (value.trim() !== (code ?? '')) onSave(value);
  };
  return (
    <PropRow label="Billing code">
      <input
        className={propSelect + ' cursor-text placeholder:text-muted-foreground/60'}
        value={value}
        maxLength={64}
        placeholder="None"
        title="Costs are grouped by it in Audit → Costs; new subtasks inherit it"
        aria-label="Billing code"
        onChange={(e) => setValue(e.target.value)}
        onBlur={save}
        onKeyDown={(e) => e.key === 'Enter' && (e.currentTarget as HTMLInputElement).blur()}
      />
    </PropRow>
  );
}

/** Email someone from this task (chat-channels/outbound-email): Rust checks it, sends through the Gmail channel, and their reply comes back to the task's agent in a child conversation. */
function EmailFromTask({ taskId, onDone }: { taskId: string; onDone: () => void }) {
  const [open, setOpen] = useState(false);
  const [to, setTo] = useState('');
  const [subject, setSubject] = useState('');
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!open) return <Button kind="ghost" onClick={() => setOpen(true)}><Mail size={12} /> Email</Button>;
  const send = async () => {
    setBusy(true);
    setError(null);
    try {
      const out = await startEmail(taskId, to, subject, text);
      setNote(out.replayed ? 'Already sent.' : 'Sent. The reply will come back to this task\'s agent.');
      setTo(''); setSubject(''); setText('');
      onDone();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="w-full rounded-lg border border-border p-3 space-y-2">
      <input className={inputFull} value={to} onChange={(e) => setTo(e.target.value)} placeholder="To (one address)" aria-label="To" />
      <input className={inputFull} value={subject} onChange={(e) => setSubject(e.target.value)} placeholder="Subject" aria-label="Subject" />
      <textarea className={inputFull + ' min-h-[70px]'} value={text} onChange={(e) => setText(e.target.value)} placeholder="Message" aria-label="Message" />
      <ErrorNote message={error} />
      {note && <p className="text-[11px] text-muted-foreground">{note}</p>}
      <div className="flex gap-2">
        <Button kind="primary" disabled={busy || !to.trim() || !subject.trim() || !text.trim()} onClick={() => void send()}>{busy ? 'Sending…' : 'Send email'}</Button>
        <Button kind="ghost" onClick={() => setOpen(false)}>Close</Button>
      </div>
    </div>
  );
}
