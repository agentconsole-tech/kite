// Work → Tasks: a one-object composer (first line is the title), a quiet filter
// bar whose view options live in one menu, and list, board and timeline layouts
// with saved columns and a sortable list header. Rust arranges everything
// (`taskView`); this file draws it.

import { useEffect, useRef, useState, type ReactNode } from 'react';
import {
  ArrowDown,
  ArrowUp,
  Bot,
  CalendarRange,
  ChevronDown,
  Columns3,
  Flag,
  FolderKanban,
  GanttChart,
  Image as ImageIcon,
  List,
  Loader2,
  Plus,
  Search,
  SlidersHorizontal,
  Target,
  User,
  X,
  type LucideIcon,
} from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { createTask, listAgents, listGoals, listProjects, listSprints, orgErrorMessage, resumeAgent, setTaskViewPrefs, taskView } from '../../lib/org-api';
import { attachPastedImages, imagesFromClipboard, pastedImageName } from '../../lib/clipboard-images';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { useToastStore } from '../../stores/toast-store';
import type { TaskColumn, TaskGroup, TaskGrouping, TaskLayout, TaskPriority, TaskSort, TaskStatus, TaskView, TaskViewPrefs, TaskViewRow, TimelineAxis } from '../../types/org';
import { AgentAvatar, agentName, ago, Button, ErrorNote, TASK_STATUS, TaskStatusPill } from './ui';

/** An object URL for a local image, revoked when it is replaced or removed. */
function useFileUrl(file: File | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!file) {
      setUrl(null);
      return;
    }
    const made = URL.createObjectURL(file);
    setUrl(made);
    return () => URL.revokeObjectURL(made);
  }, [file]);
  return url;
}

/** One pasted screenshot: the image itself, its name, a preview and remove. */
function PastedShotChip({
  file,
  index,
  onRemove,
  onPreview,
}: {
  file: File;
  index: number;
  onRemove: () => void;
  onPreview: (file: File) => void;
}) {
  const url = useFileUrl(file);
  const name = file.name || pastedImageName(file, index);
  return (
    <li className="flex items-center gap-1.5 rounded-md border border-border bg-background p-1 pr-2 text-[11px] text-muted-foreground">
      <button type="button" onClick={() => onPreview(file)} title="Preview" aria-label={`Preview ${name}`} className="shrink-0 overflow-hidden rounded border border-border">
        {url ? <img src={url} alt="" className="h-8 w-8 object-cover" /> : <ImageIcon size={14} aria-hidden />}
      </button>
      <button type="button" onClick={() => onPreview(file)} className="max-w-48 truncate text-left hover:text-foreground">
        {name}
      </button>
      <button type="button" aria-label={`Remove ${name}`} onClick={onRemove} className="rounded p-0.5 hover:bg-surface-hover hover:text-foreground">
        <X size={10} />
      </button>
    </li>
  );
}

/** A pasted screenshot shown full size before its task exists. */
function PastedShotPreview({ file, onClose }: { file: File; onClose: () => void }) {
  const url = useFileUrl(file);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-8" onClick={onClose}>
      {url && <img src={url} alt="" className="max-h-[85vh] max-w-full rounded-lg border border-border shadow-2xl" onClick={(e) => e.stopPropagation()} />}
    </div>
  );
}

/** Muted-bar colours for the priority rail every row and card carries. */
const PRIORITY_RAIL: Record<TaskPriority, string> = {
  critical: 'bg-error',
  high: 'bg-warning',
  medium: 'bg-muted-foreground/50',
  low: 'bg-border-bright',
};

/** Priority reads as a word, with a flag only when it is worth interrupting for. */
function PriorityTag({ priority }: { priority: TaskPriority }) {
  const loud = priority === 'critical' || priority === 'high';
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 text-[11px] capitalize',
        priority === 'critical' ? 'text-error' : priority === 'high' ? 'text-warning' : 'text-muted-foreground',
      )}
    >
      {loud && <Flag size={10} aria-hidden />}
      {priority}
    </span>
  );
}

/** Status tone → text colour, for the board's column heading. */
const TONE_TEXT: Record<string, string> = {
  muted: 'text-muted-foreground',
  accent: 'text-accent',
  success: 'text-success',
  warning: 'text-warning',
  error: 'text-error',
  info: 'text-info',
};

/**
 * A native picker with a leading icon, sized like the rest of the toolbar.
 * `active` tints it so a filter that changes what the list shows stands out
 * from one that is at its default.
 */
function Picker({
  icon: Icon,
  label,
  value,
  onChange,
  active,
  className,
  children,
}: {
  icon: LucideIcon;
  label: string;
  value: string;
  onChange: (value: string) => void;
  active?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn('relative inline-flex items-center', className)}>
      <Icon size={11} aria-hidden className="pointer-events-none absolute left-2 text-muted-foreground/70" />
      {/* `appearance-none` matters: WebKit ignores the padding on a native
          menulist select, so the value would sit under the leading icon and
          read as a smudge. The caret is drawn here instead of by the platform. */}
      <select
        aria-label={label}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className={cn(
          'h-7 w-full min-w-0 appearance-none rounded-lg border pl-6 pr-6 text-[11px] focus:border-accent/50 focus:outline-none',
          active ? 'border-accent/40 bg-accent-subtle text-foreground' : 'border-border bg-background text-muted-foreground hover:border-border-bright hover:text-foreground',
        )}
      >
        {children}
      </select>
      <ChevronDown size={11} aria-hidden className="pointer-events-none absolute right-1.5 text-muted-foreground/60" />
    </div>
  );
}

/** A checkbox drawn as a chip, for filters and display switches. */
function Toggle({ icon: Icon, checked, onChange, children }: { icon: LucideIcon; checked: boolean; onChange: (on: boolean) => void; children: ReactNode }) {
  return (
    <label
      className={cn(
        'inline-flex h-7 cursor-pointer select-none items-center gap-1.5 rounded-lg border px-2 text-[11px] transition-colors',
        checked ? 'border-accent/40 bg-accent-subtle text-accent' : 'border-border text-muted-foreground hover:border-border-bright hover:text-foreground',
      )}
    >
      <input type="checkbox" className="h-3 w-3 accent-accent" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      <Icon size={11} aria-hidden />
      {children}
    </label>
  );
}

/** The compose card: the text grows with the brief, and its four attributes sit below. */
function Composer({ orgId }: { orgId: string }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const goals = useOrgData(() => listGoals(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const sprints = useOrgData(() => listSprints(orgId), [orgId]);
  const [goal, setGoal] = useState('');
  const [project, setProject] = useState('');
  const [sprint, setSprint] = useState('');
  const openTask = useOrgUiStore((s) => s.openTask);
  const draftAssigneeId = useOrgUiStore((s) => s.draftAssigneeId);
  const assignTo = useOrgUiStore((s) => s.assignTo);
  const composerFocus = useOrgUiStore((s) => s.composerFocus);
  const box = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (composerFocus) box.current?.focus();
  }, [composerFocus]);
  const [text, setText] = useState('');
  // Screenshots pasted while writing the brief; attached once the task exists.
  const [shots, setShots] = useState<File[]>([]);
  const [previewShot, setPreviewShot] = useState<File | null>(null);
  // Grow with the brief (up to a point) so a multi-line request stays readable.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, [text]);
  const [assignee, setAssignee] = useState('');
  // A new task with no assignee goes to the company's queue: the router (the
  // CEO when there is one) picks the owner. Choosing an agent skips the queue.
  useEffect(() => {
    if (draftAssigneeId) {
      setAssignee(draftAssigneeId);
      assignTo(null);
    }
  }, [draftAssigneeId, assignTo]);
  const [priority, setPriority] = useState<TaskPriority>('medium');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [warning, setWarning] = useState<{ text: string; agentId: string } | null>(null);
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval');

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const body = text.trim();
    if (!body) return;
    setBusy(true);
    setError(null);
    setWarning(null);
    setPreviewShot(null);
    try {
      // First line is the title; the rest is the request (Rust derives the title if needed).
      const [first, ...rest] = body.split('\n');
      const created = await createTask({
        orgId,
        title: first.trim(),
        description: rest.join('\n').trim() || undefined,
        assigneeAgentId: assignee || undefined,
        goalId: goal || undefined,
        projectId: project || undefined,
        sprintId: sprint || undefined,
        priority,
      });
      if (created.warning && assignee) setWarning({ text: created.warning, agentId: assignee });
      if (shots.length > 0) {
        try {
          await attachPastedImages(created.task.id, shots);
        } catch (err) {
          useToastStore.getState().show({
            kind: 'warning',
            title: 'Task created, but the screenshot could not be attached',
            body: orgErrorMessage(err),
          });
        }
        setShots([]);
      }
      setText('');
      openTask(created.task.id);
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      onSubmit={submit}
      className="rounded-xl border border-border bg-surface/40 transition-colors focus-within:border-accent/40 focus-within:bg-surface/60"
    >
      <div className="flex items-start gap-2 px-3 pb-1 pt-2.5">
        <Plus size={14} aria-hidden className="mt-[9px] shrink-0 text-muted-foreground/60" />
        <textarea
          ref={box}
          rows={1}
          className="min-h-[34px] min-w-0 flex-1 resize-none overflow-y-auto bg-transparent py-2 text-[13px] leading-relaxed text-foreground placeholder:text-muted-foreground/50 focus:shadow-none focus:outline-none"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onPaste={(e) => {
            const images = imagesFromClipboard(e.clipboardData);
            if (images.length === 0) return;
            // Handled here so the task panel's window listener doesn't attach
            // them to a different task that happens to be open beside this card.
            e.preventDefault();
            e.stopPropagation();
            setShots((s) => [...s, ...images].slice(0, 10));
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) submit(e);
          }}
          placeholder="What needs doing?"
        />
        <Button kind="primary" type="submit" disabled={busy || !text.trim()} className="mt-0.5 h-8">
          {busy ? <Loader2 size={13} className="animate-spin" /> : <Plus size={13} />} Create
        </Button>
      </div>
      {shots.length > 0 && (
        <ul className="flex flex-wrap gap-1.5 px-3 pb-2" aria-label="Screenshots to attach">
          {shots.map((f, i) => (
            <PastedShotChip
              key={`${f.name}-${f.size}-${i}`}
              file={f}
              index={i}
              onPreview={setPreviewShot}
              onRemove={() => setShots((s) => s.filter((_, j) => j !== i))}
            />
          ))}
        </ul>
      )}
      {previewShot && <PastedShotPreview file={previewShot} onClose={() => setPreviewShot(null)} />}
      <div className="flex flex-wrap items-center gap-1.5 px-3 pb-2.5">
        <Picker icon={User} label="Assignee" value={assignee} onChange={setAssignee} className="w-[132px]">
          <option value="">Queue — company routes it</option>
          {live.map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
              {a.status === 'paused' ? ' (paused)' : ''}
            </option>
          ))}
        </Picker>
        {(projects.data ?? []).length > 0 && (
          <Picker icon={FolderKanban} label="Project" value={project} onChange={setProject} className="w-[120px]">
            <option value="">No project</option>
            {projects.data!.map((p) => (
              <option key={p.id} value={p.id}>{p.name}</option>
            ))}
          </Picker>
        )}
        {(sprints.data ?? []).some((s) => s.sprint.status === 'planned' || s.sprint.status === 'active') && (
          <Picker icon={CalendarRange} label="Sprint" value={sprint} onChange={setSprint} className="w-[128px]">
            <option value="">No sprint</option>
            {(sprints.data ?? [])
              .filter((s) => s.sprint.status === 'planned' || s.sprint.status === 'active')
              .map((s) => (
                <option key={s.sprint.id} value={s.sprint.id}>{s.sprint.name}</option>
              ))}
          </Picker>
        )}
        {(goals.data ?? []).length > 0 && (
          <Picker icon={Target} label="Goal" value={goal} onChange={setGoal} className="w-[120px]">
            <option value="">No goal</option>
            {goals.data!.map((g) => (
              <option key={g.id} value={g.id}>{g.title}</option>
            ))}
          </Picker>
        )}
        <Picker icon={Flag} label="Priority" value={priority} onChange={(v) => setPriority(v as TaskPriority)} className="w-[104px]">
          {(['critical', 'high', 'medium', 'low'] as const).map((p) => (
            <option key={p} value={p}>
              {p[0].toUpperCase() + p.slice(1)}
            </option>
          ))}
        </Picker>
        <span className="ml-auto hidden items-center gap-1.5 text-[11px] text-muted-foreground/80 md:flex">
          Paste a screenshot (⌘V) · First line is the title
          <kbd className="rounded border border-border bg-background px-1 py-0.5 font-mono text-[10px] text-muted-foreground">⌘</kbd>
          <kbd className="rounded border border-border bg-background px-1 py-0.5 font-mono text-[10px] text-muted-foreground">↵</kbd>
          to create
        </span>
      </div>
      {(error || warning) && (
        <div className="space-y-1.5 border-t border-border/60 px-3 py-2">
          <ErrorNote message={error} />
          {warning && (
            <p className="flex items-center gap-2 text-[12px] text-warning">
              {warning.text}
              <Button kind="ghost" type="button" className="px-2 py-0.5" onClick={() => resumeAgent(warning.agentId).then(() => setWarning(null)).catch((e) => setError(orgErrorMessage(e)))}>
                Resume {agentName(warning.agentId, agents.data, '')}
              </Button>
            </p>
          )}
        </div>
      )}
    </form>
  );
}

const COLUMN: Record<TaskColumn, { label: string; width: string; by?: TaskSort; align?: 'right' }> = {
  id: { label: 'ID', width: '76px', by: 'identifier' },
  status: { label: 'Status', width: '112px', by: 'status' },
  priority: { label: 'Priority', width: '84px', by: 'priority' },
  assignee: { label: 'Assignee', width: '136px' },
  project: { label: 'Project', width: '120px' },
  sprint: { label: 'Sprint', width: '128px' },
  parent: { label: 'Parent', width: '76px' },
  created_by: { label: 'Created by', width: '112px' },
  created: { label: 'Created', width: '96px', by: 'created', align: 'right' },
  updated: { label: 'Updated', width: '96px', by: 'updated', align: 'right' },
};
const ALL_COLUMNS = Object.keys(COLUMN) as TaskColumn[];

/** The list's grid, shared by the sticky header and every row so they line up. */
function gridOf(columns: TaskColumn[]) {
  const lead = columns.includes('id') ? (['id'] as TaskColumn[]) : [];
  const rest = columns.filter((c) => c !== 'id');
  const template = [...lead.map((c) => COLUMN[c].width), 'minmax(160px, 1fr)', ...rest.map((c) => COLUMN[c].width)].join(' ');
  return { lead, rest, template };
}

const SORTS: { value: TaskSort; label: string }[] = [
  { value: 'updated', label: 'Last updated' },
  { value: 'created', label: 'Newest' },
  { value: 'priority', label: 'Priority' },
  { value: 'status', label: 'Status' },
  { value: 'title', label: 'Title' },
  { value: 'identifier', label: 'ID' },
];
const GROUPS: { value: TaskGrouping; label: string }[] = [
  { value: 'none', label: 'No grouping' },
  { value: 'status', label: 'Status' },
  { value: 'priority', label: 'Priority' },
  { value: 'assignee', label: 'Assignee' },
  { value: 'project', label: 'Project' },
  { value: 'sprint', label: 'Sprint' },
];
const LAYOUTS: { value: TaskLayout; label: string; icon: typeof List }[] = [
  { value: 'list', label: 'List', icon: List },
  { value: 'board', label: 'Board', icon: Columns3 },
  { value: 'timeline', label: 'Timeline', icon: GanttChart },
];

function cell(c: TaskColumn, t: TaskViewRow) {
  const muted = 'text-muted-foreground truncate';
  switch (c) {
    case 'id':
      return <span key={c} className="font-mono text-[11px] tracking-tight text-muted-foreground">{t.identifier}</span>;
    case 'status':
      return <span key={c}><TaskStatusPill status={t.status} /></span>;
    case 'priority':
      return <PriorityTag key={c} priority={t.priority} />;
    case 'assignee':
      return (
        <span key={c} className="flex min-w-0 items-center gap-1.5">
          {t.assigneeAgentId && <AgentAvatar seed={t.assigneeAgentId} size={16} />}
          <span className={cn('truncate', t.assigneeAgentId ? 'text-muted-foreground' : 'text-muted-foreground/70')}>{t.assigneeName}</span>
        </span>
      );
    case 'project':
      return <span key={c} className={muted}>{t.projectName ?? '—'}</span>;
    case 'sprint':
      return <span key={c} className={muted}>{t.sprintName ?? '—'}</span>;
    case 'parent':
      return <span key={c} className={cn(muted, 'font-mono text-[11px]')}>{t.parentIdentifier ?? '—'}</span>;
    case 'created_by':
      return <span key={c} className={muted}>{t.createdByName}</span>;
    case 'created':
      return <span key={c} className={cn(muted, 'whitespace-nowrap text-right tabular-nums')}>{ago(t.createdAt)}</span>;
    case 'updated':
      return <span key={c} className={cn(muted, 'whitespace-nowrap text-right tabular-nums')}>{ago(t.updatedAt)}</span>;
  }
}

function GroupTitle({ label, count }: { label: string; count: number }) {
  if (!label) return null;
  return (
    <p className="sticky top-8 z-10 flex items-center gap-2 border-b border-border/40 bg-background/95 py-1.5 pl-5 pr-4 text-[11px] font-medium uppercase tracking-[0.08em] text-muted-foreground backdrop-blur">
      {label}
      <span className="rounded-full bg-surface-active px-1.5 py-px text-[10px] tabular-nums text-muted-foreground">{count}</span>
      <span className="h-px flex-1 bg-border/40" aria-hidden />
    </p>
  );
}

/** One clickable column label; a sorted column keeps its arrow, the rest stay quiet. */
function HeadCell({
  label,
  by,
  align,
  current,
  onSort,
}: {
  label: string;
  by?: TaskSort;
  align?: 'right';
  current: TaskSort;
  onSort: (by: TaskSort) => void;
}) {
  if (!by) return <span className={cn('truncate', align === 'right' && 'text-right')}>{label}</span>;
  const active = current === by;
  const Icon = by === 'title' || by === 'identifier' ? ArrowUp : ArrowDown;
  return (
    <button
      type="button"
      onClick={() => onSort(by)}
      aria-label={`Sort by ${label.toLowerCase()}`}
      className={cn(
        'flex min-w-0 items-center gap-1 uppercase tracking-[0.09em] hover:text-foreground',
        align === 'right' && 'justify-end',
        active && 'text-accent',
      )}
    >
      <span className="truncate">{label}</span>
      {active && <Icon size={9} aria-hidden className="shrink-0" />}
    </button>
  );
}

function ListLayout({
  view,
  selected,
  onOpen,
  onSort,
}: {
  view: TaskView;
  selected: string | null;
  onOpen: (id: string) => void;
  onSort: (by: TaskSort) => void;
}) {
  const { lead, rest, template } = gridOf(view.prefs.columns);
  return (
    <div>
      <div
        style={{ gridTemplateColumns: template }}
        className="sticky top-0 z-20 grid h-8 items-center gap-3 border-b border-border bg-surface pl-5 pr-4 text-[10px] font-medium uppercase tracking-[0.09em] text-muted-foreground"
      >
        {lead.map((c) => <HeadCell key={c} label={COLUMN[c].label} by={COLUMN[c].by} current={view.prefs.sort} onSort={onSort} />)}
        <HeadCell label="Task" by="title" current={view.prefs.sort} onSort={onSort} />
        {rest.map((c) => (
          <HeadCell key={c} label={COLUMN[c].label} by={COLUMN[c].by} align={COLUMN[c].align} current={view.prefs.sort} onSort={onSort} />
        ))}
      </div>
      {view.groups.map((g) => (
        <div key={g.key || g.label || 'all'}>
          <GroupTitle label={g.label} count={g.rows.length} />
          {g.rows.map((t) => (
            <button
              key={t.id}
              onClick={() => onOpen(t.id)}
              style={{ gridTemplateColumns: template }}
              aria-current={t.id === selected ? 'true' : undefined}
              aria-label={`${t.identifier}: ${t.title} — ${TASK_STATUS[t.status].label}, ${t.priority} priority, ${t.assigneeName}`}
              className={cn(
                'relative grid w-full cursor-pointer items-center gap-3 border-b border-border/40 py-2 pl-5 pr-4 text-left text-[12px] transition-colors',
                t.id === selected ? 'bg-accent-subtle' : 'hover:bg-surface-hover',
              )}
            >
              <span
                aria-hidden
                title={`${t.priority[0].toUpperCase() + t.priority.slice(1)} priority`}
                className={cn('absolute inset-y-0 left-0 w-[3px]', PRIORITY_RAIL[t.priority], t.id !== selected && 'opacity-70')}
              />
              {lead.map((c) => cell(c, t))}
              <span title={t.title} className="truncate text-[12.5px] font-medium text-foreground">{t.title}</span>
              {rest.map((c) => cell(c, t))}
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}

function BoardLayout({ groups, selected, onOpen }: { groups: TaskGroup[]; selected: string | null; onOpen: (id: string) => void }) {
  return (
    <div className="flex min-w-max items-start gap-3 p-4">
      {groups.map((g) => {
        const S = TASK_STATUS[g.key as TaskStatus];
        if (!S) return null;
        return (
          <section key={g.key || g.label} className="w-[268px] shrink-0">
            <header className="mb-2 flex items-center gap-1.5 px-0.5">
              <S.icon size={12} aria-hidden className={TONE_TEXT[S.tone] ?? 'text-muted-foreground'} />
              <span className="text-[11px] font-medium text-foreground">{S.label}</span>
              <span className="text-[11px] tabular-nums text-muted-foreground">{g.rows.length}</span>
              <span className="ml-1 h-px flex-1 bg-border/50" aria-hidden />
            </header>
            <div className="space-y-2">
              {g.rows.length === 0 && (
                <p className="rounded-lg border border-dashed border-border/60 py-4 text-center text-[11px] text-muted-foreground">Nothing here</p>
              )}
              {g.rows.map((t) => (
                <button
                  key={t.id}
                  onClick={() => onOpen(t.id)}
                  className={cn(
                    'relative w-full cursor-pointer overflow-hidden rounded-lg border p-2.5 text-left transition-colors hover:border-border-bright hover:bg-surface',
                    t.id === selected ? 'border-accent/50 bg-accent-subtle/40' : 'border-border bg-surface/60',
                  )}
                >
                  <span aria-hidden className={cn('absolute inset-y-0 left-0 w-[3px]', PRIORITY_RAIL[t.priority])} />
                  <p className="line-clamp-3 pl-1.5 text-[12px] leading-snug text-foreground">{t.title}</p>
                  <p className="mt-1.5 flex items-center gap-1.5 pl-1.5 text-[11px] text-muted-foreground">
                    <span className="font-mono">{t.identifier}</span>
                    <span aria-hidden className="text-border-bright">·</span>
                    {t.assigneeAgentId && <AgentAvatar seed={t.assigneeAgentId} size={13} />}
                    <span className="truncate">{t.assigneeName}</span>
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

const shortTime = (iso: string, axis: TimelineAxis) => {
  const hours = (new Date(axis.end).getTime() - new Date(axis.start).getTime()) / 3_600_000;
  return new Date(iso).toLocaleString([], hours > 48 ? { month: 'short', day: 'numeric' } : { hour: 'numeric', minute: '2-digit' });
};

function TimelineLayout({ view, selected, onOpen }: { view: TaskView; selected: string | null; onOpen: (id: string) => void }) {
  const axis = view.axis;
  if (!axis) return null;
  return (
    <div className="min-w-[640px]">
      <div className="sticky top-0 z-20 grid h-8 grid-cols-[240px_1fr] items-center border-b border-border bg-surface">
        <span className="pl-5 text-[10px] font-medium uppercase tracking-[0.09em] text-muted-foreground">Task</span>
        <div className="relative mr-8 h-8">
          {axis.ticks.map((t) => (
            <span key={t.at} style={{ left: `${t.left}%` }} className="absolute top-1/2 -translate-y-1/2 whitespace-nowrap text-[11px] tabular-nums text-muted-foreground">
              {shortTime(t.at, axis)}
            </span>
          ))}
        </div>
      </div>
      {view.groups.map((g) => (
        <div key={g.key || g.label || 'all'}>
          <GroupTitle label={g.label} count={g.rows.length} />
          {g.rows.map((t) => (
            <button
              key={t.id}
              onClick={() => onOpen(t.id)}
              aria-current={t.id === selected ? 'true' : undefined}
              className={cn(
                'relative grid w-full cursor-pointer grid-cols-[240px_1fr] items-center border-b border-border/40 text-left text-[12px] transition-colors',
                t.id === selected ? 'bg-accent-subtle' : 'hover:bg-surface-hover',
              )}
            >
              <span aria-hidden className={cn('absolute inset-y-0 left-0 w-[3px]', PRIORITY_RAIL[t.priority])} />
              <span className="flex min-w-0 gap-2 py-2 pl-5 pr-3">
                <span className="font-mono text-[11px] text-muted-foreground">{t.identifier}</span>
                <span className="truncate text-foreground">{t.title}</span>
              </span>
              <span className="relative mr-8 block h-5">
                {axis.ticks.map((k) => (
                  <span key={k.at} style={{ left: `${k.left}%` }} className="absolute inset-y-0 w-px bg-border/40" aria-hidden />
                ))}
                {t.bar && (
                  <span
                    title={`${t.assigneeName} · ${TASK_STATUS[t.status].label} · ${t.priority} priority`}
                    style={{ left: `${t.bar.left}%`, width: `${t.bar.width}%` }}
                    className={cn(
                      'absolute top-1 h-3 rounded-sm',
                      t.bar.notStarted ? 'bg-muted-foreground/40' : t.bar.open ? 'bg-info' : t.status === 'cancelled' ? 'bg-muted-foreground' : 'bg-success',
                    )}
                  />
                )}
              </span>
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}

/**
 * Sort, grouping, columns and finished work in one menu, so the filter bar can
 * stay about *what* is shown rather than *how* it is arranged.
 */
function ViewMenu({
  prefs,
  save,
}: {
  prefs: TaskViewPrefs;
  save: (p: Partial<TaskViewPrefs>) => void;
}) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      if (wrap.current && !wrap.current.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('mousedown', down);
    window.addEventListener('keydown', key);
    return () => {
      window.removeEventListener('mousedown', down);
      window.removeEventListener('keydown', key);
    };
  }, [open]);
  const toggleColumn = (c: TaskColumn) =>
    save({ columns: prefs.columns.includes(c) ? prefs.columns.filter((x) => x !== c) : [...prefs.columns, c] });
  const selectCls = 'h-7 w-full rounded-lg border border-border bg-background px-2 text-[11px] text-foreground focus:border-accent/50 focus:outline-none';
  return (
    <div ref={wrap} className="relative">
      <button
        type="button"
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen((v) => !v)}
        className={cn(
          'inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-[11px] transition-colors',
          open ? 'border-accent/40 bg-accent-subtle text-accent' : 'border-border text-muted-foreground hover:border-border-bright hover:text-foreground',
        )}
      >
        <SlidersHorizontal size={11} aria-hidden /> View
        <ChevronDown size={10} aria-hidden className={cn('transition-transform', open && 'rotate-180')} />
      </button>
      {open && (
        <div role="dialog" aria-label="View options" className="absolute right-0 top-full z-40 mt-1 w-60 space-y-2 rounded-xl border border-border bg-surface p-2 shadow-xl">
          <label className="flex items-center gap-2 px-1 text-[11px] text-muted-foreground">
            <span className="w-11 shrink-0">Sort</span>
            <select className={selectCls} value={prefs.sort} onChange={(e) => save({ sort: e.target.value as TaskSort })} aria-label="Sort by">
              {SORTS.map((o) => (
                <option key={o.value} value={o.value}>{o.label}</option>
              ))}
            </select>
          </label>
          {prefs.layout !== 'board' && (
            <label className="flex items-center gap-2 px-1 text-[11px] text-muted-foreground">
              <span className="w-11 shrink-0">Group</span>
              <select className={selectCls} value={prefs.group} onChange={(e) => save({ group: e.target.value as TaskGrouping })} aria-label="Group by">
                {GROUPS.map((o) => (
                  <option key={o.value} value={o.value}>{o.label}</option>
                ))}
              </select>
            </label>
          )}
          {prefs.layout === 'board' && <p className="px-1 text-[11px] text-muted-foreground">The board always groups by status.</p>}
          {prefs.layout === 'list' && (
            <>
              <p className="px-1 pt-1 text-[10px] font-medium uppercase tracking-[0.09em] text-muted-foreground">Columns</p>
              <div className="grid grid-cols-2 gap-x-1">
                {ALL_COLUMNS.map((c) => (
                  <label key={c} className="flex items-center gap-1.5 rounded-md px-1 py-1 text-[11px] text-foreground hover:bg-surface-hover">
                    <input type="checkbox" className="h-3 w-3 accent-accent" checked={prefs.columns.includes(c)} onChange={() => toggleColumn(c)} />
                    {COLUMN[c].label}
                  </label>
                ))}
              </div>
            </>
          )}
          <div className="h-px bg-border/60" aria-hidden />
          <label className="flex items-center justify-between rounded-md px-1 py-1 text-[11px] text-muted-foreground hover:text-foreground">
            Show finished
            <input type="checkbox" className="h-3 w-3 accent-accent" checked={prefs.showFinished} onChange={(e) => save({ showFinished: e.target.checked })} />
          </label>
        </div>
      )}
    </div>
  );
}

/** A centred placeholder with one next step, instead of a bare sentence in an empty page. */
function EmptyState({ icon: Icon, title, hint, action }: { icon: LucideIcon; title: string; hint: string; action?: ReactNode }) {
  return (
    <div className="flex h-full min-h-[280px] flex-col items-center justify-center gap-2 px-6 text-center">
      <span className="grid h-11 w-11 place-items-center rounded-2xl border border-border bg-surface text-muted-foreground">
        <Icon size={18} aria-hidden />
      </span>
      <p className="text-[13px] font-medium text-foreground">{title}</p>
      <p className="max-w-[330px] text-[11.5px] leading-relaxed text-muted-foreground">{hint}</p>
      {action}
    </div>
  );
}

/** Tasks for one org, arranged the way the Board saved. */
export function WorkSection({ orgId }: { orgId: string }) {
  const { openTask, newTask } = useOrgUiStore();
  const [search, setSearch] = useState('');
  const [debounced, setDebounced] = useState('');
  const [assignee, setAssignee] = useState('');
  const [project, setProject] = useState('');
  const [sprint, setSprint] = useState('');
  const [saveError, setSaveError] = useState<string | null>(null);
  useEffect(() => {
    const t = setTimeout(() => setDebounced(search), 150);
    return () => clearTimeout(t);
  }, [search]);
  // '' = any sprint, 'none' = work with no sprint, an id = that sprint.
  const sprintFilter = sprint === '' ? undefined : sprint === 'none' ? null : sprint;
  const view = useOrgData(() => taskView(orgId, { search: debounced || null, assigneeAgentId: assignee || null, projectId: project || null, sprintId: sprintFilter }), [orgId, debounced, assignee, project, sprint]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const sprints = useOrgData(() => listSprints(orgId), [orgId]);
  // Keep the last view on screen while a new filter loads, so the list doesn't blink.
  const last = useRef<TaskView | null>(null);
  if (view.data) last.current = view.data;
  const shown = last.current;
  const prefs = shown?.prefs;
  const [showAutomation, setShowAutomation] = useState(() => localStorage.getItem('kite.showAutomation') === '1');
  const toggleAutomation = (on: boolean) => {
    setShowAutomation(on);
    localStorage.setItem('kite.showAutomation', on ? '1' : '0');
  };
  // Agent-created tasks stay out of the way until asked for; the choice survives reload.
  const visible = shown
    ? {
        ...shown,
        groups: shown.groups.map((g) => ({ ...g, rows: g.rows.filter((r) => showAutomation || r.origin !== 'agent') })),
        total: shown.groups.reduce((n, g) => n + g.rows.filter((r) => showAutomation || r.origin !== 'agent').length, 0),
      }
    : null;
  const save = (p: Partial<TaskViewPrefs>) => {
    if (!prefs) return;
    setSaveError(null);
    setTaskViewPrefs(orgId, { ...prefs, ...p }).then(view.reload).catch((e) => setSaveError(orgErrorMessage(e)));
  };
  const filtered = Boolean(debounced || assignee || project || sprint);
  const clearFilters = () => {
    setSearch('');
    setDebounced('');
    setAssignee('');
    setProject('');
    setSprint('');
  };
  const rows = visible?.groups.flatMap((g) => g.rows) ?? [];
  const open = rows.filter((t) => t.status !== 'done' && t.status !== 'cancelled').length;
  const hiddenAutomation = !showAutomation && (shown?.groups.some((g) => g.rows.some((r) => r.origin === 'agent')) ?? false);

  return (
    <div className="flex h-full min-h-0">
      <div className="flex-1 min-w-0 flex flex-col">
        <div className="p-4 border-b border-border space-y-2.5">
          <Composer orgId={orgId} />
          {prefs && (
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[180px] flex-1 max-w-[360px]">
                <Search size={12} aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground/60" />
                <input
                  data-page-search
                  className="h-7 w-full rounded-lg border border-border bg-background pl-7 pr-7 text-[11px] text-foreground placeholder:text-muted-foreground/50 focus:border-accent/50 focus:outline-none"
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  placeholder="Search title or ID"
                  aria-label="Filter tasks"
                />
                {search ? (
                  <button
                    type="button"
                    aria-label="Clear search"
                    onClick={clearFilters}
                    className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground"
                  >
                    <X size={11} />
                  </button>
                ) : (
                  <kbd className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 rounded border border-border bg-surface px-1 font-mono text-[10px] text-muted-foreground/80">/</kbd>
                )}
              </div>
              <Picker icon={User} label="Filter by agent" value={assignee} onChange={setAssignee} active={Boolean(assignee)} className="w-[128px]">
                <option value="">Any agent</option>
                {(agents.data ?? []).map((a) => (
                  <option key={a.id} value={a.id}>{a.name}</option>
                ))}
              </Picker>
              <Picker icon={FolderKanban} label="Filter by project" value={project} onChange={setProject} active={Boolean(project)} className="w-[132px]">
                <option value="">Any project</option>
                {(projects.data ?? []).map((p) => (
                  <option key={p.id} value={p.id}>{p.name}</option>
                ))}
              </Picker>
              {(sprints.data ?? []).length > 0 && (
                <Picker icon={CalendarRange} label="Filter by sprint" value={sprint} onChange={setSprint} active={Boolean(sprint)} className="w-[132px]">
                  <option value="">Any sprint</option>
                  <option value="none">No sprint</option>
                  {(sprints.data ?? []).map((s) => (
                    <option key={s.sprint.id} value={s.sprint.id}>{s.sprint.name}</option>
                  ))}
                </Picker>
              )}
              <Toggle icon={Bot} checked={showAutomation} onChange={toggleAutomation}>Agent-created</Toggle>
              {filtered && (
                <Button kind="ghost" className="h-7" onClick={clearFilters}>
                  Clear
                </Button>
              )}
              <div className="ml-auto flex items-center gap-2">
                <span className="whitespace-nowrap text-[11px] tabular-nums text-muted-foreground">
                  <span className="font-medium text-foreground">{visible?.total ?? 0}{visible?.truncated ? '+' : ''}</span>{' '}
                  {(visible?.total ?? 0) === 1 && !visible?.truncated ? 'task' : 'tasks'}
                  {open > 0 && <span className="text-muted-foreground/80"> · {open} open</span>}
                </span>
                <div className="flex h-7 items-center rounded-lg border border-border bg-background p-0.5" role="group" aria-label="Layout">
                  {LAYOUTS.map(({ value, label, icon: Icon }) => (
                    <button
                      key={value}
                      type="button"
                      onClick={() => save({ layout: value })}
                      aria-pressed={prefs.layout === value}
                      className={cn(
                        'inline-flex h-6 items-center gap-1 rounded-md px-2 text-[11px] transition-colors',
                        prefs.layout === value ? 'bg-accent-subtle text-accent' : 'text-muted-foreground hover:text-foreground',
                      )}
                    >
                      <Icon size={12} aria-hidden /> {label}
                    </button>
                  ))}
                </div>
                <ViewMenu prefs={prefs} save={save} />
              </div>
            </div>
          )}
        </div>
        <ErrorNote message={view.error ?? saveError} />
        {visible?.truncated && <p className="px-4 py-1.5 text-[11px] text-warning border-b border-border">Showing the {visible.total} most recently updated tasks. Filter to find older ones.</p>}
        <div className="flex-1 overflow-auto">
          {!visible ? null : visible.total === 0 ? (
            filtered ? (
              <EmptyState
                icon={Search}
                title="Nothing matches"
                hint="No task title or ID matches these filters. Try a shorter search, or clear them."
                action={<Button kind="secondary" className="mt-1" onClick={clearFilters}>Clear filters</Button>}
              />
            ) : hiddenAutomation ? (
              <EmptyState
                icon={Bot}
                title="All work here was started by an agent"
                hint="Agent-created tasks are hidden by default. Show them to see what your team picked up on its own."
                action={<Button kind="secondary" className="mt-1" onClick={() => toggleAutomation(true)}>Show agent-created tasks</Button>}
              />
            ) : (
              <EmptyState
                icon={List}
                title="Nothing on the board yet"
                hint="Describe the work above. The first line becomes the title; the rest is the brief an agent reads first."
                action={<Button kind="secondary" className="mt-1" onClick={newTask}><Plus size={12} /> Write the first task</Button>}
              />
            )
          ) : visible.prefs.layout === 'list' ? (
            <ListLayout view={visible} selected={null} onOpen={openTask} onSort={(by) => save({ sort: by })} />
          ) : visible.prefs.layout === 'board' ? (
            <BoardLayout groups={visible.groups} selected={null} onOpen={openTask} />
          ) : (
            <TimelineLayout view={visible} selected={null} onOpen={openTask} />
          )}
        </div>
      </div>
    </div>
  );
}
