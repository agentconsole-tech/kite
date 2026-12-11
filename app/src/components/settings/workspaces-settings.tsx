// Settings → Workspaces: the local folders Kite makes for task checkouts and
// Map copies, with one button to delete them all so the next run starts fresh.
// Rust does the work (`rust_org_workspaces`, `rust_org_clean_workspaces`); the
// company databases, chats, repositories and branches are untouched.

import { useState } from 'react';
import { AlertTriangle, FolderOpen, Loader2, Trash2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { cleanWorkspaces, orgErrorMessage, orgWorkspaces } from '../../lib/org-api';
import { useToastStore } from '../../stores/toast-store';
import type { WorkspaceClean } from '../../types/org';

async function reveal(path: string) {
  const { revealItemInDir } = await import('@tauri-apps/plugin-opener');
  await revealItemInDir(path);
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export function WorkspacesSettingsSection() {
  const report = useOrgData(() => orgWorkspaces(), []);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<WorkspaceClean | null>(null);
  const showToast = useToastStore((s) => s.show);

  const clean = async () => {
    setBusy(true);
    setError(null);
    try {
      const result = await cleanWorkspaces();
      setDone(result);
      setConfirming(false);
      report.reload();
      showToast({
        kind: 'success',
        title: 'Workspaces cleaned',
        body: `${result.size} freed. ${result.tasks ? `${plural(result.tasks, 'task', 'tasks')} will prepare a fresh worktree.` : 'The next run starts fresh.'}`,
      });
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const data = report.data;
  const existing = data?.folders.filter((f) => f.exists) ?? [];

  return (
    <div>
      <h2 className="text-[15px] font-semibold text-foreground mb-1">Workspaces</h2>
      <p className="text-[12px] text-muted-foreground mb-6 leading-relaxed">
        Task checkouts and Map copies Kite keeps on this Mac, outside your repositories.
        Cleaning deletes them; your code, branches and company data stay.
      </p>

      <div className="space-y-3">
        <div className="rounded-xl border border-border bg-surface/50 divide-y divide-border">
          {data?.folders.map((f) => (
            <div key={f.path} className="flex items-center gap-3 px-4 py-3">
              <div className="flex-1 min-w-0">
                <p className="text-[12px] text-foreground">
                  {f.name}
                  {!f.exists && <span className="text-muted-foreground/60"> · none yet</span>}
                </p>
                <p className="text-[11px] text-muted-foreground font-mono truncate" title={f.path}>
                  {f.path}
                </p>
              </div>
              <span className="text-[11px] text-muted-foreground tabular-nums">{f.size}</span>
              {f.exists && (
                <button
                  onClick={() => reveal(f.path)}
                  className="p-1 rounded hover:bg-surface-hover text-muted-foreground"
                  title="Show in Finder"
                  aria-label={`Show ${f.name} in Finder`}
                >
                  <FolderOpen size={12} />
                </button>
              )}
            </div>
          ))}
          {!data && !report.error && <p className="px-4 py-3 text-[11px] text-muted-foreground">Reading…</p>}
        </div>
        {report.error && <p className="text-[11px] text-error">{report.error}</p>}

        <div className="flex items-center justify-between py-3 px-4 rounded-xl border border-error/20 bg-error/5">
          <div className="min-w-0">
            <p className="text-[12px] text-foreground">Clean workspaces</p>
            <p className="text-[11px] text-muted-foreground/60">
              {data
                ? `${data.size} in ${plural(existing.length, 'folder', 'folders')}${data.tasks ? ` · ${plural(data.tasks, 'task', 'tasks')} remember a worktree` : ''}`
                : 'Task checkouts and Map copies'}
            </p>
          </div>
          {confirming ? (
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                onClick={() => setConfirming(false)}
                disabled={busy}
                className="px-3 py-1.5 rounded-lg border border-border text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover transition-colors disabled:opacity-50"
              >
                Cancel
              </button>
              <button
                onClick={clean}
                disabled={busy}
                className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-error/30 bg-error/10 text-[11px] text-error hover:bg-error/20 transition-colors disabled:opacity-50"
              >
                {busy ? <Loader2 size={11} className="animate-spin" /> : <Trash2 size={11} />}
                Delete
              </button>
            </div>
          ) : (
            <button
              onClick={() => {
                setConfirming(true);
                setDone(null);
                setError(null);
              }}
              disabled={busy || existing.length === 0}
              className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-error/20 text-[11px] text-error hover:bg-error/10 transition-colors disabled:opacity-40 shrink-0"
            >
              <Trash2 size={11} />
              Clean…
            </button>
          )}
        </div>

        {confirming && (
          <p className="flex items-start gap-1.5 text-[11px] text-warning">
            <AlertTriangle size={12} className="mt-0.5 shrink-0" />
            Unmerged agent changes in worktrees will be lost. Stop running agents before cleaning.
          </p>
        )}
        {done && (
          <p className="text-[12px] text-success">
            Freed {done.size} from {plural(done.folders, 'folder', 'folders')}.
            {done.tasks > 0 && ` ${plural(done.tasks, 'task', 'tasks')} will prepare a fresh worktree.`}
          </p>
        )}
        {error && <p className="text-[11px] text-error">{error}</p>}
      </div>
    </div>
  );
}
