// Work → Chats → Conference room (shared agent space,
// experimental): one thread where the Board talks to several agents. Rust
// routes each message to the @mentioned agents (or the lead) through their
// own conversations and posts their replies here (`rust_org_room`,
// `rust_org_room_send`); this shows the thread and who is still answering.

import { useEffect, useRef, useState } from 'react';
import { Loader2, Send } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { conferenceRoom, orgErrorMessage, roomSend } from '../../lib/org-api';
import { Markdown } from '../agents/markdown';
import { AgentAvatar, ago, Avatar, Button, Empty, ErrorNote, inputFull } from './ui';

/** The conference room thread and composer. */
export function ConferenceRoom({ orgId }: { orgId: string }) {
  const room = useOrgData(() => conferenceRoom(orgId), [orgId]);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => end.current?.scrollIntoView({ block: 'end' }), [room.data?.messages.length]);
  const send = async () => {
    setBusy(true);
    setError(null);
    try {
      await roomSend(orgId, text);
      setText('');
      room.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const v = room.data;
  return (
    <div className="flex flex-col h-full min-h-0">
      <div className="px-6 py-3 border-b border-border">
        <p className="text-[13px] font-medium text-foreground">Conference room</p>
        <p className="text-[11px] text-muted-foreground">Write to several agents at once: @Name each one who should answer (nobody named = your primary agent, or the lead). Each answers here from its own conversation.</p>
      </div>
      <div className="flex-1 overflow-y-auto px-6 py-4 space-y-3">
        <ErrorNote message={room.error} />
        {v && v.messages.length === 0 && <Empty>No messages yet.</Empty>}
        {v?.messages.map((m) => (
          <div key={m.id} className="flex gap-2.5">
            {m.author.type === 'agent' ? <AgentAvatar seed={m.author.id} size={24} /> : <Avatar name="You" size={24} />}
            <div className="min-w-0 flex-1">
              <p className="text-[11px] text-muted-foreground">
                <span className="text-foreground">{m.authorName}</span> · {ago(m.createdAt)}
              </p>
              {m.author.type === 'agent' ? (
                <Markdown text={m.body} className="text-[13px] [&>*:first-child]:mt-0 [&>*:last-child]:mb-0" />
              ) : (
                <p className="text-[13px] text-foreground whitespace-pre-wrap break-words">{m.body}</p>
              )}
            </div>
          </div>
        ))}
        {v && v.waitingOn.length > 0 && (
          <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
            <Loader2 size={11} className="animate-spin" /> {v.waitingOn.join(', ')} {v.waitingOn.length === 1 ? 'is' : 'are'} answering…
          </p>
        )}
        <div ref={end} />
      </div>
      <div className="border-t border-border p-3 space-y-2">
        <ErrorNote message={error} />
        <div className="flex gap-2">
          <textarea
            className={cn(inputFull, 'flex-1')}
            rows={2}
            placeholder="@Ada @Bo can we ship Friday?"
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && text.trim()) send();
            }}
          />
          <Button kind="primary" disabled={busy || !text.trim()} onClick={send} aria-label="Send to the room">
            <Send size={13} />
          </Button>
        </div>
      </div>
    </div>
  );
}
