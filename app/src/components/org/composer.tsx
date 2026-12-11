// Task composer with the follow-up queue (steering). Rust decides whether a
// message is queued or posted, why the queue waits, whether Steer is
// available, and the stop/pause control (`TaskQueue.control`: each gate with
// the action that really lifts it, plus Interrupt / Pause task / Pause agent);
// this only renders it and collects input.

import { useLayoutEffect, useRef, useState } from 'react';
import { ArrowDown, ArrowUp, Pause, Pencil, Play, Send, Square, Trash2, Wallet, Zap } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { useDraft } from '../../lib/drafts';
import { discardMessage, editMessage, interruptTask, orgErrorMessage, pauseAgent, pauseTree, reorderMessages, resumeAgent, resumeTree, sendMessage, steerMessage, taskQueue } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { ControlAction, ControlButton, QueuedMessage } from '../../types/org';
import { Button, ErrorNote, inputFull } from './ui';
import { cn } from '../../lib/cn';

function QueuedRow({
  m,
  index,
  count,
  canSteer,
  steerWhy,
  onMove,
  run,
}: {
  m: QueuedMessage;
  index: number;
  count: number;
  canSteer: boolean;
  steerWhy: string | null;
  onMove: (from: number, to: number) => void;
  run: (fn: () => Promise<unknown>) => Promise<boolean>;
}) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(m.body);
  const sending = m.status === 'claimed';
  return (
    <li className="rounded-lg border border-border bg-surface px-3 py-2 space-y-1.5">
      <div className="flex items-center gap-1.5 text-[11px] uppercase tracking-wider text-muted-foreground">
        <span className="tabular-nums">#{index + 1}</span>
        {sending ? <span className="text-info">Sending</span> : <span>Queued</span>}
        <span className="ml-auto flex items-center gap-0.5 normal-case tracking-normal">
          {!sending && (
            <>
              <button aria-label="Move up" disabled={index === 0} onClick={() => onMove(index, index - 1)} className="p-1 rounded hover:bg-surface-hover disabled:opacity-30">
                <ArrowUp size={12} />
              </button>
              <button aria-label="Move down" disabled={index === count - 1} onClick={() => onMove(index, index + 1)} className="p-1 rounded hover:bg-surface-hover disabled:opacity-30">
                <ArrowDown size={12} />
              </button>
              <button aria-label="Edit" onClick={() => setEditing((e) => !e)} className="p-1 rounded hover:bg-surface-hover">
                <Pencil size={12} />
              </button>
              <button aria-label="Discard" onClick={() => run(() => discardMessage(m.id, m.revision))} className="p-1 rounded hover:bg-surface-hover text-error">
                <Trash2 size={12} />
              </button>
            </>
          )}
        </span>
      </div>
      {editing ? (
        <div className="space-y-1.5">
          <textarea className={cn(inputFull, 'min-h-[64px]')} value={text} onChange={(e) => setText(e.target.value)} />
          <div className="flex gap-2">
            <Button kind="primary" disabled={!text.trim()} onClick={async () => (await run(() => editMessage(m.id, text, m.revision))) && setEditing(false)}>
              Save
            </Button>
            <Button kind="ghost" onClick={() => (setEditing(false), setText(m.body))}>
              Cancel
            </Button>
          </div>
        </div>
      ) : (
        <p className="text-[12px] text-foreground whitespace-pre-wrap break-words">{m.body}</p>
      )}
      {!sending && !editing && (
        <Button kind="ghost" disabled={!canSteer} title={canSteer ? 'Send into the running turn now' : steerWhy ?? undefined} onClick={() => run(() => steerMessage(m.id, m.revision))}>
          <Zap size={12} /> Steer
        </Button>
      )}
    </li>
  );
}

const CONTROL_ICON: Record<ControlAction, typeof Square> = {
  interrupt: Square,
  pause_task: Pause,
  pause_agent: Pause,
  resume_task: Play,
  resume_agent: Play,
  open_budgets: Wallet,
};

/** One stop/pause/resume button from Rust's control; runs the matching command. */
function ControlButtonView({ b, run }: { b: ControlButton; run: (fn: () => Promise<unknown>) => Promise<boolean> }) {
  const openAudit = useOrgUiStore((s) => s.openAudit);
  const Icon = CONTROL_ICON[b.action];
  const go = () => {
    switch (b.action) {
      case 'interrupt':
        return run(() => interruptTask(b.targetId));
      case 'pause_task':
        return run(() => pauseTree(b.targetId));
      case 'pause_agent':
        return run(() => pauseAgent(b.targetId));
      case 'resume_task':
        return run(() => resumeTree(b.targetId));
      case 'resume_agent':
        return run(() => resumeAgent(b.targetId));
      case 'open_budgets':
        return openAudit('budgets');
    }
  };
  return (
    <Button kind="ghost" type="button" title={b.hint} onClick={go}>
      <Icon size={11} /> {b.label}
    </Button>
  );
}

/** The task chat's composer + follow-up queue: a growing box (Enter sends, Shift+Enter breaks a line) with the stop/pause controls. Key it by task id so drafts follow the task. */
export function TaskComposer({ taskId, placeholder }: { taskId: string; placeholder: string }) {
  const queue = useOrgData(() => taskQueue(taskId), [taskId]);
  const [draft, setDraft, clearDraft] = useDraft(`task.${taskId}`, '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const q = queue.data;
  const waiting = q?.messages ?? [];

  const run = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      queue.reload();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      queue.reload();
      return false;
    }
  };
  const move = (from: number, to: number) => {
    const queued = waiting.filter((m) => m.status === 'queued');
    const ids = queued.map((m) => m.id);
    const [id] = ids.splice(from - (waiting.length - queued.length), 1);
    ids.splice(to - (waiting.length - queued.length), 0, id);
    run(() => reorderMessages(taskId, ids));
  };
  // The box grows with its text up to its max height, then scrolls.
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${el.scrollHeight}px`;
  }, [draft]);
  const send = async () => {
    if (!draft.trim() || busy) return;
    setBusy(true);
    // The draft is cleared only once Rust has the message.
    if (await run(() => sendMessage(taskId, draft))) clearDraft();
    setBusy(false);
  };

  return (
    <div className="space-y-2">
      {waiting.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-[11px] text-muted-foreground">{q!.waitReason}</p>
          {q!.liveRunId && !q!.canSteer && q!.steerUnavailable && <p className="text-[11px] text-muted-foreground">Steer: {q!.steerUnavailable}.</p>}
          <ul className="space-y-1.5">
            {waiting.map((m, i) => (
              <QueuedRow key={`${m.id}:${m.revision}`} m={m} index={i} count={waiting.length} canSteer={q!.canSteer} steerWhy={q!.steerUnavailable} onMove={move} run={run} />
            ))}
          </ul>
        </div>
      )}
      <ErrorNote message={error} />
      <form
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
        className="rounded-2xl border border-border bg-surface shadow-sm transition focus-within:border-accent/50 focus-within:ring-2 focus-within:ring-accent/15"
      >
        <textarea
          ref={box}
          rows={1}
          className="block w-full resize-none bg-transparent px-4 pt-3 pb-1 text-[13px] leading-relaxed text-foreground placeholder:text-muted-foreground/60 focus:outline-none"
          style={{ minHeight: 52, maxHeight: 260 }}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            // Chat keys: Enter sends, Shift+Enter is a new line; ⌘↵ also sends.
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send();
            }
          }}
          placeholder={q?.liveRunId ? 'Queue a follow-up for the agent' : placeholder}
          aria-label="Message the agent"
        />
        <div className="flex items-center gap-1.5 px-2 pb-2">
          {q?.control.actions.map((b) => <ControlButtonView key={b.action} b={b} run={run} />)}
          <span className="ml-auto hidden text-[11px] text-muted-foreground sm:inline">
            {q?.liveRunId ? 'Working · messages wait for this turn' : '↵ send · ⇧↵ new line'}
          </span>
          <Button type="submit" kind="primary" className="h-8 rounded-xl px-3" disabled={!draft.trim() || busy} aria-label={q?.liveRunId ? 'Queue message' : 'Send message'}>
            <Send size={13} /> {q?.liveRunId ? 'Queue' : 'Send'}
          </Button>
        </div>
      </form>
      {(q?.control.gates.length ?? 0) > 0 && (
        <ul className="space-y-1">
          {q!.control.gates.map((g) => (
            <li key={g.gate} className="flex items-center gap-2 rounded-lg border border-warning/30 bg-warning/10 px-3 py-1.5 text-[12px]">
              <span className="flex-1 text-foreground">{g.says}</span>
              {g.action && <ControlButtonView b={g.action} run={run} />}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
