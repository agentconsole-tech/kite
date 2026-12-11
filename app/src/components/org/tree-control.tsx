// Pause / resume a task tree from the task panel. Which hold applies and its
// one-click Resume are shown by the composer's stop/pause control
// (composer.tsx); Pause / Cancel tree, Resume and Restore open a preview from Rust (`rust_org_tree_preview`:
// every task in the tree, what's skipped and why, runs that will stop,
// warnings) and act only on Confirm. Statuses never change. SessionReset
// starts a task's next run in a fresh CLI session (runs-adapters/session).

import { useState } from 'react';
import { Ban, Pause, Play, RotateCcw, Undo2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { cancelTree, orgErrorMessage, pauseTree, resetTaskSession, restoreTree, resumeTree, taskHold, treePreview } from '../../lib/org-api';
import type { TaskStatus, TreeMode, TreePreview } from '../../types/org';
import { ago, Button, ErrorNote, TaskStatusPill } from './ui';

const MODE_TEXT: Record<TreeMode, { title: string; effect: string; button: string }> = {
  pause: { title: 'Pause this task tree?', effect: "will stop being picked up. Statuses don't change.", button: 'Pause tree' },
  resume: { title: 'Resume this task tree?', effect: "can be picked up again. Statuses don't change.", button: 'Resume tree' },
  cancel: { title: 'Cancel this task tree?', effect: 'will be cancelled. A snapshot is kept so you can restore them.', button: 'Cancel tree' },
  restore: { title: 'Restore this task tree?', effect: 'will get back the status they had before the cancel.', button: 'Restore tree' },
};

/** The tree controls for one task, refreshed on `org:changed`. */
export function TreeControl({ taskId, status }: { taskId: string; status: TaskStatus }) {
  const hold = useOrgData(() => taskHold(taskId), [taskId]);
  const [preview, setPreview] = useState<TreePreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const open = async (mode: TreeMode) => {
    setError(null);
    try {
      setPreview(await treePreview(taskId, mode));
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const confirm = async () => {
    if (!preview) return;
    setBusy(true);
    setError(null);
    try {
      if (preview.mode === 'pause') await pauseTree(taskId);
      else if (preview.mode === 'resume') await resumeTree(taskId);
      else if (preview.mode === 'cancel') await cancelTree(taskId);
      else await restoreTree(taskId);
      setPreview(null);
      hold.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const h = hold.data;
  const pausedHere = h && h.rootTaskId === taskId;
  return (
    <div className="space-y-2">
      {h ? (
        // The held banner and its one-click Resume are in the composer's stop/pause control; this is the tree-wide preview.
        pausedHere && (
          <Button kind="ghost" title={`Paused ${ago(h.createdAt)}. See every task this releases first`} onClick={() => open('resume')}>
            <Play size={12} /> Resume tree…
          </Button>
        )
      ) : status === 'cancelled' ? (
        <Button kind="ghost" onClick={() => open('restore')}>
          <Undo2 size={12} /> Restore tree
        </Button>
      ) : (
        hold.data === null &&
        status !== 'done' && (
          <span className="inline-flex gap-1">
            <Button kind="ghost" onClick={() => open('pause')}>
              <Pause size={12} /> Pause tree
            </Button>
            <Button kind="ghost" onClick={() => open('cancel')}>
              <Ban size={12} /> Cancel tree
            </Button>
          </span>
        )
      )}
      <ErrorNote message={error} />
      {preview && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={() => !busy && setPreview(null)}>
          <div className="w-full max-w-lg rounded-xl border border-border bg-background p-5 space-y-3" onClick={(e) => e.stopPropagation()}>
            <h3 className="text-[14px] font-semibold text-foreground">{MODE_TEXT[preview.mode].title}</h3>
            <p className="text-[12px] text-muted-foreground">
              {preview.affected} task{preview.affected === 1 ? '' : 's'} {MODE_TEXT[preview.mode].effect}
            </p>
            {preview.warnings.map((w) => (
              <p key={w} className="text-[12px] text-warning">
                {w}
              </p>
            ))}
            <ul className="max-h-64 overflow-y-auto rounded-lg border border-border divide-y divide-border/60 text-[12px]">
              {preview.tasks.map((t) => (
                <li key={t.identifier} className={cn('flex items-center gap-2 px-3 py-1.5', t.skip && 'opacity-50')} style={{ paddingLeft: 12 + t.depth * 16 }}>
                  <span className="font-mono text-muted-foreground">{t.identifier}</span>
                  <span className="flex-1 truncate text-foreground">{t.title}</span>
                  {t.running && !t.skip && <span className="text-[11px] text-warning">running</span>}
                  {t.skip ? <span className="text-[11px] text-muted-foreground">{t.skip}</span> : <TaskStatusPill status={t.status} />}
                </li>
              ))}
            </ul>
            <div className="flex justify-end gap-2">
              <Button kind="ghost" disabled={busy} onClick={() => setPreview(null)}>
                Cancel
              </Button>
              <Button kind="primary" disabled={busy || preview.affected === 0} onClick={confirm}>
                {MODE_TEXT[preview.mode].button}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** "Fresh session": the next run starts a new CLI chat with the full brief instead of resuming. */
export function SessionReset({ taskId }: { taskId: string }) {
  const [state, setState] = useState<'idle' | 'busy' | 'done'>('idle');
  const [error, setError] = useState<string | null>(null);
  const reset = async () => {
    if (!confirm('Start the next run in a fresh session? The agent gets the full task brief again instead of continuing its last chat.')) return;
    setState('busy');
    setError(null);
    try {
      await resetTaskSession(taskId);
      setState('done');
    } catch (e) {
      setError(orgErrorMessage(e));
      setState('idle');
    }
  };
  return (
    <span className="inline-flex flex-col">
      <Button kind="ghost" disabled={state !== 'idle'} onClick={reset}>
        <RotateCcw size={12} /> {state === 'done' ? 'Next run starts fresh' : 'Fresh session'}
      </Button>
      <ErrorNote message={error} />
    </span>
  );
}
