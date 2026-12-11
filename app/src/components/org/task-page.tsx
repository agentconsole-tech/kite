// The Task section: one task on its own chat page. Opening a task anywhere
// (Tasks, Inbox, Search, Home, links) lands here. The sidebar's Task row opens
// a new task in the same chat shape: write what you want, pick who does it,
// press Enter, and the task is created and opened here (no list in between).

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ImagePlus, Send, Sparkles, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { attachPastedImages, imagesFromClipboard } from '../../lib/clipboard-images';
import { createTask, listAgents, listProjects, orgErrorMessage } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { useToastStore } from '../../stores/toast-store';
import type { TaskPriority } from '../../types/org';
import { TaskPanel } from './task-panel';
import { Button, ErrorNote } from './ui';

/** The full-page Task section: the open task's chat, or a new task to write. */
export function TaskPageSection({ orgId }: { orgId: string }) {
  const pageTaskId = useOrgUiStore((s) => s.pageTaskId);
  if (pageTaskId) return <TaskPanel key={pageTaskId} taskId={pageTaskId} orgId={orgId} />;
  return <NewTaskChat orgId={orgId} />;
}

/** Compact select used as a chip under the new-task box. */
const chip =
  'h-7 max-w-[180px] cursor-pointer truncate rounded-lg border border-border bg-background px-2 text-[12px] text-foreground hover:bg-surface-hover focus:border-accent/50 focus:outline-none';

/**
 * A new task as the start of a chat: one big box (first line = title, the rest
 * = the brief; Enter creates, Shift+Enter breaks a line), with assignee,
 * project and priority chips and pasted screenshots. Creating opens the task.
 * The box is pinned to the bottom like the task chat's composer, with the
 * prompt centred in the empty space above it.
 */
function NewTaskChat({ orgId }: { orgId: string }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const [text, setText] = useState('');
  const [assignee, setAssignee] = useState('');
  const [project, setProject] = useState('');
  const [priority, setPriority] = useState<TaskPriority>('medium');
  const [shots, setShots] = useState<File[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval');

  useEffect(() => box.current?.focus(), []);
  // The box grows with the brief up to its max height, then scrolls.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${el.scrollHeight}px`;
  }, [text]);

  const submit = async () => {
    const body = text.trim();
    if (!body || busy) return;
    setBusy(true);
    setError(null);
    try {
      const [first, ...rest] = body.split('\n');
      const created = await createTask({
        orgId,
        title: first.trim(),
        description: rest.join('\n').trim() || undefined,
        assigneeAgentId: assignee || undefined,
        projectId: project || undefined,
        priority,
      });
      if (created.warning) useToastStore.getState().show({ kind: 'warning', title: 'Task created', body: created.warning });
      if (shots.length > 0) {
        try {
          await attachPastedImages(created.task.id, shots);
        } catch (err) {
          useToastStore.getState().show({ kind: 'warning', title: 'Task created, but the screenshot could not be attached', body: orgErrorMessage(err) });
        }
      }
      setText('');
      setShots([]);
      openTask(created.task.id);
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center overflow-y-auto px-6 py-10">
        <div className="w-full max-w-[720px] space-y-1.5 text-center">
          <span className="mx-auto inline-flex h-10 w-10 items-center justify-center rounded-2xl bg-accent/15 text-accent">
            <Sparkles size={18} />
          </span>
          <h2 className="text-[20px] font-semibold tracking-tight text-foreground">What should get done?</h2>
          <p className="text-[13px] text-muted-foreground">Describe it like a message. The first line becomes the title; the agent reads the rest as its brief.</p>
        </div>
      </div>

      {/* The box sits at the bottom, where the task's chat composer will be. */}
      <div className="flex shrink-0 justify-center px-6 pb-4 pt-3">
        <div className="w-full max-w-[780px] space-y-2">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
          className="rounded-2xl border border-border bg-surface shadow-sm transition focus-within:border-accent/50 focus-within:ring-2 focus-within:ring-accent/15"
        >
          <textarea
            ref={box}
            rows={1}
            className="block w-full resize-none bg-transparent px-4 pt-4 pb-2 text-[14px] leading-relaxed text-foreground placeholder:text-muted-foreground/60 focus:outline-none"
            style={{ minHeight: 72, maxHeight: 320 }}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void submit();
              }
            }}
            onPaste={(e) => {
              const images = imagesFromClipboard(e.clipboardData);
              if (images.length === 0) return;
              e.preventDefault();
              setShots((s) => [...s, ...images]);
            }}
            placeholder={'Fix the overflow in the Inbox filter bar\nIt wraps under 900px; keep it on one line and…'}
            aria-label="New task"
            disabled={busy}
          />
          {shots.length > 0 && (
            <div className="flex flex-wrap gap-1.5 px-4 pb-2">
              {shots.map((f, i) => (
                <span key={i} className="inline-flex items-center gap-1 rounded-md border border-border bg-background px-2 py-0.5 text-[11px] text-muted-foreground">
                  <ImagePlus size={11} /> {f.name || `Screenshot ${i + 1}`}
                  <button type="button" aria-label="Remove screenshot" onClick={() => setShots((s) => s.filter((_, j) => j !== i))} className="rounded hover:text-error">
                    <X size={11} />
                  </button>
                </span>
              ))}
            </div>
          )}
          <div className="flex flex-wrap items-center gap-1.5 border-t border-border/60 px-3 py-2">
            <select className={chip} value={assignee} onChange={(e) => setAssignee(e.target.value)} aria-label="Assignee">
              <option value="">Auto-assign</option>
              {live.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                  {a.status === 'paused' ? ' (paused)' : ''}
                </option>
              ))}
            </select>
            <select className={chip} value={project} onChange={(e) => setProject(e.target.value)} aria-label="Project">
              <option value="">No project</option>
              {(projects.data ?? []).map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
            </select>
            <select className={chip} value={priority} onChange={(e) => setPriority(e.target.value as TaskPriority)} aria-label="Priority">
              {(['critical', 'high', 'medium', 'low'] as const).map((p) => (
                <option key={p} value={p}>
                  {p[0].toUpperCase() + p.slice(1)}
                </option>
              ))}
            </select>
            <span className="ml-auto hidden text-[11px] text-muted-foreground sm:inline">↵ create · ⇧↵ new line</span>
            <Button type="submit" kind="primary" className="h-8 rounded-xl px-3" disabled={!text.trim() || busy}>
              <Send size={13} /> {busy ? 'Creating…' : 'Create task'}
            </Button>
          </div>
        </form>
        <ErrorNote message={error} />
        <p className="text-center text-[11px] text-muted-foreground">Auto-assign sends it to the company's queue, where the lead picks an owner. Paste a screenshot to attach it.</p>
        </div>
      </div>
    </div>
  );
}
