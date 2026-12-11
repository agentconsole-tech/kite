// ⌘K: one search box over the company (actions, other companies, search hits)
// and agent chats. Company rows come first on the Company screen, last elsewhere.

import { useState, useEffect, useRef } from 'react';
import { Search, X, ArrowRight, Bot, Briefcase, CalendarRange, Plus, type LucideIcon } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useAppStore } from '../../stores/app-store';
import { searchChats } from '../../lib/agent-api';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import type { AgentChat } from '../../types/agent';
import { listOrgs, searchOrg } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Org, SearchHit } from '../../types/org';

const ORG_KIND_LABEL: Record<SearchHit['kind'], string> = { task: 'Task', comment: 'Comment', document: 'Document', annotation: 'Doc comment', project: 'Project', agent: 'Agent' };

// A Company row: an action, an org to switch to, or a search result.
interface OrgItem {
  key: string;
  icon: LucideIcon;
  label: string;
  hint: string;
  run: () => void;
}

/** The ⌘K palette; renders nothing while closed. */
export function CommandPalette() {
  const { commandPaletteOpen, toggleCommandPalette } = useAppStore();

  const [query, setQuery] = useState('');
  // Agent chats matching the query.
  const [chatResults, setChatResults] = useState<AgentChat[]>([]);
  const openChat = useAgentUiStore((s) => s.openChat);
  const [selectedIndex, setSelectedIndex] = useState(0);
  // Company results and actions; first when on the Company page, last elsewhere.
  const activeMode = useAppStore((s) => s.activeMode);
  const setActiveMode = useAppStore((s) => s.setActiveMode);
  const activeOrgId = useOrgUiStore((s) => s.activeOrgId);
  const [orgHits, setOrgHits] = useState<SearchHit[]>([]);
  const [orgs, setOrgs] = useState<Org[]>([]);
  const inputRef = useRef<HTMLInputElement>(null);

  // Focus input on open
  useEffect(() => {
    if (commandPaletteOpen) {
      setQuery('');
      setChatResults([]);
      setOrgHits([]);
      setSelectedIndex(0);
      listOrgs().then(setOrgs).catch(() => setOrgs([]));
      setTimeout(() => inputRef.current?.focus(), 50);
    }
  }, [commandPaletteOpen]);

  // Search via Rust engine (debounced)
  useEffect(() => {
    if (!query.trim()) {
      setChatResults([]);
      setOrgHits([]);
      setSelectedIndex(0);
      return;
    }

    const timer = setTimeout(async () => {
      setSelectedIndex(0);
      // Agent chats come from agent-store; absent outside the desktop app.
      searchChats(query.trim(), 5).then(setChatResults).catch(() => setChatResults([]));
      if (activeOrgId) searchOrg({ orgId: activeOrgId, text: query.trim(), limit: 6 }).then((r) => setOrgHits(r.hits)).catch(() => setOrgHits([]));
    }, 100);

    return () => clearTimeout(timer);
  }, [query, activeOrgId]);

  const inCompany = (run: () => void) => () => {
    setActiveMode('org');
    run();
    toggleCommandPalette();
  };
  const searchAll = inCompany(() => useOrgUiStore.getState().openSearch(query.trim()));
  const q = query.trim().toLowerCase();
  const ui = useOrgUiStore.getState();
  const orgItems: OrgItem[] = !q
    ? []
    : [
        ...(activeOrgId && 'new task'.includes(q) ? [{ key: 'new-task', icon: Plus, label: 'New task', hint: 'Company', run: inCompany(ui.newTask) }] : []),
        ...(activeOrgId && 'sprints'.includes(q) ? [{ key: 'sprints', icon: CalendarRange, label: 'Sprints', hint: 'Tasks', run: inCompany(() => ui.setSection('sprints')) }] : []),
        ...orgs
          .filter((o) => o.id !== activeOrgId && o.name.toLowerCase().includes(q))
          .map((o) => ({ key: `org:${o.id}`, icon: Briefcase, label: `Switch to ${o.name}`, hint: 'Company', run: inCompany(() => ui.setActiveOrg(o.id)) })),
        ...orgHits.map((h) => ({
          key: `${h.kind}:${h.recordId}`,
          icon: Briefcase,
          label: `${h.identifier ? `${h.identifier} ` : ''}${h.title}`,
          hint: ORG_KIND_LABEL[h.kind],
          run: inCompany(() => (h.chatAgentId ? ui.openChat(h.chatAgentId) : h.kind === 'document' ? ui.openDocument(h.recordId) : h.taskId ? ui.openTask(h.taskId) : h.kind === 'agent' ? ui.openAgent(h.recordId) : ui.setSection('projects'))),
        })),
        ...(activeOrgId ? [{ key: 'search-all', icon: Search, label: `Search all of Company for "${query.trim()}"`, hint: '⌘↵', run: searchAll }] : []),
      ];
  const orgFirst = activeMode === 'org';
  const chatBase = orgFirst ? orgItems.length : 0;
  const orgBase = orgFirst ? 0 : chatResults.length;

  const total = orgItems.length + chatResults.length;
  const openAt = (i: number) => {
    if (i >= orgBase && i < orgBase + orgItems.length) {
      orgItems[i - orgBase].run();
    } else if (i >= chatBase && i < chatBase + chatResults.length) {
      openChat(chatResults[i - chatBase].id);
      toggleCommandPalette();
    }
  };

  const orgRows = orgItems.map((it, j) => {
    const i = orgBase + j;
    return (
      <button
        key={it.key}
        onClick={it.run}
        onMouseEnter={() => setSelectedIndex(i)}
        className={cn('w-full flex items-center gap-3 px-4 py-2.5 text-left transition-colors', selectedIndex === i ? 'bg-accent/10' : 'hover:bg-surface-hover/30')}
      >
        <it.icon size={13} className="w-10 shrink-0 text-muted-foreground" />
        <span className="flex-1 min-w-0 text-[12px] text-foreground truncate">{it.label}</span>
        <span className="text-[10px] text-muted-foreground/40 shrink-0">{it.hint}</span>
        {selectedIndex === i && <ArrowRight size={11} className="text-accent/50 shrink-0" />}
      </button>
    );
  });

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      toggleCommandPalette();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setSelectedIndex((i) => Math.min(i + 1, total - 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setSelectedIndex((i) => Math.max(i - 1, 0));
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && activeOrgId && query.trim()) {
      e.preventDefault();
      searchAll();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      openAt(selectedIndex);
    }
  };

  if (!commandPaletteOpen) return null;

  return (
    <>
      {/* Backdrop */}
      <div className="fixed inset-0 bg-black/50 z-[100]" onClick={toggleCommandPalette} />

      {/* Palette */}
      <div className="fixed top-[15%] left-1/2 -translate-x-1/2 w-[540px] bg-surface border border-border rounded-xl shadow-2xl z-[101] overflow-hidden">
        {/* Search input */}
        <div className="flex items-center gap-3 px-4 py-3 border-b border-border/50">
          <Search size={15} className="text-muted-foreground/40 shrink-0" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={handleKeyDown}
            placeholder="Search tasks, documents, agents, chats..."
            className="flex-1 bg-transparent text-[13px] text-foreground placeholder:text-muted-foreground/30 outline-none"
          />
          {query && (
            <button onClick={() => setQuery('')} className="text-muted-foreground/30 hover:text-muted-foreground">
              <X size={13} />
            </button>
          )}
          <kbd className="px-1.5 py-0.5 rounded bg-muted text-[10px] font-mono text-muted-foreground/40">ESC</kbd>
        </div>

        {/* Results */}
        <div className="max-h-[400px] overflow-y-auto">
          {orgFirst && orgRows}
          {chatResults.map((chat, c) => {
            const i = chatBase + c;
            return (
            <button
              key={chat.id}
              onClick={() => openAt(i)}
              onMouseEnter={() => setSelectedIndex(i)}
              className={cn(
                'w-full flex items-center gap-3 px-4 py-2.5 text-left transition-colors',
                selectedIndex === i ? 'bg-accent/10' : 'hover:bg-surface-hover/30'
              )}
            >
              <Bot size={13} className="w-10 shrink-0 text-muted-foreground" />
              <span className="flex-1 min-w-0 text-[12px] text-foreground truncate">{chat.title}</span>
              <span className="text-[10px] text-muted-foreground/40 shrink-0">Agent chat</span>
              {selectedIndex === i && <ArrowRight size={11} className="text-accent/50 shrink-0" />}
            </button>
            );
          })}
          {total === 0 && query.trim() ? (
            <div className="flex items-center justify-center py-8 text-muted-foreground/30 text-[12px]">
              No results for "{query}"
            </div>
          ) : total === 0 ? (
            <div className="flex items-center justify-center py-8 text-muted-foreground/20 text-[11px]">
              Type to search your company and chats
            </div>
          ) : null}
          {!orgFirst && orgRows}
        </div>
      </div>
    </>
  );
}
