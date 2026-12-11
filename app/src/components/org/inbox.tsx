// Inbox: a Decisions tab (everything that needs the Board — recoveries, agent
// questions and confirmations, permission requests, hires and budget
// overrides — with J/K triage and a detail pane per kind) beside the personal
// task views (Mine, Unread, Recent, Blocked, All, Archived) from inbox-tasks.tsx.
// Guard can file hundreds of findings at once, so Decisions groups them (asks,
// then one group per check), folds groups, pages long ones, and adds search,
// filter and density controls; the words and tones come from Rust's records.
// Opened from the morning brief, the Inbox leads with the Board pack: the
// brief as it was sent (decisions, spend, work done), from `rust_org_last_brief`;
// otherwise a "Show the morning brief" link brings a missed brief back.

import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  CircleDollarSign,
  HelpCircle,
  Inbox as InboxIcon,
  ListChecks,
  MessageCircleQuestion,
  RotateCcw,
  Search,
  ShieldAlert,
  ShieldQuestion,
  UserPlus,
  Wrench,
  X,
  type LucideIcon,
} from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { approvalComments, commentApproval, lastBrief, decideApproval, listAgents, listApprovals, listFindings, listInteractions, listRecoveries, orgErrorMessage, repairWorkspace, requestRevision, resubmitApproval, resolveIncident, resolveRecovery, retryRecovery, updateTask } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Agent, Approval, Finding, Interaction, RecoveryAction } from '../../types/org';
import { FindingCard } from './map';
import { InteractionCard } from './interaction-card';
import { PlanDetail } from './goals';
import { actorName, ago, Button, Empty, ErrorNote, formatMoney, inputCls, inputFull } from './ui';
import { TaskInbox, type InboxTab } from './inbox-tasks';

const KIND: Record<string, { icon: typeof Check; label: string }> = {
  tool_call: { icon: ShieldQuestion, label: 'Permission' },
  request_board_approval: { icon: HelpCircle, label: 'Question' },
  hire_agent: { icon: UserPlus, label: 'Hire' },
  plan: { icon: ListChecks, label: 'Plan' },
  budget_override_required: { icon: CircleDollarSign, label: 'Budget' },
};

const str = (v: unknown) => (typeof v === 'string' ? v : '');

function summary(a: Approval, agents: Agent[] | null): string {
  const p = a.payload;
  switch (a.type) {
    case 'tool_call':
      return str(p.reason) || `${actorName(a.requestedBy, agents)} wants to use ${str(p.tool)}`;
    case 'request_board_approval':
      return `${actorName(a.requestedBy, agents)} asks: ${str(p.question)}`;
    case 'plan': {
      const n = Array.isArray(p.items) ? p.items.length : 0;
      return `${actorName(a.requestedBy, agents)}'s plan for “${str(p.goalTitle)}” · ${n} ${n === 1 ? 'task' : 'tasks'}${p.totalEstimate ? ` · est ${formatMoney(p.totalEstimate as number)}` : ''}`;
    }
    case 'hire_agent':
      return `${actorName(a.requestedBy, agents)} wants to hire ${str(p.name)}`;
    case 'budget_override_required':
      return `${str(p.name)} hit its ${formatMoney(p.limit as number)} budget`;
    default:
      return a.type.replace(/_/g, ' ');
  }
}

/** The exact thing a tool call would do, so the Board decides on facts. */
function ToolDetail({ a }: { a: Approval }) {
  const input = (a.payload.input ?? {}) as Record<string, unknown>;
  const body = str(input.command) || str(input.file_path) || JSON.stringify(input, null, 2);
  return (
    <div className="space-y-2">
      <p className="text-[11px] text-muted-foreground">Tool: <span className="font-mono text-foreground">{str(a.payload.tool)}</span></p>
      <pre className="text-[12px] font-mono bg-background border border-border rounded-lg p-3 whitespace-pre-wrap break-all max-h-60 overflow-auto">{body}</pre>
      {typeof input.content === 'string' && (
        <details className="text-[11px] text-muted-foreground">
          <summary className="cursor-pointer">Content to write</summary>
          <pre className="mt-1 font-mono bg-background border border-border rounded-lg p-3 whitespace-pre-wrap break-all max-h-60 overflow-auto">{input.content}</pre>
        </details>
      )}
    </div>
  );
}

function Detail({ a, agents, onDone }: { a: Approval; agents: Agent[] | null; onDone: () => void }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const [note, setNote] = useState('');
  const [raise, setRaise] = useState('');
  const [comment, setComment] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const comments = useOrgData(() => approvalComments(a.id), [a.id]);
  const options = Array.isArray(a.payload.options) ? (a.payload.options as string[]) : [];
  const pattern = str(a.payload.pattern);
  const open = a.status === 'pending' || a.status === 'revision_requested';

  useEffect(() => {
    setNote('');
    setRaise('');
    setComment('');
    setError(null);
  }, [a.id]);

  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onDone();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const approve = (n?: string, always?: boolean) => act(() => decideApproval(a.id, 'approve', n ?? (note.trim() || undefined), always));
  const reject = () => act(() => decideApproval(a.id, 'reject', note.trim() || undefined));
  const answerMissing = a.type === 'request_board_approval' && !note.trim() && options.length === 0;
  /** The item's main button: Resume agents for a budget stop, otherwise Approve / Answer. */
  const primary = () =>
    a.type === 'budget_override_required'
      ? act(async () => {
          const dollars = parseFloat(raise);
          const incidentId = str(a.payload.incidentId);
          if (raise.trim() && incidentId) await resolveIncident(incidentId, Math.round(dollars * 1_000_000));
          await decideApproval(a.id, 'approve', note.trim() || undefined);
        })
      : approve();

  // ⌘↵ presses the main button, also while typing the note or answer. Ignored
  // when another dialog is on top or a request is open (App.tsx sends it there).
  const primaryRef = useRef(primary);
  primaryRef.current = primary;
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Enter' || !(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
      if (document.querySelector('[data-request-surface],[role="dialog"]')) return;
      if (busy || answerMissing) return;
      e.preventDefault();
      primaryRef.current();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, busy, answerMissing]);

  return (
    <div className="p-5 space-y-4">
      <div className="space-y-1">
        <p className="text-[11px] text-muted-foreground">{ago(a.createdAt)} · from {actorName(a.requestedBy, agents)}</p>
        <h2 className="text-[15px] font-semibold text-foreground">{summary(a, agents)}</h2>
        {a.taskId && (
          <button className="text-[11px] text-accent hover:underline" onClick={() => openTask(a.taskId)}>
            Open the task
          </button>
        )}
      </div>

      {a.type === 'tool_call' && <ToolDetail a={a} />}

      {a.type === 'request_board_approval' && options.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {options.map((o) => (
            <Button key={o} disabled={busy} onClick={() => approve(o)}>
              {o}
            </Button>
          ))}
        </div>
      )}

      {a.type === 'budget_override_required' && (
        <div className="space-y-1">
          <p className="text-[12px] text-muted-foreground">
            Spent {formatMoney(a.payload.observed as number)} of {formatMoney(a.payload.limit as number)}. Its agents are paused until you decide.
          </p>
          <label className="flex items-center gap-2 text-[12px]">
            Raise the limit to $
            <input className={cn(inputCls, 'w-28')} inputMode="decimal" value={raise} onChange={(e) => setRaise(e.target.value)} placeholder="optional" />
          </label>
        </div>
      )}

      {open && (
        <>
      <textarea
        className={cn(inputFull, 'min-h-[64px]')}
        value={note}
        onChange={(e) => setNote(e.target.value)}
        placeholder={a.type === 'request_board_approval' ? 'Your answer' : 'Note for the agent (optional)'}
      />
      <ErrorNote message={error} />

      <div className="flex flex-wrap gap-2">
        {a.type === 'budget_override_required' ? (
          <Button kind="primary" disabled={busy} onClick={primary}>
            <Check size={13} /> Resume agents
            <kbd className="ml-1 text-[10px] opacity-60">⌘↵</kbd>
          </Button>
        ) : (
          <Button kind="primary" disabled={busy || answerMissing} onClick={primary}>
            <Check size={13} /> {a.type === 'request_board_approval' ? 'Answer' : 'Approve'}
            <kbd className="ml-1 text-[10px] opacity-60">⌘↵</kbd>
          </Button>
        )}
        {a.type === 'tool_call' && pattern && (
          <Button disabled={busy} onClick={() => approve(undefined, true)} title="Saves a rule; future calls that start with this run without asking. Chained commands still ask.">
            Always allow <span className="font-mono">{pattern}</span>
          </Button>
        )}
        <Button kind="danger" disabled={busy} onClick={reject}>
          <X size={13} /> Decline
        </Button>
        {a.status === 'pending' && (
          <Button kind="ghost" disabled={busy || !note.trim()} onClick={() => act(() => requestRevision(a.id, note.trim()))}>
            Request changes
          </Button>
        )}
        {a.status === 'revision_requested' && (
          <Button kind="secondary" disabled={busy} onClick={() => act(() => resubmitApproval(a.id))}>
            Resubmit
          </Button>
        )}
      </div>
        </>
      )}

      <div className="space-y-2 border-t border-border pt-3">
        <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Discussion</p>
        {(comments.data ?? []).length === 0 && <p className="text-[12px] text-muted-foreground">No comments yet.</p>}
        {(comments.data ?? []).map((c) => (
          <p key={c.id} className="text-[12px] text-foreground">
            <span className="font-medium">{actorName(c.author, agents)}</span> <span className="text-muted-foreground">· {ago(c.createdAt)}</span>
            <br />
            <span className="whitespace-pre-wrap">{c.body}</span>
          </p>
        ))}
        <div className="flex items-center gap-2">
          <input className={cn(inputCls, 'flex-1')} value={comment} onChange={(e) => setComment(e.target.value)} placeholder="Add a comment" aria-label="Approval comment" />
          <Button
            disabled={busy || !comment.trim()}
            onClick={() =>
              act(async () => {
                await commentApproval(a.id, comment.trim());
                setComment('');
                comments.reload();
              })
            }
          >
            Comment
          </Button>
        </div>
      </div>
    </div>
  );
}

function RecoveryDetail({ r, agents, onDone }: { r: RecoveryAction; agents: Agent[] | null; onDone: () => void }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const openAgent = useOrgUiStore((s) => s.openAgent);
  const [checked, setChecked] = useState(false);
  const [reassign, setReassign] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setChecked(false);
    setReassign('');
    setError(null);
  }, [r.id]);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onDone();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const name = agents?.find((a) => a.id === r.agentId)?.name ?? 'The agent';
  return (
    <div className="p-5 space-y-4">
      <div className="space-y-1">
        <p className="text-[11px] text-muted-foreground">{ago(r.updatedAt)} · {r.attempts} attempt{r.attempts === 1 ? '' : 's'}</p>
        <h2 className="text-[15px] font-semibold text-foreground">{name}'s work needs your attention</h2>
        <button className="text-[11px] text-accent hover:underline" onClick={() => openTask(r.taskId)}>
          Open the task
        </button>
        <span className="text-[11px] text-muted-foreground">·</span>
        <button className="text-[11px] text-accent hover:underline" onClick={() => openAgent(r.agentId)}>
          Open {name}
        </button>
      </div>
      <p className="text-[13px] text-foreground">{r.explanation}</p>
      <div className="space-y-1">
        <p className="text-[11px] text-muted-foreground">What the run reported</p>
        <pre className="text-[12px] font-mono bg-background border border-border rounded-lg p-3 whitespace-pre-wrap break-all max-h-48 overflow-auto">{r.message}</pre>
      </div>
      {r.uncertainTool && (
        <label className="flex items-start gap-2 rounded-lg border border-warning/30 bg-warning/10 px-3 py-2 text-[12px] text-foreground">
          <input type="checkbox" className="mt-0.5" checked={checked} onChange={(e) => setChecked(e.target.checked)} />
          The run stopped while using <span className="font-mono">{r.uncertainTool}</span>, so it may or may not have taken effect. I checked what it did.
        </label>
      )}
      <ErrorNote message={error} />
      <div className="flex flex-wrap items-center gap-2">
        <Button kind="primary" disabled={busy || (!!r.uncertainTool && !checked)} onClick={() => act(() => retryRecovery(r.id, checked))}>
          <RotateCcw size={13} /> Retry with {name}
        </Button>
        {r.cause === 'workspace' && (
          <Button kind="secondary" disabled={busy} onClick={() => act(() => repairWorkspace(r.taskId))}>
            <Wrench size={13} /> Repair workspace
          </Button>
        )}
        <select className={cn(inputCls, 'w-44')} value={reassign} onChange={(e) => setReassign(e.target.value)} aria-label="Reassign to">
          <option value="">Reassign to…</option>
          {(agents ?? [])
            .filter((a) => a.id !== r.agentId && a.status !== 'terminated')
            .map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
        </select>
        <Button
          disabled={busy || !reassign}
          onClick={() =>
            act(async () => {
              await updateTask(r.taskId, { assigneeAgentId: reassign });
              await resolveRecovery(r.id, 'Reassigned by the Board');
            })
          }
        >
          Reassign
        </Button>
        <Button kind="ghost" disabled={busy} onClick={() => act(() => resolveRecovery(r.id))}>
          Resolve
        </Button>
      </div>
    </div>
  );
}

type Item = { key: string; at: string; approval?: Approval; recovery?: RecoveryAction; question?: Interaction; finding?: Finding };

function QuestionDetail({ i, onDone }: { i: Interaction; onDone: () => void }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  return (
    <div className="p-5 space-y-3">
      <button className="text-[11px] text-accent hover:underline" onClick={() => openTask(i.taskId)}>
        {i.taskIdentifier} — {i.taskTitle}
      </button>
      {/* key: a fresh form per request (drafts are kept by id). */}
      <InteractionCard key={i.id} i={i} onChanged={onDone} />
    </div>
  );
}

/** A tone for a list row or group header; the word always travels with it. */
type ListTone = 'error' | 'warning' | 'accent' | 'muted';

const TONE_TEXT: Record<ListTone, string> = {
  error: 'text-error',
  warning: 'text-warning',
  accent: 'text-accent',
  muted: 'text-muted-foreground',
};

/** Board-facing names for Guard's check ids; an unknown check reads as its id. */
const CHECK_TITLE: Record<string, string> = {
  graph_complexity: 'High complexity',
  graph_cycle: 'Circular dependencies',
  graph_dead_import: 'Unused imports',
  secret: 'Secrets in code',
  secrets: 'Secrets in code',
  env_committed: 'Committed .env',
  rls: 'Row-level security',
  public_bucket: 'Public storage bucket',
  open_route: 'Open route',
  cors: 'CORS',
};

const checkTitle = (check: string) => CHECK_TITLE[check] ?? check.replace(/_/g, ' ');

/** The folder name at the end of a repository path. */
const repoName = (path: string) => path.split('/').filter(Boolean).pop() ?? path;

/** A short age (`3d`, `4h`) for a dense row; the exact wording is the title. */
function shortAgo(iso: string): string {
  const then = new Date(iso).getTime();
  if (!Number.isFinite(then)) return '—';
  const s = Math.max(0, (Date.now() - then) / 1000);
  if (s < 60) return 'now';
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h`;
  if (s < 604_800) return `${Math.floor(s / 86_400)}d`;
  if (s < 2_592_000) return `${Math.floor(s / 604_800)}w`;
  if (s < 31_536_000) return `${Math.floor(s / 2_592_000)}mo`;
  return `${Math.floor(s / 31_536_000)}y`;
}

/** Icon, short label and tone for one Inbox item, from what Rust says it is. */
function kindOf(it: Item): { icon: LucideIcon; label: string; long: string; tone: ListTone } {
  const f = it.finding;
  if (f) {
    const serious = f.severity === 'red';
    return { icon: ShieldAlert, label: 'Finding', long: 'Guard finding', tone: serious ? 'error' : 'warning' };
  }
  const r = it.recovery;
  if (r) return { icon: AlertTriangle, label: 'Needs attention', long: 'Recovery · Needs attention', tone: 'error' };
  const q = it.question;
  if (q) {
    const dismissed = q.dismissedAt ? ' · dismissed' : '';
    return q.kind === 'ask_user_questions'
      ? { icon: MessageCircleQuestion, label: 'Question', long: `Question${dismissed}`, tone: 'accent' }
      : { icon: ListChecks, label: 'Confirm', long: `Confirmation${dismissed}`, tone: 'accent' };
  }
  const a = it.approval!;
  const k = KIND[a.type] ?? { icon: HelpCircle, label: a.type };
  const tone: ListTone = a.type === 'budget_override_required' ? 'error' : a.type === 'tool_call' ? 'warning' : 'accent';
  return { icon: k.icon, label: k.label, long: `${k.label} request`, tone };
}

/** The one line a row shows, and the quieter line under it (where it is, who from). */
function linesFor(it: Item, agents: Agent[] | null): { text: string; meta: string; mono: boolean } {
  const f = it.finding;
  if (f) return { text: f.title, meta: `${f.file}:${f.line}`, mono: true };
  const r = it.recovery;
  if (r) {
    const name = agents?.find((a) => a.id === r.agentId)?.name ?? 'An agent';
    return { text: `${name}'s work needs your attention`, meta: r.explanation, mono: false };
  }
  const q = it.question;
  if (q) return { text: q.headline, meta: `${q.taskIdentifier} · from ${q.createdByName ?? 'the Board'}`, mono: false };
  const a = it.approval!;
  return { text: summary(a, agents), meta: `from ${actorName(a.requestedBy, agents)}`, mono: false };
}

/** Everything a search can match for one item. */
function searchText(it: Item, agents: Agent[] | null): string {
  const f = it.finding;
  const r = it.recovery;
  const q = it.question;
  const parts = f
    ? [f.title, f.detail, f.file, f.check, f.repoPath]
    : r
      ? [r.explanation, r.message, r.cause]
      : q
        ? [q.headline, q.taskIdentifier, q.taskTitle, q.createdByName]
        : [summary(it.approval!, agents)];
  return parts.filter(Boolean).join(' ').toLowerCase();
}

/** A section of the Decisions list: the asks only the Board can answer, or one kind of Guard finding. */
type Section = { id: string; title: string; icon: LucideIcon; tone: ListTone; items: Item[]; note: string | null };

/** One selectable filter over the list. */
type KindFilter = 'all' | 'needs' | 'findings';

/** A small keyboard key, for the hints under the list. */
function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="mr-0.5 rounded border border-border bg-surface px-1 py-px font-mono text-[10px] text-muted-foreground">{children}</kbd>;
}

/** A checkbox-shaped filter that stays quiet until it is on. */
function Toggle({ on, onClick, label }: { on: boolean; onClick: () => void; label: string }) {
  return (
    <button
      onClick={onClick}
      aria-pressed={on}
      className={cn('inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] whitespace-nowrap', on ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:text-foreground')}
    >
      <span className={cn('grid h-2.5 w-2.5 shrink-0 place-items-center rounded-[3px] border', on ? 'border-accent bg-accent text-accent-foreground' : 'border-border')}>
        {on && <Check size={8} strokeWidth={3} />}
      </span>
      {label}
    </button>
  );
}

/**
 * The org's Inbox. Guard commonly files hundreds of findings at once, so the
 * list is grouped (the asks that block work, then one group per check), each
 * group collapses, and a group shows a page at a time. Search, filters and a
 * compact density keep a long queue scannable; J/K/A still drive it.
 */
function DecisionsPanel({ orgId, onCount }: { orgId: string; onCount?: (n: number) => void }) {
  const [showDecided, setShowDecided] = useState(false);
  const approvals = useOrgData(() => listApprovals(orgId, !showDecided), [orgId, showDecided]);
  const recoveries = useOrgData(() => listRecoveries(orgId, true), [orgId]);
  const [showDismissed, setShowDismissed] = useState(false);
  const questions = useOrgData(() => listInteractions(orgId, showDismissed), [orgId, showDismissed]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const findings = useOrgData(() => listFindings(orgId), [orgId]);
  // Recoveries first (work is stuck), then questions agents wait on, then
  // approvals; newest first within each.
  const items = useMemo<Item[]>(
    () => [
      ...(recoveries.data ?? []).map((r) => ({ key: `r:${r.id}`, at: r.updatedAt, recovery: r })),
      ...(questions.data ?? []).map((q) => ({ key: `q:${q.id}`, at: q.createdAt, question: q })),
      ...(approvals.data ?? []).filter((a) => !(a.type === 'plan' && a.status === 'revision_requested')).map((a) => ({ key: `a:${a.id}`, at: a.createdAt, approval: a })),
      ...(findings.data ?? []).filter((f) => f.needsBoard && f.severity === 'red').map((f) => ({ key: `f:${f.id}`, at: f.firstSeenAt, finding: f })),
    ],
    [approvals.data, recoveries.data, questions.data, findings.data],
  );

  const [selected, setSelected] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState<KindFilter>('all');
  const [compact, setCompact] = useState(false);
  // Which groups the Board opened or closed by hand; a group not in here uses the default below.
  const [opens, setOpens] = useState<Record<string, boolean>>({});
  const [shown, setShown] = useState<Record<string, number>>({});
  const searchRef = useRef<HTMLInputElement | null>(null);

  const decisionCount = items.filter((i) => !i.finding).length;
  const findingCount = items.length - decisionCount;
  // A read that hasn't answered yet must not read as "nothing needs you".
  const loading = !approvals.data && !recoveries.data && !questions.data && !findings.data;

  // Tell the tab bar how many items wait, so Decisions carries a count like the task views.
  useEffect(() => onCount?.(items.length), [items.length, onCount]);

  const q = query.trim().toLowerCase();
  const filtered = useMemo(
    () =>
      items.filter((it) => {
        if (kind === 'needs' && it.finding) return false;
        if (kind === 'findings' && !it.finding) return false;
        return !q || searchText(it, agents.data).includes(q);
      }),
    [items, kind, q, agents.data],
  );

  const sections = useMemo<Section[]>(() => {
    const asks: Item[] = [];
    const byCheck = new Map<string, Item[]>();
    for (const it of filtered) {
      if (!it.finding) {
        asks.push(it);
        continue;
      }
      const list = byCheck.get(it.finding.check);
      if (list) list.push(it);
      else byCheck.set(it.finding.check, [it]);
    }
    const out: Section[] = [];
    if (asks.length) {
      out.push({ id: 'asks', title: 'Needs your decision', icon: InboxIcon, tone: 'accent', items: asks, note: 'Work waits until you answer' });
    }
    // Biggest group first: that is where the noise is, and what a bulk read solves.
    for (const [check, group] of [...byCheck.entries()].sort((a, b) => b[1].length - a[1].length)) {
      const repos = new Set(group.map((it) => it.finding!.repoPath));
      const files = new Set(group.map((it) => it.finding!.file)).size;
      out.push({
        id: `c:${check}`,
        title: checkTitle(check),
        icon: ShieldAlert,
        tone: group.some((it) => it.finding!.severity === 'red') ? 'error' : 'warning',
        items: group,
        note: repos.size === 1 ? `${repoName([...repos][0])} · ${files} ${files === 1 ? 'file' : 'files'}` : `${repos.size} repos`,
      });
    }
    return out;
  }, [filtered]);

  // J/K walks every filtered item in list order, opening a group when it lands in one.
  const order = useMemo(() => sections.flatMap((s) => s.items), [sections]);
  // Default to the first row actually drawn (group order), not the first record returned.
  const current = order.find((i) => i.key === selected) ?? order[0] ?? null;
  const index = current ? order.findIndex((i) => i.key === current.key) : -1;

  // A group the Board hasn't chosen yet uses the default: the asks are always
  // open, and the first finding group opens when nothing is waiting on a
  // decision, so a findings-only Inbox isn't a wall of closed rows.
  const isOpen = (s: Section) => opens[s.id] ?? (s.id === 'asks' || (sections[0]?.id === s.id && !sections.some((x) => x.id === 'asks')));

  const show = (it: Item) => {
    setSelected(it.key);
    const section = sections.find((s) => s.items.some((x) => x.key === it.key));
    if (section && !isOpen(section)) setOpens((m) => ({ ...m, [section.id]: true }));
  };

  const reload = () => {
    approvals.reload();
    recoveries.reload();
    questions.reload();
    // FindingCard's actions (create a task, accept the risk) change finding rows.
    findings.reload();
  };

  // Keep the keyboard cursor on screen, including when J/K just opened its group.
  useEffect(() => {
    if (!selected) return;
    document.querySelector<HTMLElement>('[data-inbox-selected="true"]')?.scrollIntoView({ block: 'nearest' });
  }, [selected, order]);

  // Keyboard triage: J/K to move, A to approve the simple ones, / to search.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement;
      if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || e.metaKey || e.ctrlKey) return;
      if (e.key === '/') {
        e.preventDefault();
        searchRef.current?.focus();
        return;
      }
      const i = current ? order.findIndex((x) => x.key === current.key) : -1;
      if (e.key === 'j' && i >= 0 && i < order.length - 1) show(order[i + 1]);
      if (e.key === 'k' && i > 0) show(order[i - 1]);
      const a = current?.approval;
      if (e.key === 'a' && a && (a.type === 'tool_call' || a.type === 'hire_agent')) decideApproval(a.id, 'approve').catch(() => {});
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
    // `show` closes over the current sections; re-attach when they or the cursor change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [order, current, opens]);

  const chips: { id: KindFilter; label: string; n: number }[] = [
    { id: 'all', label: 'All', n: items.length },
    { id: 'needs', label: 'Decisions', n: decisionCount },
    { id: 'findings', label: 'Findings', n: findingCount },
  ];
  const kindNow = current ? kindOf(current) : null;
  const KindIcon = kindNow?.icon ?? HelpCircle;
  const kindTone = kindNow?.tone ?? 'muted';
  const kindLong = kindNow?.long ?? '';

  return (
    <div className="flex h-full min-h-0">
      {/* List */}
      <div className="flex w-[clamp(320px,32vw,400px)] shrink-0 flex-col border-r border-border">
        <div className="shrink-0 space-y-2 border-b border-border/60 px-3 py-2.5">
          <div className="flex items-center gap-2">
            <div className="relative min-w-0 flex-1">
              <Search size={12} aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground" />
              <input
                ref={searchRef}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Escape') {
                    setQuery('');
                    e.currentTarget.blur();
                  }
                }}
                placeholder="Search inbox"
                aria-label="Search the Inbox"
                className={cn(inputCls, 'w-full pl-7 pr-7')}
              />
              {query ? (
                <button aria-label="Clear search" onClick={() => setQuery('')} className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground">
                  <X size={12} />
                </button>
              ) : (
                <kbd aria-hidden className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 rounded border border-border px-1 font-mono text-[10px] text-muted-foreground/70">/</kbd>
              )}
            </div>
            <button
              onClick={() => setCompact((c) => !c)}
              aria-pressed={compact}
              title={compact ? 'Comfortable rows' : 'Compact rows'}
              className={cn('rounded-lg border px-2 py-1.5 text-[11px] whitespace-nowrap', compact ? 'border-accent/40 bg-accent-subtle text-accent' : 'border-border text-muted-foreground hover:text-foreground')}
            >
              Compact
            </button>
          </div>
          <div className="flex flex-wrap items-center gap-1">
            {chips.map((c) =>
              c.n === 0 && c.id !== 'all' ? null : (
                <button
                  key={c.id}
                  onClick={() => setKind(c.id)}
                  aria-pressed={kind === c.id}
                  className={cn(
                    'rounded-md px-2 py-0.5 text-[11px] whitespace-nowrap',
                    kind === c.id ? 'bg-surface-active font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {c.label} <span className="tabular-nums text-muted-foreground">{c.n}</span>
                </button>
              ),
            )}
            <span className="mx-1 h-3 w-px bg-border" aria-hidden />
            <Toggle on={showDecided} onClick={() => setShowDecided((v) => !v)} label="Decided" />
            <Toggle on={showDismissed} onClick={() => setShowDismissed((v) => !v)} label="Accepted" />
          </div>
        </div>

        <div className="flex-1 min-h-0 overflow-y-auto">
          <ErrorNote message={approvals.error ?? recoveries.error ?? questions.error ?? findings.error} />
          {!loading && order.length === 0 && (
            <Empty>
              {q
                ? `Nothing matches “${query.trim()}”.`
                : kind !== 'all'
                  ? 'Nothing in this filter.'
                  : showDecided || showDismissed
                    ? 'Nothing here.'
                    : 'Nothing needs you right now.'}
            </Empty>
          )}
          {sections.map((s) => {
            const expanded = isOpen(s);
            const limit = shown[s.id] ?? 12;
            const visible = s.items.slice(0, limit);
            return (
              <section key={s.id}>
                <button
                  onClick={() => setOpens((m) => ({ ...m, [s.id]: !expanded }))}
                  aria-expanded={expanded}
                  className="sticky top-0 z-10 flex w-full items-center gap-1.5 border-b border-border/60 bg-background px-3 py-1.5 text-left hover:bg-surface-hover"
                >
                  <ChevronRight size={11} className={cn('shrink-0 text-muted-foreground transition-transform', expanded && 'rotate-90')} />
                  <s.icon size={11} className={cn('shrink-0', TONE_TEXT[s.tone])} />
                  <span className="min-w-0 flex-1 truncate text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">{s.title}</span>
                  {s.note && <span className="hidden min-w-0 truncate text-[11px] text-muted-foreground/70 sm:block">{s.note}</span>}
                  <span className="rounded-full bg-surface-active px-1.5 text-[11px] tabular-nums text-muted-foreground">{s.items.length}</span>
                </button>
                {expanded &&
                  visible.map((it) => {
                    const k = kindOf(it);
                    const l = linesFor(it, agents.data);
                    const active = current?.key === it.key;
                    return (
                      <button
                        key={it.key}
                        onClick={() => setSelected(it.key)}
                        aria-current={active ? 'true' : undefined}
                        data-inbox-selected={active ? 'true' : undefined}
                        className={cn(
                          'relative flex w-full items-start gap-2.5 border-b border-border/40 pl-3 pr-2.5 text-left',
                          compact ? 'py-1.5' : 'py-2.5',
                          active ? 'bg-accent-subtle' : 'hover:bg-surface-hover',
                        )}
                      >
                        <span aria-hidden className={cn('absolute inset-y-0 left-0 w-[2px]', active ? 'bg-accent' : 'bg-transparent')} />
                        <span className="mt-px grid h-6 w-6 shrink-0 place-items-center rounded-md border border-border/70 bg-surface/60">
                          <k.icon size={12} className={TONE_TEXT[k.tone]} />
                        </span>
                        <span className="min-w-0 flex-1">
                          <span className={cn('block text-[12px] leading-snug text-foreground', compact ? 'truncate' : 'line-clamp-2', active && 'font-medium')}>{l.text}</span>
                          {!compact && (
                            <span className="mt-0.5 flex items-baseline gap-1 text-[11px] text-muted-foreground" title={l.meta}>
                              <span className="shrink-0">{k.label}</span>
                              <span aria-hidden>·</span>
                              <span className={cn('min-w-0 flex-1 truncate', l.mono && 'font-mono')}>{l.meta}</span>
                            </span>
                          )}
                        </span>
                        <span className="mt-0.5 shrink-0 text-[11px] tabular-nums text-muted-foreground" title={ago(it.at)}>
                          {shortAgo(it.at)}
                        </span>
                      </button>
                    );
                  })}
                {expanded && s.items.length > limit && (
                  <button
                    onClick={() => setShown((m) => ({ ...m, [s.id]: limit + 12 }))}
                    className="w-full px-3 py-1.5 text-left text-[11px] text-accent hover:underline"
                  >
                    Show {Math.min(12, s.items.length - limit)} more of {s.items.length}
                  </button>
                )}
              </section>
            );
          })}
        </div>

        <div className="flex h-7 shrink-0 items-center gap-2.5 border-t border-border/60 px-3 text-[11px] text-muted-foreground">
          <span><Kbd>J</Kbd><Kbd>K</Kbd> move</span>
          <span><Kbd>A</Kbd> approve</span>
          <span><Kbd>⌘↵</Kbd> main action</span>
          <span><Kbd>/</Kbd> search</span>
          <span className="flex-1" />
          <span className="tabular-nums">{order.length === items.length ? `${items.length} waiting` : `${order.length} of ${items.length}`}</span>
        </div>
      </div>

      {/* Detail */}
      <div className="flex min-w-0 flex-1 flex-col">
        {current ? (
          <>
            <div className="flex h-10 shrink-0 items-center gap-2 border-b border-border/60 px-4">
              <span className={cn('inline-flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider', TONE_TEXT[kindTone])}>
                <KindIcon size={12} /> {kindLong}
              </span>
              <span className="text-[11px] text-muted-foreground">· {ago(current.at)}</span>
              <span className="flex-1" />
              <span className="text-[11px] tabular-nums text-muted-foreground">
                {index + 1} of {order.length}
              </span>
              <button
                aria-label="Previous item"
                title="Previous (K)"
                disabled={index <= 0}
                onClick={() => index > 0 && show(order[index - 1])}
                className="p-1 rounded-md text-muted-foreground hover:text-foreground hover:bg-surface-hover disabled:opacity-30 disabled:pointer-events-none"
              >
                <ChevronUp size={13} />
              </button>
              <button
                aria-label="Next item"
                title="Next (J)"
                disabled={index < 0 || index >= order.length - 1}
                onClick={() => index >= 0 && index < order.length - 1 && show(order[index + 1])}
                className="p-1 rounded-md text-muted-foreground hover:text-foreground hover:bg-surface-hover disabled:opacity-30 disabled:pointer-events-none"
              >
                <ChevronDown size={13} />
              </button>
            </div>
            <div className="flex-1 min-h-0 overflow-y-auto">
              <div className="mx-auto w-full max-w-[760px] p-5">
                {current.approval?.type === 'plan' && <PlanDetail key={current.approval.id} a={current.approval} agents={agents.data} onDone={reload} />}
                {current.approval && current.approval.type !== 'plan' && <Detail a={current.approval} agents={agents.data} onDone={reload} />}
                {current.finding && <FindingCard key={current.finding.id} f={current.finding} onChanged={reload} />}
                {current.recovery && <RecoveryDetail r={current.recovery} agents={agents.data} onDone={reload} />}
                {current.question && <QuestionDetail i={current.question} onDone={reload} />}
              </div>
            </div>
          </>
        ) : loading ? (
          <div className="flex h-full items-center justify-center p-8 text-[12px] text-muted-foreground">Reading the Inbox…</div>
        ) : items.length > 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-1.5 p-8 text-center">
            <Search size={24} className="text-muted-foreground/50" />
            <p className="text-[14px] font-medium text-foreground">Nothing matches</p>
            <p className="max-w-xs text-[12px] text-muted-foreground">Try another word, or clear the search and filters to see everything waiting.</p>
            <Button
              kind="ghost"
              className="mt-1"
              onClick={() => {
                setQuery('');
                setKind('all');
              }}
            >
              Clear search and filters
            </Button>
          </div>
        ) : (
          <div className="flex h-full flex-col items-center justify-center gap-1.5 p-8 text-center">
            <InboxIcon size={26} className="text-muted-foreground/50" />
            <p className="text-[14px] font-medium text-foreground">You&rsquo;re all clear</p>
            <p className="max-w-xs text-[12px] text-muted-foreground">Permissions, questions and Guard findings land here. Nothing is waiting on you.</p>
          </div>
        )}
      </div>
    </div>
  );
}

/** The Board pack: the last morning brief as it was sent, at the top of the Inbox when opened from it; otherwise a "Show the morning brief" link that opens it. */
function BoardPack({ orgId }: { orgId: string }) {
  const { inboxBrief, dismissInboxBrief, openTask, setSection } = useOrgUiStore();
  const brief = useOrgData(() => lastBrief(orgId), [orgId]);
  const b = brief.data;
  if (!b) return null;
  // Missed or dismissed: a one-line way back to the last brief, which Rust keeps.
  if (!inboxBrief) {
    return (
      <div className="mx-6 mt-3">
        <button
          className="text-[12px] text-muted-foreground hover:text-foreground hover:underline"
          onClick={() => useOrgUiStore.setState({ inboxBrief: true })}
        >
          Show the morning brief · {ago(b.sentAt)}
        </button>
      </div>
    );
  }
  const stats: { label: string; value: string; onClick?: () => void }[] = [
    { label: 'Decisions', value: String(b.decisions) },
    { label: 'Spent', value: formatMoney(b.spend), onClick: () => setSection('dashboard') },
    { label: 'Done', value: String(b.doneCount), onClick: () => setSection('tasks') },
    { label: 'To review', value: String(b.inReview) },
  ];
  return (
    <section className="mx-6 mt-4 rounded-xl border border-accent/30 bg-accent/5 px-4 py-3" aria-label="Board pack">
      <div className="flex items-center gap-2">
        <p className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">Board pack</p>
        <p className="text-[11px] text-muted-foreground">· morning brief, {ago(b.sentAt)}</p>
        <Button kind="ghost" className="ml-auto px-2 py-1" onClick={dismissInboxBrief} aria-label="Dismiss the Board pack">
          <X size={12} />
        </Button>
      </div>
      <p className="mt-0.5 text-[13px] font-medium text-foreground">{b.line}</p>
      <div className="mt-2 grid grid-cols-4 gap-2">
        {stats.map((st) => (
          <button key={st.label} onClick={st.onClick} disabled={!st.onClick} className="rounded-lg px-2 py-1.5 text-left hover:bg-surface-hover disabled:hover:bg-transparent">
            <p className="text-[11px] text-muted-foreground">{st.label}</p>
            <p className="text-[15px] font-semibold tabular-nums text-foreground">{st.value}</p>
          </button>
        ))}
      </div>
      {b.done.length > 0 && (
        <ul className="mt-2 space-y-0.5">
          {b.done.map((t) => (
            <li key={t.taskId} className="text-[12px]">
              <button className="text-foreground hover:underline" onClick={() => openTask(t.taskId)}>
                <span className="mr-2 font-mono text-[11px] text-muted-foreground">{t.identifier}</span>{t.title}
              </button>
            </li>
          ))}
        </ul>
      )}
      <p className="mt-2 text-[11px] text-muted-foreground">{b.decisions > 0 ? 'Your decisions are below.' : 'Nothing is waiting on a decision.'}</p>
    </section>
  );
}

/** Inbox page: the Board pack (when opened from the brief), Decisions, and the personal task views. */
export function InboxSection({ orgId }: { orgId: string }) {
  const [tab, setTab] = useState<InboxTab>(() => {
    // A link straight to a tab (the first win's result) is used once.
    const wanted = useOrgUiStore.getState().inboxTab as InboxTab | null;
    if (wanted) useOrgUiStore.setState({ inboxTab: null });
    return wanted ?? 'decisions';
  });
  // The Decisions count comes from its own reads, so the tab reads like the task views.
  const [decisionsCount, setDecisionsCount] = useState(0);
  return (
    <div className="flex flex-col h-full min-h-0">
      <BoardPack orgId={orgId} />
      <TaskInbox
        orgId={orgId}
        tab={tab}
        onTab={setTab}
        decisionsCount={decisionsCount}
        decisions={<DecisionsPanel orgId={orgId} onCount={setDecisionsCount} />}
      />
    </div>
  );
}
