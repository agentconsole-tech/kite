// Search page (⌘K → "Search all"): text plus operators over tasks, comments,
// documents, projects and agents. Rust parses, ranks and writes the snippets;
// this page sends the query and draws what comes back.

import { useEffect, useRef, useState } from 'react';
import { Search as SearchIcon } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { searchOrg } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { SearchHit, SearchKind } from '../../types/org';
import { ago, Empty, ErrorNote, inputFull, TaskStatusPill } from './ui';

const KINDS: { kind: SearchKind; label: string }[] = [
  { kind: 'task', label: 'Tasks' },
  { kind: 'comment', label: 'Comments' },
  { kind: 'document', label: 'Documents' },
  { kind: 'annotation', label: 'Doc comments' },
  { kind: 'project', label: 'Projects' },
  { kind: 'agent', label: 'Agents' },
];

const KIND_LABEL: Record<SearchKind, string> = { task: 'Task', comment: 'Comment', document: 'Document', annotation: 'Doc comment', project: 'Project', agent: 'Agent' };

const OPERATORS = ['assignee:me', 'is:open', 'updated:>7d', 'status:blocked', 'priority:high', 'project:"Name"'];

function Hit({ hit }: { hit: SearchHit }) {
  const { openTask, openAgent, openChat, openDocument, setSection } = useOrgUiStore();
  const open = () => {
    if (hit.chatAgentId) openChat(hit.chatAgentId);
    else if (hit.kind === 'document') openDocument(hit.recordId);
    else if (hit.taskId) openTask(hit.taskId);
    else if (hit.kind === 'agent') openAgent(hit.recordId);
    else setSection('projects');
  };
  return (
    <button onClick={open} className="w-full text-left px-6 py-3 border-b border-border/40 hover:bg-surface-hover space-y-1">
      <p className="flex items-center gap-2 text-[12px]">
        {hit.identifier && <span className="font-mono text-[11px] text-muted-foreground">{hit.identifier}</span>}
        <span className="text-foreground truncate flex-1">{hit.title}</span>
        {hit.taskStatus && <TaskStatusPill status={hit.taskStatus} />}
        <span className="text-[11px] text-muted-foreground whitespace-nowrap">
          {KIND_LABEL[hit.kind]} · {ago(hit.updatedAt)}
        </span>
      </p>
      {hit.snippet.length > 0 && (
        <p className="text-[12px] text-muted-foreground truncate">
          {hit.snippet.map((p, i) => (p.hit ? <mark key={i} className="bg-accent-subtle text-foreground rounded-sm">{p.text}</mark> : <span key={i}>{p.text}</span>))}
        </p>
      )}
    </button>
  );
}

/** The Search page for one org; its text lives in the UI store so ⌘K can hand a query over. */
export function SearchSection({ orgId }: { orgId: string }) {
  const { searchText, setSearchText } = useOrgUiStore();
  const [debounced, setDebounced] = useState(searchText);
  const [kinds, setKinds] = useState<SearchKind[]>([]);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  useEffect(() => {
    const t = setTimeout(() => setDebounced(searchText), 120);
    return () => clearTimeout(t);
  }, [searchText]);
  const results = useOrgData(() => searchOrg({ orgId, text: debounced, kinds, limit: 100 }), [orgId, debounced, kinds.join()]);
  const hits = results.data?.hits ?? [];
  const toggle = (k: SearchKind) => setKinds((v) => (v.includes(k) ? v.filter((x) => x !== k) : [...v, k]));

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="p-4 border-b border-border space-y-2">
        <div className="relative">
          <SearchIcon size={14} className="absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
          <input data-page-search ref={input} className={cn(inputFull, 'pl-8')} value={searchText} onChange={(e) => setSearchText(e.target.value)} placeholder="Search tasks, comments, documents, projects, agents…" aria-label="Search" />
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {KINDS.map(({ kind, label }) => (
            <button key={kind} aria-pressed={kinds.includes(kind)} onClick={() => toggle(kind)} className={cn('px-2 py-0.5 rounded-md text-[11px] border border-border', kinds.includes(kind) ? 'bg-accent-subtle text-accent' : 'text-muted-foreground hover:bg-surface-hover')}>
              {label}
            </button>
          ))}
          {results.data?.pills.map((p) => (
            <span key={`${p.key}:${p.value}`} className="px-2 py-0.5 rounded-md text-[11px] font-mono bg-surface-active text-foreground">
              {p.key}:{p.value}
            </span>
          ))}
        </div>
      </div>
      <ErrorNote message={results.error} />
      <div className="flex-1 overflow-auto">
        {!searchText.trim() ? (
          <Empty>
            Search everything in this company. Narrow with{' '}
            {OPERATORS.map((o) => (
              <button key={o} onClick={() => setSearchText(`${o} `)} className="mx-0.5 px-1.5 py-0.5 rounded bg-surface-active font-mono text-[11px] text-foreground hover:bg-surface-hover">
                {o}
              </button>
            ))}
          </Empty>
        ) : hits.length === 0 && results.data ? (
          <Empty>{results.data.note ?? `Nothing matches "${searchText.trim()}".`}</Empty>
        ) : (
          hits.map((h) => <Hit key={`${h.kind}:${h.recordId}`} hit={h} />)
        )}
      </div>
    </div>
  );
}
