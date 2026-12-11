// View state for the Company page only (which org, which section, what's
// selected). Org data itself is never cached here: screens read it from Rust
// through `useOrgData`, which refetches on every `org:changed` event.

import { create } from 'zustand';
import { useAppStore } from './app-store';

/** Sections of the Company sidebar. */
export type OrgSection =
  | 'dashboard'
  | 'inbox'
  | 'map'
  | 'code'
  | 'search'
  | 'tasks'
  | 'task'
  | 'sprints'
  | 'chats'
  | 'goals'
  | 'cases'
  | 'flows'
  | 'projects'
  | 'routines'
  | 'artifacts'
  | 'agents'
  | 'skills'
  | 'connectors'
  | 'channels'
  | 'secrets'
  | 'runtime'
  | 'audit';

/** Agent page sub-sections (grouped Agent · Runtime · Governance · Audit). */
export type AgentTab =
  | 'overview'
  | 'repository'
  | 'memory'
  | 'chat'
  | 'instructions'
  | 'skills'
  | 'runtime'
  | 'secrets'
  | 'tools'
  | 'channels'
  | 'permissions'
  | 'api-keys'
  | 'revisions'
  | 'activity'
  | 'runs'
  | 'costs'
  | 'budgets';

const ACTIVE_KEY = 'kite.org.active';

function readActive(): string | null {
  try {
    return localStorage.getItem(ACTIVE_KEY);
  } catch {
    return null;
  }
}

interface OrgUiState {
  activeOrgId: string | null;
  section: OrgSection;
  selectedAgentId: string | null;
  agentTab: AgentTab;
  setAgentTab: (t: AgentTab) => void;
  /** Assignee the Tasks composer starts with (from an agent's Assign Task). */
  draftAssigneeId: string | null;
  assignTo: (agentId: string | null) => void;
  setActiveOrg: (id: string | null) => void;
  setSection: (s: OrgSection) => void;
  /**
   * Open a task on the full-page Task section, remembering where it was opened
   * from; null closes it and goes back there (or to the empty Task page).
   */
  openTask: (id: string | null) => void;
  /** The task on the full-page Task section; null shows its empty page. */
  pageTaskId: string | null;
  /** The section a task was opened from, where closing it returns. */
  taskReturn: OrgSection | null;
  /** The case open on the Cases page. */
  selectedCaseId: string | null;
  /** Open a case's page, or go back to the list. */
  openCase: (id: string | null) => void;
  /** The sprint open on the Sprints page. */
  selectedSprintId: string | null;
  /** Open a sprint's page, or go back to the list. */
  openSprint: (id: string | null) => void;
  openAgent: (id: string | null) => void;
  /** A document opened over any section (search results, links). */
  openDocumentId: string | null;
  openDocument: (id: string | null) => void;
  /** Agent whose conversation Work → Chats shows. */
  selectedChatAgentId: string | null;
  /** Open the conversation with an agent. */
  openChat: (agentId: string | null) => void;
  /** The Ask bar (⌘L, Brain) is open. */
  askOpen: boolean;
  /** Open or close the Ask bar (⌘L). */
  toggleAsk: () => void;
  /** Open the Ask bar (e.g. from a Brain toast). */
  openAsk: () => void;
  /** Close the Ask bar. */
  closeAsk: () => void;
  /** What the Search page searches for. */
  searchText: string;
  /** Open the Search page on this text (⌘K "Search all"). */
  openSearch: (text: string) => void;
  setSearchText: (text: string) => void;
  /** Bumped to move focus to the Tasks composer (⌘K "New task"). */
  composerFocus: number;
  newTask: () => void;
  /** Audit tab to open on next visit (e.g. 'budgets' from a budget stop); read once by the Audit page. */
  auditTab: string | null;
  openAudit: (tab: string) => void;
  /** Inbox tab to open on next visit (e.g. 'mine' after the first win); read once by the Inbox. */
  inboxTab: string | null;
  /** Show the Board pack (the last morning brief) at the top of the Inbox, until dismissed. */
  inboxBrief: boolean;
  /** Open the Inbox, optionally on one tab and with the Board pack showing. */
  openInbox: (opts?: { tab?: string; brief?: boolean }) => void;
  dismissInboxBrief: () => void;
}

/** Any company navigation brings the main area back to the company. */
const inOrg = () => useAppStore.setState({ activeMode: 'org' });

/** Company page view state: active org, section, selected task and agent. */
export const useOrgUiStore = create<OrgUiState>((set) => ({
  activeOrgId: readActive(),
  section: 'dashboard',
  selectedAgentId: null,
  agentTab: 'overview',
  setAgentTab: (agentTab) => set({ agentTab }),
  draftAssigneeId: null,
  assignTo: (draftAssigneeId) => {
    inOrg();
    set({ draftAssigneeId, section: 'tasks' });
  },
  setActiveOrg: (id) => {
    try {
      if (id) localStorage.setItem(ACTIVE_KEY, id);
      else localStorage.removeItem(ACTIVE_KEY);
    } catch {
      // Remembering the org is a convenience; the page works without it.
    }
    inOrg();
    set({ activeOrgId: id, pageTaskId: null, taskReturn: null, selectedAgentId: null, selectedCaseId: null, selectedSprintId: null, openDocumentId: null });
  },
  // A sidebar section always opens at its top level (Agents → the list).
  setSection: (section) => {
    inOrg();
    // The sidebar's Task row opens the empty page; a task goes there through openTask.
    set({ section, selectedAgentId: null, selectedCaseId: null, selectedSprintId: null, openDocumentId: null, pageTaskId: null, taskReturn: null });
  },
  pageTaskId: null,
  taskReturn: null,
  openTask: (id) => {
    inOrg();
    set((s) =>
      id
        ? { pageTaskId: id, section: 'task', taskReturn: s.section === 'task' ? s.taskReturn : s.section }
        : { pageTaskId: null, section: s.taskReturn ?? 'task', taskReturn: null },
    );
  },
  selectedCaseId: null,
  openCase: (selectedCaseId) => {
    inOrg();
    set({ selectedCaseId, section: 'cases' });
  },
  selectedSprintId: null,
  openSprint: (selectedSprintId) => {
    inOrg();
    set({ selectedSprintId, section: 'sprints' });
  },
  openAgent: (selectedAgentId) => {
    inOrg();
    set({ selectedAgentId, section: 'agents', agentTab: 'overview' });
  },
  openDocumentId: null,
  openDocument: (openDocumentId) => set({ openDocumentId }),
  selectedChatAgentId: null,
  openChat: (selectedChatAgentId) => {
    inOrg();
    set({ selectedChatAgentId, section: 'chats', selectedAgentId: null });
  },
  askOpen: false,
  toggleAsk: () => set((s) => ({ askOpen: !s.askOpen })),
  openAsk: () => set({ askOpen: true }),
  closeAsk: () => set({ askOpen: false }),
  searchText: '',
  openSearch: (searchText) => {
    inOrg();
    set({ searchText, section: 'search', selectedAgentId: null });
  },
  setSearchText: (searchText) => set({ searchText }),
  composerFocus: 0,
  newTask: () => {
    inOrg();
    set((s) => ({ section: 'tasks', composerFocus: s.composerFocus + 1 }));
  },
  auditTab: null,
  openAudit: (auditTab) => {
    inOrg();
    set({ auditTab, section: 'audit', selectedAgentId: null });
  },
  inboxTab: null,
  inboxBrief: false,
  openInbox: (opts) => {
    inOrg();
    set({ inboxTab: opts?.tab ?? null, inboxBrief: opts?.brief ?? false, section: 'inbox', selectedAgentId: null });
  },
  dismissInboxBrief: () => set({ inboxBrief: false }),
}));
