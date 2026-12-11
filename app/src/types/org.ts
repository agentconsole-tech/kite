// Mirror of org-core / org-store / org-engine payloads (serde camelCase).
// Shapes only: every value is computed in Rust and rendered as received.

import type { Recurrence } from './agent';
/** Record ids: UUID text. */
export type Id = string;
/** Integer micro-dollars (1 USD = 1_000_000). Format with `formatMoney`. */
export type Money = number;

/** Agent status machine (org-core agent_rules): `terminated` is final. */
export type AgentStatus = 'pending_approval' | 'idle' | 'running' | 'paused' | 'error' | 'terminated';
/** What an agent is hired as. */
export type AgentRole = 'ceo' | 'cto' | 'cmo' | 'cfo' | 'security' | 'engineer' | 'designer' | 'pm' | 'qa' | 'devops' | 'researcher' | 'general';
/** Task status machine (org-core task_rules): `done` and `cancelled` are final. */
export type TaskStatus = 'backlog' | 'todo' | 'in_progress' | 'in_review' | 'blocked' | 'done' | 'cancelled';
/** Task priority, most urgent first. */
export type TaskPriority = 'critical' | 'high' | 'medium' | 'low';
/** Who may sign off a task in review. */
export type ReviewPolicy = 'anyone' | 'not_creator' | 'human_only';
/** Where a goal sits: company, team, agent or task. */
export type GoalLevel = 'company' | 'team' | 'agent' | 'task';
/** A goal's progress. */
export type GoalStatus = 'planned' | 'active' | 'achieved' | 'cancelled';
/** A project's progress. */
export type ProjectStatus = 'backlog' | 'planned' | 'in_progress' | 'completed' | 'cancelled';
/** What a formal Board approval is for. */
export type ApprovalType = 'hire_agent' | 'approve_ceo_strategy' | 'budget_override_required' | 'request_board_approval' | 'plan' | 'tool_call';
/** Approval status machine (org-core approval_rules). */
export type ApprovalStatus = 'pending' | 'revision_requested' | 'approved' | 'rejected' | 'cancelled';
/** One agent turn's status. */
export type RunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled' | 'timed_out';
/** What a budget limits. */
export type BudgetScope = 'org' | 'project' | 'agent';

/** Who did something. Every Ledger entry carries one (`actor_type` + `actor_id`: `user | agent | system`). */
export type Actor = { type: 'board'; id: Id } | { type: 'agent'; id: Id } | { type: 'system' };

/** A company: its own agents, tasks, budget and task prefix. */
export interface Org {
  id: Id;
  name: string;
  description: string | null;
  taskPrefix: string;
  taskCounter: number;
  repoPath: string | null;
  requireBoardApprovalForNewAgents: boolean;
  pausedAt: string | null;
  archivedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** An AI employee: role, reporting line, CLI and model, instructions, autonomy and status. */
export interface Agent {
  id: Id;
  orgId: Id;
  name: string;
  role: AgentRole;
  title: string | null;
  icon: string | null;
  status: AgentStatus;
  reportsTo: Id | null;
  capabilities: string | null;
  provider: string;
  accountId: Id | null;
  model: string | null;
  effort: string | null;
  instructions: string;
  autonomy: number;
  builtIn: boolean;
  pauseReason: string | null;
  pausedAt: string | null;
  errorReason: string | null;
  lastRunAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A goal in the org's hierarchy; tasks and projects link to it for "why". */
export interface Goal {
  id: Id;
  orgId: Id;
  title: string;
  description: string | null;
  level: GoalLevel;
  status: GoalStatus;
  parentId: Id | null;
  ownerAgentId: Id | null;
  dueDate: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A group of tasks with shared instructions and, optionally, its own repository. */
export interface Project {
  id: Id;
  orgId: Id;
  goalId: Id | null;
  name: string;
  description: string | null;
  status: ProjectStatus;
  leadAgentId: Id | null;
  repoPath: string | null;
  instructions: string | null;
  targetDate: string | null;
  pausedAt: string | null;
  archivedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A sprint's life. Only one sprint per company may be `active`. */
export type SprintStatus = 'planned' | 'active' | 'completed' | 'cancelled';

/** A time-boxed commitment: a set of tasks, a goal and an optional spend cap. */
export interface Sprint {
  id: Id;
  orgId: Id;
  name: string;
  goal: string | null;
  goalId: Id | null;
  status: SprintStatus;
  /** First day, inclusive (`YYYY-MM-DD`). */
  startsOn: string;
  /** Last day, inclusive (`YYYY-MM-DD`). */
  endsOn: string;
  /** What the Board expects to spend, in micro-dollars. */
  spendCap: number | null;
  startedAt: string | null;
  completedAt: string | null;
  cancelledAt: string | null;
  /** Frozen when the Board closed the sprint; `null` until then. */
  resultTotal: number | null;
  resultDone: number | null;
  resultCancelled: number | null;
  resultCarried: number | null;
  resultSpend: number | null;
  createdBy: Actor;
  createdAt: string;
  updatedAt: string;
}

/** A sprint's tasks by status. */
export interface SprintCounts {
  total: number;
  backlog: number;
  todo: number;
  inProgress: number;
  inReview: number;
  blocked: number;
  done: number;
  cancelled: number;
}

/** One end-of-day point on a sprint's burndown. */
export interface BurndownPoint {
  date: string;
  remaining: number;
  ideal: number;
}

/** Everything Work → Sprints draws for one sprint. */
export interface SprintProgress {
  sprint: Sprint;
  counts: SprintCounts;
  /** Spend on its tasks inside the sprint's window, in micro-dollars. */
  spend: number;
  /** Days until the last day; negative once it is past. */
  daysLeft: number;
  /** Active and past its last day: the Board still has to close it. */
  ended: boolean;
  /** Done as a share of the work that still counts. */
  percentDone: number;
  burndown: BurndownPoint[];
}

/** What creating a sprint takes. A blank name becomes "Sprint N". */
export interface NewSprint {
  orgId: Id;
  name?: string;
  goal?: string | null;
  goalId?: Id | null;
  startsOn: string;
  endsOn: string;
  spendCap?: number | null;
}

/** Sprint fields to change; `null` clears a field. */
export interface SprintPatch {
  name?: string;
  goal?: string | null;
  goalId?: Id | null;
  startsOn?: string;
  endsOn?: string;
  spendCap?: number | null;
}

/** One repository inside a project's coverage row. */
export interface RepoIntel {
  label: string;
  root: string;
  language: string | null;
  filesSeen: number;
  filesParsed: number;
  filesSkipped: number;
  errors: number;
  nodes: number;
  edges: number;
  embedded: number;
  embeddable: number;
  truncated: boolean;
  scannedAt: string | null;
  mapNodes: number;
  mapEdges: number;
  mapRoutes: number;
}

/** How far a project's code intelligence has got: mapped, parsed, embedded. */
export interface ProjectIntel {
  projectId: Id;
  name: string;
  repoPath: string | null;
  enabled: boolean;
  reposTotal: number;
  reposIndexed: number;
  reposMapped: number;
  filesSeen: number;
  filesParsed: number;
  filesSkipped: number;
  errors: number;
  nodes: number;
  edges: number;
  embedded: number;
  embeddable: number;
  mappedPct: number;
  parsedPct: number;
  semanticPct: number;
  overallPct: number;
  truncated: boolean;
  scannedAt: string | null;
  repos: RepoIntel[];
}

/** A symbol hit from the Code page's semantic search. */
export interface CodegraphHit {
  id: string;
  name: string;
  kind: string;
  repo: string;
  path: string;
  line: number;
  signature: string | null;
  language: string | null;
}

/** One node in the Code page's codebase graph. */
export interface CodeGraphNode {
  id: string;
  label: string;
  kind: string;
  path: string;
  line: number;
  x: number;
  y: number;
  focus: boolean;
}

/** One edge in the Code page's codebase graph. */
export interface CodeGraphEdge {
  from: string;
  to: string;
  kind: string;
}

/** A bounded codebase graph laid out by Rust. */
export interface CodeGraphView {
  repo: string;
  mode: 'files' | 'symbols';
  nodes: CodeGraphNode[];
  edges: CodeGraphEdge[];
  width: number;
  height: number;
  truncated: boolean;
}

/** Live scan progress for the Code page loader. */
export interface CodegraphProgress {
  active: boolean;
  phase: 'indexing' | 'semantic' | 'mapping' | 'done' | string;
  percent: number;
  detail: string;
}

/** First-launch ONNX runtime/model download progress. */
export interface DownloadProgress {
  active: boolean;
  phase: 'runtime' | 'model' | 'ready' | 'fallback' | string;
  percent: number;
  detail: string;
}

/** CPU/memory use of Kite's local runtime. */
export interface RuntimeUsage {  cpuPercent: number;
  cpuCores: number;
  memoryMb: number;
  virtualMemoryMb: number;
  systemTotalMb: number;
  systemAvailableMb: number;
  embedder: string;
  embedderDim: number;
  onnxCompiled: boolean;
  onnxActive: boolean;
}

/** A unit of work (the `issues` shape), with its status machine, assignee and execution lock. */export interface Task {
  id: Id;
  orgId: Id;
  identifier: string;
  number: number;
  projectId: Id | null;
  goalId: Id | null;
  /** The sprint this task is committed to, if any (planning only). */
  sprintId: Id | null;
  parentId: Id | null;
  title: string;
  description: string | null;
  status: TaskStatus;
  statusVersion: number;
  priority: TaskPriority;
  reviewPolicy: ReviewPolicy | null;
  assigneeAgentId: Id | null;
  assigneeUserId: Id | null;
  createdBy: Actor;
  origin: string;
  requestDepth: number;
  billingCode: string | null;
  checkoutRunId: Id | null;
  executionRunId: Id | null;
  executionLockedAt: string | null;
  worktreePath: string | null;
  startedAt: string | null;
  completedAt: string | null;
  cancelledAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A message on a task thread, by the Board, an agent or Kite. */
export interface Comment {
  id: Id;
  orgId: Id;
  taskId: Id;
  author: Actor;
  body: string;
  runId: Id | null;
  createdAt: string;
}

/** A formal request for a Board decision (hire, tool call, budget override…). */
/** A comment on an approval's discussion. */
export interface ApprovalComment {
  id: Id;
  approvalId: Id;
  author: Actor;
  body: string;
  createdAt: string;
}

/** A Board approval request: what it asks, who asked, and the decision. */
export interface Approval {
  id: Id;
  orgId: Id;
  type: ApprovalType;
  status: ApprovalStatus;
  requestedBy: Actor;
  taskId: Id | null;
  payload: Record<string, unknown>;
  decisionNote: string | null;
  decidedBy: Id | null;
  decidedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One agent turn on a task (the `heartbeat_runs` shape), with its chat and cost. */
export interface Run {
  id: Id;
  orgId: Id;
  agentId: Id;
  taskId: Id | null;
  source: string;
  status: RunStatus;
  chatId: Id | null;
  error: string | null;
  cost: Money;
  inputTokens: number;
  outputTokens: number;
  startedAt: string | null;
  finishedAt: string | null;
  createdAt: string;
}

/** A monthly limit on an org, agent or project. */
export interface BudgetPolicy {
  id: Id;
  orgId: Id;
  scope: BudgetScope;
  scopeId: Id;
  amount: Money;
  warnPercent: number;
  hardStop: boolean;
  active: boolean;
  createdAt: string;
  updatedAt: string;
}

/** A budget threshold being crossed (warn or hard stop) and how it was resolved. */
export interface BudgetIncident {
  id: Id;
  orgId: Id;
  policyId: Id;
  scope: BudgetScope;
  scopeId: Id;
  threshold: 'warn' | 'hard_stop';
  windowStart: string;
  windowEnd: string;
  amountLimit: Money;
  amountObserved: Money;
  status: 'open' | 'resolved';
  approvalId: Id | null;
  resolvedAt: string | null;
  createdAt: string;
}

/** Where spend stands against a limit, with the percentage used. */
export type BudgetState = { state: 'unlimited' } | { state: 'ok' | 'warn' | 'exceeded'; percent: number };

/** A budget policy with this month's spend and reservations. */
export interface BudgetLine {
  policy: BudgetPolicy;
  spent: Money;
  reserved: Money;
  state: BudgetState;
}

/** Spend grouped by one dimension, for Ledger → Spend. */
export interface SpendRow {
  key: string | null;
  cost: Money;
  inputTokens: number;
  outputTokens: number;
  events: number;
}

/** What a Managed Agent setup/probe sends. */
export interface ManagedAgentSetup {
  orgId: Id;
  profileKey: string;
  displayName: string;
  apiKeySecret: string;
  model: string;
  maxSessionCost: Money;
  agentId?: string | null;
  agentVersion?: string | null;
  environmentId?: string | null;
  probe?: boolean;
  acknowledgeRetention?: boolean;
}

/** A pinned Anthropic Managed Agents profile. */
export interface ManagedAgentProfile {
  id: Id;
  orgId: Id;
  profileKey: string;
  displayName: string;
  anthropicAgentId: string;
  agentVersion: string;
  environmentId: string;
  model: string;
  maxSessionCost: Money;
  apiKeySecret: string;
  enabled: boolean;
  retentionAcknowledged: boolean;
  qualification: Record<string, unknown>;
  qualifiedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One setting a plugin declares. */
export interface PluginSetting {
  key: string;
  label: string;
  kind: 'string' | 'number' | 'boolean' | 'secret';
  required: boolean;
  help: string | null;
}

/** A tool a plugin declares (listed, not executed by this host). */
export interface PluginTool {
  name: string;
  description: string;
}

/** A page a plugin contributes. */
export interface PluginPage {
  key: string;
  title: string;
  file: string;
}

/** What a plugin contributes: settings fields, tools and pages. */
export interface PluginContributions {
  settings: PluginSetting[];
  tools: PluginTool[];
  pages: PluginPage[];
}

/** A local plugin's manifest: name, version and contributions. */
export interface PluginManifest {
  name: string;
  version: string;
  description: string | null;
  contributions: PluginContributions;
}

/** An installed local plugin. */
export interface Plugin {
  id: Id;
  name: string;
  version: string;
  description: string | null;
  path: string;
  enabled: boolean;
  manifest: PluginManifest;
  installedAt: string;
  updatedAt: string;
}

/** A contributed page's text. */
export interface PluginPageView {
  title: string;
  text: string;
}

/** Whether a subscription's fee counts in the monthly total. */
export type SubscriptionStatus = 'active' | 'ended' | 'excluded';
/** How a subscription is billed. */
export type SubscriptionInterval = 'monthly' | 'annual';

/** A paid account or seat, separate from per-token API spend. */
export interface Subscription {
  id: Id;
  orgId: Id;
  label: string;
  provider: string;
  plan: string | null;
  price: Money;
  currency: string;
  interval: SubscriptionInterval;
  status: SubscriptionStatus;
  linkedTo: Id | null;
  createdAt: string;
  updatedAt: string;
}

/** Add (`id` absent) or edit a subscription. */
export interface NewSubscription {
  id?: Id | null;
  orgId: Id;
  label: string;
  provider: string;
  plan: string | null;
  price: Money;
  currency: string | null;
  interval: SubscriptionInterval;
  status?: SubscriptionStatus | null;
  linkedTo: Id | null;
}

/** A Ledger entry with its sequence number (the paging key). */
export interface LedgerRow {
  seq: number;
  id: Id;
  orgId: Id;
  actor: Actor;
  action: string;
  entityType: string;
  entityId: Id;
  agentId: Id | null;
  runId: Id | null;
  details: Record<string, unknown>;
  createdAt: string;
}

/** One page of the Ledger, newest first. */
export interface LedgerPage {
  rows: LedgerRow[];
  nextBeforeSeq: number | null;
}

/** A Diligence Pack: one Markdown document plus the counts shown beside it. */
export interface DiligencePack {
  orgId: Id;
  orgName: string;
  generatedAt: string;
  markdown: string;
  repos: number;
  services: number;
  stores: number;
  vendors: number;
  openFindings: number;
  approvals: number;
  ledgerRows: number;
  soc2Controls: number;
  soc2Gaps: number;
}

/** Filters for Ledger → Activity (agent, responsible user, action, entity, date range). */
export interface LedgerQuery {
  orgId: Id;
  actorType?: 'board' | 'agent' | 'system';
  agentId?: Id;
  actionPrefix?: string;
  entityType?: string;
  entityId?: Id;
  from?: string;
  to?: string;
  beforeSeq?: number;
  limit?: number;
}

/** List filters (Work → Tasks). Keyset paging on `(updated_at, id)`. */
export interface TaskQuery {
  orgId: Id;
  statuses?: TaskStatus[];
  assigneeAgentId?: Id;
  projectId?: Id;
  goalId?: Id;
  search?: string;
  after?: { updatedAt: string; id: Id };
  limit?: number;
}

/** One page of tasks. */
export interface TaskPage {
  tasks: Task[];
  next: { updatedAt: string; id: Id } | null;
}

/** A created or patched task, with any warning for the Board. */
export interface CreatedTask {
  task: Task;
  deduplicated: boolean;
  warning: string | null;
}

/** Result of a hire: the agent, and the approval it waits on, if any. */
export interface Hired {
  agent: Agent;
  approvalId: Id | null;
}

/** Outcome of a decision: the approval, and whether it changed (a repeated identical decision is a no-op, not an error). */
export interface Decided {
  approval: Approval;
  applied: boolean;
}

/** Home's numbers for one org. */
export interface Dashboard {
  agents: Record<AgentStatus, number>;
  tasks: Record<TaskStatus, number>;
  monthSpend: Money;
  orgBudget: Money | null;
  budgetState: BudgetState;
  pendingApprovals: number;
  openIncidents: number;
  recoveries: number;
  /** Open questions and confirmations (not dismissed). */
  questions: number;
  /** Everything the Inbox shows. */
  needsYou: number;
  allAgentsPaused: boolean;
  redFindings: number;
  amberFindings: number;
  findingsNeedYou: number;
  /** The one active sprint with progress, so Home needs no second read. */
  activeSprint: SprintProgress | null;
  /** Home's Spend & safety strip. */
  safety: Safety;
}

/** What Kite's limits did this calendar month (UTC), from Rust's `Safety`. */
export interface Safety {
  /** A company budget exists (the hard-stop switch needs one). */
  hasBudget: boolean;
  /** At the company limit every agent pauses. */
  hardStop: boolean;
  /** The company budget's warning percentage, kept when toggling. */
  warnPercent: number | null;
  /** Runs stopped at the run time limit. */
  runsCapped: number;
  /** Run starts a hard budget refused, once per task. */
  runsRefused: number;
  /** Estimated cost of those refused runs (never charged). */
  stopped: Money;
  /** Risky actions agents asked the Board for. */
  actionsHeld: number;
  /** Of those, still waiting. */
  actionsWaiting: number;
  /** Of those, turned down. */
  actionsRefused: number;
  /** One sentence for the strip, written in Rust. */
  summary: string;
}

/** A node in the drawn org chart. */
export interface TreeNode {
  id: Id;
  name: string;
  status: AgentStatus;
  headcount: number;
  children: TreeNode[];
}

/** One saved configuration change. */
export interface AgentRevision {
  id: Id;
  agentId: Id;
  actor: Actor;
  source: 'patch' | 'rollback';
  rolledBackFrom: Id | null;
  changedKeys: string[];
  before: Record<string, unknown>;
  after: Record<string, unknown>;
  createdAt: string;
}

/** One line of an agent's "Finish setup" checklist (agent header action). Advisory: it never blocks Resume (plan/v2 01-product §1.7). */
export interface SetupItem {
  key: string;
  label: string;
  done: boolean;
}

/** A saved "always allow" rule. */
export interface PolicyRule {
  id: Id;
  agentId: Id;
  tool: string;
  pattern: string;
  createdAt: string;
}

/** Result card data for a task in review (plan/v2 02-ux "Task"). */
export interface ResultSummary {
  task: Task;
  diff: { filesChanged: number; insertions: number; deletions: number } | null;
  branchDir: string | null;
}

/** One piece of agent commentary. */
export interface Commentary {
  id: Id;
  orgId: Id;
  agentId: Id;
  runId: Id;
  taskId: Id | null;
  kind: 'complaint' | 'suggestion';
  body: string;
  createdAt: string;
}

/** One day of the company's history (feature `activity/timeline`). */
export interface TimelineDay {
  date: string;
  tasksCreated: number;
  tasksDone: number;
  runs: number;
  failedRuns: number;
  decisions: number;
  spend: Money;
  highlights: LedgerRow[];
}

/** One task's recovery after a failed run. */
export interface RecoveryAction {
  id: Id;
  orgId: Id;
  taskId: Id;
  agentId: Id;
  lastRunId: Id | null;
  cause: 'transient' | 'quota' | 'billing' | 'auth' | 'workspace' | 'secret' | 'unknown';
  explanation: string;
  message: string;
  uncertainTool: string | null;
  attempts: number;
  maxAttempts: number;
  status: 'retrying' | 'waiting_quota' | 'needs_board' | 'resolved';
  nextAttemptAt: string | null;
  resolution: string | null;
  createdAt: string;
  updatedAt: string;
}

/** What changed, so the UI refreshes the right thing. */
export type OrgEvent = { kind: 'agent' | 'task' | 'run' | 'org'; id: Id };

/** Errors from every `rust_org_*` command. */
export interface OrgError {
  kind: 'notFound' | 'conflict' | 'invalid' | 'forbidden' | 'storage';
  message?: string;
  what?: string;
  holder?: string | null;
}

// Inputs

/** What creating an org takes. */
export interface NewOrg {
  name: string;
  description?: string;
  taskPrefix?: string;
  repoPath?: string;
}

/** What hiring an agent takes. */
export interface NewAgent {
  orgId: Id;
  name: string;
  role: AgentRole;
  title?: string;
  reportsTo?: Id | null;
  capabilities?: string;
  provider: string;
  model?: string | null;
  instructions?: string;
  autonomy?: number;
}

/** `null` clears a field; a missing key leaves it alone. */
export interface AgentPatch {
  name?: string;
  role?: AgentRole;
  title?: string | null;
  reportsTo?: Id | null;
  capabilities?: string | null;
  /** Harness id from `agent-providers` (`"claude"`, `"opencode"`). */
  provider?: string;
  /** `null` = the provider's default login. */
  accountId?: Id | null;
  model?: string | null;
  effort?: string | null;
  instructions?: string;
  autonomy?: number;
}

/** What creating a task takes. */
export interface NewTask {
  orgId: Id;
  title: string;
  description?: string;
  projectId?: Id;
  goalId?: Id;
  sprintId?: Id;
  parentId?: Id;
  priority?: TaskPriority;
  reviewPolicy?: ReviewPolicy;
  assigneeAgentId?: Id;
}

/** Task fields to change; `Some(None)` clears a field. */
export interface TaskPatch {
  title?: string;
  description?: string | null;
  priority?: TaskPriority;
  reviewPolicy?: ReviewPolicy | null;
  projectId?: Id | null;
  goalId?: Id | null;
  /** `null` takes the task out of its sprint. */
  sprintId?: Id | null;
  assigneeAgentId?: Id | null;
  /** Cost attribution code; subtasks created later inherit it. Rust trims it (empty clears it). */
  billingCode?: string | null;
}

/** What creating a goal takes. */
export interface NewGoal {
  orgId: Id;
  title: string;
  description?: string;
  level: GoalLevel;
  parentId?: Id;
  ownerAgentId?: Id;
}

/** What creating a project takes. */
export interface NewProject {
  orgId: Id;
  name: string;
  description?: string;
  goalId?: Id;
  leadAgentId?: Id;
  repoPath?: string;
}

// ─── Questions and confirmations (org-core interactions) ────────────────────

/** One option of a choice question or checkbox confirmation. */
export interface Choice {
  id: string;
  label: string;
  description?: string;
}

/** One question in a form. */
export interface Question {
  id: string;
  prompt: string;
  helpText?: string;
  mode: 'single' | 'multi' | 'text';
  required: boolean;
  options: Choice[];
  allowCustom: boolean;
  minLength?: number;
  maxLength?: number;
  pattern?: string;
}

/** A confirmation; with `options` it's a checkbox confirmation. */
export interface Confirmation {
  prompt: string;
  details?: string;
  acceptLabel?: string;
  rejectLabel?: string;
  rejectRequiresReason: boolean;
  /** A connection request: the Composio app the agent needs (accept is refused until it's granted). */
  connection?: string;
  /** A secret proposal: the environment variable the agent needs (accept is refused until it's bound). */
  secret?: string;
  options?: Choice[];
  defaultSelected?: string[];
  minSelected?: number;
  maxSelected?: number;
}

/** An agent's question form or (checkbox) confirmation, tagged by `kind`. */
export type InteractionRequest =
  | ({ kind: 'ask_user_questions' } & { title?: string; submitLabel?: string; questions: Question[] })
  | ({ kind: 'request_confirmation' } & Confirmation)
  | ({ kind: 'request_checkbox_confirmation' } & Confirmation);

/** The answer to one question. */
export interface Answer {
  questionId: string;
  optionIds: string[];
  text?: string;
}

/** What the Board sends back: answers, accept (with picked items) or reject (with a reason). */
export type InteractionResponse =
  | { action: 'answer'; answers: Answer[] }
  | { action: 'accept'; selected?: string[] }
  | { action: 'reject'; reason?: string };

/** A request's state; only `pending` can be acted on. */
export type InteractionStatus = 'pending' | 'answered' | 'accepted' | 'rejected' | 'cancelled' | 'expired';

/** A request as the UI and the agent tools see it. */
export interface Interaction {
  id: Id;
  orgId: Id;
  taskId: Id;
  taskIdentifier: string;
  taskTitle: string;
  kind: InteractionRequest['kind'];
  status: InteractionStatus;
  request: InteractionRequest;
  headline: string;
  continuation: 'none' | 'wake_assignee' | 'wake_assignee_on_accept';
  resolverPolicy: 'anyone' | 'not_creator' | 'human_only';
  supersedeOnBoardComment: boolean;
  createdBy: Actor;
  createdByName: string | null;
  sourceRunId: Id | null;
  addressee: Actor | null;
  response: InteractionResponse | null;
  outcome: string | null;
  outcomeRef: Id | null;
  summary: string | null;
  resolvedBy: Actor | null;
  resolvedAt: string | null;
  dismissedAt: string | null;
  delivery: 'pending' | 'claimed' | 'delivered' | 'dropped' | null;
  actionable: boolean;
  notActionableReason: string | null;
  createdAt: string;
  updatedAt: string;
}

/** What answering did. */
export interface ResolvedInteraction {
  interaction: Interaction;
  applied: boolean;
  wakes: boolean;
}

// ─── Steering (org-core steering) ───────────────────────────────────────────

/** A Board follow-up waiting for, or delivered to, a run. */
export interface QueuedMessage {
  id: Id;
  orgId: Id;
  taskId: Id;
  author: Actor;
  body: string;
  position: number;
  status: 'queued' | 'claimed' | 'dispatched' | 'discarded' | 'dropped';
  revision: number;
  runId: Id | null;
  delivery: 'prompt' | 'steered' | null;
  commentId: Id | null;
  createdAt: string;
  updatedAt: string;
  dispatchedAt: string | null;
}

/** The task's queue as the composer shows it. */
export interface TaskQueue {
  messages: QueuedMessage[];
  waitReason: string;
  liveRunId: Id | null;
  canSteer: boolean;
  steerUnavailable: string | null;
  canInterrupt: boolean;
  /** The composer's stop/pause control, from `org_core::steering::task_control`. */
  control: TaskControl;
}

/** What keeps a task from running. */
export type Gate = 'archived' | 'task_hold' | 'ancestor_hold' | 'budget_hold' | 'agent_paused';
/** A stop/pause/resume button. */
export type ControlAction = 'interrupt' | 'pause_task' | 'pause_agent' | 'resume_task' | 'resume_agent' | 'open_budgets';

/** A worded button and the task or agent it acts on. */
export interface ControlButton {
  action: ControlAction;
  label: string;
  hint: string;
  targetId: Id;
}

/** One gate and the action that lifts it (null: nothing on this screen does). */
export interface GateRow {
  gate: Gate;
  says: string;
  action: ControlButton | null;
}

/** Stop vs pause for one task: gates in force, then what applies now. */
export interface TaskControl {
  gates: GateRow[];
  actions: ControlButton[];
}

/** What sending did. */
export interface Sent {
  queued: QueuedMessage | null;
  comment: Comment | null;
}

// ─── Routines (org-core routines / org-store routines) ──────────────────────

/** Whether a routine's schedules fire (Run now works unless archived). */
export type RoutineStatus = 'active' | 'paused' | 'archived';
/** What a firing does while the routine's last task is still open. */
export type ConcurrencyPolicy = 'coalesce_if_active' | 'always_enqueue' | 'skip_if_active';
/** What happens to schedule times missed while Kite was closed. */
export type CatchUpPolicy = 'skip_missed' | 'enqueue_missed_with_cap';
/** How one routine firing ended up. */
export type RoutineRunStatus = 'task_created' | 'coalesced' | 'skipped' | 'failed';
/** The input a variable takes. */
export type VariableType = 'text' | 'textarea' | 'number' | 'boolean' | 'select' | 'date';

/** One `{{name}}` input of a routine (type, default, required, options). */
export interface RoutineVariable {
  name: string;
  label: string | null;
  type: VariableType;
  defaultValue: unknown;
  required: boolean;
  options: string[];
}

/** The editable definition (also each revision's snapshot). */
export interface RoutineDef {
  title: string;
  description: string | null;
  assigneeAgentId: Id | null;
  projectId: Id | null;
  goalId: Id | null;
  priority: TaskPriority;
  concurrencyPolicy: ConcurrencyPolicy;
  catchUpPolicy: CatchUpPolicy;
  variables: RoutineVariable[];
  folder: string | null;
}

/** A schedule on a routine, with its description and next time from Rust. */
export interface RoutineTrigger {
  id: Id;
  routineId: Id;
  label: string | null;
  enabled: boolean;
  recurrence: import('./agent').Recurrence;
  description: string;
  nextRunAt: string | null;
  lastFiredAt: string | null;
  lastResult: RoutineRunStatus | null;
  createdAt: string;
}

/** One firing and what came of it. */
export interface RoutineRun {
  id: Id;
  routineId: Id;
  triggerId: Id | null;
  source: 'schedule' | 'manual' | 'webhook';
  status: RoutineRunStatus;
  revision: number;
  inputs: Record<string, string>;
  taskId: Id | null;
  taskIdentifier: string | null;
  taskStatus: TaskStatus | null;
  reason: string | null;
  triggeredAt: string;
}

/** A routine with its triggers and latest firing, ready to render. */
export interface Routine extends RoutineDef {
  id: Id;
  orgId: Id;
  status: RoutineStatus;
  revision: number;
  createdBy: Actor;
  triggers: RoutineTrigger[];
  nextRunAt: string | null;
  lastRun: RoutineRun | null;
  lastTriggeredAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One saved version of a routine's definition. */
export interface RoutineRevision {
  id: Id;
  routineId: Id;
  revision: number;
  snapshot: RoutineDef;
  actor: Actor;
  restoredFrom: number | null;
  createdAt: string;
}

/** The schedule editor's preview: the schedule in words and its next time. */
export interface SchedulePreview {
  description: string;
  nextRunAt: string | null;
}

// ─── Documents & artifacts (org-core documents / org-store documents) ───────

/** How a document body is shown. */
export type DocFormat = 'markdown' | 'text' | 'excalidraw';
/** Whether a comment's quote is still where it was. */
export type AnchorState = 'active' | 'stale' | 'orphaned';
/** How a comment's quote was found again after an edit. */
export type AnchorConfidence = 'exact' | 'duplicate' | 'fuzzy' | 'ambiguous' | 'missing';
/** What a work product is. */
export type WorkProductKind = 'branch' | 'merge' | 'link';
/** What a library item is. */
export type ArtifactKind = 'document' | 'attachment' | 'work_product';

/** A task document at its latest revision. */
export interface Document {
  id: Id;
  orgId: Id;
  taskId: Id;
  key: string;
  title: string | null;
  format: DocFormat;
  body: string;
  revision: number;
  createdBy: Actor;
  updatedBy: Actor;
  openThreads: number;
  createdAt: string;
  updatedAt: string;
}

/** Where a chat channel's messages come from. */
export type ChannelProvider = 'slack' | 'gmail' | 'telegram' | 'github' | 'discord' | 'teams' | 'imessage';

/** A provider for the channel setup form (`ProviderInfo`). */
export interface ChannelProviderInfo {
  id: ChannelProvider;
  label: string;
  targetHint: string;
  fetchAction: string;
  sendAction: string;
  /** How it's set up, in words (Composio sign-in, or macOS permissions for iMessage). */
  setup: string;
}

/** One chat channel (`org_store::channels::Channel`). */
export interface Channel {
  id: Id;
  orgId: Id;
  provider: ChannelProvider;
  name: string;
  target: string;
  agentId: Id;
  fetchAction: string;
  sendAction: string;
  enabled: boolean;
  cursor: string | null;
  lastPolledAt: string | null;
  lastError: string | null;
  createdAt: string;
}

/** A new channel (`NewChannel`). */
export interface NewChannel {
  orgId: Id;
  provider: ChannelProvider;
  name: string;
  target: string;
  agentId: Id;
  fetchAction?: string | null;
  sendAction?: string | null;
}

/** A change to a channel (`ChannelPatch`); `""` actions go back to the default. */
export interface ChannelPatch {
  name?: string;
  agentId?: Id;
  enabled?: boolean;
  fetchAction?: string;
  sendAction?: string;
}

/** Whether a sender may talk to the channel's agent. */
export type SenderStatus = 'allowed' | 'pending' | 'blocked';

/** A sender on a channel (`ChannelIdentity`). */
export interface ChannelSender {
  externalId: string;
  displayName: string;
  status: SenderStatus;
  updatedAt: string;
}

/** One message in a channel's activity (`ChannelMessage`). */
export interface ChannelMessage {
  id: Id;
  direction: 'in' | 'out';
  externalThread: string | null;
  senderName: string | null;
  body: string;
  state: 'delivered' | 'held' | 'dropped' | 'pending' | 'sent' | 'failed';
  error: string | null;
  taskId: Id | null;
  createdAt: string;
  /** Files it carried, each with its delivery state. */
  files: ChannelFile[];
}

/** One channel file and how its transfer went (`org_store::channels::ChannelFile`). */
export interface ChannelFile {
  id: Id;
  messageId: Id;
  direction: 'in' | 'out';
  name: string;
  /** The task attachment it became or came from. */
  attachmentId: Id | null;
  state: 'waiting' | 'pending' | 'transferred' | 'failed' | 'unsupported';
  /** Why it failed or isn't supported here. */
  error: string | null;
}

/** What one poll did (`PollReport`). */
export interface PollReport {
  delivered: number;
  held: number;
  sent: number;
  failed: number;
}

/** A change to a company (`org_store::orgs::OrgPatch`); `null` clears a field, absent keeps it. */
export interface OrgPatch {
  name?: string;
  description?: string | null;
  repoPath?: string | null;
  requireBoardApprovalForNewAgents?: boolean;
}

/** How a worktree file differs (`org_core::worktree::FileStatus`). */
export type FileStatus = 'modified' | 'added' | 'deleted' | 'renamed' | 'untracked';

/** A task worktree's branch and changes (`WorktreeStatus`). */
export interface WorktreeStatus {
  root: string;
  branch: string | null;
  changes: { path: string; status: FileStatus }[];
}

/** One folder entry in a worktree (`WorktreeEntry`). */
export interface WorktreeEntry {
  name: string;
  path: string;
  isDir: boolean;
  status: FileStatus | null;
}

/** A worktree file preview (`WorktreeFile`); `text` is null for binary files. */
export interface WorktreeFile {
  path: string;
  size: number;
  text: string | null;
  truncated: boolean;
}

/** One sidebar shortcut (`org_store::preferences::NavLink`). */
export interface NavLink {
  kind: 'task' | 'agent' | 'project';
  id: Id;
  label: string;
}

/** The sidebar's Starred and Recent lists (`NavLinks`). */
export interface NavLinks {
  starred: NavLink[];
  recent: NavLink[];
}

/** The result of checking an agent's setup (`org_engine::ports::AgentCheck`). */
export interface AgentCheck {
  ok: boolean;
  steps: { label: string; ok: boolean; detail: string }[];
}

/** Pausing or resuming a task tree (`org_core::tree_control::TreeMode`). */
export type TreeMode = 'pause' | 'resume' | 'cancel' | 'restore';

/** What a tree pause or resume would do (`TreePreview`). */
export interface TreePreview {
  mode: TreeMode;
  tasks: { identifier: string; title: string; status: TaskStatus; depth: number; running: boolean; skip: string | null }[];
  affected: number;
  stopsRuns: number;
  warnings: string[];
}

/** The hold pausing a task (`org_store::holds::TaskHold`). */
export interface TaskHold {
  holdId: Id;
  rootTaskId: Id;
  rootIdentifier: string;
  createdBy: Actor;
  createdAt: string;
}

/** A personal Inbox view (`org_core::inbox::InboxView`). */
export type InboxView = 'mine' | 'unread' | 'recent' | 'blocked' | 'all' | 'archived';

/** When a snooze ends (`org_core::inbox::SnoozePreset`). */
export type SnoozePreset = 'later_today' | 'tomorrow' | 'next_week';

/** One task row in an Inbox view (`InboxTask`). */
export interface InboxTask {
  taskId: Id;
  identifier: string;
  title: string;
  status: TaskStatus;
  statusLabel: string;
  assignee: string | null;
  unread: boolean;
  /** "Waiting on you", "New comment", … (Mine only). */
  reason: string | null;
  archived: boolean;
  snoozedUntil: string | null;
  updatedAt: string;
}

/** A view's rows and every tab's count (`InboxTasksView`). */
export interface InboxTasksView {
  view: InboxView;
  tabs: { view: InboxView; label: string; count: number }[];
  rows: InboxTask[];
}

/** A room in the Office building (`org_core::office::Room`). */
export type OfficeRoomId = 'development' | 'meeting' | 'research' | 'data_center' | 'hallway';

/** What an agent is doing, as the Office colours it ("moving" is the page's own animation). */
export type OfficeState = 'working' | 'busy' | 'idle' | 'paused';

/** The task an agent is on, for the Office details panel. */
export interface OfficeTask {
  id: Id;
  identifier: string;
  title: string;
  statusLabel: string;
}

/** One agent in the building, placed by Rust (`org_core::office::OfficeAgent`). */
export interface OfficeAgent {
  id: Id;
  name: string;
  role: string;
  title: string | null;
  state: OfficeState;
  /** "Working", "Waiting on the Board", "In a meeting", … */
  stateLabel: string;
  room: OfficeRoomId;
  roomLabel: string;
  /** Position inside the room, from 0; meeting partners get neighbouring slots. */
  slot: number;
  task: OfficeTask | null;
  /** What's being said, while in a meeting. */
  bubble: string | null;
  withName: string | null;
  /** The run chat for "View logs". */
  chatId: Id | null;
}

/** The Office building (`org_core::office::OfficeView`). */
export interface OfficeView {
  rooms: { id: OfficeRoomId; label: string; count: number }[];
  agents: OfficeAgent[];
}

/** An agent-drawn diagram ready to draw (`DiagramScene`): an SVG drawn in Rust, plus counts. */
export interface DiagramScene {
  documentId: Id;
  key: string;
  title: string;
  revision: number;
  nodes: number;
  edges: number;
  /** The whole diagram as an SVG document (`org_core::svg`), for an `<img>`. */
  svg: string;
  /** `A → B (verb); …`, bounded. */
  outline: string;
  /** The last revision came from the Canvas; the stored spec is stale. */
  editedByBoard: boolean;
  /** Images whose stored asset is gone. */
  missingFiles: number;
}


/** A transient scene for an Inbox/Map/Case preview (never persisted). */
export interface ScenePreview {
  /** The diagram as an SVG document drawn in Rust, for an `<img>`. */
  svg: string;
  nodes: number;
  edges: number;
  outline: string;
}

/** A diagram that shows a linked record (`customData.kiteRef`). */
export interface DiagramLink {
  documentId: Id;
  elementId: string;
  entityType: string;
  entityId: Id;
  key: string;
  title: string | null;
  taskId: Id;
  updatedAt: string;
}

/** One saved version of a document. */
export interface DocumentRevision {
  id: Id;
  documentId: Id;
  revision: number;
  title: string | null;
  format: DocFormat;
  body: string;
  summary: string | null;
  actor: Actor;
  runId: Id | null;
  restoredFrom: number | null;
  createdAt: string;
}

/** What saving a document sends (`baseRevision` = the revision being edited). */
export interface DocumentInput {
  key: string;
  title?: string | null;
  format?: DocFormat | null;
  body: string;
  baseRevision?: number | null;
  summary?: string | null;
}

/** A quote's place in a revision; `sourceStart/End` are code-point offsets in the body. */
export interface Anchor {
  selectedText: string;
  prefixText: string;
  suffixText: string;
  start: number;
  end: number;
  sourceStart: number;
  sourceEnd: number;
}

/** A comment on a thread. */
export interface AnnotationComment {
  id: Id;
  body: string;
  author: Actor;
  runId: Id | null;
  createdAt: string;
}

/** A comment thread anchored to a quote of a document. */
export interface AnnotationThread {
  id: Id;
  taskId: Id;
  documentId: Id;
  status: 'open' | 'resolved';
  anchorState: AnchorState;
  anchorConfidence: AnchorConfidence;
  anchor: Anchor;
  originalRevision: number;
  currentRevision: number;
  createdBy: Actor;
  resolvedBy: Actor | null;
  resolvedAt: string | null;
  comments: AnnotationComment[];
  createdAt: string;
  updatedAt: string;
}

/** A file attached to a task (stored once per content hash). */
export interface Attachment {
  id: Id;
  orgId: Id;
  taskId: Id;
  fileName: string;
  contentType: string;
  byteSize: number;
  sha256: string;
  createdBy: Actor;
  runId: Id | null;
  createdAt: string;
}

/** An attachment preview from Rust. */
export type AttachmentPreview = { kind: 'text'; text: string; truncated: boolean } | { kind: 'image'; dataUrl: string } | { kind: 'pdf'; dataUrl: string } | { kind: 'video'; dataUrl: string } | { kind: 'rich'; blocks: RichBlock[] } | { kind: 'none'; reason: string };

/** A deliverable linked to a task. */
export interface WorkProduct {
  id: Id;
  orgId: Id;
  taskId: Id;
  kind: WorkProductKind;
  title: string;
  url: string | null;
  summary: string | null;
  metadata: Record<string, unknown>;
  createdBy: Actor;
  runId: Id | null;
  createdAt: string;
  updatedAt: string;
}

/** One item in the Artifacts library. */
export interface Artifact {
  kind: ArtifactKind;
  id: Id;
  title: string;
  detail: string;
  /** How it's shown, and which gallery filter it's under. */
  media: ArtifactMedia;
  updatedAt: string;
}

/** A task's artifacts (one stack in the library). */
export interface ArtifactStack {
  taskId: Id;
  taskIdentifier: string;
  taskTitle: string;
  items: Artifact[];
  updatedAt: string;
}

/** Library filters. */
export interface ArtifactQuery {
  orgId: Id;
  kind?: ArtifactKind | null;
  search?: string | null;
  /** Gallery filter: only these kinds of media. Empty means all. */
  media?: ArtifactMedia[];
}

/** A kind of searchable record. */
export type SearchKind = 'task' | 'comment' | 'document' | 'annotation' | 'project' | 'agent';

/** What to search: text plus operators (`assignee:me`, `is:open`, `updated:>7d`…). */
export interface SearchQuery {
  orgId: Id;
  text: string;
  /** Empty = every kind. */
  kinds?: SearchKind[];
  limit?: number;
}

/** A piece of a snippet; `hit` pieces matched the query. */
export interface SnippetPart {
  text: string;
  hit: boolean;
}

/** One search result, ready to render and follow to its record. */
export interface SearchHit {
  kind: SearchKind;
  recordId: Id;
  /** Following the hit opens this task, when set. */
  taskId: Id | null;
  /** Set when it's in a conversation: following the hit opens that chat instead. */
  chatAgentId: Id | null;
  identifier: string | null;
  title: string;
  taskStatus: TaskStatus | null;
  snippet: SnippetPart[];
  updatedAt: string;
}

/** An operator the query was understood to contain. */
export interface SearchPill {
  key: string;
  value: string;
}

/** Search results plus how the query was understood. */
export interface SearchResults {
  hits: SearchHit[];
  pills: SearchPill[];
  /** Why nothing could match (a name that doesn't exist). */
  note: string | null;
}

/** Why the Board is being told something. */
export type NotifyKind = 'mention' | 'needs_you' | 'status' | 'comment' | 'brief';

/** Where clicking a notification goes. */
export type NotifyTarget = { kind: 'task'; id: Id } | { kind: 'chat'; id: Id } | { kind: 'inbox' } | { kind: 'home' } | { kind: 'sprint'; id: Id };

/** One toast or native notification, worded by Rust (`org:notification`). */
export interface OrgNotification {
  orgId: Id;
  kind: NotifyKind;
  title: string;
  body: string;
  taskId: Id | null;
  target: NotifyTarget;
}

/** The Company sidebar as this person arranged it. */
export interface SidebarPrefs {
  /** More → Work (routines). Tasks and Chats are essentials, never listed here. */
  work: string[];
  /** More → Records (goals, projects). */
  records: string[];
  /** More → Org (skills, connectors, audit). Agents is an essential. */
  org: string[];
  /** More → Advanced: power features (cases, flows, artifacts, code, channels, runtime, secrets). */
  more: string[];
  /** Collapsed groups: "more" (collapsed by default) and/or "agents". */
  collapsed: string[];
}

/** One change to the sidebar. */
export type SidebarChange = { kind: 'move'; item: string; delta: number } | { kind: 'toggle'; group: string };

/** How Work → Tasks lays tasks out. */
export type TaskLayout = 'list' | 'board' | 'timeline';
/** Optional list columns (the title is always shown). */
export type TaskColumn = 'id' | 'status' | 'priority' | 'assignee' | 'project' | 'sprint' | 'parent' | 'created_by' | 'created' | 'updated';
/** Task order within a group. */
export type TaskSort = 'updated' | 'created' | 'priority' | 'status' | 'title' | 'identifier';
/** How tasks are grouped. */
export type TaskGrouping = 'none' | 'status' | 'priority' | 'assignee' | 'project' | 'sprint';

/** Work → Tasks as this person arranged it. */
export interface TaskViewPrefs {
  layout: TaskLayout;
  columns: TaskColumn[];
  sort: TaskSort;
  group: TaskGrouping;
  showFinished: boolean;
}

/** Narrowing that isn't saved. */
export interface TaskViewFilter {
  search?: string | null;
  assigneeAgentId?: Id | null;
  projectId?: Id | null;
  /** `null` = only tasks with no sprint; omitted = any sprint. */
  sprintId?: Id | null;
  /** Force a layout for an embedded view instead of the saved one. */
  layout?: TaskLayout;
  /** Show finished work even when the saved view hides it. */
  includeFinished?: boolean;
}

/** A task's place on the timeline, in percent of the window. */
export interface TimelineBar {
  left: number;
  width: number;
  notStarted: boolean;
  open: boolean;
}

/** A task with the names its row shows. */
export interface TaskViewRow extends Task {
  assigneeName: string;
  projectName: string | null;
  sprintName: string | null;
  parentIdentifier: string | null;
  createdByName: string;
  bar: TimelineBar | null;
}

/** One titled group of tasks. */
export interface TaskGroup {
  key: string;
  /** Empty when ungrouped. */
  label: string;
  rows: TaskViewRow[];
}

/** The timeline's time axis. */
export interface TimelineAxis {
  start: string;
  end: string;
  ticks: { at: string; left: number }[];
}

/** Everything Work → Tasks draws. */
export interface TaskView {
  prefs: TaskViewPrefs;
  groups: TaskGroup[];
  axis: TimelineAxis | null;
  total: number;
  /** More tasks match than one view shows. */
  truncated: boolean;
}

/** Whose runs a binding reaches. */
export type BindingTarget = 'agent' | 'project';

/** Where a secret or credential is used. */
export interface SecretUse {
  bindingId: Id;
  targetType: BindingTarget;
  targetId: Id;
  targetName: string;
  envKey: string;
  required: boolean;
}

/** A company secret. Rust never sends its value. */
export interface Secret {
  id: Id;
  orgId: Id;
  name: string;
  description: string | null;
  latestVersion: number;
  lastRotatedAt: string | null;
  lastResolvedAt: string | null;
  createdAt: string;
  updatedAt: string;
  usedBy: SecretUse[];
  /** Set when the value lives in an outside vault (op://, aws-sm://, gcp-sm://, vault://). */
  externalRef: string | null;
}

/** A credential each person supplies for themselves. */
export interface UserSecretDefinition {
  id: Id;
  orgId: Id;
  name: string;
  usageGuidance: string | null;
  /** Set when this person has a value (never the value itself). */
  mySecretId: Id | null;
  myVersion: number | null;
  createdAt: string;
  usedBy: SecretUse[];
}

/** What a new binding puts where: a `secretId` or a `definitionId`. */
export interface NewBinding {
  orgId: Id;
  targetType: BindingTarget;
  targetId: Id;
  envKey: string;
  secretId?: Id | null;
  definitionId?: Id | null;
  required: boolean;
}

/** A binding as an agent's or project's page lists it. */
export interface Binding {
  id: Id;
  targetType: BindingTarget;
  targetId: Id;
  envKey: string;
  required: boolean;
  secretId: Id | null;
  definitionId: Id | null;
  name: string;
  /** A personal credential the Board hasn't set yet. */
  missing: boolean;
}

/** A named agent credential. Rust never sends the key after creation. */
export interface AgentApiKey {
  id: Id;
  orgId: Id;
  agentId: Id;
  name: string;
  lastUsedAt: string | null;
  revokedAt: string | null;
  createdAt: string;
}

/** A new API key with its token, available this once. */
export interface CreatedApiKey {
  key: AgentApiKey;
  token: string;
}

/** How an agent's skills are limited. */
export type AgentSkillMode = 'all' | 'only';

/** One agent's skill rule. */
export interface AgentSkillPolicy {
  mode: AgentSkillMode;
  allowed: string[];
}

/** Where a skill comes from. */
export type SkillSource = 'library' | 'account' | 'repository';

/** One skill the org's agents can use. */
export interface CatalogSkill {
  name: string;
  description: string | null;
  body: string;
  source: SkillSource;
  path: string | null;
  /** Set for library skills (what Remove takes). */
  libraryId: Id | null;
  hasScripts: boolean;
  /** Agents allowed to use it. */
  enabledFor: Id[];
}

/** A skill on this Mac the org doesn't use yet. */
export interface DiscoveredSkill {
  name: string;
  description: string | null;
  folder: string;
  foundIn: string;
}

/** An agent and its skill rule. */
export interface CatalogAgent {
  id: Id;
  name: string;
  policy: AgentSkillPolicy;
}

/** Everything the Skills page and an agent's Skills tab draw. */
export interface SkillCatalog {
  installed: CatalogSkill[];
  discover: DiscoveredSkill[];
  agents: CatalogAgent[];
}

/** A skill imported into the org's library. */
export interface LibrarySkill {
  id: Id;
  orgId: Id;
  name: string;
  description: string | null;
  body: string;
  sourcePath: string;
  fileCount: number;
  byteSize: number;
  hasScripts: boolean;
  createdAt: string;
  /** The newest saved version (0 = none yet: imported before Skill Studio). */
  currentVersion: number;
  updatedAt: string | null;
}

/** One row of the conversations list. */
export interface ChatSummary {
  agentId: Id;
  agentName: string;
  agentStatus: AgentStatus;
  /** Null until the first message. */
  taskId: Id | null;
  lastMessage: string | null;
  lastAt: string | null;
  /** A reply is due or being written. */
  replying: boolean;
}

/** Everything a conversation's page draws. */
export interface ChatView {
  agent: Agent;
  taskId: Id | null;
  messages: Comment[];
  replying: boolean;
  /** A run is working on the reply now, so it can be stopped. */
  live: boolean;
  /** Sent while the agent was replying; they go out with its next turn. */
  queued: string[];
  /** Why the reply hasn't started. */
  waiting: string | null;
  /** Why this conversation can't take a message. */
  closed: string | null;
  handoffs: Task[];
}

/** What handing work off from a conversation creates. */
export interface ChatHandoff {
  title: string;
  description?: string | null;
  assigneeAgentId?: Id | null;
  projectId?: Id | null;
  priority?: TaskPriority | null;
}

/** One task a plan proposes. */
export interface PlanItem {
  title: string;
  description?: string | null;
  assigneeAgentId: Id;
  priority?: TaskPriority | null;
  estimate?: Money | null;
  /** Indexes of earlier items this one waits for. */
  dependsOn: number[];
}

/** A plan, as held in its approval's payload. */
export interface Plan {
  goalId: Id;
  goalTitle: string;
  summary: string;
  revision: number;
  items: PlanItem[];
  totalEstimate: Money;
  /** The sprint its tasks are committed to, when it came from Plan this sprint. */
  sprintId: Id | null;
  sprintName: string | null;
  /** What it would add to the Map, when it came from Build this. */
  mapChanges: MapChange | null;
}

/** Where a goal's planning stands. */
export interface PlanningState {
  taskId: Id;
  identifier: string;
  awaitingApproval: boolean;
}

/** A goal in the tree, with what's happening under it. */
export interface GoalRow extends Goal {
  depth: number;
  ownerName: string | null;
  openTasks: number;
  doneTasks: number;
  planningTask: PlanningState | null;
}

/** A finished task in the brief. */
export interface BriefTask {
  taskId: Id;
  identifier: string;
  title: string;
}

/** The last day in numbers and a sentence. */
export interface Brief {
  since: string;
  headline: string;
  done: BriefTask[];
  inReview: number;
  failedRuns: number;
  spend: Money;
  needsYou: number;
  /** The notification line, decisions first ("3 decisions · $4.10 spent · 2 tasks done"); null on a quiet day. */
  line: string | null;
  /** Nothing happened, nothing was spent and nothing is waiting. */
  quiet: boolean;
}

/** The last morning brief as it was sent (Rust `SentBrief`), for the Inbox's Board pack card. */
export interface SentBrief {
  sentAt: string;
  /** The notification's line. */
  line: string;
  headline: string;
  decisions: number;
  spend: Money;
  inReview: number;
  failedRuns: number;
  /** Work finished in the brief's window, newest first (at most 5). */
  done: BriefTask[];
  doneCount: number;
}

/** A company's morning brief settings (Rust `BriefSettings`). */
export interface BriefSettings {
  enabled: boolean;
  /** Local hour 0–23 from which it goes out, once a day. */
  hour: number;
}

/** Where the first run's first win stands. */
export type FirstWinPhase = 'unavailable' | 'proposed' | 'running' | 'ready' | 'failed';

/** The first win as the first-run card draws it (Rust `FirstWinView`). */
export interface FirstWinView {
  phase: FirstWinPhase;
  title: string;
  agentName: string | null;
  /** One sentence for this phase, written in Rust. */
  note: string;
  taskId: Id | null;
  identifier: string | null;
  /** When the run started, for a live timer. */
  startedAt: string | null;
  /** The start of the agent's result, once ready. */
  preview: string | null;
  previewCut: boolean;
  /** What one run usually costs this agent (an estimate). */
  estimate: Money;
}

/** An agent's record supports more autonomy. */
export interface AutonomySuggestion {
  agentId: Id;
  agentName: string;
  fromLevel: number;
  toLevel: number;
  toName: string;
  reason: string;
}

/** Where an Ask bar line went. */
export type AskOutcome = { kind: 'chat'; agentId: Id } | { kind: 'task'; taskId: Id; warning: string | null };

/** A place in a repo. */
export interface MapAnchor {
  file: string;
  line: number;
}

/** One route a service serves. */
export interface MapRoute {
  method: string;
  path: string;
  anchor: MapAnchor;
}

/** A part's status ring. */
export type MapHealth = 'unchecked' | 'ok' | 'amber' | 'red';

/** One stop on the onboarding tour, built from the Map. */
export interface TourStop {
  id: Id;
  repoPath: string;
  kind: 'service' | 'store' | 'vendor';
  label: string;
  tech: string;
  path: string;
  routes: MapRoute[];
  anchors: MapAnchor[];
  ownerName: string | null;
  outgoing: string[];
  incoming: string[];
  narration: string;
}

/** A part of the system, with its owner and place in the picture. */
export interface MapNode {
  key: string;
  repoPath: string;
  id: string;
  kind: 'service' | 'store' | 'vendor';
  label: string;
  tech: string;
  path: string;
  anchors: MapAnchor[];
  routes: MapRoute[];
  x: number;
  y: number;
  ownerAgentId: Id | null;
  /** Its ring. `ok` only means Guard's own checks found nothing. */
  health: MapHealth;
  openFindings: number;
  /** Appeared since the Board's last review. */
  isNew: boolean;
  /** Routes added since the Board's last review. */
  newRoutes: number;
  /** The kit icon it's drawn with, if any. */
  icon: string | null;
  /** The card's second line, worded by Rust (tech, New, problems); may be empty. */
  caption: string;
  /** The icon as SVG elements in Map coordinates, drawn by Rust from the kit; empty without one. */
  iconSvg: string;
}

/** A proposed part, drawn dashed until it's built or rejected. */
export interface MapGhost {
  key: string;
  repoPath: string;
  goalId: Id;
  label: string;
  kind: string;
  x: number;
  y: number;
}

/** What changed in a repo since the Board last reviewed it, in words. */
export interface MapDrift {
  repoPath: string;
  repoName: string;
  lines: string[];
}

/** What Build this proposes for the Map. */
export interface MapChange {
  addNodes: { label: string; kind: string }[];
  addEdges: { from: string; to: string }[];
}

/** One part using another. */
export interface MapEdge {
  fromKey: string;
  toKey: string;
  from: string;
  to: string;
  evidence: 'imported' | 'declared';
  anchor: MapAnchor;
}

/** A repo in the org and how its scan stands. */
export interface MapRepo {
  path: string;
  name: string;
  scannedAt: string | null;
  truncated: boolean;
  y: number;
}

/** An agent in the Org layer. */
export interface MapAgent {
  id: Id;
  name: string;
  status: AgentStatus;
  managerId: Id | null;
  x: number;
  y: number;
  /** The agent icon as SVG elements in Map coordinates, drawn by Rust from the kit. */
  iconSvg: string;
}

/** One picture of the company. */
export interface MapView {
  repos: MapRepo[];
  nodes: MapNode[];
  edges: MapEdge[];
  agents: MapAgent[];
  ghosts: MapGhost[];
  ghostEdges: { repoPath: string; from: string; to: string }[];
  drift: MapDrift[];
  /** Flows placed on the picture, for the Flows layer. */
  flows: MapFlow[];
  cardW: number;
  cardH: number;
  /** The whole picture's size from 0, 0 (Rust measures it, with a margin). */
  width: number;
  height: number;
}

/** One agent build of a map (`org_store::map_builds::MapBuild`). */
export interface MapBuild {
  id: Id;
  orgId: Id;
  repoPath: string;
  kind: 'system' | 'service';
  serviceId: string | null;
  serviceLabel: string | null;
  agentId: Id;
  taskId: Id;
  documentKey: string;
  /** Set once ready: the diagram document it drew. */
  documentId: Id | null;
  revision: number | null;
  commit: string | null;
  state: 'building' | 'ready' | 'failed';
  error: string | null;
  createdAt: string;
  finishedAt: string | null;
}

/** One map as a tab draws it: the newest build and the newest drawn one. */
export interface MapCard {
  latest: MapBuild;
  latestAgent: string;
  shown: MapBuild | null;
  shownAgent: string | null;
  shownCommit: string | null;
  /** The code moved on since the shown map was built. */
  stale: boolean;
}

/** A service on the Data flow tab. */
export interface ServiceFlow {
  serviceId: string;
  label: string;
  card: MapCard | null;
}

/** An agent the Board can pick for a build, worded by Rust. */
export interface BuildAgent {
  id: Id;
  name: string;
  harness: string;
  model: string | null;
  available: boolean;
  whyNot: string | null;
}

/** The System design and Data flow tabs for one repo. */
export interface MapBuildsView {
  repoPath: string;
  repoName: string;
  system: MapCard | null;
  services: ServiceFlow[];
  agents: BuildAgent[];
  asOf: string;
}

/** What a scan did. */
export interface ScanReport {
  scanned: number;
  problems: string[];
  newRed: number;
  newAmber: number;
  resolved: number;
  /** Tasks this scan started by itself. */
  tasksStarted: number;
  /** Would have started, but the per-scan limit was reached. */
  tasksHeldBack: number;
}

/** A problem Guard found. Never holds a secret's value, only its kind and location. */
export interface Finding {
  id: Id;
  orgId: Id;
  repoPath: string;
  check: string;
  severity: 'red' | 'amber';
  status: 'open' | 'resolved' | 'dismissed';
  title: string;
  detail: string;
  file: string;
  line: number;
  nodeId: string | null;
  taskId: Id | null;
  taskIdentifier: string | null;
  taskStatus: TaskStatus | null;
  /** A goal still in play has taken this on. */
  goalId: Id | null;
  /** Open with nothing working on it. */
  needsBoard: boolean;
  note: string | null;
  firstSeenAt: string;
  lastSeenAt: string;
}

/** Where the first run is. */
export type FirstRunStep = 'welcome' | 'repo' | 'scan' | 'staff' | 'goal' | 'done';

/** The first run's saved position. */
export interface FirstRunState {
  step: FirstRunStep;
  orgId: Id | null;
  repoPath: string | null;
  /** The team was hired, so going back can't hire it twice. */
  hired: boolean;
  /** The team as edited (harness, model, account, environment), restored on reload. */
  team: StarterAgent[];
}

/** An agent the first run proposes, editable before hiring. */
export interface StarterAgent {
  name: string;
  role: AgentRole;
  title: string;
  instructions: string;
  /** Map node ids it would own. */
  owns: string[];
  lead: boolean;
  /** The employee this one reports to, by name; null/lead means the Board. */
  manager: string | null;
  /** Started when the first goal starts. */
  startFirst: boolean;
  monthlyBudget: Money;
  /** The harness this agent runs on (`claude`, `codex`, `opencode`). */
  provider: string;
  /** A model id, or the harness default. */
  model: string | null;
  /** The local account (login folder) to run as. */
  accountId: string | null;
  /** The execution environment, or null for this Mac. */
  environmentId: string | null;
}

/** What the staffing and goal steps start from. */
export interface FirstRunProposal {
  agents: StarterAgent[];
  goal: string | null;
}

/** Brain's design for a new company: the roster, mission and first goal. */
export interface CompanyBlueprint {
  name: string;
  mission: string;
  outputs: string[];
  firstGoal: string;
  agents: StarterAgent[];
}

/** An app a template works with. Installing grants nothing. */
export interface TemplateApp {
  toolkit: string;
  label: string;
  why: string;
  required: boolean;
}

/** Repeat work a template sets up. Its schedule starts off. */
export interface TemplateRoutine {
  title: string;
  description: string;
  /** When it would run, in words. */
  schedule: string;
}

/** A step left between installing a template and it doing its job. */
export interface SetupStep {
  label: string;
  done: boolean;
  required: boolean;
  target: 'connectors' | 'routines' | 'agent';
}

/** A company's use of a template. */
export interface InstalledTemplate {
  agentId: Id;
  agentName: string;
  /** `false` when an install stopped partway. Installing again continues it. */
  finished: boolean;
  steps: SetupStep[];
  ready: boolean;
}

/** A catalog entry and where this company stands with it. */
export interface TemplateView {
  id: string;
  name: string;
  summary: string;
  agentName: string;
  role: AgentRole;
  instructions: string;
  monthlyBudget: Money;
  /** Must keep an approved replies section. */
  customerFacing: boolean;
  apps: TemplateApp[];
  /** Actions set to ask the Board, in Composio's spelling. */
  askActions: string[];
  routines: TemplateRoutine[];
  install: InstalledTemplate | null;
}

/** What the Board chose in a template's preview. */
export interface TemplateChoice {
  agentName: string;
  instructions: string;
  monthlyBudget: Money;
}

/** Where a case stands. `done` and `cancelled` are closed, and can be reopened. */
export type CaseStatus = 'draft' | 'active' | 'waiting' | 'done' | 'cancelled';

/** A structured record of ongoing work. */
export interface Case {
  id: Id;
  orgId: Id;
  /** Like `KIT-C7`. */
  identifier: string;
  caseType: string;
  title: string;
  summary: string | null;
  status: CaseStatus;
  fields: Record<string, unknown>;
  projectId: Id | null;
  parentCaseId: Id | null;
  /** The task that moves between agents. */
  workTaskId: Id | null;
  phase: string | null;
  /** Bumped by each handoff; a handoff names the one it read. */
  handoffVersion: number;
  createdBy: Actor;
  completedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** What creating a case takes. */
export interface NewCase {
  orgId: Id;
  caseType: string;
  title: string;
  summary?: string;
  fields?: Record<string, unknown>;
  projectId?: Id;
  parentCaseId?: Id;
  phase?: string;
  /** Give the first task to this agent right away. */
  kickoffAgentId?: Id;
  /** What that first task asks. Required with `kickoffAgentId`. */
  kickoffRequest?: string;
}

/** Case fields to change; absent ones stay as they are. */
export interface CasePatch {
  title?: string;
  summary?: string;
  status?: CaseStatus;
  fields?: Record<string, unknown>;
}

/** Case list filters. */
export interface CaseQuery {
  orgId: Id;
  /** Empty means every open case. */
  statuses?: CaseStatus[];
  caseType?: string;
  projectId?: Id;
  /** Matches identifier, title or summary. */
  search?: string;
}

/** A row in the Cases list. */
export interface CaseRow extends Case {
  ownerName: string | null;
  projectName: string | null;
}

/** A task from the case's point of view. */
export interface CaseTask {
  id: Id;
  identifier: string;
  title: string;
  status: TaskStatus;
  assigneeName: string | null;
  /** The primary task, as opposed to one that's only linked. */
  primary: boolean;
}

/** A document on one of the case's tasks. */
export interface CaseDocument {
  taskId: Id;
  taskIdentifier: string;
  documentId: Id;
  key: string;
  title: string | null;
  revision: number;
}

/** One move of the case between agents; names as they were at the time. */
export interface CaseHandoff {
  id: Id;
  version: number;
  fromName: string | null;
  toName: string;
  phase: string | null;
  note: string | null;
  createdAt: string;
}

/** Everything a case's page draws. History comes from the Ledger. */
export interface CaseDetail extends Case {
  /** Fields as dotted paths, ready to show. */
  fieldRows: { key: string; value: string }[];
  parent: Case | null;
  children: Case[];
  tasks: CaseTask[];
  documents: CaseDocument[];
  handoffs: CaseHandoff[];
}

/** When a card refreshes by itself. */
export type CardRefresh = 'manual' | 'daily';

/** A saved question and its latest answer. */
export interface StatusCard {
  id: Id;
  orgId: Id;
  title: string;
  prompt: string;
  /** Search text picking the work it watches. */
  query: string | null;
  agentId: Id;
  agentName: string;
  refresh: CardRefresh;
  /** `failed`: any summary shown is older than the failed attempt. */
  state: 'idle' | 'refreshing' | 'failed';
  /** From the last refresh that succeeded. */
  summary: string | null;
  summaryAt: string | null;
  lastError: string | null;
  refreshingTaskId: Id | null;
  archivedAt: string | null;
  createdAt: string;
}

/** What creating or changing a card takes. */
export interface CardInput {
  title: string;
  prompt: string;
  query?: string | null;
  agentId: Id;
  refresh: CardRefresh;
}

/** One refresh, kept for comparing against the source work. */
export interface CardUpdate {
  id: Id;
  succeeded: boolean;
  /** The summary, or why it failed. */
  text: string;
  /** The tasks it looked at, one line each. */
  watched: string[];
  createdAt: string;
}

/** What an action may do, set by the Board. */
export type ActionPolicy = 'off' | 'ask' | 'allow';

/** The org's Composio connection. Its key lives in the Keychain. */
export interface AppConnection {
  id: Id;
  orgId: Id;
  secretId: Id;
  status: 'active' | 'failed';
  lastError: string | null;
  checkedAt: string | null;
  createdAt: string;
}

/** One signed-in account of an app: identity and status only. */
export interface AppAccount {
  id: string;
  alias: string | null;
  status: string;
}

/** An app seen through the connection, as of its last check. */
export interface AppRow {
  toolkit: string;
  accounts: AppAccount[];
  /** Some account is active, as of `checkedAt`. */
  active: boolean;
  /** The last check failed, so `accounts` may be out of date. */
  checkFailed: boolean;
  checkedAt: string;
  /** Agents allowed to use it. */
  agentIds: Id[];
}

/** The Board's setting for one action. */
export interface ActionRow {
  action: string;
  policy: ActionPolicy;
}

/** Everything the Connectors page draws. */
export interface ConnectorsView {
  connection: AppConnection | null;
  apps: AppRow[];
  actions: ActionRow[];
}

/** What asking for an app's sign-in found. */
export type AppSetup = { status: 'connected' } | { status: 'signIn'; url: string };

/** How a flow step signs in. Values come from company secrets, by name. */
export type FlowAuth =
  | { kind: 'none' }
  | { kind: 'bearer'; secret: string }
  | { kind: 'basic'; username: string; secret: string }
  | { kind: 'apiKey'; header: string; secret: string };

/** One value checked in an answer. */
export interface FieldCheck {
  /** Like `data.items[0].id`. */
  path: string;
  rule: { kind: 'exists' | 'string' | 'number' | 'boolean' | 'array' | 'object' } | { kind: 'equals'; value: unknown };
}

/** One request in a flow. */
export interface FlowStep {
  name: string;
  method: string;
  url: string;
  headers: [string, string][];
  body: string | null;
  auth: FlowAuth;
  /** Values carried to later steps as `{{var}}`. */
  extract: { var: string; path: string }[];
  expect: { status: number | null; maxMs: number | null; fields: FieldCheck[] };
}

/** What creating or changing a flow takes. */
export interface FlowInput {
  name: string;
  kind: 'check' | 'vendor';
  repoPath: string | null;
  fromNode: string | null;
  toNode: string | null;
  steps: FlowStep[];
  recurrence: Recurrence | null;
  /** May a schedule send POST, PUT, PATCH or DELETE? */
  allowWrites: boolean;
}

/** A saved flow and how it last went. */
export interface Flow extends FlowInput {
  id: Id;
  orgId: Id;
  nextRunAt: string | null;
  status: 'never' | 'passed' | 'failed';
  failuresInARow: number;
  lastRunAt: string | null;
  openTaskId: Id | null;
  createdAt: string;
}

/** One past run: nothing from the answers beyond their status. */
export interface FlowRun {
  id: Id;
  trigger: 'manual' | 'schedule';
  passed: boolean;
  steps: { name: string; status: number | null; ms: number; failures: string[] }[];
  createdAt: string;
}

/** A flow placed on the Map. `fromKey` is empty for one that only checks a part. */
export interface MapFlow {
  id: Id;
  name: string;
  kind: 'check' | 'vendor';
  status: Flow['status'];
  fromKey: string;
  toKey: string;
}

/** How an artifact is shown. */
export type ArtifactMedia = 'image' | 'video' | 'pdf' | 'document' | 'table' | 'chart' | 'diagram' | 'text' | 'file' | 'link';

/** A table ready to draw. */
export interface RichTable {
  headers: string[];
  rows: string[][];
  /** Columns holding only numbers, to align right. */
  numeric: boolean[];
  truncated: boolean;
}

/** A chart ready to draw: one vertical scale, with every height computed in Rust. */
export interface RichChart {
  kind: 'bar' | 'line';
  title: string | null;
  labels: string[];
  series: { name: string; values: (number | null)[]; heights: (number | null)[] }[];
  /** Axis marks, bottom to top, as [value, height]. */
  ticks: [number, number][];
  /** Height of zero, where bars grow from. */
  baseline: number;
}

/** One piece of a document. */
export type RichBlock =
  | { kind: 'markdown'; text: string }
  | { kind: 'table'; table: RichTable }
  | { kind: 'chart'; chart: RichChart }
  | { kind: 'diagram'; source: string }
  | { kind: 'broken'; reason: string; source: string };

/** A written company export (`rust_org_export_company`). */
export interface ExportSummary {
  path: string;
  agents: number;
  goals: number;
  projects: number;
  routines: number;
  skills: number;
  bytes: number;
}

/** Where an import goes: a new company, or an existing one with a rule for clashing names. */
export type ImportTarget = { kind: 'new'; name?: string | null } | { kind: 'existing'; orgId: string; onConflict: 'rename' | 'skip' };

/** One row of an import preview, worded by Rust. */
export interface ImportPlanItem {
  kind: 'agent' | 'goal' | 'project' | 'routine' | 'skill';
  key: string;
  name: string;
  action: 'create' | 'rename' | 'skip';
  /** The new name, for `rename`. */
  to?: string;
  note: string | null;
}

/** What an import would do (`org_core::portability::ImportPlan`). */
export interface ImportPlan {
  companyName: string;
  exportedAt: string | null;
  items: ImportPlanItem[];
  counts: Record<string, number>;
  conflicts: number;
  secretsNeeded: string[];
  appsNeeded: string[];
  reposNeeded: string[];
  notes: string[];
}

/** What an import did. */
export interface ImportReport {
  orgId: string;
  plan: ImportPlan;
  notes: string[];
}

/** One health check, worded by Rust (`org_core::doctor::Check`). */
export interface DoctorCheck {
  id: string;
  label: string;
  status: 'ok' | 'warn' | 'fail';
  detail: string;
  fix: string | null;
}

/** The engine's health report; `status` is the worst check. */
export interface DoctorReport {
  status: 'ok' | 'warn' | 'fail';
  checks: DoctorCheck[];
  checkedAt: string;
}

/** One item of Kite's data folder. */
export interface StorageItem {
  name: string;
  path: string;
  bytes: number;
  size: string;
  isDir: boolean;
}

/** Kite's data folder and its contents, biggest first. */
export interface StorageReport {
  dataDir: string;
  items: StorageItem[];
  size: string;
}

/** One local workspace folder Kite made for task checkouts. */
export interface WorkspaceFolder {
  name: string;
  path: string;
  exists: boolean;
  bytes: number;
  size: string;
}

/** Local workspace files, for Settings → Workspaces. */
export interface WorkspaceReport {
  folders: WorkspaceFolder[];
  bytes: number;
  size: string;
  /** Tasks that still remember a worktree path. */
  tasks: number;
}

/** What cleaning the workspaces removed. */
export interface WorkspaceClean {
  bytes: number;
  size: string;
  folders: number;
  tasks: number;
}

/** A backup file checked in a throwaway restored copy. */
export interface BackupCheck {
  path: string;
  restorable: boolean;
  integrity: string;
  schemaVersion: number | null;
  bytes: number;
  size: string;
  counts: [string, number][];
  tables: number;
}

/** A finished backup: the folder and each database's check. */
export interface BackupReport {
  folder: string;
  files: BackupCheck[];
  ok: boolean;
  size: string;
}

/** One text file of a skill. */
export interface SkillFile {
  path: string;
  text: string;
}

/** Where a library skill came from: made in Studio, a folder that's still there, or a folder that's gone. */
export interface SkillOrigin {
  kind: 'studio' | 'folder' | 'missing';
  path: string | null;
  /** The source folder has an update waiting. */
  changed: boolean;
}

/** A skill as Skill Studio edits it (`rust_org_open_skill`). */
export interface SkillDraft {
  skill: LibrarySkill;
  files: SkillFile[];
  /** Non-text files kept in the folder but not versioned. */
  otherFiles: string[];
  source: SkillOrigin;
}

/** One saved version of a skill, without its files. */
export interface SkillVersionMeta {
  skillId: Id;
  version: number;
  description: string | null;
  note: string | null;
  sourceHash: string | null;
  fileCount: number;
  createdBy: Actor;
  createdAt: string;
}

/** One line of a diff. */
export interface DiffLine {
  kind: 'same' | 'added' | 'removed';
  text: string;
}

/** One file's diff; `null` lines stand for skipped unchanged lines. */
export interface FileDiff {
  path: string;
  change: 'added' | 'removed' | 'changed';
  added: number;
  removed: number;
  lines: (DiffLine | null)[];
}

/** An update waiting in a skill's source folder. */
export interface SourceUpdate {
  source: SkillOrigin;
  diff: FileDiff[];
}

/** One bounded Studio test. */
export interface SkillTestRun {
  id: Id;
  orgId: Id;
  skillId: Id;
  version: number;
  agentId: Id;
  input: string;
  taskId: Id;
  status: 'running' | 'passed' | 'failed';
  output: string | null;
  error: string | null;
  createdAt: string;
  finishedAt: string | null;
}

/** A team in the catalog (`org_core::teams::TeamSummary`). */
export interface TeamSummary {
  slug: string;
  name: string;
  description: string;
  category: string;
  tags: string[];
  /** "Name (role)", manager first. */
  agents: string[];
  projects: string[];
  routines: string[];
  skills: string[];
}

/** One agent of a team, for inspecting. */
export interface TeamAgentView {
  key: string;
  name: string;
  role: string;
  title: string | null;
  reportsTo: string | null;
  provider: string;
  model: string | null;
  capabilities: string | null;
  instructions: string;
}

/** A team's full contents. */
export interface TeamDetail extends TeamSummary {
  manager: string;
  members: TeamAgentView[];
}

/** Install choices: who the team reports to and each agent's harness/model. */
export interface TeamOptions {
  reportsTo?: Id | null;
  agents?: Record<string, { provider?: string | null; model?: string | null }>;
}

/** What installing would do here. */
export interface TeamPreview {
  plan: ImportPlan;
  reportsTo: string | null;
}

/** One installed agent's setup check. */
export interface AgentReadiness {
  agentId: Id;
  name: string;
  check: AgentCheck;
}

/** What an install did; `agentIds` manager first. */
export interface TeamInstall {
  report: ImportReport;
  agentIds: Id[];
}

/** A product announcement shipped with the app. */
export interface Announcement {
  id: string;
  title: string;
  body: string;
  published: string;
  /** A Company section it points to, if any. */
  section: string | null;
}

/** An experimental flag and whether it's on for this Mac. */
export interface FlagState {
  id: string;
  label: string;
  description: string;
  stage: 'experimental' | 'dev';
  enabled: boolean;
}

/** One labelled request-card state from the interaction lab. */
export interface LabCase {
  label: string;
  interaction: Interaction;
}

/** The long-thread fixture. */
export interface LabThread {
  comments: Comment[];
  buildMs: number;
}

/** A company's quick AI services settings (`org_core::ai_services::AiSettings`). */
export interface AiSettings {
  decisionEnabled: boolean;
  decisionModel: string | null;
  decisionBackground: boolean;
  fastEnabled: boolean;
  fastModel: string | null;
}

/** One recorded decision or acknowledgement call. */
export interface AiInvocation {
  id: Id;
  orgId: Id;
  service: 'decision' | 'fast';
  feature: string;
  model: string | null;
  status: 'ok' | 'failed' | 'skipped';
  outcome: string | null;
  error: string | null;
  taskId: Id | null;
  durationMs: number;
  createdAt: string;
}

/** One conference room message. */
export interface RoomMessage {
  id: Id;
  orgId: Id;
  author: Actor;
  authorName: string;
  body: string;
  createdAt: string;
}

/** The conference room: messages (oldest first) and agents still answering. */
export interface RoomView {
  messages: RoomMessage[];
  waitingOn: string[];
}

/** Up or down on an agent's comment. */
export type FeedbackVoteValue = 'up' | 'down';

/** Which votes a report or export takes; empty = all. */
export interface FeedbackFilter {
  vote?: FeedbackVoteValue | null;
  taskId?: Id | null;
  projectId?: Id | null;
  agentId?: Id | null;
  from?: string | null;
  to?: string | null;
}

/** One vote with names. */
export interface FeedbackVote {
  id: Id;
  orgId: Id;
  taskId: Id;
  taskIdentifier: string;
  taskTitle: string;
  projectId: Id | null;
  commentId: Id;
  agentId: Id;
  agentName: string;
  runId: Id | null;
  userId: string;
  vote: FeedbackVoteValue;
  reason: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A report row: the vote and a redacted excerpt. */
export interface FeedbackRow extends FeedbackVote {
  excerpt: string;
}

/** Votes matching a filter, with totals. */
export interface FeedbackReport {
  format: string;
  up: number;
  down: number;
  downByAgent: [string, number][];
  rows: FeedbackRow[];
}

/** One redacted comment in a trace. */
export interface TraceComment {
  author: string;
  body: string;
  createdAt: string;
}

/** A vote's trace. */
export interface FeedbackTrace {
  format: string;
  vote: FeedbackVote;
  agentModel: string | null;
  agentProvider: string;
  run: { id: Id; status: string; costMicros: number; inputTokens: number; outputTokens: number; startedAt: string | null; finishedAt: string | null } | null;
  target: TraceComment;
  context: TraceComment[];
  redactions: number;
}

/** What a feedback export wrote. */
export interface FeedbackExport {
  folder: string;
  votes: number;
  traces: number;
  redactions: number;
}

/** A kite CLI login waiting for approval. */
export interface CliLogin {
  userCode: string;
  clientName: string;
  kind: 'cli' | 'assistant';
  /** For an assistant: the company it asks for. */
  orgId: Id | null;
  orgName: string | null;
  scope: 'read' | 'write';
  status: 'pending' | 'approved' | 'denied' | 'expired';
  createdAt: string;
  expiresAt: string;
}

/** A kite CLI token's record (never its value). */
export interface CliToken {
  id: Id;
  name: string;
  kind: 'cli' | 'assistant' | 'gateway';
  orgId: Id | null;
  orgName: string | null;
  scope: 'read' | 'write';
  gatewayId: Id | null;
  createdAt: string;
  lastUsedAt: string | null;
  revokedAt: string | null;
}

/** A just-connected assistant: its record, the saved profile and the config to paste. */
export interface AssistantConnected {
  connection: CliToken;
  profile: string;
  /** JSON for the assistant's MCP config (no token inside). */
  config: string;
}

/** A reusable list of app actions. */
export interface ToolProfile {
  id: Id;
  orgId: Id;
  name: string;
  actions: string[];
  gateways: number;
  createdAt: string;
  updatedAt: string;
}

/** An MCP endpoint backed by one profile. */
export interface ToolGateway {
  id: Id;
  orgId: Id;
  name: string;
  profileId: Id;
  profileName: string;
  actions: string[];
  enabled: boolean;
  clients: number;
  createdAt: string;
}

/** One listing or call at a gateway. */
export interface GatewayActivity {
  id: Id;
  gatewayId: Id;
  client: string | null;
  kind: 'discover' | 'call';
  action: string | null;
  ok: boolean;
  error: string | null;
  durationMs: number;
  createdAt: string;
}

/** An SSH target's details. */
export interface SshTarget {
  host: string;
  user?: string | null;
  port?: number | null;
  remoteDir?: string | null;
  /** Sandbox only: the OCI image reference. */
  image?: string | null;
}

/** What a probe found. */
export interface ProbeResult {
  reachable: boolean;
  os: string | null;
  arch: string | null;
  git: string | null;
  agentCli: string | null;
  /** Sandbox only: the image repo digest Docker reported. */
  imageDigest: string | null;
  problems: string[];
}

/** A saved execution environment. */
export interface ExecEnvironment {
  id: Id;
  orgId: Id;
  name: string;
  kind: 'local' | 'ssh' | 'sandbox';
  target: SshTarget;
  lastProbe: ProbeResult | null;
  probedAt: string | null;
  assigned: string[];
  createdAt: string;
}

/** This Mac or a saved environment, with what it can do. */
export interface EnvironmentView {
  environment: ExecEnvironment | null;
  name: string;
  kind: 'local' | 'ssh' | 'sandbox';
  capabilities: { runsAgents: boolean; gitWorktrees: boolean; kiteTools: boolean; secrets: boolean; notes: string[] };
}

/** A company's OTLP destination. */
export interface ObservabilitySettings {
  enabled: boolean;
  endpoint: string;
  protocol: 'httpProtobuf' | 'httpJson' | 'grpc';
  headersSecret: string | null;
  includePrompts: boolean;
}

/** The prompt-injection guard's settings. */
export interface GuardSettings {
  mode: 'off' | 'warn' | 'block';
  useClassifier: boolean;
}

/** The company's OS sandbox switch for agent runs (org_core::sandbox). */
export interface SandboxSettings {
  enabled: boolean;
}

/** The company's automation switch (`rust_org_automation`). Off by default. */
export interface AutomationSettings {
  autoAccept: boolean;
}

/** One guard detection. */
export interface GuardEvent {
  id: Id;
  source: string;
  findings: string[];
  action: 'warned' | 'blocked' | 'cleared';
  agentId: Id | null;
  taskId: Id | null;
  createdAt: string;
}

/** A vault read check (never the value). */
export interface VaultCheck {
  ok: boolean;
  length: number;
  error: string | null;
}

/** A task's workspace service. */
export interface WorkspaceService {
  id: Id;
  orgId: Id;
  taskId: Id;
  name: string;
  command: string;
  status: 'running' | 'stopped' | 'exited' | 'failed';
  handle: string | null;
  url: string | null;
  exitDetail: string | null;
  startedAt: string;
  stoppedAt: string | null;
}

/** One agent harness on this Mac. */
export interface RuntimeStatus {
  provider: string;
  name: string;
  installed: boolean;
  path: string | null;
  version: string | null;
  verified: boolean | null;
  install: string | null;
  signIn: string | null;
  minVersion: string | null;
  docs: string | null;
  adapterVerified: boolean;
}

/** How a webhook delivery proves itself (`org_core::webhooks::WebhookSigning`). */
export type WebhookSigning = 'bearer' | 'hmac' | 'github';

/** A routine webhook with its URL (null until the listener is up). The secret is never here. */
export interface RoutineWebhook {
  id: Id;
  orgId: Id;
  routineId: Id;
  label: string;
  publicId: string;
  signing: WebhookSigning;
  replayWindowSecs: number;
  enabled: boolean;
  secretVersion: number;
  lastDeliveryAt: string | null;
  /** received | rejected | replayed | inactive */
  lastDeliveryStatus: string | null;
  createdAt: string;
  rotatedAt: string | null;
  url: string | null;
  /** How to call it, from Rust. */
  how: string;
}

/** Create / rotate answer: the secret is shown this once. */
export interface WebhookSecret {
  view: RoutineWebhook;
  secret: string;
}

/** A skill found in a git source's checkout. */
export interface SourceSkill {
  name: string;
  description: string | null;
  /** The folder Import takes. */
  folder: string;
  /** Path inside the repository. */
  path: string;
  imported: boolean;
}

/** A git skill source (`org_engine::skill_sources`). */
export interface SkillSourceView {
  id: Id;
  orgId: Id;
  url: string;
  gitRef: string | null;
  commitSha: string | null;
  lastCheckedAt: string | null;
  lastError: string | null;
  createdAt: string;
  skills: SourceSkill[];
}

/** How a pool picks an account. */
export type PoolMode = 'round_robin' | 'usage_aware';

/** One account in a pool, with an optional model. */
export interface PoolMember {
  accountId: string;
  model: string | null;
}

/** A pool's settings (`org_core::account_pools::PoolConfig`). */
export interface PoolConfig {
  name: string;
  mode: PoolMode;
  thresholdPercent: number;
  members: PoolMember[];
}

/** A saved pool with the agents bound to it. */
export interface AccountPool extends PoolConfig {
  id: Id;
  orgId: Id;
  lastMember: string | null;
  agentIds: Id[];
  createdAt: string;
  updatedAt: string;
}

/** The agent that owns a repository, as the repo list shows it (`org_engine::repo_agents::RepoOwner`). */
export interface RepoOwner {
  agentId: Id;
  name: string;
  status: AgentStatus;
}

/** One git repository found in a project's folder (`org_engine::repo_agents::ProjectRepo`). */
export interface ProjectRepo {
  /** Path relative to the project folder; `.` = the folder itself. */
  repo: string;
  label: string;
  path: string;
  owner: RepoOwner | null;
}

/** A project's repositories, ready to list (`org_engine::repo_agents::ProjectRepos`). */
export interface ProjectRepos {
  projectId: Id;
  projectName: string;
  folder: string | null;
  repos: ProjectRepo[];
  /** Why there's nothing to list. */
  note: string | null;
}

/** What crafting a repo agent takes (`org_engine::repo_agents::CreateRepoAgent`). */
export interface CreateRepoAgent {
  orgId: Id;
  projectId: Id;
  repo: string;
  name: string;
  title?: string | null;
  provider: string;
  model?: string | null;
  effort?: string | null;
  autonomy?: number | null;
  reportsTo?: Id | null;
  /** What it's especially for; added to its capabilities line. */
  focus?: string | null;
  /** Extra standing instructions. */
  instructions?: string | null;
  /** Create the study task (read the repo, write the first knowledge). */
  study: boolean;
  /** Resume it right away. */
  start: boolean;
}

/** One kind of agent memory (`org_core::agent_memory::MemoryKind`), each its own `.md` file. */
export type MemoryKind = 'notes' | 'repoKnowledge';

/** One memory file of an agent (`org_engine::agent_memory::MemoryFile`). */
export interface MemoryFile {
  kind: MemoryKind;
  label: string;
  about: string;
  /** `notes.md` / `repo-knowledge.md`. */
  fileName: string;
  /** Absolute path on this Mac; `null` when memory files are off. */
  path: string | null;
  body: string;
  chars: number;
  limit: number;
  updatedAt: string | null;
  updatedBy: string | null;
  /** The agent tool that rewrites it. */
  tool: string;
  /** Why the file and the stored memory differ (an outside edit over the cap, a failed write). */
  problem: string | null;
}

/** An agent's memory folder and files (`org_engine::agent_memory::AgentMemory`). */
export interface AgentMemory {
  agentId: Id;
  agentName: string;
  /** `<app data>/org/memory/<org>/<agent>`; `null` when memory files are off. */
  folder: string | null;
  repoAgent: boolean;
  /** Repo knowledge first (repo agents), then running notes. */
  files: MemoryFile[];
}

/** A repo agent's repository and knowledge (`org_engine::repo_agents::RepoAgentView`). */
export interface RepoAgentView {
  agentId: Id;
  agentName: string;
  projectId: Id;
  projectName: string;
  repo: string;
  label: string;
  path: string | null;
  /** False when the folder is gone or isn't a git repository. */
  present: boolean;
  knowledge: string;
  knowledgeChars: number;
  knowledgeLimit: number;
  knowledgeCommit: string | null;
  knowledgeUpdatedAt: string | null;
  knowledgeUpdatedBy: string | null;
  /** Commits on HEAD since the knowledge was written. */
  commitsSince: number | null;
  studyTaskId: Id | null;
}
