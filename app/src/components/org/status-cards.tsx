// Dashboard → Status cards: saved questions an agent answers. Rust decides when a card
// may refresh and keeps the old summary through a failure; this page must never make
// that older text look current, so a failed card says so above it.

import { useState } from 'react';
import { Archive, History, Pencil, Plus, RefreshCw, RotateCcw, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { archiveStatusCard, cancelCardRefresh, createStatusCard, listAgents, listStatusCards, orgErrorMessage, refreshStatusCard, statusCardUpdates, updateStatusCard } from '../../lib/org-api';
import type { CardRefresh, StatusCard } from '../../types/org';
import { ago, Button, Card, Empty, ErrorNote, inputFull } from './ui';

function CardForm({ orgId, card, onDone }: { orgId: string; card: StatusCard | null; onDone: () => void }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [title, setTitle] = useState(card?.title ?? '');
  const [prompt, setPrompt] = useState(card?.prompt ?? '');
  const [query, setQuery] = useState(card?.query ?? '');
  const [agentId, setAgentId] = useState(card?.agentId ?? '');
  const [refresh, setRefresh] = useState<CardRefresh>(card?.refresh ?? 'manual');
  const [error, setError] = useState<string | null>(null);
  const usable = (agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval');
  const chosen = agentId || usable[0]?.id || '';
  const save = () => {
    const input = { title, prompt, query: query.trim() || null, agentId: chosen, refresh };
    (card ? updateStatusCard(card.id, input) : createStatusCard(orgId, input)).then(onDone).catch((e) => setError(orgErrorMessage(e)));
  };
  return (
    <div className="space-y-2 border border-border rounded-md p-3 text-[12px]">
      <input className={inputFull} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Title, like Launch" aria-label="Card title" />
      <textarea className={inputFull} rows={2} value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder="What do you want to know? Like: is the launch on track, and what's in the way?" aria-label="Question" />
      <input className={inputFull} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Work to watch, as a search. Like: launch is:open (optional)" aria-label="Work to watch" />
      <div className="flex items-center gap-2">
        <select className={inputFull} value={chosen} onChange={(e) => setAgentId(e.target.value)} aria-label="Agent">
          {usable.map((a) => (
            <option key={a.id} value={a.id}>{a.name}</option>
          ))}
        </select>
        <select className={inputFull} value={refresh} onChange={(e) => setRefresh(e.target.value as CardRefresh)} aria-label="Refresh">
          <option value="manual">Refresh when I ask</option>
          <option value="daily">Refresh every morning (one run a day)</option>
        </select>
        <Button kind="primary" onClick={save} disabled={!title.trim() || !prompt.trim() || !chosen}>Save</Button>
        <Button kind="ghost" onClick={onDone}>Cancel</Button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

function CardHistory({ id }: { id: string }) {
  const ups = useOrgData(() => statusCardUpdates(id), [id]);
  if (ups.data && ups.data.length === 0) return <p className="text-[11px] text-muted-foreground">No refreshes yet.</p>;
  return (
    <ul className="space-y-2 border-t border-border/60 pt-2">
      {(ups.data ?? []).map((u) => (
        <li key={u.id} className="text-[11px]">
          <p className="text-muted-foreground">{ago(u.createdAt)} · {u.succeeded ? 'Refreshed' : 'Failed'}</p>
          <p className="text-foreground whitespace-pre-wrap">{u.text}</p>
          {u.watched.length > 0 && (
            <details className="text-muted-foreground">
              <summary className="cursor-pointer">Looked at {u.watched.length} task{u.watched.length === 1 ? '' : 's'}</summary>
              <pre className="whitespace-pre-wrap">{u.watched.join('\n')}</pre>
            </details>
          )}
        </li>
      ))}
    </ul>
  );
}

function OneCard({ card, onEdit, onError }: { card: StatusCard; onEdit: () => void; onError: (m: string | null) => void }) {
  const [history, setHistory] = useState(false);
  const act = (p: Promise<unknown>) => p.then(() => onError(null)).catch((e) => onError(orgErrorMessage(e)));
  return (
    <div className="border border-border rounded-md p-3 space-y-2">
      <div className="flex items-center gap-1">
        <p className="text-[13px] font-medium text-foreground truncate flex-1" title={card.prompt}>{card.title}</p>
        {card.state === 'refreshing' ? (
          <Button kind="ghost" className="px-2 py-1" title="Give up if it hasn't started" onClick={() => act(cancelCardRefresh(card.id))}><X size={12} /></Button>
        ) : !card.archivedAt && (
          <Button kind="ghost" className="px-2 py-1" title="Refresh now: one paid run" onClick={() => act(refreshStatusCard(card.id))}><RefreshCw size={12} /></Button>
        )}
        <Button kind="ghost" className="px-2 py-1" title="History" onClick={() => setHistory(!history)}><History size={12} /></Button>
        {!card.archivedAt && <Button kind="ghost" className="px-2 py-1" title="Edit" onClick={onEdit}><Pencil size={12} /></Button>}
        <Button kind="ghost" className="px-2 py-1" title={card.archivedAt ? 'Restore' : 'Archive'} onClick={() => act(archiveStatusCard(card.id, !card.archivedAt))}>
          {card.archivedAt ? <RotateCcw size={12} /> : <Archive size={12} />}
        </Button>
      </div>
      {card.state === 'failed' && (
        <p className="text-[11px] text-red-500">
          The last refresh failed: {card.lastError}. {card.summary ? 'What follows is older.' : ''}
        </p>
      )}
      {card.state === 'refreshing' && <p className="text-[11px] text-muted-foreground">{card.agentName} is refreshing this.</p>}
      {card.summary ? (
        <p className={`text-[12px] whitespace-pre-wrap ${card.state === 'failed' ? 'text-muted-foreground' : 'text-foreground'}`}>{card.summary}</p>
      ) : (
        card.state === 'idle' && <p className="text-[12px] text-muted-foreground">Not refreshed yet.</p>
      )}
      <p className="text-[11px] text-muted-foreground">
        {card.agentName} · {card.summaryAt ? `summary from ${ago(card.summaryAt)}` : 'no summary yet'} · {card.refresh === 'daily' ? 'every morning' : 'when you ask'}
        {card.query ? ` · watching "${card.query}"` : ''}
      </p>
      {history && <CardHistory id={card.id} />}
    </div>
  );
}

/** The org's status cards, for the dashboard: add, refresh, inspect, archive. */
export function StatusCards({ orgId }: { orgId: string }) {
  const [archived, setArchived] = useState(false);
  const cards = useOrgData(() => listStatusCards(orgId, archived), [orgId, archived]);
  const [editing, setEditing] = useState<StatusCard | 'new' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const list = cards.data ?? [];
  const done = () => {
    setEditing(null);
    cards.reload();
  };
  return (
    <Card
      title="Status cards"
      action={
        <div className="flex items-center gap-1">
          <Button kind="ghost" className="px-2 py-1" onClick={() => setArchived(!archived)}>{archived ? 'Live' : 'Archived'}</Button>
          {!archived && <Button kind="ghost" className="px-2 py-1" onClick={() => setEditing('new')}><Plus size={12} /> Add</Button>}
        </div>
      }
    >
      <div className="space-y-3">
        <ErrorNote message={error ?? cards.error} />
        {editing && <CardForm orgId={orgId} card={editing === 'new' ? null : editing} onDone={done} />}
        {cards.data && list.length === 0 && !editing && (
          <Empty>{archived ? 'Nothing archived.' : 'Save a question, like "Is the launch on track?". An agent answers it when you press refresh. Each refresh is one paid run.'}</Empty>
        )}
        <div className="grid grid-cols-2 gap-3">
          {list.map((c) => (
            <OneCard key={c.id} card={c} onEdit={() => setEditing(c)} onError={setError} />
          ))}
        </div>
      </div>
    </Card>
  );
}
