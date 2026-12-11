// Work → Chats and Agent → Chat: a standing conversation with an agent (and,
// with its experimental flag on, the Conference room at the top). Rust
// decides what's due, why a reply waits and what `/new` does; this draws messages
// and collects input, typed or spoken (Talk, talk.tsx). Drafts stay per device, like the task composer's.

import { useEffect, useRef, useState } from 'react';
import { ArrowUpRight, Loader2, Send, Square, Users } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { useDraft } from '../../lib/drafts';
import { chatHandOff, chatSend, chatView, interruptTask, listAgents, listChats, listFlags, listProjects, orgErrorMessage } from '../../lib/org-api';
import { ConferenceRoom } from './conference';
import { TalkControl } from './talk';
import { Markdown } from '../agents/markdown';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Comment } from '../../types/org';
import { AgentAvatar, ago, Avatar, Button, Empty, ErrorNote, inputCls, inputFull, TaskStatusPill } from './ui';

function HandOff({ agentId, orgId, plan, onClose }: { agentId: string; orgId: string; plan: string; onClose: () => void }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const [title, setTitle] = useState('');
  const [description, setDescription] = useState(plan);
  const [assignee, setAssignee] = useState(agentId);
  const [project, setProject] = useState('');
  const [error, setError] = useState<string | null>(null);
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    chatHandOff(agentId, { title, description, assigneeAgentId: assignee, projectId: project || null })
      .then(onClose)
      .catch((err) => setError(orgErrorMessage(err)));
  };
  return (
    <form onSubmit={submit} className="rounded-lg border border-border bg-surface p-3 space-y-2">
      <p className="text-[12px] text-foreground font-medium">Hand off as a task</p>
      <ErrorNote message={error} />
      <input autoFocus className={inputFull} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Task title" aria-label="Task title" />
      <textarea className={cn(inputFull, 'min-h-[96px] resize-y')} value={description} onChange={(e) => setDescription(e.target.value)} aria-label="Task request" />
      <div className="flex items-center gap-2">
        <select className={cn(inputCls, 'w-40')} value={assignee} onChange={(e) => setAssignee(e.target.value)} aria-label="Assignee">
          {(agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval').map((a) => (
            <option key={a.id} value={a.id}>{a.name}</option>
          ))}
        </select>
        <select className={cn(inputCls, 'w-40')} value={project} onChange={(e) => setProject(e.target.value)} aria-label="Project">
          <option value="">No project</option>
          {(projects.data ?? []).map((p) => (
            <option key={p.id} value={p.id}>{p.name}</option>
          ))}
        </select>
        <span className="flex-1" />
        <Button kind="ghost" onClick={onClose}>Cancel</Button>
        <Button kind="primary" type="submit" disabled={!title.trim()}>Create task</Button>
      </div>
    </form>
  );
}

/** One conversation: messages, composer, `/new`, Stop and Hand off. */
export function ChatPane({ agentId, orgId }: { agentId: string; orgId: string }) {
  const view = useOrgData(() => chatView(agentId), [agentId]);
  const { openTask } = useOrgUiStore();
  const [text, setText, clearText] = useDraft<string>(`chat:${agentId}`, '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [handOff, setHandOff] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);
  const v = view.data;
  const count = v?.messages.length ?? 0;
  useEffect(() => {
    end.current?.scrollIntoView({ block: 'end' });
  }, [count, v?.queued.length]);

  const send = async () => {
    const body = text.trim();
    if (!body) return;
    setBusy(true);
    try {
      await chatSend(agentId, body);
      // Cleared only once Rust has it, so a failed send keeps what was typed.
      clearText();
      setError(null);
      view.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const nameOf = (c: Comment) => (c.author.type === 'board' ? 'You' : c.author.type === 'system' ? 'Kite' : v?.agent.name ?? 'Agent');

  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="flex-1 overflow-y-auto px-6 py-4 space-y-3">
        <ErrorNote message={view.error} />
        {v && v.messages.length === 0 && <Empty>Ask {v.agent.name} anything. Type /new at any time to start a fresh session.</Empty>}
        {v?.messages.map((c) => {
          const who = nameOf(c);
          if (c.author.type === 'system') return <p key={c.id} className="text-center text-[11px] text-muted-foreground">{c.body}</p>;
          return (
            <div key={c.id} className="group flex gap-2.5 max-w-3xl">
              {c.author.type === 'agent' ? <AgentAvatar seed={agentId} size={22} /> : <Avatar name={who} />}
              <div className="min-w-0 flex-1">
                <p className="text-[11px] text-muted-foreground">
                  <span className="text-foreground font-medium">{who}</span> · {ago(c.createdAt)}
                  {c.author.type === 'agent' && (
                    <button onClick={() => setHandOff(c.body)} className="ml-2 opacity-0 group-hover:opacity-100 focus:opacity-100 text-accent hover:underline">
                      Hand off
                    </button>
                  )}
                </p>
                {c.author.type === 'agent' ? (
                  <Markdown text={c.body} className="text-[13px] [&>*:first-child]:mt-0 [&>*:last-child]:mb-0" />
                ) : (
                  <p className="text-[13px] text-foreground whitespace-pre-wrap break-words">{c.body}</p>
                )}
              </div>
            </div>
          );
        })}
        {v?.queued.map((q, i) => (
          <p key={i} className="max-w-3xl pl-8 text-[12px] text-muted-foreground whitespace-pre-wrap">
            <span className="text-[11px] uppercase tracking-wider">Queued</span> {q}
          </p>
        ))}
        {v?.replying && (
          <p className="flex items-center gap-2 pl-8 text-[12px] text-muted-foreground">
            <Loader2 size={12} className="animate-spin" /> {v.waiting ?? `${v.agent.name} is replying…`}
          </p>
        )}
        {v && v.handoffs.length > 0 && (
          <div className="max-w-3xl pl-8 space-y-1">
            <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">From this conversation</p>
            {v.handoffs.map((t) => (
              <button key={t.id} onClick={() => openTask(t.id)} className="flex items-center gap-2 text-[12px] text-foreground hover:underline">
                <ArrowUpRight size={12} /> <span className="font-mono text-[11px]">{t.identifier}</span> {t.title} <TaskStatusPill status={t.status} />
              </button>
            ))}
          </div>
        )}
        <div ref={end} />
      </div>
      <div className="p-4 border-t border-border space-y-2">
        <ErrorNote message={error} />
        {handOff !== null && <HandOff agentId={agentId} orgId={orgId} plan={handOff} onClose={() => { setHandOff(null); view.reload(); }} />}
        {v?.closed ? (
          <p className="text-[12px] text-muted-foreground">{v.closed}</p>
        ) : (
          <div className="flex gap-2 items-end">
            <textarea
              className={cn(inputFull, 'min-h-[38px] max-h-40 resize-y')}
              rows={1}
              value={text}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  void send();
                }
              }}
              placeholder={`Message ${v?.agent.name ?? 'the agent'}. Enter to send, /new for a fresh session`}
              aria-label="Message"
            />
            <TalkControl
              lastReply={[...(v?.messages ?? [])].reverse().find((c) => c.author.type === 'agent') ?? null}
              onSend={async (said) => {
                await chatSend(agentId, said);
                view.reload();
              }}
              onError={setError}
            />
            {v?.live && v.taskId && (
              <Button onClick={() => interruptTask(v.taskId!).catch((e) => setError(orgErrorMessage(e)))}>
                <Square size={12} /> Stop
              </Button>
            )}
            <Button kind="primary" disabled={busy || !text.trim()} onClick={() => void send()} aria-label="Send">
              <Send size={13} />
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}

/** Work → Chats: every agent you can talk to, most recent conversation first. */
export function ChatsSection({ orgId }: { orgId: string }) {
  const chats = useOrgData(() => listChats(orgId), [orgId]);
  const { selectedChatAgentId, openChat } = useOrgUiStore();
  const flags = useOrgData(() => listFlags(), []);
  const roomOn = flags.data?.some((f) => f.id === 'experimental.conference-room' && f.enabled) ?? false;
  const [inRoom, setInRoom] = useState(false);
  const list = chats.data ?? [];
  const known = list.some((c) => c.agentId === selectedChatAgentId);
  // A remembered agent from another company isn't shown as if it were this one's.
  const selected = known ? selectedChatAgentId : list[0]?.agentId ?? null;
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Chats</h1>
      </header>
      <div className="flex flex-1 min-h-0">
        <div className="w-72 shrink-0 border-r border-border overflow-y-auto">
          <ErrorNote message={chats.error} />
          {roomOn && (
            <button onClick={() => setInRoom(true)} className={cn('w-full flex items-center gap-2.5 px-4 py-3 text-left border-b border-border/40 hover:bg-surface-hover text-[13px] text-foreground', inRoom && 'bg-accent-subtle')}>
              <Users size={16} className="text-muted-foreground" /> Conference room
            </button>
          )}
          {chats.data && list.length === 0 && <Empty>Hire an agent to start talking.</Empty>}
          {list.map((c) => (
            <button
              key={c.agentId}
              onClick={() => {
                setInRoom(false);
                openChat(c.agentId);
              }}
              className={cn('w-full flex items-start gap-2.5 px-4 py-3 text-left border-b border-border/40 hover:bg-surface-hover', !inRoom && c.agentId === selected && 'bg-accent-subtle')}
            >
              <AgentAvatar seed={c.agentId} size={24} />
              <span className="flex-1 min-w-0">
                <span className="flex items-center gap-2 text-[13px] text-foreground">
                  <span className="truncate">{c.agentName}</span>
                  {c.replying && <Loader2 size={11} className="animate-spin text-muted-foreground" aria-label="Replying" />}
                  {c.lastAt && <span className="ml-auto text-[11px] text-muted-foreground whitespace-nowrap">{ago(c.lastAt)}</span>}
                </span>
                <span className="block text-[11px] text-muted-foreground truncate">{c.lastMessage ?? 'No messages yet'}</span>
              </span>
            </button>
          ))}
        </div>
        <div className="flex-1 min-w-0">{inRoom && roomOn ? <ConferenceRoom orgId={orgId} /> : selected && <ChatPane key={selected} agentId={selected} orgId={orgId} />}</div>
      </div>
    </div>
  );
}
