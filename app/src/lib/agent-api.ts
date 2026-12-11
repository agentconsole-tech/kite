// IPC wrappers for the agent workspace (Dashboard / Agents / Connectors).
// Every call is a one-line `invoke` into app/src-tauri/src/agent.rs, which
// delegates to the Tauri-free crates in ../agent. Errors arrive as
// user-readable strings from agent-store and are shown as-is.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AgentChat,
  AgentPing,
  AgentProject,
  ChatCounts,
  ChatScope,
  OpenTabs,
  PermissionMode,
  ProviderInfo,
  ProviderStatus,
  SendOutcome,
  Turn,
  AgentSettings,
  UserInput,
  Account,
  AgentRow,
  QuotaSnapshot,
  Resources,
  StatsPeriod,
  UsageStats,
  Recurrence,
  Schedule,
  ScheduleInput,
  ScheduleRun,
  ProviderOptions,
  Skill,
  SkillScope,
  Memory,
} from '../types/agent';

export const agentPing = () => invoke<AgentPing>('rust_agent_ping');

// ─── Projects ────────────────────────────────────────────────────────────────

export const listProjects = () => invoke<AgentProject[]>('rust_agent_list_projects');

/** `name` defaults to the folder's basename (decided in Rust). */
export const addProject = (path: string, name?: string) =>
  invoke<AgentProject>('rust_agent_add_project', { path, name: name ?? null });

export const renameProject = (id: string, name: string) =>
  invoke<AgentProject>('rust_agent_rename_project', { id, name });

/** Forgets the project and its chats; never touches the folder on disk. */
export const removeProject = (id: string) => invoke<void>('rust_agent_remove_project', { id });

// ─── Chats ───────────────────────────────────────────────────────────────────

/** Chats for a sidebar filter, newest activity first. */
export const listChats = (scope: ChatScope) => invoke<AgentChat[]>('rust_agent_list_chats', { scope });

export const chatCounts = () => invoke<ChatCounts>('rust_agent_chat_counts');

/** Open tabs saved last session (stale entries already removed in Rust). */
export const getTabs = () => invoke<OpenTabs>('rust_agent_get_tabs');

export const saveTabs = (chatIds: string[], activeChatId: string | null) =>
  invoke<OpenTabs>('rust_agent_set_tabs', { chatIds, activeChatId });

export const createChat = (projectId: string, provider?: string) =>
  invoke<AgentChat>('rust_agent_create_chat', { projectId, provider: provider ?? null });

export const renameChat = (id: string, title: string) =>
  invoke<AgentChat>('rust_agent_rename_chat', { id, title });

export const archiveChat = (id: string, archived: boolean) =>
  invoke<AgentChat>('rust_agent_archive_chat', { id, archived });

export const deleteChat = (id: string) => invoke<void>('rust_agent_delete_chat', { id });

export const setPermissionMode = (chatId: string, mode: PermissionMode) =>
  invoke<AgentChat>('rust_agent_set_permission_mode', { chatId, mode });

/** null = the CLI's default model. */
export const setModel = (chatId: string, model: string | null) =>
  invoke<AgentChat>('rust_agent_set_model', { chatId, model });

// ─── Turns ───────────────────────────────────────────────────────────────────

/** Every provider Kite has an adapter for (instant; no CLI detection). */
export const listProviders = () => invoke<ProviderInfo[]>('rust_agent_providers');

export const providerStatus = (refresh = false) =>
  invoke<ProviderStatus>('rust_agent_provider_status', { refresh });

export const listTurns = (chatId: string) => invoke<Turn[]>('rust_agent_list_turns', { chatId });

/** Starts a turn, queues it if the chat is busy, or (Send right away) stops the current turn. */
export const sendPrompt = (chatId: string, input: UserInput) =>
  invoke<SendOutcome>('rust_agent_send', { chatId, input });

export const getChat = (chatId: string) => invoke<AgentChat>('rust_agent_get_chat', { chatId });

/** Chats whose title matches (⌘K palette). */
export const searchChats = (query: string, limit = 8) => invoke<AgentChat[]>('rust_agent_search_chats', { query, limit });

export const getAgentSettings = () => invoke<AgentSettings>('rust_agent_get_settings');

export const setAgentSettings = (settings: AgentSettings) =>
  invoke<AgentSettings>('rust_agent_set_settings', { settings });

/** Stops the running turn (whole process tree) and drops the queue. */
export const interruptChat = (chatId: string) => invoke<void>('rust_agent_interrupt', { chatId });

export const queuedCount = (chatId: string) => invoke<number>('rust_agent_queued', { chatId });

// ─── Live updates (emitted by agent.rs's TauriSink) ──────────────────────────

/** Whole turn snapshots, ~30/s while streaming, plus the final state. */
export const onTurn = (cb: (turn: Turn) => void): Promise<UnlistenFn> =>
  listen<Turn>('agent:turn', (e) => cb(e.payload));

/** A chat's status, title or session changed. */
export const onChat = (cb: (chat: AgentChat) => void): Promise<UnlistenFn> =>
  listen<AgentChat>('agent:chat', (e) => cb(e.payload));

export const onQueue = (cb: (chatId: string, queued: number) => void): Promise<UnlistenFn> =>
  listen<{ chatId: string; queued: number }>('agent:queue', (e) => cb(e.payload.chatId, e.payload.queued));

// ─── Terminal pane (one shell per chat; id = chat id) ────────────────────────

export interface OpenedTerminal {
  /** False when reattaching to a shell that was already running. */
  created: boolean;
  /** Recent output to redraw the screen with. */
  scrollback: string;
}

/** Start (or reattach to) the chat's shell in its project folder. */
export const termOpen = (chatId: string, cols: number, rows: number) =>
  invoke<OpenedTerminal>('rust_agent_term_open', { chatId, cols, rows });

export const termWrite = (chatId: string, data: string) => invoke<void>('rust_agent_term_write', { chatId, data });

export const termResize = (chatId: string, cols: number, rows: number) =>
  invoke<void>('rust_agent_term_resize', { chatId, cols, rows });

/** Kill the chat's shell and everything it started (no-op if none). */
export const termClose = (chatId: string) => invoke<void>('rust_agent_term_close', { chatId });

export const onTermOutput = (cb: (id: string, data: string) => void): Promise<UnlistenFn> =>
  listen<{ id: string; data: string }>('agent:term-output', (e) => cb(e.payload.id, e.payload.data));

export const onTermExit = (cb: (id: string, code: number | null) => void): Promise<UnlistenFn> =>
  listen<{ id: string; code: number | null }>('agent:term-exit', (e) => cb(e.payload.id, e.payload.code));

// ─── Accounts (Phase 4.a) ────────────────────────────────────────────────────

export const listAccounts = () => invoke<Account[]>('rust_agent_list_accounts');

export const getAccount = (id: string) => listAccounts().then((all) => all.find((a) => a.id === id) ?? null);

/** New signed-out account; then open its login sheet. */
export const addAccount = (label: string) => invoke<Account>('rust_agent_add_account', { label });

export const renameAccount = (id: string, label: string) => invoke<Account>('rust_agent_rename_account', { id, label });

/** Re-read email / plan / signed-in from `claude auth status`. */
export const refreshAccount = (id: string) => invoke<Account>('rust_agent_refresh_account', { id });

/** Signs the CLI out, deletes the account's folder; its chats move to the default login. */
export const removeAccount = (id: string) => invoke<void>('rust_agent_remove_account', { id });

/** Terminal running `claude auth login` for the account; id `login:<accountId>`. */
export const accountLoginOpen = (accountId: string, cols: number, rows: number) =>
  invoke<OpenedTerminal>('rust_agent_account_login_open', { accountId, cols, rows });

export const setChatAccount = (chatId: string, accountId: string) =>
  invoke<AgentChat>('rust_agent_set_chat_account', { chatId, accountId });

// ─── Dashboard (Phase 4.b–4.f) ───────────────────────────────────────────────

export const markRead = (chatId: string) => invoke<AgentChat>('rust_agent_mark_read', { chatId });

export const usageStats = (period: StatsPeriod, accountId: string | null) =>
  invoke<UsageStats>('rust_agent_usage_stats', { period, accountId });

export const quotas = () => invoke<QuotaSnapshot[]>('rust_agent_quotas');

export const agentRows = (limit = 20) => invoke<AgentRow[]>('rust_agent_agent_rows', { limit });

export const resources = () => invoke<Resources>('rust_agent_resources');

/** Usage or quota numbers changed (turn finished, rate-limit reading). */
export const onUsage = (cb: () => void): Promise<UnlistenFn> => listen('agent:usage', () => cb());

/** A quota window just crossed 80%. */
export const onQuotaAlert = (cb: (q: QuotaSnapshot) => void): Promise<UnlistenFn> =>
  listen<QuotaSnapshot>('agent:quota-alert', (e) => cb(e.payload));

/** Human name for a quota window id. */
export const windowLabel = (w: string) => (w === 'five_hour' ? '5-hour' : w === 'seven_day' ? 'Weekly' : w.replace(/_/g, ' '));

// ─── Scheduler (Phase 5) ─────────────────────────────────────────────────────

export const listSchedules = () => invoke<Schedule[]>('rust_agent_list_schedules');
export const createSchedule = (input: ScheduleInput) => invoke<Schedule>('rust_agent_create_schedule', { input });
export const updateSchedule = (id: string, input: ScheduleInput) => invoke<Schedule>('rust_agent_update_schedule', { id, input });
export const setScheduleEnabled = (id: string, enabled: boolean) =>
  invoke<Schedule>('rust_agent_set_schedule_enabled', { id, enabled });
export const deleteSchedule = (id: string) => invoke<void>('rust_agent_delete_schedule', { id });
/** An extra run now; the schedule's own times don't move. */
export const runScheduleNow = (id: string) => invoke<ScheduleRun>('rust_agent_run_schedule_now', { id });
export const listRuns = (scheduleId: string | null = null, limit = 100) =>
  invoke<ScheduleRun[]>('rust_agent_list_runs', { scheduleId, limit });
/** Next fire times for a recurrence (validated and computed in Rust). */
export const previewSchedule = (recurrence: Recurrence, count = 3) =>
  invoke<string[]>('rust_agent_preview_schedule', { recurrence, count });

export const onSchedules = (cb: () => void): Promise<UnlistenFn> => listen('agent:schedules', () => cb());
export const onScheduleFinished = (cb: (run: ScheduleRun) => void): Promise<UnlistenFn> =>
  listen<ScheduleRun>('agent:schedule-finished', (e) => cb(e.payload));
/** Scheduled runs paused for low battery (payload: percent). */
export const onSchedulerPaused = (cb: (percent: number) => void): Promise<UnlistenFn> =>
  listen<number>('agent:scheduler-paused', (e) => cb(e.payload));

const WEEKDAY_NAMES: Record<string, string> = {
  Mon: 'Monday', Tue: 'Tuesday', Wed: 'Wednesday', Thu: 'Thursday', Fri: 'Friday', Sat: 'Saturday', Sun: 'Sunday',
};

/** "Every weekday at 9:00 AM" — display wording only. */
export function describeRecurrence(r: Recurrence): string {
  const clock = (h: number, m: number) => new Date(2000, 0, 1, h, m).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  switch (r.kind) {
    case 'once':
      return `Once, ${new Date(r.at).toLocaleString([], { weekday: 'short', day: 'numeric', month: 'short', hour: 'numeric', minute: '2-digit' })}`;
    case 'daily':
      return `Every day at ${clock(r.hour, r.minute)}`;
    case 'weekdays':
      return `Every weekday at ${clock(r.hour, r.minute)}`;
    case 'weekly':
      return `Every ${WEEKDAY_NAMES[r.weekday]} at ${clock(r.hour, r.minute)}`;
    case 'everyHours':
      return r.hours === 1 ? 'Every hour' : `Every ${r.hours} hours`;
  }
}

// ─── Model · effort · plan (Phase 6.a) ───────────────────────────────────────

export const providerOptions = (provider = 'claude') => invoke<ProviderOptions>('rust_agent_provider_options', { provider });
export const setEffort = (chatId: string, effort: string | null) => invoke<AgentChat>('rust_agent_set_effort', { chatId, effort });
/** Switch to Accept edits and have the agent carry out its latest plan. */
export const approvePlan = (chatId: string) => invoke<SendOutcome>('rust_agent_approve_plan', { chatId });

// ─── Skills (Phase 6.f) ──────────────────────────────────────────────────────

/** Project + global SKILL.md skills, then CLI built-ins (for the / picker). */
export const listSkills = (projectId: string, accountId: string | null = null) =>
  invoke<Skill[]>('rust_agent_list_skills', { projectId, accountId });
export const saveSkill = (scope: SkillScope, projectId: string, name: string, description: string, body: string, accountId: string | null = null) =>
  invoke<Skill>('rust_agent_save_skill', { scope, projectId, accountId, name, description, body });
export const deleteSkill = (scope: SkillScope, projectId: string, name: string, accountId: string | null = null) =>
  invoke<void>('rust_agent_delete_skill', { scope, projectId, accountId, name });
/** Up to 2 skills whose description matches the draft (suggestion chips). */
export const suggestSkills = (chatId: string, text: string) => invoke<Skill[]>('rust_agent_suggest_skills', { chatId, text });

/** Pre-start the chat's next turn (warm pool); harmless if already warm. */
export const prewarm = (chatId: string) => invoke<boolean>('rust_agent_prewarm', { chatId });

// ─── Memory (Phase 6.e) ──────────────────────────────────────────────────────

export const listMemories = (query: string | null = null) => invoke<Memory[]>('rust_agent_list_memories', { query });
/** projectId null = every project. */
export const addMemory = (projectId: string | null, text: string) => invoke<Memory>('rust_agent_add_memory', { projectId, text });
export const updateMemory = (id: string, text: string, pinned: boolean) => invoke<Memory>('rust_agent_update_memory', { id, text, pinned });
export const deleteMemory = (id: string) => invoke<void>('rust_agent_delete_memory', { id });
