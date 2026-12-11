// Read-only viewer for one agent chat, opened from a
// Dashboard recent run, ⌘K or an "Agent finished" toast. It replaced the
// Agents page (removed 2026-11-06; company agents are driven from Company):
// it shows the transcript, follows a live turn, and has no composer.

import { useEffect, useState } from 'react';
import { Bot, X } from 'lucide-react';
import { getChat, listTurns, onTurn } from '../../lib/agent-api';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import type { AgentChat, Turn } from '../../types/agent';
import { Transcript } from './transcript';

/** Mounted once in App; shows the chat `useAgentUiStore.viewChatId` names. */
export function ChatViewer() {
  const chatId = useAgentUiStore((s) => s.viewChatId);
  const close = useAgentUiStore((s) => s.closeChat);
  const [chat, setChat] = useState<AgentChat | null>(null);
  const [turns, setTurns] = useState<Turn[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!chatId) return;
    let cancelled = false;
    setChat(null);
    setTurns([]);
    setError(null);
    const load = () =>
      Promise.all([getChat(chatId), listTurns(chatId)])
        .then(([c, t]) => {
          if (!cancelled) {
            setChat(c);
            setTurns(t);
          }
        })
        .catch((e) => !cancelled && setError(String(e)));
    void load();
    const sub = onTurn((turn) => turn.chatId === chatId && void load());
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && close();
    window.addEventListener('keydown', onKey);
    return () => {
      cancelled = true;
      window.removeEventListener('keydown', onKey);
      void sub.then((off) => off());
    };
  }, [chatId, close]);

  if (!chatId) return null;
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm" onClick={close}>
      <div
        onClick={(e) => e.stopPropagation()}
        className="w-[900px] max-w-[92vw] h-[680px] max-h-[88vh] bg-background border border-border rounded-xl shadow-2xl flex flex-col overflow-hidden"
      >
        <header className="flex items-center gap-2.5 px-4 py-3 border-b border-border shrink-0">
          <Bot size={15} className="text-muted-foreground" />
          <p className="flex-1 min-w-0 text-[13px] font-semibold text-foreground truncate">{chat?.title ?? 'Agent chat'}</p>
          <button onClick={close} title="Close" aria-label="Close chat" className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
            <X size={15} />
          </button>
        </header>
        {error && <p className="px-4 py-2 text-[12px] text-error">{error}</p>}
        <div className="flex-1 min-h-0 flex flex-col">
          {chat && turns.length > 0 ? (
            <Transcript turns={turns} projectId={chat.projectId} />
          ) : (
            chat && <p className="m-auto text-[12px] text-muted-foreground">Nothing in this chat yet.</p>
          )}
        </div>
      </div>
    </div>
  );
}
