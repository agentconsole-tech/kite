// Small shared pieces for the Company screens. Status is always icon + word,
// never color alone (plan/v2 02-ux §2.6).

import type { ReactNode } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Circle,
  CircleDashed,
  CircleDot,
  CirclePause,
  CircleSlash,
  Clock,
  Eye,
  Hourglass,
  Loader2,
  OctagonX,
  type LucideIcon,
} from 'lucide-react';
import { cn } from '../../lib/cn';
import { formatRelativeTime } from '../../lib/format';
import { errorDetails, type ErrorFix } from '../../lib/org-api';
import { useAppStore } from '../../stores/app-store';
import type { Actor, Agent, AgentStatus, Money, RunStatus, TaskStatus } from '../../types/org';

/** Micro-dollars as `$1,234.56`, rounded to the cent (none counts as `$0.00`). */
export function formatMoney(micros: Money | null | undefined): string {
  const cents = Math.round((micros ?? 0) / 10_000);
  const sign = cents < 0 ? '-' : '';
  const abs = Math.abs(cents);
  return `${sign}$${Math.floor(abs / 100).toLocaleString()}.${String(abs % 100).padStart(2, '0')}`;
}

/** A time relative to now (e.g. `5 minutes ago`); `—` when there is none. */
export function ago(iso: string | null | undefined): string {
  return iso ? formatRelativeTime(iso) : '—';
}

type Tone = 'muted' | 'accent' | 'success' | 'warning' | 'error' | 'info';

const TONE: Record<Tone, string> = {
  muted: 'text-muted-foreground bg-surface-active',
  accent: 'text-accent bg-accent-subtle',
  success: 'text-success bg-success/10',
  warning: 'text-warning bg-warning/10',
  error: 'text-error bg-error/10',
  info: 'text-info bg-info/10',
};

/** Status chip: always icon + word, never colour alone. */
export function Pill({ icon: Icon, label, tone, spin }: { icon: LucideIcon; label: string; tone: Tone; spin?: boolean }) {
  return (
    <span className={cn('inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[11px] font-medium whitespace-nowrap', TONE[tone])}>
      <Icon size={10} className={spin ? 'animate-spin' : undefined} />
      {label}
    </span>
  );
}

const AGENT_STATUS: Record<AgentStatus, { icon: LucideIcon; label: string; tone: Tone; spin?: boolean }> = {
  running: { icon: Loader2, label: 'Working', tone: 'info', spin: true },
  idle: { icon: Circle, label: 'Idle', tone: 'success' },
  paused: { icon: CirclePause, label: 'Paused', tone: 'warning' },
  error: { icon: AlertTriangle, label: 'Needs attention', tone: 'error' },
  pending_approval: { icon: Hourglass, label: 'Awaiting approval', tone: 'info' },
  terminated: { icon: CircleSlash, label: 'Terminated', tone: 'muted' },
};

/** Chip for an agent's status. */
export function AgentStatusPill({ status }: { status: AgentStatus }) {
  return <Pill {...AGENT_STATUS[status]} />;
}

/** Icon, label and tone for each task status. */
export const TASK_STATUS: Record<TaskStatus, { icon: LucideIcon; label: string; tone: Tone }> = {
  backlog: { icon: CircleDashed, label: 'Backlog', tone: 'muted' },
  todo: { icon: Circle, label: 'To do', tone: 'muted' },
  in_progress: { icon: CircleDot, label: 'In progress', tone: 'accent' },
  in_review: { icon: Eye, label: 'In review', tone: 'info' },
  blocked: { icon: OctagonX, label: 'Blocked', tone: 'error' },
  done: { icon: CheckCircle2, label: 'Done', tone: 'success' },
  cancelled: { icon: CircleSlash, label: 'Cancelled', tone: 'muted' },
};

/** Chip for a task's status. */
export function TaskStatusPill({ status }: { status: TaskStatus }) {
  return <Pill {...TASK_STATUS[status]} />;
}

const RUN_STATUS: Record<RunStatus, { icon: LucideIcon; label: string; tone: Tone; spin?: boolean }> = {
  queued: { icon: Clock, label: 'Queued', tone: 'muted' },
  running: { icon: Loader2, label: 'Running', tone: 'info', spin: true },
  succeeded: { icon: CheckCircle2, label: 'Succeeded', tone: 'success' },
  failed: { icon: AlertTriangle, label: 'Failed', tone: 'error' },
  cancelled: { icon: CircleSlash, label: 'Stopped', tone: 'muted' },
  timed_out: { icon: Hourglass, label: 'Timed out', tone: 'error' },
};

/** Chip for a run's status. */
export function RunStatusPill({ status }: { status: RunStatus }) {
  return <Pill {...RUN_STATUS[status]} />;
}

/** "Board", an agent's name, or "Kite". */
export function actorName(actor: Actor, agents: Agent[] | null | undefined): string {
  if (actor.type === 'board') return 'You';
  if (actor.type === 'system') return 'Kite';
  return agents?.find((a) => a.id === actor.id)?.name ?? 'An agent';
}

/** An agent's name by id, or `empty` when unassigned. */
export function agentName(id: string | null | undefined, agents: Agent[] | null | undefined, empty = 'Unassigned'): string {
  if (!id) return empty;
  return agents?.find((a) => a.id === id)?.name ?? 'Unknown agent';
}

/** Initials in a circle. */
export function Avatar({ name, size = 22 }: { name: string; size?: number }) {
  const initials = name
    .split(/\s+/)
    .map((w) => w[0])
    .join('')
    .slice(0, 2)
    .toUpperCase();
  return (
    <span
      className="inline-flex items-center justify-center rounded-full bg-accent-subtle text-accent font-semibold shrink-0"
      style={{ width: size, height: size, fontSize: Math.max(9, size * 0.4) }}
      aria-hidden
    >
      {initials || '?'}
    </span>
  );
}

type ButtonKind = 'primary' | 'secondary' | 'danger' | 'ghost';

/** The Company screens' button (`primary`, `secondary`, `ghost`, `danger`). */
export function Button({
  kind = 'secondary',
  children,
  className,
  ...rest
}: { kind?: ButtonKind; children: ReactNode } & React.ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      {...rest}
      className={cn(
        'inline-flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-lg text-[12px] font-medium whitespace-nowrap shrink-0 transition-colors disabled:opacity-50 disabled:pointer-events-none',
        kind === 'primary' && 'bg-accent text-accent-foreground hover:opacity-90',
        kind === 'secondary' && 'border border-border text-foreground hover:bg-surface-hover',
        kind === 'danger' && 'border border-error/30 text-error hover:bg-error/10',
        kind === 'ghost' && 'text-muted-foreground hover:text-foreground hover:bg-surface-hover',
        className,
      )}
    >
      {children}
    </button>
  );
}

/** Bordered section with an optional title and action. */
export function Card({ title, action, children, className }: { title?: ReactNode; action?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={cn('rounded-xl border border-border bg-surface/50', className)}>
      {(title || action) && (
        <header className="flex items-center justify-between px-4 py-2.5 border-b border-border/60">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">{title}</h3>
          {action}
        </header>
      )}
      <div className="p-4">{children}</div>
    </section>
  );
}

/** Placeholder text for an empty list; with `action`, a button under it for the obvious next step. */
export function Empty({ children, action }: { children: ReactNode; action?: { label: string; onClick: () => void } }) {
  if (!action) return <p className="text-[12px] text-muted-foreground py-6 text-center">{children}</p>;
  return (
    <div className="flex flex-col items-center gap-2 py-6 text-center">
      <p className="text-[12px] text-muted-foreground">{children}</p>
      <Button kind="secondary" className="px-2.5 py-1 text-[12px]" onClick={action.onClick}>
        {action.label}
      </Button>
    </div>
  );
}

/**
 * The state for a record that's gone or can't be loaded: what's missing, the
 * reason from Rust if any, and a way back. `loading` shows nothing yet, so a slow read doesn't flash it.
 */
export function NotFound({ what, error, loading, onBack, backLabel = 'Close' }: { what: string; error: string | null; loading: boolean; onBack: () => void; backLabel?: string }) {
  if (loading) return null;
  return (
    <div className="flex flex-col items-start gap-2 p-6">
      <p className="text-[14px] font-semibold text-foreground">This {what} isn't available</p>
      <p className="text-[12px] text-muted-foreground">{error ?? `It may have been deleted, or it belongs to another company.`}</p>
      <Button kind="secondary" onClick={onBack}>
        {backLabel}
      </Button>
    </div>
  );
}

/** An error line, or nothing. For an `OrgError` passed through `orgErrorMessage`, adds Rust's fix button and the raw text as a hover tooltip. */
export function ErrorNote({ message }: { message: string | null }) {
  if (!message) return null;
  // Rust's plain sentence may come with a fix (open Diagnostics / Agent settings) and the raw engine text.
  const details = errorDetails(message);
  const fix = details?.fix ? FIXES[details.fix] : null;
  return (
    <div role="alert" className="flex flex-wrap items-start gap-x-2 gap-y-1 text-[12px] text-error">
      <p className="flex items-start gap-1.5" title={details?.raw && details.raw !== message ? `Details: ${details.raw}` : undefined}>
        <AlertTriangle size={13} className="mt-px shrink-0" />
        {message}
      </p>
      {fix && (
        <button className="rounded-md border border-error/30 px-2 py-0.5 text-[11px] font-medium hover:bg-error/10" onClick={fix.run}>
          {fix.label}
        </button>
      )}
    </div>
  );
}

/** What each Rust-suggested fix button says and does. */
const FIXES: Record<ErrorFix, { label: string; run: () => void }> = {
  openDiagnostics: { label: 'Open Diagnostics', run: () => useAppStore.getState().openSettings('diagnostics') },
  openAgentSettings: { label: 'Open Agent settings', run: () => useAppStore.getState().openSettings('agents') },
};

/**
 * Base input style, without a width. `cn` is plain clsx (no tailwind-merge),
 * so width is never part of the base: conflicting w-* classes would resolve
 * by CSS order, not by call order. Add a width, or use `inputFull`.
 */
export const inputCls =
  'px-3 py-1.5 rounded-lg border border-border bg-background text-[12px] text-foreground placeholder:text-muted-foreground/50 focus:outline-none focus:border-accent/50';
/** `inputCls` at full width. */
export const inputFull = `${inputCls} w-full`;

/** Stable hue per agent id. */
function hueOf(seed: string): number {
  let h = 0;
  for (let i = 0; i < seed.length; i++) h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  return h % 360;
}

/** A small rounded character with a face; colour is stable per agent. */
export function AgentAvatar({ seed, size = 32 }: { seed: string; size?: number }) {
  const hue = hueOf(seed);
  const id = `g${hue}-${size}`;
  return (
    <svg width={size} height={size} viewBox="0 0 40 40" aria-hidden className="shrink-0">
      <defs>
        <linearGradient id={id} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor={`hsl(${hue} 85% 68%)`} />
          <stop offset="1" stopColor={`hsl(${(hue + 20) % 360} 80% 48%)`} />
        </linearGradient>
      </defs>
      <path d="M6 22a14 14 0 0 1 28 0v12a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2z" fill={`url(#${id})`} />
      <circle cx="15.5" cy="22" r="1.6" fill="#1a1a1a" />
      <circle cx="24.5" cy="22" r="1.6" fill="#1a1a1a" />
      <path d="M16.5 26.5q3.5 3 7 0" stroke="#1a1a1a" strokeWidth="1.5" fill="none" strokeLinecap="round" />
    </svg>
  );
}

/** A section whose backend lands in a later milestone (nothing is hidden). */
export function Soon({ title, milestone, children }: { title: string; milestone: string; children: ReactNode }) {
  return (
    <div className="max-w-xl rounded-xl border border-dashed border-border p-6 space-y-2">
      <p className="flex items-center gap-2 text-[14px] font-semibold text-foreground">
        {title}
        <span className="px-1.5 py-0.5 rounded-md bg-surface-active text-[11px] font-medium text-muted-foreground">Coming in {milestone}</span>
      </p>
      <div className="text-[12px] text-muted-foreground leading-relaxed">{children}</div>
    </div>
  );
}

/** Display names of agent CLIs. */
export const HARNESS_LABEL: Record<string, string> = { claude: 'Claude Code', opencode: 'OpenCode', codex: 'Codex', gemini: 'Gemini CLI' };
