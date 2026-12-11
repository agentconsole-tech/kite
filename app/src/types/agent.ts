// Mirrors agent/core/src/lib.rs field-for-field (serialized camelCase).
// Rust owns these shapes — change them there first, then here.

export interface AgentProject {
  id: string;
  name: string;
  /** Absolute folder; null only for the Default project. */
  path: string | null;
  isDefault: boolean;
  createdAt: string;
  updatedAt: string;
}

export type AgentChatStatus = 'idle' | 'running' | 'waiting' | 'error';

/** What the agent may do without asking (Claude Code --permission-mode). */
export type PermissionMode = 'default' | 'acceptEdits' | 'plan';

export interface AgentChat {
  id: string;
  projectId: string;
  title: string;
  provider: string;
  sessionId: string | null;
  status: AgentChatStatus;
  archived: boolean;
  permissionMode: PermissionMode;
  /** CLI model alias/id; null = CLI default. */
  model: string | null;
  /** Reasoning effort (low…max); null = CLI default. */
  effort: string | null;
  /** Login the chat runs as; fixed once the chat has a session. */
  accountId: string;
  /** The latest answer finished while the chat wasn't open. */
  unread: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Sidebar filter (AG-3). Archived chats are never listed. */
export type ChatScope = { kind: 'project'; projectId: string } | { kind: 'active' } | { kind: 'all' };

export interface ChatCounts {
  total: number;
  running: number;
  waiting: number;
  errored: number;
  unread: number;
  projects: number;
}

/** Open tabs as cleaned up by agent-store (no deleted/archived chats). */
export interface OpenTabs {
  chats: AgentChat[];
  activeChatId: string | null;
}

export type TurnStatus = 'running' | 'done' | 'interrupted' | 'error';

export interface Usage {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
}

/** One piece of an answer. Render-ready: labels/paths are computed in Rust. */
export type Block =
  | { kind: 'text'; text: string }
  | { kind: 'thinking'; estTokens: number }
  | {
      kind: 'tool';
      id: string;
      name: string;
      summary: string;
      detail: string | null;
      output: string | null;
      isError: boolean;
      done: boolean;
    };

export interface Turn {
  id: string;
  chatId: string;
  seq: number;
  prompt: string;
  accountId: string | null;
  /** Absolute paths attached to the prompt. */
  attachments: string[];
  status: TurnStatus;
  blocks: Block[];
  model: string | null;
  usage: Usage | null;
  contextWindow: number | null;
  costUsd: number | null;
  durationMs: number | null;
  deniedTools: string[];
  error: string | null;
  /** A plan proposed in plan mode, awaiting approval. */
  plan: PlanProposal | null;
  /** Memories given to the agent with this prompt, and why. */
  recalled: RecalledMemory[];
  startedAt: string;
  endedAt: string | null;
}

export interface PlanProposal {
  path: string;
  markdown: string;
}

export interface ModelOption {
  id: string;
  label: string;
  note: string | null;
}

/** What the composer's Model · Effort pickers offer (from Rust). */
export interface ProviderOptions {
  provider: string;
  models: ModelOption[];
  efforts: string[];
}

export interface ProviderStatus {
  id: string;
  installed: boolean;
  path: string | null;
  version: string | null;
  hint: string | null;
}

/** One provider Kite has an adapter for (no detection run). */
export interface ProviderInfo {
  id: string;
  name: string;
  verified: boolean;
}

/** What the composer sends: text plus attached files (absolute paths). */
export interface UserInput {
  text: string;
  attachments: string[];
}

export type SendOutcome =
  | { kind: 'started' }
  | { kind: 'queued'; position: number }
  /** "Send right away": the running turn is stopping; this runs next. */
  | { kind: 'stoppedCurrent' };

/** Settings → Agents (stored in agent-store; defaults decided in Rust). */
export interface AgentSettings {
  sendRightAway: boolean;
  copyOnSelect: boolean;
  /** Hold off idle sleep while agents work (on by default). */
  keepAwake: boolean;
  /** System notifications when Kite isn't focused (off by default). */
  notifications: boolean;
  /** Pre-start the next turn's process for faster replies (on by default). */
  warmStart: boolean;
}

/** rust_agent_ping — agent workspace health (store + supervisor). */
export interface AgentPing {
  schemaVersion: number;
  dbPath: string;
  liveChildren: number;
  orphansCleaned: number;
}

// ─── Phase 4: accounts, usage, quota ─────────────────────────────────────────

export const DEFAULT_ACCOUNT_ID = 'claude-default';

/** A provider login. Identity fields come only from `claude auth status`. */
export interface Account {
  id: string;
  provider: string;
  label: string;
  /** null = the user's own default Claude Code login. */
  configDir: string | null;
  isDefault: boolean;
  loggedIn: boolean;
  email: string | null;
  plan: string | null;
  checkedAt: string | null;
  createdAt: string;
}

/** Latest quota reading for an account window ("five_hour" | "seven_day"). */
export interface QuotaSnapshot {
  accountId: string;
  window: string;
  /** 0–1 */
  utilization: number;
  /** Unix seconds. */
  resetsAt: number;
  observedAt: string;
}

export type StatsPeriod = 'week' | 'month' | 'all';

export interface DayPoint {
  day: string;
  tokens: number;
  turns: number;
}

export interface Share {
  name: string;
  tokens: number;
  turns: number;
}

export interface UsageStats {
  tokensIn: number;
  tokensOut: number;
  turns: number;
  chats: number;
  projects: number;
  costUsd: number;
  daily: DayPoint[];
  /** Turns per local hour, 0–23. */
  hourly: number[];
  peakHour: number | null;
  byModel: Share[];
  byProject: Share[];
  turnLength: Share[];
  avgTurnMs: number | null;
}

export interface AgentRow {
  chat: AgentChat;
  projectName: string;
  lastTurnAt: string | null;
  model: string | null;
  /** 0–1 share of the context window the last turn used. */
  contextUsed: number | null;
}

export interface ChildInfo {
  id: number;
  pid: number;
  label: string;
  startedAt: number;
}

export interface Resources {
  usage: { appMb: number; agentsMb: number; agentProcesses: number };
  tasks: ChildInfo[];
}

// ─── Phase 5: scheduler ──────────────────────────────────────────────────────

export type Weekday = 'Mon' | 'Tue' | 'Wed' | 'Thu' | 'Fri' | 'Sat' | 'Sun';

/** Calendar kinds are local wall-clock times; Rust computes the next runs. */
export type Recurrence =
  | { kind: 'once'; at: string }
  | { kind: 'daily'; hour: number; minute: number }
  | { kind: 'weekdays'; hour: number; minute: number }
  | { kind: 'weekly'; weekday: Weekday; hour: number; minute: number }
  | { kind: 'everyHours'; hours: number };

export interface ScheduleInput {
  title: string;
  prompt: string;
  projectId: string;
  accountId: string;
  model: string | null;
  permissionMode: PermissionMode;
  recurrence: Recurrence;
}

export interface Schedule extends ScheduleInput {
  id: string;
  enabled: boolean;
  /** null once a one-time schedule has run. */
  nextRunAt: string | null;
  lastRunAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export type RunStatus = 'running' | 'done' | 'failed' | 'skipped';

export interface ScheduleRun {
  id: string;
  scheduleId: string;
  scheduleTitle: string;
  /** The chat the run created; open it to read the answer. */
  chatId: string | null;
  status: RunStatus;
  scheduledFor: string;
  startedAt: string;
  finishedAt: string | null;
  note: string | null;
  /** "Run now" rather than the schedule's own time. */
  manual: boolean;
}

// ─── Skills (Phase 6.f) — native Claude Code SKILL.md files ─────────────────

export type SkillScope = 'global' | 'project' | 'builtin';

export interface Skill {
  name: string;
  description: string | null;
  scope: SkillScope;
  /** SKILL.md path; null for CLI built-ins. */
  path: string | null;
  body: string;
}

// ─── Memory (Phase 6.e) ──────────────────────────────────────────────────────

export interface Memory {
  id: string;
  /** null = every project. */
  projectId: string | null;
  text: string;
  pinned: boolean;
  useCount: number;
  lastUsedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RecalledMemory {
  id: string;
  text: string;
  /** "Pinned" or "Matched “word”, …" */
  reason: string;
}
