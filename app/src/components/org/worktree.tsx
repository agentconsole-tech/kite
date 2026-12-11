// Task panel "Worktree" card: the task's
// branch and changed files, a folder browser, and a read-only file preview.
// Rust runs git and reads the files, keeping every path inside the worktree;
// this only draws them.

import { useState } from 'react';
import { ChevronLeft, Code2, File, Folder, GitBranch, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { openEditorWindow } from '../../lib/editor-api';
import { orgErrorMessage, worktreeDir, worktreeFile, worktreeStatus } from '../../lib/org-api';
import type { FileStatus, WorktreeFile } from '../../types/org';
import { Button, Card, ErrorNote } from './ui';

const STATUS: Record<FileStatus, { letter: string; cls: string }> = {
  modified: { letter: 'M', cls: 'text-warning' },
  added: { letter: 'A', cls: 'text-success' },
  deleted: { letter: 'D', cls: 'text-error' },
  renamed: { letter: 'R', cls: 'text-info' },
  untracked: { letter: 'U', cls: 'text-success' },
};

function Mark({ status }: { status: FileStatus | null }) {
  if (!status) return null;
  return <span className={cn('font-mono text-[11px] font-bold w-3 shrink-0', STATUS[status].cls)}>{STATUS[status].letter}</span>;
}

/** The Worktree card for one task (shown once the task has a worktree). */
export function WorktreeCard({ taskId }: { taskId: string }) {
  const status = useOrgData(() => worktreeStatus(taskId), [taskId]);
  const [dir, setDir] = useState<string | null>(null);
  const listing = useOrgData(() => (dir === null ? Promise.resolve(null) : worktreeDir(taskId, dir)), [taskId, dir]);
  const [file, setFile] = useState<WorktreeFile | null>(null);
  const [error, setError] = useState<string | null>(null);

  const open = async (path: string) => {
    setError(null);
    try {
      setFile(await worktreeFile(taskId, path));
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const openInEditor = async () => {
    setError(null);
    try {
      await openEditorWindow(taskId);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  if (status.error && !status.data) return null;
  const s = status.data;
  const up = dir ? dir.split('/').slice(0, -1).join('/') : '';

  return (
    <Card title="Worktree">
      <div className="space-y-2 text-[12px]">
        <ErrorNote message={error ?? listing.error} />
        {s && (
          <p className="flex items-center gap-1.5 text-muted-foreground">
            <GitBranch size={12} /> <span className="font-mono text-foreground">{s.branch ?? 'detached'}</span> · {s.changes.length} change{s.changes.length === 1 ? '' : 's'}
            <Button kind="ghost" className="ml-auto" onClick={() => void openInEditor()}>
              <Code2 size={12} /> Open editor
            </Button>
          </p>
        )}
        {dir === null ? (
          <>
            <ul className="space-y-0.5">
              {(s?.changes ?? []).slice(0, 30).map((c) => (
                <li key={c.path}>
                  <button className="flex items-center gap-2 w-full text-left hover:underline disabled:no-underline" disabled={c.status === 'deleted' || c.path.endsWith('/')} onClick={() => open(c.path)}>
                    <Mark status={c.status} />
                    <span className="font-mono truncate text-foreground">{c.path}</span>
                  </button>
                </li>
              ))}
            </ul>
            <Button kind="ghost" onClick={() => setDir('')}>
              <Folder size={12} /> Browse files
            </Button>
          </>
        ) : (
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <button aria-label="Back" className="p-1 rounded hover:bg-surface-hover" onClick={() => setDir(dir === '' ? null : up)}>
                <ChevronLeft size={13} />
              </button>
              <span className="font-mono text-muted-foreground truncate">/{dir}</span>
            </div>
            <ul className="max-h-64 overflow-y-auto rounded-lg border border-border divide-y divide-border/50">
              {(listing.data ?? []).map((e) => (
                <li key={e.path}>
                  <button className="flex items-center gap-2 w-full text-left px-2 py-1 hover:bg-surface-hover" onClick={() => (e.isDir ? setDir(e.path) : open(e.path))}>
                    {e.isDir ? <Folder size={12} className="text-muted-foreground shrink-0" /> : <File size={12} className="text-muted-foreground shrink-0" />}
                    <span className="flex-1 truncate text-foreground">{e.name}</span>
                    <Mark status={e.status} />
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
      {file && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={() => setFile(null)}>
          <div className="w-full max-w-4xl max-h-full flex flex-col rounded-xl border border-border bg-background" onClick={(e) => e.stopPropagation()}>
            <header className="flex items-center gap-2 px-4 py-2.5 border-b border-border">
              <span className="flex-1 font-mono text-[12px] text-foreground truncate">{file.path}</span>
              <span className="text-[11px] text-muted-foreground">{Math.max(1, Math.ceil(file.size / 1024))} KB{file.truncated ? ' · first 256 KB' : ''}</span>
              <button aria-label="Close preview" onClick={() => setFile(null)} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
                <X size={14} />
              </button>
            </header>
            {file.text === null ? (
              <p className="p-6 text-[12px] text-muted-foreground">Binary file; not shown.</p>
            ) : (
              <pre className="flex-1 overflow-auto p-4 text-[12px] font-mono text-foreground whitespace-pre">{file.text}</pre>
            )}
          </div>
        </div>
      )}
    </Card>
  );
}
