// Agent → Memory: what one agent carries between tasks, and the folder Kite
// keeps it in as Markdown (`<app data>/org/memory/<org>/<agent>/`): repo
// knowledge for a repo agent, running notes for every agent. Rust computes it
// all (`org_engine::agent_memory`, which also takes in edits made to the files
// outside Kite); this file only renders, edits and saves.

import { useState } from 'react';
import { Copy, FileText, FolderOpen } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { agentMemory, orgErrorMessage, saveAgentMemory } from '../../lib/org-api';
import { useToastStore } from '../../stores/toast-store';
import type { AgentMemory, MemoryFile } from '../../types/org';
import { Button, Card, ErrorNote, ago, inputFull } from './ui';

async function reveal(path: string) {
  const { revealItemInDir } = await import('@tauri-apps/plugin-opener');
  await revealItemInDir(path);
}

/** Agent → Memory: the agent's memory folder, then one editable card per memory file. */
export function AgentMemoryPanel({ agentId }: { agentId: string }) {
  const view = useOrgData(() => agentMemory(agentId), [agentId]);
  const v = view.data;
  if (!v) return <ErrorNote message={view.error} />;
  return (
    <div className="space-y-4">
      <MemoryFolder memory={v} />
      {v.files.map((f) => (
        <MemoryFileCard key={f.kind} agentId={agentId} file={f} onSaved={view.reload} />
      ))}
    </div>
  );
}

/** Where this agent's memory lives on disk, with Show in Finder and Copy path. */
function MemoryFolder({ memory }: { memory: AgentMemory }) {
  const show = useToastStore((s) => s.show);
  const folder = memory.folder;
  const copy = async () => {
    if (!folder) return;
    await navigator.clipboard.writeText(folder);
    show({ kind: 'success', title: 'Path copied', body: folder });
  };
  return (
    <Card title="Memory folder">
      <div className="space-y-2 text-[12px]">
        <p className="text-muted-foreground">
          {memory.repoAgent
            ? `${memory.agentName} keeps its repo knowledge and running notes here as Markdown. `
            : `${memory.agentName} keeps its running notes here as Markdown. `}
          Kite rewrites the files whenever the memory changes, and an edit you make to a file is taken in the next time {memory.agentName} reads it.
        </p>
        {folder ? (
          <div className="flex items-center gap-2">
            <code className="flex-1 min-w-0 truncate rounded-md bg-surface px-2 py-1 font-mono text-[11px] text-foreground" title={folder}>
              {folder}
            </code>
            <Button kind="ghost" className="px-2 py-1" onClick={() => reveal(folder)} title="Show in Finder">
              <FolderOpen size={13} />
            </Button>
            <Button kind="ghost" className="px-2 py-1" onClick={copy} title="Copy path">
              <Copy size={13} />
            </Button>
          </div>
        ) : (
          <p className="text-muted-foreground">Memory files are off in this build; memory is kept in Kite's database only.</p>
        )}
      </div>
    </Card>
  );
}

/** One memory file: what it is, who wrote it last, an editor with its count and cap, Save. */
function MemoryFileCard({ agentId, file, onSaved }: { agentId: string; file: MemoryFile; onSaved: () => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const text = draft ?? file.body;
  const count = [...text].length;
  const over = count > file.limit;

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await saveAgentMemory(agentId, file.kind, text);
      setDraft(null);
      onSaved();
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card
      title={
        <span className="inline-flex items-center gap-1.5">
          <FileText size={12} /> {file.label} <span className="normal-case tracking-normal font-mono text-[11px]">· {file.fileName}</span>
        </span>
      }
      action={
        file.path ? (
          <Button kind="ghost" className="px-2 py-1" onClick={() => reveal(file.path!)}>
            Show file
          </Button>
        ) : undefined
      }
    >
      <div className="space-y-2">
        <p className="text-[11px] text-muted-foreground">
          {file.about}{' '}
          {file.updatedAt ? `Written ${ago(file.updatedAt)} by ${file.updatedBy ?? 'the agent'}.` : 'Nothing written yet.'}
        </p>
        {file.problem && <p className="text-[12px] text-warning">{file.problem}</p>}
        <textarea
          className={inputFull + ' min-h-[260px] font-mono text-[12px]'}
          value={text}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={file.kind === 'repoKnowledge' ? '## Purpose\n## Architecture\n## Commands (build, test, run, lint)\n## Conventions\n## Where things live\n## Gotchas' : 'Durable facts worth carrying to the next task…'}
        />
        <div className="flex items-center gap-3">
          <Button kind="primary" disabled={busy || draft === null || over} onClick={save}>
            Save
          </Button>
          {draft !== null && (
            <Button disabled={busy} onClick={() => setDraft(null)}>
              Discard
            </Button>
          )}
          <span className={'text-[11px] ' + (over ? 'text-red-400' : 'text-muted-foreground')}>
            {count.toLocaleString()} / {file.limit.toLocaleString()}
          </span>
        </div>
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}
