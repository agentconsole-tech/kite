// Org → Channels (chat channels): connect a Slack channel, Gmail
// search, Telegram chat, GitHub issue, Discord or Teams channel (through
// Composio) or an iMessage conversation (on this Mac) to an agent. Rust
// polls, holds messages from senders the Board hasn't allowed, delivers the
// rest into one conversation per thread, and sends the agent's replies back.
// This page sets channels up, lists senders to allow or block, and shows
// each message's delivery state and each file's (transferred, failed or not
// supported, with why).

import { useState } from 'react';
import { Check, Paperclip, Plus, RefreshCw, RotateCcw, Trash2, X } from 'lucide-react';
import type { ChannelFile } from '../../types/org';

/** A file's state in words. */
const FILE_STATE: Record<ChannelFile['state'], string> = { waiting: 'waits for the sender to be allowed', pending: 'transferring', transferred: 'transferred', failed: 'failed', unsupported: 'not supported here' };
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  channelActivity,
  channelProviders,
  channelSenders,
  createChannel,
  deleteChannel,
  listAgents,
  listChannels,
  orgErrorMessage,
  pollChannel,
  retryChannelReply,
  setChannelSender,
  updateChannel,
} from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Channel, ChannelProvider } from '../../types/org';
import { ago, Button, Card, Empty, ErrorNote, inputFull } from './ui';

const STATE_CLS: Record<string, string> = {
  delivered: 'text-success',
  sent: 'text-success',
  held: 'text-warning',
  pending: 'text-info',
  failed: 'text-error',
  dropped: 'text-muted-foreground',
};

function useAct() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, act };
}

function NewChannelForm({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const providers = useOrgData(() => channelProviders(), []);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [provider, setProvider] = useState<ChannelProvider>('slack');
  const [name, setName] = useState('');
  const [target, setTarget] = useState('');
  const [agentId, setAgentId] = useState('');
  const { busy, error, act } = useAct();
  const info = providers.data?.find((p) => p.id === provider);
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated');
  return (
    <Card title="New channel">
      <div className="space-y-2 text-[12px]">
        <div className="flex gap-2">
          {(providers.data ?? []).map((p) => (
            <button key={p.id} onClick={() => setProvider(p.id)} className={cn('px-3 py-1 rounded-md border', provider === p.id ? 'border-accent text-accent' : 'border-border text-muted-foreground')}>
              {p.label}
            </button>
          ))}
        </div>
        <input className={inputFull} placeholder="Name, e.g. support" value={name} onChange={(e) => setName(e.target.value)} />
        <input className={inputFull} placeholder={info?.targetHint ?? ''} value={target} onChange={(e) => setTarget(e.target.value)} />
        <select className={inputFull} value={agentId} onChange={(e) => setAgentId(e.target.value)} aria-label="Agent">
          <option value="">Which agent answers?</option>
          {live.map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
            </option>
          ))}
        </select>
        {info && (
          <p className="text-[11px] text-muted-foreground">
            {info.setup} Old messages aren't replayed; only what arrives after setup.
          </p>
        )}
        <ErrorNote message={error} />
        <div className="flex gap-2">
          <Button kind="primary" disabled={busy || !name.trim() || !agentId} onClick={async () => (await act(() => createChannel({ orgId, provider, name, target, agentId }))) && onDone()}>
            <Plus size={12} /> Add channel
          </Button>
          <Button kind="ghost" onClick={onDone}>
            Cancel
          </Button>
        </div>
      </div>
    </Card>
  );
}

function ChannelDetail({ ch, onChange }: { ch: Channel; onChange: () => void }) {
  const senders = useOrgData(() => channelSenders(ch.id), [ch.id]);
  const activity = useOrgData(() => channelActivity(ch.id), [ch.id]);
  const openTask = useOrgUiStore((s) => s.openTask);
  const { busy, error, act } = useAct();
  const reload = () => {
    senders.reload();
    activity.reload();
    onChange();
  };
  const run = async (fn: () => Promise<unknown>) => (await act(fn)) && reload();
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <Button kind="secondary" disabled={busy} onClick={() => run(() => pollChannel(ch.id))}>
          <RefreshCw size={12} /> Check now
        </Button>
        <Button kind="ghost" disabled={busy} onClick={() => run(() => updateChannel(ch.id, { enabled: !ch.enabled }))}>
          {ch.enabled ? 'Turn off' : 'Turn on'}
        </Button>
        <Button kind="ghost" disabled={busy} onClick={() => confirm(`Remove ${ch.name}? Its conversations stay.`) && run(() => deleteChannel(ch.id))}>
          <Trash2 size={12} /> Remove
        </Button>
        <span className="text-[11px] text-muted-foreground">{ch.lastPolledAt ? `checked ${ago(ch.lastPolledAt)}` : 'not checked yet'}</span>
      </div>
      {ch.lastError && <p className="text-[12px] text-error">{ch.lastError}</p>}
      <ErrorNote message={error} />
      <Card title="Who can talk to the agent">
        {(senders.data ?? []).length === 0 ? (
          <p className="text-[12px] text-muted-foreground">Nobody yet. The first message from someone waits here until you allow them.</p>
        ) : (
          <ul className="space-y-1 text-[12px]">
            {senders.data!.map((p) => (
              <li key={p.externalId} className="flex items-center gap-2">
                <span className="flex-1 text-foreground truncate">
                  {p.displayName} <span className="font-mono text-muted-foreground">{p.externalId}</span>
                </span>
                <span className={cn('text-[11px]', p.status === 'pending' ? 'text-warning' : p.status === 'allowed' ? 'text-success' : 'text-muted-foreground')}>
                  {p.status === 'pending' ? 'waiting for you' : p.status}
                </span>
                {p.status !== 'allowed' && (
                  <button className="p-1 rounded hover:bg-surface-hover text-success" title="Allow" aria-label={`Allow ${p.displayName}`} disabled={busy} onClick={() => run(() => setChannelSender(ch.id, p.externalId, 'allowed'))}>
                    <Check size={13} />
                  </button>
                )}
                {p.status !== 'blocked' && (
                  <button className="p-1 rounded hover:bg-surface-hover text-error" title="Block" aria-label={`Block ${p.displayName}`} disabled={busy} onClick={() => run(() => setChannelSender(ch.id, p.externalId, 'blocked'))}>
                    <X size={13} />
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
      </Card>
      <Card title="Activity">
        {(activity.data ?? []).length === 0 ? (
          <p className="text-[12px] text-muted-foreground">No messages yet.</p>
        ) : (
          <ul className="space-y-1.5 text-[12px]">
            {activity.data!.map((m) => (
              <li key={m.id} className="flex items-start gap-2">
                <span className="w-8 shrink-0 text-muted-foreground">{m.direction === 'in' ? 'in' : 'out'}</span>
                <button className="flex-1 min-w-0 text-left" disabled={!m.taskId} onClick={() => m.taskId && openTask(m.taskId)}>
                  <span className="text-foreground">{m.senderName ? `${m.senderName}: ` : ''}</span>
                  <span className="text-muted-foreground line-clamp-2">{m.body}</span>
                  {m.error && <span className="block text-error">{m.error}</span>}
                  {m.files.map((f) => (
                    <span key={f.id} className="mt-0.5 flex items-center gap-1 text-[11px]" title={f.error ?? undefined}>
                      <Paperclip size={10} className="text-muted-foreground" />
                      <span className="text-foreground">{f.name}</span>
                      <span className={f.state === 'transferred' ? 'text-success' : f.state === 'failed' ? 'text-error' : 'text-muted-foreground'}>
                        {FILE_STATE[f.state]}
                      </span>
                      {f.error && f.state !== 'transferred' && <span className="text-muted-foreground truncate">· {f.error}</span>}
                    </span>
                  ))}
                </button>
                <span className={cn('text-[11px] shrink-0', STATE_CLS[m.state])}>{m.state}</span>
                {m.state === 'failed' && (
                  <button className="p-1 rounded hover:bg-surface-hover" title="Retry" aria-label="Retry reply" disabled={busy} onClick={() => run(() => retryChannelReply(ch.id, m.id))}>
                    <RotateCcw size={12} />
                  </button>
                )}
                <span className="text-[11px] text-muted-foreground shrink-0">{ago(m.createdAt)}</span>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}

/** Org → Channels page. */
export function ChannelsSection({ orgId }: { orgId: string }) {
  const channels = useOrgData(() => listChannels(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [adding, setAdding] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const list = channels.data ?? [];
  const current = list.find((c) => c.id === selected) ?? list[0] ?? null;
  return (
    <div className="flex h-full min-h-0">
      <aside className="w-72 shrink-0 border-r border-border p-4 space-y-2 overflow-y-auto">
        <Button kind="secondary" onClick={() => setAdding(true)}>
          <Plus size={12} /> New channel
        </Button>
        <ErrorNote message={channels.error} />
        {list.map((c) => (
          <button key={c.id} onClick={() => { setSelected(c.id); setAdding(false); }} className={cn('w-full text-left rounded-lg px-3 py-2 text-[12px]', current?.id === c.id && !adding ? 'bg-surface-active' : 'hover:bg-surface-hover')}>
            <p className="text-foreground">
              {c.name} <span className="text-muted-foreground">· {c.provider}</span>
            </p>
            <p className={cn('text-[11px]', c.lastError ? 'text-error' : 'text-muted-foreground')}>
              {c.lastError ? 'needs attention' : c.enabled ? `→ ${agents.data?.find((a) => a.id === c.agentId)?.name ?? 'agent'}` : 'off'}
            </p>
          </button>
        ))}
      </aside>
      <div className="flex-1 min-w-0 overflow-y-auto p-6">
        {adding || list.length === 0 ? (
          adding ? (
            <NewChannelForm orgId={orgId} onDone={() => { setAdding(false); channels.reload(); }} />
          ) : (
            <Empty>Connect Slack, Gmail, Telegram, a GitHub issue, Discord, Teams or an iMessage conversation so people can message an agent from there.</Empty>
          )
        ) : (
          current && <ChannelDetail ch={current} onChange={channels.reload} />
        )}
      </div>
    </div>
  );
}
