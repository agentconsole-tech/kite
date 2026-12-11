// The Inbox's tab bar and personal task views (inbox search and
// triage): Decisions, then Mine, Unread, Recent, Blocked, All and
// Archived from `rust_org_inbox_tasks`. Rust decides membership, unread,
// reasons and counts; this draws rows and sends the triage actions (open,
// mark read/unread, archive, snooze, restore), none of which change a task.
// Every tab carries its count and a view can be searched by id, title, reason
// or assignee.

import { useState, type ReactNode } from 'react';
import { Archive, AlarmClock, Mail, MailOpen, Search, Undo2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { archiveInboxTask, inboxTasks, orgErrorMessage, restoreInboxTask, setTaskRead } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { InboxTask, InboxView, SnoozePreset } from '../../types/org';
import { ago, Empty, ErrorNote, TaskStatusPill } from './ui';

/** Which Inbox tab is showing. */
export type InboxTab = 'decisions' | InboxView;

const SNOOZES: { preset: SnoozePreset; label: string }[] = [
  { preset: 'later_today', label: 'Later today' },
  { preset: 'tomorrow', label: 'Tomorrow 9 AM' },
  { preset: 'next_week', label: 'Next Monday 9 AM' },
];

const iconBtn = 'p-1.5 rounded-md text-muted-foreground hover:text-foreground hover:bg-surface-hover disabled:opacity-40';

function Row({ t, onAct, busy }: { t: InboxTask; onAct: (fn: () => Promise<unknown>) => void; busy: boolean }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const [snoozing, setSnoozing] = useState(false);
  return (
    <li className="group flex items-center gap-3 px-4 py-2.5 border-b border-border/60 hover:bg-surface-hover/50">
      <span className={cn('w-2 h-2 rounded-full shrink-0', t.unread ? 'bg-accent' : 'bg-transparent')} aria-label={t.unread ? 'Unread' : undefined} />
      <button className="flex-1 min-w-0 text-left" onClick={() => openTask(t.taskId)}>
        <p className={cn('text-[13px] truncate', t.unread ? 'font-semibold text-foreground' : 'text-foreground')}>
          <span className="font-mono text-[11px] text-muted-foreground mr-2">{t.identifier}</span>
          {t.title}
        </p>
        <p className="text-[11px] text-muted-foreground truncate">
          {[t.reason, t.assignee, t.snoozedUntil ? `snoozed until ${new Date(t.snoozedUntil).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' })}` : null, ago(t.updatedAt)]
            .filter(Boolean)
            .join(' · ')}
        </p>
      </button>
      <TaskStatusPill status={t.status} />
      <div className="flex items-center gap-0.5 opacity-60 group-hover:opacity-100 relative">
        {t.archived ? (
          <button className={iconBtn} disabled={busy} title="Bring back" aria-label={`Bring back ${t.identifier}`} onClick={() => onAct(() => restoreInboxTask(t.taskId))}>
            <Undo2 size={14} />
          </button>
        ) : (
          <>
            <button
              className={iconBtn}
              disabled={busy}
              title={t.unread ? 'Mark read' : 'Mark unread'}
              aria-label={t.unread ? `Mark ${t.identifier} read` : `Mark ${t.identifier} unread`}
              onClick={() => onAct(() => setTaskRead(t.taskId, t.unread))}
            >
              {t.unread ? <MailOpen size={14} /> : <Mail size={14} />}
            </button>
            <button className={iconBtn} disabled={busy} title="Snooze" aria-label={`Snooze ${t.identifier}`} onClick={() => setSnoozing((v) => !v)}>
              <AlarmClock size={14} />
            </button>
            <button className={iconBtn} disabled={busy} title="Archive (doesn't change the task)" aria-label={`Archive ${t.identifier}`} onClick={() => onAct(() => archiveInboxTask(t.taskId))}>
              <Archive size={14} />
            </button>
          </>
        )}
        {snoozing && (
          <div className="absolute right-0 top-full mt-1 z-20 w-44 rounded-lg border border-border bg-surface shadow-xl py-1">
            {SNOOZES.map((s) => (
              <button
                key={s.preset}
                className="w-full text-left px-3 py-1.5 text-[12px] text-foreground hover:bg-surface-hover"
                onClick={() => {
                  setSnoozing(false);
                  onAct(() => archiveInboxTask(t.taskId, s.preset));
                }}
              >
                {s.label}
              </button>
            ))}
          </div>
        )}
      </div>
    </li>
  );
}

/** Tab bar plus the selected view; `decisions` renders the existing Decisions pane. */
export function TaskInbox({
  orgId,
  tab,
  onTab,
  decisions,
  decisionsCount = 0,
}: {
  orgId: string;
  tab: InboxTab;
  onTab: (t: InboxTab) => void;
  decisions: ReactNode;
  decisionsCount?: number;
}) {
  // The Mine query also carries every tab's count, so it's read even on the Decisions tab.
  const view: InboxView = tab === 'decisions' ? 'mine' : tab;
  const data = useOrgData(() => inboxTasks(orgId, view), [orgId, view]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      data.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  // Switching views starts a fresh search; a query from one queue rarely matches the next.
  const pick = (v: InboxTab) => {
    setQuery('');
    onTab(v);
  };

  const tabs = data.data?.tabs ?? [];
  const allRows = data.data?.rows ?? [];
  const q = query.trim().toLowerCase();
  const rows = q
    ? allRows.filter((t) => [t.identifier, t.title, t.reason, t.assignee].filter(Boolean).join(' ').toLowerCase().includes(q))
    : allRows;
  return (
    <>
      <nav className="flex items-center gap-1 px-4 h-11 shrink-0 border-b border-border overflow-x-auto" aria-label="Inbox views">
        {[
          { view: 'decisions' as InboxTab, label: 'Decisions', count: decisionsCount },
          ...tabs.map((t) => ({ view: t.view as InboxTab, label: t.label, count: t.count as number })),
        ].map((t) => (
          <button
            key={t.view}
            onClick={() => pick(t.view)}
            aria-current={tab === t.view ? 'page' : undefined}
            className={cn(
              'flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[12px] whitespace-nowrap',
              tab === t.view ? 'bg-surface-hover text-foreground font-medium' : 'text-muted-foreground hover:text-foreground',
            )}
          >
            {t.label}
            {t.count > 0 && (
              <span className={cn('min-w-[16px] rounded-full px-1 text-center text-[11px] leading-4 tabular-nums', tab === t.view ? 'bg-accent-subtle text-accent' : 'bg-surface-active text-muted-foreground')}>
                {t.count}
              </span>
            )}
          </button>
        ))}
      </nav>
      {tab === 'decisions' ? (
        <div className="flex-1 min-h-0">{decisions}</div>
      ) : (
        <>
          <div className="flex items-center gap-2 px-4 py-2 shrink-0 border-b border-border/60">
            <Search size={12} aria-hidden className="shrink-0 text-muted-foreground" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
              placeholder="Search this view"
              aria-label="Search this Inbox view"
              className="min-w-0 flex-1 bg-transparent text-[12px] text-foreground placeholder:text-muted-foreground/50 focus:outline-none"
            />
            {query && (
              <button aria-label="Clear search" onClick={() => setQuery('')} className="rounded p-0.5 text-muted-foreground hover:text-foreground">
                <X size={12} />
              </button>
            )}
            <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
              {q ? `${rows.length} of ${allRows.length}` : `${allRows.length} ${allRows.length === 1 ? 'item' : 'items'}`}
            </span>
          </div>
          <div className="flex-1 min-h-0 overflow-y-auto">
            <ErrorNote message={error ?? data.error} />
            {data.data && rows.length === 0 && (
              <div className="p-6">
                <Empty>
                  {q
                    ? `Nothing matches “${query.trim()}”.`
                    : tab === 'unread'
                      ? 'Nothing new.'
                      : tab === 'archived'
                        ? 'Nothing archived or snoozed.'
                        : 'No tasks here.'}
                </Empty>
              </div>
            )}
            <ul>
              {rows.map((t) => (
                <Row key={t.taskId} t={t} onAct={act} busy={busy} />
              ))}
            </ul>
          </div>
        </>
      )}
    </>
  );
}
