// IPC wrappers for the org engine (Home / Inbox / Work / Team / Ledger).
// One `invoke` per command in app/src-tauri/src/org.rs, which forwards to
// the Tauri-free crates in ../org. Errors arrive as `OrgError` objects
// ({ kind, message }) — show `orgErrorMessage(e)`.

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { Recurrence } from '../types/agent';
import type {
  AccountPool,
  CreateRepoAgent,
  ProjectRepos,
  RepoAgentView,
  AgentMemory,
  MemoryKind,
  PoolConfig,
  SkillSourceView,
  RoutineWebhook,
  WebhookSecret,
  WebhookSigning,
  DiagramScene,
  DiagramLink,
  ScenePreview,
  InboxTasksView,
  InboxView,
  OfficeView,
  SnoozePreset,
  AgentCheck,
  NavLink,
  NavLinks,
  OrgPatch,
  Channel,
  ChannelMessage,
  ChannelPatch,
  ChannelProviderInfo,
  ChannelSender,
  NewChannel,
  PollReport,
  SenderStatus,
  WorktreeEntry,
  WorktreeFile,
  WorktreeStatus,
  TaskHold,
  TreeMode,
  TreePreview,
  RichBlock,
  Flow,
  FlowInput,
  FlowRun,
  ActionPolicy,
  AppConnection,
  AppSetup,
  ConnectorsView,
  Case,
  CaseDetail,
  CasePatch,
  CaseQuery,
  CaseRow,
  CardInput,
  CardUpdate,
  NewCase,
  StatusCard,
  FirstRunProposal,
  CompanyBlueprint,
  TemplateChoice,
  TemplateView,
  FirstRunState,
  StarterAgent,
  MapChange,
  Finding,
  MapView,
  MapBuild,
  MapBuildsView,
  TourStop,
  ScanReport,
  GoalStatus,
  AskOutcome,
  AutonomySuggestion,
  Brief,
  BriefSettings,
  FirstWinView,
  SentBrief,
  GoalRow,
  PlanItem,
  ChatHandoff,
  ChatSummary,
  ChatView,
  AgentSkillMode,
  AgentSkillPolicy,
  LibrarySkill,
  SkillCatalog,
  AgentApiKey,
  Binding,
  BindingTarget,
  CreatedApiKey,
  NewBinding,
  Secret,
  UserSecretDefinition,
  OrgNotification,
  SearchQuery,
  SearchResults,
  SidebarChange,
  SidebarPrefs,
  TaskView,
  TaskViewFilter,
  TaskViewPrefs,
  NewSprint,
  Sprint,
  SprintPatch,
  SprintProgress,
  Agent,
  AgentPatch,
  AgentRevision,
  Approval,
  ApprovalComment,
  BudgetIncident,
  BudgetLine,
  BudgetPolicy,
  BudgetScope,
  Comment,
  Commentary,
  CreatedTask,
  Dashboard,
  Decided,
  DiligencePack,
  Goal,
  Hired,
  Id,
  Interaction,
  InteractionResponse,
  LedgerPage,
  LedgerQuery,
  Money,
  NewAgent,
  NewGoal,
  NewOrg,
  NewProject,
  NewTask,
  Org,
  ExportSummary,
  SkillDraft,
  CliLogin,
  EnvironmentView,
  ExecEnvironment,
  SshTarget,
  ProbeResult,
  ObservabilitySettings,
  GuardSettings,
  SandboxSettings,
  AutomationSettings,
  GuardEvent,
  VaultCheck,
  WorkspaceService,
  RuntimeStatus,
  ToolProfile,
  ToolGateway,
  GatewayActivity,
  AssistantConnected,
  CliToken,
  FeedbackVoteValue,
  FeedbackFilter,
  FeedbackVote,
  FeedbackReport,
  FeedbackTrace,
  FeedbackExport,
  RoomView,
  RoomMessage,
  AiSettings,
  AiInvocation,
  Announcement,
  FlagState,
  LabCase,
  LabThread,
  TeamSummary,
  TeamDetail,
  TeamOptions,
  TeamPreview,
  TeamInstall,
  AgentReadiness,
  SkillFile,
  SkillVersionMeta,
  FileDiff,
  SourceUpdate,
  SkillTestRun,
  DoctorReport,
  StorageReport,
  WorkspaceReport,
  WorkspaceClean,
  BackupReport,
  BackupCheck,
  ImportPlan,
  ImportReport,
  ImportTarget,
  OrgEvent,
  PolicyRule,
  RecoveryAction,
  AnnotationThread,
  ArtifactQuery,
  ArtifactStack,
  Attachment,
  AttachmentPreview,
  Document,
  DocumentInput,
  DocumentRevision,
  WorkProduct,
  Routine,
  RoutineDef,
  RoutineRevision,
  RoutineRun,
  RoutineStatus,
  RoutineVariable,
  SchedulePreview,
  ResolvedInteraction,
  QueuedMessage,
  Sent,
  TaskQueue,
  Project,
  ProjectIntel,
  CodegraphHit,
  CodeGraphView,
  CodegraphProgress,
  RuntimeUsage,
  DownloadProgress,
  ProjectStatus,
  Plugin,
  PluginPageView,
  ManagedAgentProfile,
  ManagedAgentSetup,
  ResultSummary,
  SetupItem,
  Run,
  SpendRow,
  Subscription,
  NewSubscription,
  SubscriptionStatus,
  Task,
  TaskPage,
  TaskPatch,
  TaskQuery,
  TaskStatus,
  TimelineDay,
  TreeNode,
} from '../types/org';

/** A button Rust suggests under an error (`org_core::ErrorFix`). */
export type ErrorFix = 'openDiagnostics' | 'openAgentSettings';

/** Fix and raw engine text for each plain sentence handed out, so `ErrorNote` can show them from the string alone. */
const explained = new Map<string, { fix: ErrorFix | null; raw: string }>();

/** What `orgErrorMessage` recorded for `text`: Rust's fix button, if any, and the raw engine message (for a details tooltip). */
export function errorDetails(text: string): { fix: ErrorFix | null; raw: string } | undefined {
  return explained.get(text);
}

/**
 * Readable text for anything a command threw. An `OrgError` carries Rust's
 * `plain` sentence (`OrgError::plain`: no SQLite or OS text), which wins over
 * the raw `message`; its `fix` is remembered for `ErrorNote`.
 */
export function orgErrorMessage(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e && typeof e === 'object') {
    const o = e as { message?: string; what?: string; kind?: string; plain?: string; fix?: ErrorFix | null };
    const raw = o.message ?? (o.kind === 'notFound' && o.what ? `${o.what} not found` : '');
    if (o.plain) {
      if (explained.size > 200) explained.clear();
      explained.set(o.plain, { fix: o.fix ?? null, raw });
      return o.plain;
    }
    if (raw) return raw;
  }
  return 'Something went wrong';
}

/** Listen for `org:changed` (what changed: agent, task, run or org). Resolves to the unlisten function. */
export const onOrgChanged = (cb: (e: OrgEvent) => void): Promise<UnlistenFn> =>
  listen<OrgEvent>('org:changed', (e) => cb(e.payload));

/** Listen for `org:notification` (Rust already decided the Board should hear it). Resolves to the unlisten function. */
export const onOrgNotification = (cb: (n: OrgNotification) => void): Promise<UnlistenFn> =>
  listen<OrgNotification>('org:notification', (e) => cb(e.payload));
/** Tell Rust the window is listening (call after `onOrgNotification` resolves): returns the
 *  notifications held since launch, oldest first; later ones arrive as events. */
export const orgNotificationsReady = () => invoke<OrgNotification[]>('rust_org_notifications_ready');

// Orgs
/** A task's documents, by key. */
export const listDocuments = (taskId: Id) => invoke<Document[]>('rust_org_documents', { taskId });
/** One document at its latest revision. */
export const getDocument = (documentId: Id) => invoke<Document>('rust_org_document', { documentId });
/** Create or save a document (`baseRevision` = the revision being edited; a stale one is refused). */
export const putDocument = (taskId: Id, input: DocumentInput) => invoke<Document>('rust_org_put_document', { taskId, input });
/** Every saved version, newest first. */
export const documentRevisions = (documentId: Id) => invoke<DocumentRevision[]>('rust_org_document_revisions', { documentId });
/** Restore an older revision (saved as a new one). */
export const restoreDocumentRevision = (documentId: Id, revision: number) => invoke<Document>('rust_org_restore_document_revision', { documentId, revision });
/** A document's comment threads, open first. */
export const listAnnotations = (documentId: Id) => invoke<AnnotationThread[]>('rust_org_annotations', { documentId });
/** Comment on the quote at `[from, to)` (code points) of `revision`. */
export const createAnnotation = (documentId: Id, revision: number, from: number, to: number, body: string) =>
  invoke<AnnotationThread>('rust_org_create_annotation', { documentId, revision, from, to, body });
/** Reply on a comment thread (reopens it if resolved). */
export const replyAnnotation = (threadId: Id, body: string) => invoke<AnnotationThread>('rust_org_reply_annotation', { threadId, body });
/** Resolve or reopen a comment thread. */
export const setAnnotationResolved = (threadId: Id, resolved: boolean) => invoke<AnnotationThread>('rust_org_set_annotation_resolved', { threadId, resolved });
/** A task's attachments. */
export const listAttachments = (taskId: Id) => invoke<Attachment[]>('rust_org_attachments', { taskId });
/** Attach a file (path from the file dialog) to a task. */
export const attachFile = (taskId: Id, path: string) => invoke<Attachment>('rust_org_attach_file', { taskId, path });
/** Attach image bytes that didn't come from disk (a pasted screenshot), base64-encoded. */
export const attachImageData = (taskId: Id, fileName: string, data: string) => invoke<Attachment>('rust_org_attach_image_data', { taskId, fileName, data });
/** Upload a Markdown file as a versioned task document. */
export const uploadDocument = (taskId: Id, path: string) => invoke<Document>('rust_org_upload_document', { taskId, path });
/** Text or image preview of an attachment (or why there is none). */
export const attachmentPreview = (orgId: Id, attachmentId: Id) => invoke<AttachmentPreview>('rust_org_attachment_preview', { orgId, attachmentId });
/** Save an attachment to `dest` (from the save dialog). */
export const saveAttachment = (orgId: Id, attachmentId: Id, dest: string) => invoke<void>('rust_org_save_attachment', { orgId, attachmentId, dest });
/** A task's work products (branch, merge, links). */
export const listWorkProducts = (taskId: Id) => invoke<WorkProduct[]>('rust_org_work_products', { taskId });
/** Record a link work product on a task. */
export const addWorkProduct = (taskId: Id, title: string, url: string, summary?: string) =>
  invoke<WorkProduct>('rust_org_add_work_product', { taskId, title, url, summary: summary ?? null });
/** Work → Artifacts: one stack per task, filtered by kind or text. */
export const listArtifacts = (query: ArtifactQuery) => invoke<ArtifactStack[]>('rust_org_artifacts', { query });

/** Every org (the switcher). */
export const listOrgs = () => invoke<Org[]>('rust_org_list');
/** Create an org. */
export const createOrg = (org: NewOrg) => invoke<Org>('rust_org_create', { org });
/** Brain designs a company (name, mission, outputs, roster, first goal) from a brief. */
export const designCompany = (brief: string) => invoke<CompanyBlueprint>('rust_org_design_company', { brief });
/** Home numbers (counts, spend, budget state, what needs you). */
export const orgDashboard = (orgId: Id) => invoke<Dashboard>('rust_org_dashboard', { orgId });

// Agents
/** The org's agents. */
export const listAgents = (orgId: Id) => invoke<Agent[]>('rust_org_agents', { orgId });
/** Hire an agent (Board hires start paused). */
export const hireAgent = (agent: NewAgent) => invoke<Hired>('rust_org_hire', { agent });
/** Change an agent's setup (saved as a revision). */
export const updateAgent = (agentId: Id, patch: AgentPatch) => invoke<Agent>('rust_org_update_agent', { agentId, patch });
/** Pause an agent; a running turn is stopped. */
export const pauseAgent = (agentId: Id, reason?: string) => invoke<Agent>('rust_org_pause_agent', { agentId, reason: reason ?? null });
/** Resume a paused or errored agent. */
export const resumeAgent = (agentId: Id) => invoke<Agent>('rust_org_resume_agent', { agentId });
/** Terminate an agent (irreversible). */
export const terminateAgent = (agentId: Id) => invoke<Agent>('rust_org_terminate_agent', { agentId });
/** The kill switch: pause every agent in the org. Returns how many. */
export const pauseAll = (orgId: Id) => invoke<number>('rust_org_pause_all', { orgId });
/** The reporting tree. */
export const orgChart = (orgId: Id) => invoke<TreeNode[]>('rust_org_chart', { orgId });
/** "Finish setup" checklist. */
export const agentSetup = (agentId: Id) => invoke<SetupItem[]>('rust_org_agent_setup', { agentId });
/** An agent's setup history. */
export const agentRevisions = (agentId: Id) => invoke<AgentRevision[]>('rust_org_agent_revisions', { agentId });
/** Restore an earlier setup (saved as a new revision). */
export const restoreRevision = (revisionId: Id) => invoke<Agent>('rust_org_restore_revision', { revisionId });
/** An agent's "always allow" rules. */
export const policyRules = (agentId: Id) => invoke<PolicyRule[]>('rust_org_policy_rules', { agentId });
/** Delete an "always allow" rule. */
export const removePolicyRule = (ruleId: Id, agentId: Id) => invoke<void>('rust_org_remove_policy_rule', { ruleId, agentId });
/** "Run now": look for work immediately. */
export const runNow = () => invoke<void>('rust_org_run_now');

// Goals and projects
/** The org's goals. */
export const listGoals = (orgId: Id) => invoke<Goal[]>('rust_org_goals', { orgId });
/** Create a goal. */
export const createGoal = (goal: NewGoal) => invoke<Goal>('rust_org_create_goal', { goal });
/** The org's projects. */
export const listProjects = (orgId: Id) => invoke<Project[]>('rust_org_projects', { orgId });
/** Per-project code-intelligence coverage: mapped, parsed, semantic. */
export const projectIntel = (orgId: Id) => invoke<ProjectIntel[]>('rust_org_project_intel', { orgId });
/** Hybrid semantic search over a project's indexed code. */
export const codegraphSearch = (orgId: Id, query: string, repo?: string, limit?: number) =>
  invoke<CodegraphHit[]>('rust_org_codegraph_search', { orgId, query, repo: repo ?? null, limit: limit ?? null });
/** A bounded codebase graph for one repository. */
export const codegraphGraph = (orgId: Id, repo: string | undefined, mode: 'files' | 'symbols', focus?: string, limit?: number) =>
  invoke<CodeGraphView>('rust_org_codegraph_graph', { orgId, repo: repo ?? null, mode, focus: focus ?? null, limit: limit ?? null });
/** Live scan progress for the Code page loader. */
export const codegraphProgress = (orgId: Id) => invoke<CodegraphProgress>('rust_org_codegraph_progress', { orgId });
/** CPU/memory use of Kite's local runtime (indexing + embeddings). */
export const runtimeUsage = () => invoke<RuntimeUsage>('rust_org_runtime_usage');
/** First-launch ONNX runtime/model download progress. */
export const codegraphDownload = () => invoke<DownloadProgress>('rust_org_codegraph_download');
/** Delete a project and its project-only work, Map rows and code graph. */
export const deleteProject = (orgId: Id, projectId: Id) => invoke<number>('rust_org_delete_project', { orgId, projectId });
/** Create a project. */
export const createProject = (project: NewProject) => invoke<Project>('rust_org_create_project', { project });
/** Change a project's name, status, lead, goal, repository, instructions or target date. */
export const updateProject = (projectId: Id, patch: { name?: string; description?: string | null; status?: ProjectStatus; leadAgentId?: Id | null; goalId?: Id | null; repoPath?: string | null; instructions?: string | null }) =>
  invoke<Project>('rust_org_update_project', { projectId, patch });
/** Archive or restore a project (archived projects start no work). */
export const setProjectArchived = (projectId: Id, archived: boolean) => invoke<Project>('rust_org_set_project_archived', { projectId, archived });

// Tasks
/** A page of tasks (filters, keyset paging). */
export const listTasks = (query: TaskQuery) => invoke<TaskPage>('rust_org_tasks', { query });
/** One task. */
export const getTask = (taskId: Id) => invoke<Task>('rust_org_task', { taskId });
/** Create a task (replays a repeated idempotency key). */
export const createTask = (task: NewTask) => invoke<CreatedTask>('rust_org_create_task', { task });
/** Change a task's fields. */
export const updateTask = (taskId: Id, patch: TaskPatch) => invoke<CreatedTask>('rust_org_update_task', { taskId, patch });
/** Move a task through its status machine (`expectedVersion` guards stale views). */
export const transitionTask = (taskId: Id, to: TaskStatus, expectedVersion?: number) =>
  invoke<Task>('rust_org_transition_task', { taskId, to, expectedVersion: expectedVersion ?? null });
/** A task's thread, oldest first. */
export const listComments = (taskId: Id) => invoke<Comment[]>('rust_org_comments', { taskId });
/** Post on a task's thread now (the composer uses `sendMessage`, which queues while a run is live). */
export const addComment = (taskId: Id, body: string) => invoke<Comment>('rust_org_add_comment', { taskId, body });
/** Delete a comment the Board wrote (authors only). */
export const deleteComment = (commentId: Id) => invoke<void>('rust_org_delete_comment', { commentId });
/** Unfinished tasks this one waits for. */
export const openBlockers = (taskId: Id) => invoke<Task[]>('rust_org_open_blockers', { taskId });
/** Make `taskId` wait for `blockedBy` (no cycles, same company). */
export const addBlocker = (taskId: Id, blockedBy: Id) => invoke<void>('rust_org_add_blocker', { taskId, blockedBy });
/** Remove a dependency. */
export const removeBlocker = (taskId: Id, blockedBy: Id) => invoke<void>('rust_org_remove_blocker', { taskId, blockedBy });
/** Result card: the task, its diff stat and workspace. */
export const taskResult = (taskId: Id) => invoke<ResultSummary>('rust_org_result', { taskId });
/** Accept a result: merge the worktree and mark the task done. */
export const acceptResult = (taskId: Id) => invoke<Task>('rust_org_accept', { taskId });
/** Send a result back with a note; the agent continues in the same chat. */
export const sendBack = (taskId: Id, note: string) => invoke<Task>('rust_org_send_back', { taskId, note });
/** Throw a result away and cancel the task. */
export const discardResult = (taskId: Id) => invoke<Task>('rust_org_discard', { taskId });

// Approvals (Inbox)
/** Approvals (only open ones with `openOnly`). */
export const listApprovals = (orgId: Id, openOnly: boolean) => invoke<Approval[]>('rust_org_approvals', { orgId, openOnly });
/** `decision`: `approve` | `reject`. `alwaysAllow` saves a policy rule (tool-call approvals only). */
/** Ask the requester to revise an approval. */
export const requestRevision = (approvalId: Id, note?: string) => invoke<Approval>('rust_org_request_revision', { approvalId, note: note ?? null });
/** Put a revised approval back in the queue. */
export const resubmitApproval = (approvalId: Id) => invoke<Approval>('rust_org_resubmit_approval', { approvalId });
/** An approval's discussion, oldest first. */
export const approvalComments = (approvalId: Id) => invoke<ApprovalComment[]>('rust_org_approval_comments', { approvalId });
/** Add to an approval's discussion. */
export const commentApproval = (approvalId: Id, body: string) => invoke<ApprovalComment>('rust_org_comment_approval', { approvalId, body });
/** Approve or reject an approval, with an optional note and an always-allow rule. */
export const decideApproval = (approvalId: Id, decision: 'approve' | 'reject', note?: string, alwaysAllow?: boolean) =>
  invoke<Decided>('rust_org_decide', { approvalId, decision, note: note ?? null, alwaysAllow: alwaysAllow ?? false });

// Budgets and spend
/** Set a monthly budget on the org, an agent or a project. */
export const setBudget = (orgId: Id, scope: BudgetScope, scopeId: Id, amount: Money, warnPercent?: number, hardStop?: boolean) =>
  invoke<BudgetPolicy>('rust_org_set_budget', { orgId, scope, scopeId, input: { amount, warnPercent: warnPercent ?? null, hardStop: hardStop ?? null } });
/** Budgets with this month's spend. */
export const listBudgets = (orgId: Id) => invoke<BudgetLine[]>('rust_org_budgets', { orgId });
/** Budget incidents (only unresolved ones with `openOnly`). */
export const listIncidents = (orgId: Id, openOnly: boolean) => invoke<BudgetIncident[]>('rust_org_incidents', { orgId, openOnly });
/** Resolve an incident, optionally raising the limit; agents it paused resume. */
export const resolveIncident = (incidentId: Id, raiseTo?: Money) =>
  invoke<BudgetIncident>('rust_org_resolve_incident', { incidentId, raiseTo: raiseTo ?? null });
/** This month's spend grouped by `dimension` (`code` = billing code, `billing` = API vs plan). */
export const spendBy = (orgId: Id, dimension: 'agent' | 'project' | 'task' | 'model' | 'goal' | 'code' | 'billing') =>
  invoke<SpendRow[]>('rust_org_spend_by', { orgId, dimension });
/** A company's Managed Agent profiles. */
export const listManagedAgentProfiles = (orgId: Id) => invoke<ManagedAgentProfile[]>('rust_org_managed_agent_profiles', { orgId });
/** Probe, create or adopt a Managed Agent profile. */
export const setupManagedAgent = (input: ManagedAgentSetup) => invoke<ManagedAgentProfile>('rust_org_setup_managed_agent', { input });

/** Installed local plugins. */
export const listPlugins = () => invoke<Plugin[]>('rust_org_plugins');
/** Install a local plugin folder (reads and validates `plugin.json`). */
export const installPlugin = (path: string) => invoke<Plugin>('rust_org_install_plugin', { path });
/** Enable or disable a plugin. */
export const setPluginEnabled = (id: Id, enabled: boolean) => invoke<Plugin>('rust_org_set_plugin_enabled', { id, enabled });
/** Remove a plugin and its configuration. */
export const removePlugin = (id: Id) => invoke<void>('rust_org_remove_plugin', { id });
/** A company's saved configuration for a plugin. */
export const pluginConfig = (pluginId: Id, orgId: Id) => invoke<Record<string, unknown>>('rust_org_plugin_config', { pluginId, orgId });
/** Validate and save a company's configuration for a plugin. */
export const setPluginConfig = (pluginId: Id, orgId: Id, config: Record<string, unknown>) => invoke<void>('rust_org_set_plugin_config', { pluginId, orgId, config });
/** A contributed page's text. */
export const pluginPage = (pluginId: Id, key: string) => invoke<PluginPageView>('rust_org_plugin_page', { pluginId, key });

/** A company's paid accounts/seats, separate from per-token spend. */
export const listSubscriptions = (orgId: Id) => invoke<Subscription[]>('rust_org_subscriptions', { orgId });
/** Add or edit a subscription (Board only). */
export const saveSubscription = (subscription: NewSubscription) => invoke<Subscription>('rust_org_save_subscription', { subscription });
/** End, exclude or reactivate a subscription (Board only). */
export const setSubscriptionStatus = (id: Id, status: SubscriptionStatus) => invoke<Subscription>('rust_org_set_subscription_status', { id, status });
/** Link a duplicate record to the subscription it duplicates, or clear it (Board only). */
export const linkSubscription = (id: Id, linkedTo: Id | null) => invoke<Subscription>('rust_org_link_subscription', { id, linkedTo });

// Ledger and runs
/** A page of the Ledger. */
export const ledger = (query: LedgerQuery) => invoke<LedgerPage>('rust_org_ledger', { query });
/** The Ledger as CSV (formula-safe). */
export const ledgerCsv = (query: LedgerQuery) => invoke<string>('rust_org_ledger_csv', { query });
/** Generate the org's Markdown Diligence Pack (no model call). */
export const diligencePack = (orgId: Id, ledgerLimit = 200) => invoke<DiligencePack>('rust_org_diligence_pack', { orgId, ledgerLimit });
/** Runs matching the query. */
export const listRuns = (orgId: Id, opts: { agentId?: Id; taskId?: Id; statuses?: string[]; limit?: number } = {}) =>
  invoke<Run[]>('rust_org_runs', { query: { orgId, ...opts } });
/** Audit → Commentary (agents' suggestions and complaints). */
export const listCommentary = (orgId: Id, opts: { kind?: 'complaint' | 'suggestion'; agentId?: Id; search?: string } = {}) =>
  invoke<Commentary[]>('rust_org_commentary', { query: { orgId, ...opts } });
/** Days in the viewer's time zone. */
export const timeline = (orgId: Id, days = 30) =>
  invoke<TimelineDay[]>('rust_org_timeline', { orgId, days, utcOffsetMinutes: -new Date().getTimezoneOffset() });
/** Recoveries: all open ones, or only those the Board owns (Inbox). */
export const listRecoveries = (orgId: Id, boardOnly: boolean) => invoke<RecoveryAction[]>('rust_org_recoveries', { orgId, boardOnly });
/** The task's open recovery, if any. */
export const taskRecovery = (taskId: Id) => invoke<RecoveryAction | null>('rust_org_task_recovery', { taskId });
/** Retry now with a fresh attempt budget. `checked`: the Board looked at an uncertain tool call's effects. */
export const retryRecovery = (actionId: Id, checked: boolean) => invoke<RecoveryAction>('rust_org_retry_recovery', { actionId, checked });
/** Inbox → Questions: open requests (dismissed ones only when asked for). */
export const listInteractions = (orgId: Id, includeDismissed: boolean) => invoke<Interaction[]>('rust_org_interactions', { orgId, includeDismissed });
/** Every request on a task, oldest first (the thread shows settled ones too). */
export const taskInteractions = (taskId: Id) => invoke<Interaction[]>('rust_org_task_interactions', { taskId });
/** Answer, accept or decline: `{action: "answer", answers}` | `{action: "accept", selected}` | `{action: "reject", reason}`. Settles once; a repeat of the same answer replays. */
export const resolveInteraction = (interactionId: Id, response: InteractionResponse) =>
  invoke<ResolvedInteraction>('rust_org_resolve_interaction', { interactionId, response });
/** Dismiss (hide from the Inbox, not an answer) or reopen. */
export const setInteractionDismissed = (interactionId: Id, dismissed: boolean) =>
  invoke<Interaction>('rust_org_set_interaction_dismissed', { interactionId, dismissed });
/** Task composer: queued behind a live run, or a comment now when nothing runs. */
export const sendMessage = (taskId: Id, body: string) => invoke<Sent>('rust_org_send_message', { taskId, body });
/** Waiting follow-ups, why they wait, and whether steer / interrupt are available. */
export const taskQueue = (taskId: Id) => invoke<TaskQueue>('rust_org_task_queue', { taskId });
/** Edit a queued message. */
export const editMessage = (messageId: Id, body: string, expectedRevision: number) =>
  invoke<QueuedMessage>('rust_org_edit_message', { messageId, body, expectedRevision });
/** Discard a queued message. */
export const discardMessage = (messageId: Id, expectedRevision: number) => invoke<QueuedMessage>('rust_org_discard_message', { messageId, expectedRevision });
/** `ids` = every still-queued message, in the new order. */
export const reorderMessages = (taskId: Id, ids: Id[]) => invoke<QueuedMessage[]>('rust_org_reorder_messages', { taskId, ids });
/** Send a queued message into the live turn (when the agent's CLI supports it). */
export const steerMessage = (messageId: Id, expectedRevision: number) => invoke<QueuedMessage>('rust_org_steer_message', { messageId, expectedRevision });
/** Stop the task's live turn (not a pause); the queue goes out with the next run. */
export const interruptTask = (taskId: Id) => invoke<void>('rust_org_interrupt_task', { taskId });
/** Work → Routines list (archived ones only when asked for). */
export const listRoutines = (orgId: Id, includeArchived: boolean) => invoke<Routine[]>('rust_org_routines', { orgId, includeArchived });
/** One routine with its schedules and latest run. */
export const getRoutine = (routineId: Id) => invoke<Routine>('rust_org_routine', { routineId });
/** Create a routine (variables are synced to its `{{placeholders}}`). */
export const createRoutine = (orgId: Id, def: RoutineDef) => invoke<Routine>('rust_org_create_routine', { orgId, def });
/** Save a routine as its next revision (`expectedRevision` guards a stale editor). */
export const updateRoutine = (routineId: Id, def: RoutineDef, expectedRevision: number) =>
  invoke<Routine>('rust_org_update_routine', { routineId, def, expectedRevision });
/** Activate, pause or archive. */
export const setRoutineStatus = (routineId: Id, status: RoutineStatus) => invoke<Routine>('rust_org_set_routine_status', { routineId, status });
/** Saved versions, newest first. */
export const routineRevisions = (routineId: Id) => invoke<RoutineRevision[]>('rust_org_routine_revisions', { routineId });
/** Restore an older revision (saved as a new one). */
export const restoreRoutineRevision = (routineId: Id, revision: number) => invoke<Routine>('rust_org_restore_routine_revision', { routineId, revision });
/** Add a schedule. */
export const addRoutineTrigger = (routineId: Id, recurrence: Recurrence, label?: string) =>
  invoke<Routine>('rust_org_add_routine_trigger', { routineId, recurrence, label: label ?? null });
/** Enable, disable or change a schedule. */
export const updateRoutineTrigger = (triggerId: Id, enabled: boolean | null, recurrence: Recurrence | null) =>
  invoke<Routine>('rust_org_update_routine_trigger', { triggerId, enabled, recurrence });
/** Delete a schedule (its past runs stay in History). */
export const deleteRoutineTrigger = (triggerId: Id) => invoke<Routine>('rust_org_delete_routine_trigger', { triggerId });
/** A routine's firings, newest first. */
export const routineRuns = (routineId: Id, limit?: number) => invoke<RoutineRun[]>('rust_org_routine_runs', { routineId, limit: limit ?? null });
/** A routine's webhooks (no secrets). */
export const listWebhooks = (routineId: Id) => invoke<RoutineWebhook[]>('rust_org_webhooks', { routineId });
/** Add a webhook; the answer's secret is shown once. */
export const createWebhook = (routineId: Id, label: string, signing: WebhookSigning, replayWindowSecs?: number) =>
  invoke<WebhookSecret>('rust_org_create_webhook', { routineId, label, signing, replayWindowSecs: replayWindowSecs ?? null });
/** New secret (shown once); the old one stops working. */
export const rotateWebhook = (webhookId: Id) => invoke<WebhookSecret>('rust_org_rotate_webhook', { webhookId });
/** Turn a webhook on or off. */
export const setWebhookEnabled = (webhookId: Id, enabled: boolean) => invoke<RoutineWebhook>('rust_org_set_webhook_enabled', { webhookId, enabled });
/** Delete a webhook; its URL stops working. */
export const deleteWebhook = (webhookId: Id) => invoke<void>('rust_org_delete_webhook', { webhookId });
/** Run now with these inputs (refused if a required one is missing). */
export const runRoutine = (routineId: Id, inputs: Record<string, unknown>) => invoke<RoutineRun>('rust_org_run_routine', { routineId, inputs });
/** Editor preview: the variables these templates need (existing definitions kept). */
export const routineVariables = (title: string, description: string | null, existing: RoutineVariable[]) =>
  invoke<RoutineVariable[]>('rust_org_routine_variables', { title, description, existing });
/** Schedule preview for the trigger editor: the schedule in words and its next time. */
export const describeSchedule = (recurrence: Recurrence) => invoke<SchedulePreview>('rust_org_describe_schedule', { recurrence });
/** Close a recovery without retrying. */
export const resolveRecovery = (actionId: Id, note?: string) => invoke<RecoveryAction>('rust_org_resolve_recovery', { actionId, note: note ?? null });
/** Recreate/repair a task's worktree and resolve its workspace recovery. */
export const repairWorkspace = (taskId: Id) => invoke<Task>('rust_org_repair_workspace', { taskId });
/** Rejects with a readable reason if agents can't branch from `path`. */
export const checkRepo = (path: string) => invoke<void>('rust_org_check_repo', { path });
/** Does this agent chat belong to an org run? */
export const isRunChat = (chatId: string) => invoke<boolean>('rust_org_is_run_chat', { chatId });
/** Search one org: text plus operators. */
export const searchOrg = (query: SearchQuery) => invoke<SearchResults>('rust_org_search', { query });
/** The Company sidebar as the Board arranged it. */
export const sidebarPrefs = (orgId: Id) => invoke<SidebarPrefs>('rust_org_sidebar_prefs', { orgId });
/** Move a sidebar section or collapse a group. */
export const updateSidebar = (orgId: Id, change: SidebarChange) => invoke<SidebarPrefs>('rust_org_update_sidebar', { orgId, change });
/** Work → Tasks: saved arrangement applied, names resolved, timeline laid out. */
export const taskView = (orgId: Id, filter: TaskViewFilter) => invoke<TaskView>('rust_org_task_view', { orgId, filter });
/** Save how Work → Tasks is arranged. */
export const setTaskViewPrefs = (orgId: Id, prefs: TaskViewPrefs) => invoke<TaskViewPrefs>('rust_org_set_task_view_prefs', { orgId, prefs });
/** Work → Sprints: every sprint in the company with derived progress. */
export const listSprints = (orgId: Id) => invoke<SprintProgress[]>('rust_org_sprints', { orgId });
/** One sprint with its counts, spend and burndown. */
export const getSprint = (sprintId: Id) => invoke<SprintProgress>('rust_org_sprint', { sprintId });
/** Create a planned sprint (a blank name becomes "Sprint N"). */
export const createSprint = (sprint: NewSprint) => invoke<Sprint>('rust_org_create_sprint', { sprint });
/** Change a planned or active sprint. */
export const updateSprint = (sprintId: Id, patch: SprintPatch) => invoke<Sprint>('rust_org_update_sprint', { sprintId, patch });
/** Start a planned sprint; one sprint per company is active. */
export const startSprint = (sprintId: Id) => invoke<Sprint>('rust_org_start_sprint', { sprintId });
/** Close a running sprint, carrying unfinished work into `carryoverTo` or none. */
export const completeSprint = (sprintId: Id, carryoverTo?: Id | null) => invoke<Sprint>('rust_org_complete_sprint', { sprintId, carryoverTo: carryoverTo ?? null });
/** Cancel a planned or running sprint; its tasks leave it. */
export const cancelSprint = (sprintId: Id) => invoke<Sprint>('rust_org_cancel_sprint', { sprintId });
/** Delete a sprint that never ran or was cancelled; returns tasks released. */
export const deleteSprint = (sprintId: Id) => invoke<number>('rust_org_delete_sprint', { sprintId });
/** Commit tasks to a sprint (planning only). */
export const addTasksToSprint = (sprintId: Id, taskIds: Id[]) => invoke<number>('rust_org_add_tasks_to_sprint', { sprintId, taskIds });
/** Take tasks out of their sprint. */
export const removeTasksFromSprint = (orgId: Id, taskIds: Id[]) => invoke<number>('rust_org_remove_tasks_from_sprint', { orgId, taskIds });
/** Ask the sprint's goal owner (or the lead) to plan it; approved tasks land in it. */
export const planSprint = (sprintId: Id) => invoke<Task>('rust_org_plan_sprint', { sprintId });
/** Company secrets with where each is used. Never values. */
export const listSecrets = (orgId: Id) => invoke<Secret[]>('rust_org_secrets', { orgId });
/** Store a new company secret; the value goes to the Keychain. */
export const createSecret = (orgId: Id, name: string, value: string, description?: string) => invoke<Secret>('rust_org_create_secret', { orgId, name, description: description ?? null, value });
/** Rename or re-describe a company secret. */
export const updateSecret = (secretId: Id, name: string, description?: string | null) => invoke<Secret>('rust_org_update_secret', { secretId, name, description: description ?? null });
/** Replace a company secret's value; runs use it from their next start. */
export const rotateSecret = (secretId: Id, value: string) => invoke<Secret>('rust_org_rotate_secret', { secretId, value });
/** Delete a company secret nothing uses. */
export const deleteSecret = (orgId: Id, secretId: Id) => invoke<void>('rust_org_delete_secret', { orgId, secretId });
/** Personal credentials this org asks for, with the Board's own state. */
export const listUserSecretDefinitions = (orgId: Id) => invoke<UserSecretDefinition[]>('rust_org_user_secret_definitions', { orgId });
/** Declare a credential each person supplies themselves. */
export const createUserSecretDefinition = (orgId: Id, name: string, usageGuidance?: string) => invoke<Id>('rust_org_create_user_secret_definition', { orgId, name, usageGuidance: usageGuidance ?? null });
/** Delete a personal credential nothing uses. */
export const deleteUserSecretDefinition = (orgId: Id, definitionId: Id) => invoke<void>('rust_org_delete_user_secret_definition', { orgId, definitionId });
/** Set or replace the Board's own value of a personal credential. */
export const setUserSecret = (orgId: Id, definitionId: Id, value: string) => invoke<void>('rust_org_set_user_secret', { orgId, definitionId, value });
/** Remove the Board's own value of a personal credential. */
export const clearUserSecret = (orgId: Id, definitionId: Id) => invoke<void>('rust_org_clear_user_secret', { orgId, definitionId });
/** What's bound to an agent's or project's runs. */
export const secretBindings = (targetType: BindingTarget, targetId: Id) => invoke<Binding[]>('rust_org_secret_bindings', { targetType, targetId });
/** Put a secret in one environment variable of an agent's or project's runs. */
export const bindSecret = (binding: NewBinding) => invoke<Binding>('rust_org_bind_secret', { binding });
/** Remove a binding. */
export const unbindSecret = (orgId: Id, bindingId: Id) => invoke<void>('rust_org_unbind_secret', { orgId, bindingId });
/** An agent's API keys (metadata only). */
export const agentApiKeys = (agentId: Id) => invoke<AgentApiKey[]>('rust_org_agent_api_keys', { agentId });
/** Create a named API key. The reply holds the key; it can't be read again. */
export const createAgentApiKey = (agentId: Id, name: string) => invoke<CreatedApiKey>('rust_org_create_agent_api_key', { agentId, name });
/** Revoke an API key for good. */
export const revokeAgentApiKey = (keyId: Id) => invoke<AgentApiKey>('rust_org_revoke_agent_api_key', { keyId });
/** The Skills page: what agents can use, who may use each, what else is on this Mac. */
export const skillCatalog = (orgId: Id) => invoke<SkillCatalog>('rust_org_skill_catalog', { orgId });
/** Start a new email from a task (Gmail channel); its replies come back to the task's agent. */
export const startEmail = (taskId: Id, to: string, subject: string, text: string) => invoke<{ taskId: Id; messageId: Id; replayed: boolean }>('rust_org_start_email', { taskId, to, subject, text });
/** The org's account pools. */
export const listAccountPools = (orgId: Id) => invoke<AccountPool[]>('rust_org_account_pools', { orgId });
/** Create an account pool. */
export const createAccountPool = (orgId: Id, config: PoolConfig) => invoke<AccountPool>('rust_org_create_account_pool', { orgId, config });
/** Replace a pool's settings. */
export const updateAccountPool = (poolId: Id, config: PoolConfig) => invoke<AccountPool>('rust_org_update_account_pool', { poolId, config });
/** Delete a pool. */
export const deleteAccountPool = (poolId: Id) => invoke<void>('rust_org_delete_account_pool', { poolId });
/** Bind an agent to a pool, or null for its own account. */
export const setAgentPool = (agentId: Id, poolId: Id | null) => invoke<AccountPool | null>('rust_org_set_agent_pool', { agentId, poolId });
/** Git skill sources with the skills found in each. */
export const listSkillSources = (orgId: Id) => invoke<SkillSourceView[]>('rust_org_skill_sources', { orgId });
/** Add a git repository as a skill source (clones it; git's reason on failure). */
export const addSkillSource = (orgId: Id, url: string, gitRef: string) => invoke<SkillSourceView>('rust_org_add_skill_source', { orgId, url, gitRef: gitRef || null });
/** Fetch a source's branch. */
export const refreshSkillSource = (sourceId: Id) => invoke<SkillSourceView>('rust_org_refresh_skill_source', { sourceId });
/** Remove a source and its checkout; imported skills stay. */
export const removeSkillSource = (sourceId: Id) => invoke<void>('rust_org_remove_skill_source', { sourceId });
/** Copy a skill folder into the org's library. Unsafe content refuses the whole import. */
export const importSkill = (orgId: Id, folder: string) => invoke<LibrarySkill>('rust_org_import_skill', { orgId, folder });
/** Remove a library skill, its files and every selection of it. */
export const removeSkill = (orgId: Id, skillId: Id) => invoke<void>('rust_org_remove_skill', { orgId, skillId });
/** Let an agent use every skill, or only selected ones. */
export const setAgentSkillMode = (agentId: Id, mode: AgentSkillMode) => invoke<AgentSkillPolicy>('rust_org_set_agent_skill_mode', { agentId, mode });
/** Turn one skill on or off for an agent. */
export const setAgentSkillEnabled = (agentId: Id, skill: string, enabled: boolean) => invoke<AgentSkillPolicy>('rust_org_set_agent_skill_enabled', { agentId, skill, enabled });
/** The person's conversations: every agent they can talk to, plus ended ones with history. */
export const listChats = (orgId: Id) => invoke<ChatSummary[]>('rust_org_chats', { orgId });
/** One conversation's page. */
export const chatView = (agentId: Id) => invoke<ChatView>('rust_org_chat_view', { agentId });
/** Send a message to an agent, or start a fresh session on `/new`. */
export const chatSend = (agentId: Id, body: string) => invoke<void>('rust_org_chat_send', { agentId, body });
/** Create an ordinary task from a conversation, linked back to it. */
export const chatHandOff = (agentId: Id, handoff: ChatHandoff) => invoke<Task>('rust_org_chat_hand_off', { agentId, handoff });
/** Goals as a tree, with task counts and where planning stands. */
export const goalRows = (orgId: Id) => invoke<GoalRow[]>('rust_org_goal_rows', { orgId });
/** Give a goal's owner (or the lead) a task to plan it. */
export const planGoal = (goalId: Id) => invoke<Task>('rust_org_plan_goal', { goalId });
/** Edit a plan under review. `expectedRevision` is what the Board was looking at. */
export const editPlan = (approvalId: Id, items: PlanItem[], expectedRevision: number) => invoke<Approval>('rust_org_edit_plan', { approvalId, items, expectedRevision });
/** Approve or reject the plan revision that was read. */
export const decidePlan = (approvalId: Id, approve: boolean, expectedRevision: number, note?: string) => invoke<Decided>('rust_org_decide_plan', { approvalId, approve, note: note ?? null, expectedRevision });
/** Ask the planner to rework a plan. */
export const requestPlanChanges = (approvalId: Id, note: string) => invoke<Approval>('rust_org_request_plan_changes', { approvalId, note });
/** The last day in numbers and a sentence. */
export const orgBrief = (orgId: Id) => invoke<Brief>('rust_org_brief', { orgId });
/** The last morning brief as it was sent, or null before the first. */
export const lastBrief = (orgId: Id) => invoke<SentBrief | null>('rust_org_last_brief', { orgId });
/** The company's morning brief switch and hour. */
export const getBriefSettings = (orgId: Id) => invoke<BriefSettings>('rust_org_brief_settings', { orgId });
/** Save the morning brief switch and hour (0–23). */
export const setBriefSettings = (orgId: Id, settings: BriefSettings) => invoke<BriefSettings>('rust_org_set_brief_settings', { orgId, settings });
/** Agents whose record supports more autonomy. */
export const autonomySuggestions = (orgId: Id) => invoke<AutonomySuggestion[]>('rust_org_autonomy_suggestions', { orgId });
/** Don't suggest this level for this agent again. */
export const dismissAutonomySuggestion = (agentId: Id, toLevel: number) => invoke<void>('rust_org_dismiss_autonomy_suggestion', { agentId, toLevel });
/** Run one Ask bar line: `@Name` to talk, `→ Name` for a task, otherwise ask the lead. */
export const orgAsk = (orgId: Id, text: string) => invoke<AskOutcome>('rust_org_ask', { orgId, text });
/** A goal's chain from the top down: why a task exists. */
export const goalAncestry = (goalId: Id) => invoke<Goal[]>('rust_org_goal_ancestry', { goalId });
/** Change a goal: status, title, level, parent or owner. */
export const updateGoal = (goalId: Id, patch: { status?: GoalStatus; title?: string; description?: string | null; ownerAgentId?: Id | null; dueDate?: string | null }) => invoke<Goal>('rust_org_update_goal', { goalId, patch });
/** One picture of the company: Org and System layers with ownership. */
export const mapView = (orgId: Id) => invoke<MapView>('rust_org_map_view', { orgId });
/** The node-by-node onboarding tour built from the latest Map scans. */
export const mapTour = (orgId: Id) => invoke<TourStop[]>('rust_org_map_tour', { orgId });
/** The git repositories in a project's folder, with the repo agent that owns each. */
export const projectRepos = (projectId: Id) => invoke<ProjectRepos>('rust_org_project_repos', { projectId });
/** Craft a repo agent for one repository of a project (optionally study + start). */
export const createRepoAgent = (input: CreateRepoAgent) => invoke<RepoAgentView>('rust_org_repo_agent_create', { input });
/** An agent's repository and repo knowledge; `null` for an ordinary agent. */
export const repoAgent = (agentId: Id) => invoke<RepoAgentView | null>('rust_org_repo_agent', { agentId });
/** Save a repo agent's knowledge as the Board. */
export const saveRepoKnowledge = (agentId: Id, body: string) => invoke<RepoAgentView>('rust_org_repo_knowledge_save', { agentId, body });
/** Give a repo agent its study (or re-study) task. */
export const studyRepo = (agentId: Id) => invoke<Task>('rust_org_repo_agent_study', { agentId });
/** An agent's memory: its folder and Markdown files (outside edits to them are taken in first). */
export const agentMemory = (agentId: Id) => invoke<AgentMemory>('rust_org_agent_memory', { agentId });
/** Save one of an agent's memories as the Board; its file is rewritten. */
export const saveAgentMemory = (agentId: Id, kind: MemoryKind, body: string) => invoke<AgentMemory>('rust_org_agent_memory_save', { agentId, kind, body });
/** The System design and Data flow tabs for one repo (agent-built maps). */
export const mapBuilds = (orgId: Id, repoPath: string) => invoke<MapBuildsView>('rust_org_map_builds', { orgId, repoPath });
/** Ask a company agent to draw a repo's system design, or one service's data flow. */
export const startMapBuild = (
  orgId: Id,
  repoPath: string,
  agentId: Id,
  kind: 'system' | 'service',
  serviceId?: string,
  serviceLabel?: string,
) => invoke<MapBuild>('rust_org_map_build_start', { orgId, repoPath, agentId, kind, serviceId: serviceId ?? null, serviceLabel: serviceLabel ?? null });
/** Redraw a drawn map with Kite's current layout (new revision, no agent run). */
export const redrawMapBuild = (orgId: Id, buildId: Id) => invoke<MapBuild>('rust_org_map_build_redraw', { orgId, buildId });
/** Stop a map build (interrupts its run, or closes it if it hasn't started). */
export const stopMapBuild = (orgId: Id, buildId: Id) => invoke<void>('rust_org_map_build_stop', { orgId, buildId });
/** Scan the org's repos and write each one's map into Kite's state folder. */
export const scanMap = (orgId: Id) => invoke<ScanReport>('rust_org_map_scan', { orgId });
/** Give a part of the map to an agent, or clear it with `null`. */
export const setMapOwner = (orgId: Id, repoPath: string, nodeId: string, agentId: Id | null) => invoke<void>('rust_org_set_map_owner', { orgId, repoPath, nodeId, agentId });
/** Guard's findings that are open or dismissed, worst first. */
export const listFindings = (orgId: Id) => invoke<Finding[]>('rust_org_findings', { orgId });
/** Start the fix for a finding: its part's owner, else the lead. */
export const fixFinding = (findingId: Id) => invoke<Task>('rust_org_fix_finding', { findingId });
/** Accept a finding, with why. */
export const dismissFinding = (findingId: Id, note: string) => invoke<Finding>('rust_org_dismiss_finding', { findingId, note });
/** Undo accepting a finding. */
export const reopenFinding = (findingId: Id) => invoke<Finding>('rust_org_reopen_finding', { findingId });
/** The Board has looked at what changed in a repo since their last review. */
export const reviewMap = (orgId: Id, repoPath: string) => invoke<void>('rust_org_review_map', { orgId, repoPath });
/** ⌘↵ on the Map: a task about the selected parts, for their owner or the lead. */
export const mapTask = (orgId: Id, repoPath: string, nodeIds: string[], request: string) => invoke<Task>('rust_org_map_task', { orgId, repoPath, nodeIds, request });
/** Build this: proposed parts become a goal and a plan for the Inbox. */
export const buildThis = (orgId: Id, repoPath: string, change: MapChange, request: string) => invoke<Task>('rust_org_build_this', { orgId, repoPath, change, request });
/** The first run's saved position, or `null` when there's nothing to resume. */
export const firstRunState = () => invoke<FirstRunState | null>('rust_org_first_run_state');
/** Start setting up another company. */
export const firstRunBegin = () => invoke<FirstRunState>('rust_org_first_run_begin');
/** Go back a step, or on (which is also how a step is skipped). */
export const firstRunMove = (forward: boolean) => invoke<FirstRunState>('rust_org_first_run_move', { forward });
/** Create the company, once. */
export const firstRunCreateOrg = (name: string, repoPath: string | null) => invoke<FirstRunState>('rust_org_first_run_create_org', { name, repoPath });
/** Who to hire and what to do first, from what the scan found. */
export const firstRunProposal = (orgId: Id) => invoke<FirstRunProposal>('rust_org_first_run_proposal', { orgId });
/** Hire the team as edited: paused, with reporting lines, ownership and budgets. */
export const firstRunHire = (orgId: Id, team: StarterAgent[]) => invoke<FirstRunState>('rust_org_first_run_hire', { orgId, team });
/** Remember the edited team without hiring it, so Back/reload keeps the choices. */
export const firstRunSaveTeam = (orgId: Id, team: StarterAgent[]) => invoke<FirstRunState>('rust_org_first_run_save_team', { orgId, team });
/** Start: the first goal goes to the lead, and only the named agents are resumed. */
export const firstRunStart = (orgId: Id, goal: string, startFirst: string[]) => invoke<Task>('rust_org_first_run_start', { orgId, goal, startFirst });
/** The first win's state for the first-run card. */
export const firstWin = (orgId: Id) => invoke<FirstWinView>('rust_org_first_win', { orgId });
/** Start the first win: the lead audits the repo for 3 quick wins in Shadow mode. */
export const firstWinStart = (orgId: Id) => invoke<FirstWinView>('rust_org_first_win_start', { orgId });
/** The org templates, with what this company has done with each. */
export const listTemplates = (orgId: Id) => invoke<TemplateView[]>('rust_org_templates', { orgId });
/** Install a template as edited: a paused agent, its budget, and routines with schedules off. */
export const installTemplate = (orgId: Id, templateId: string, choice: TemplateChoice) => invoke<TemplateView>('rust_org_template_install', { orgId, templateId, choice });

/** The org's cases, most recently changed first. Closed ones only when asked for. */
export const listCases = (query: CaseQuery) => invoke<CaseRow[]>('rust_org_cases', { query });
/** The case types this org has used. */
export const caseTypes = (orgId: Id) => invoke<string[]>('rust_org_case_types', { orgId });
/** One case's page: details, relatives, tasks, documents, handoffs. */
export const caseDetail = (id: Id) => invoke<CaseDetail>('rust_org_case_detail', { id });
/** Create a case, with its first task if a kickoff is given. */
export const createCase = (input: NewCase) => invoke<Case>('rust_org_case_create', { new: input });
/** Change a case's title, summary, status or fields. Its work isn't touched. */
export const updateCase = (id: Id, patch: CasePatch) => invoke<Case>('rust_org_case_update', { id, patch });
/** Set or clear a case's parent. */
export const setCaseParent = (id: Id, parentId: Id | null) => invoke<Case>('rust_org_case_set_parent', { id, parentId });
/** Link a task to a case. The first one linked becomes its primary work. */
export const linkCaseTask = (caseId: Id, taskId: Id) => invoke<void>('rust_org_case_link_task', { caseId, taskId });
/** Remove a task's link. The primary task can't be removed. */
export const unlinkCaseTask = (caseId: Id, taskId: Id) => invoke<void>('rust_org_case_unlink_task', { caseId, taskId });
/** Hand a case's primary task to another agent. `version` is what the page read. */
export const handOffCase = (id: Id, toAgentId: Id, phase: string | null, note: string | null, version: number) => invoke<Case>('rust_org_case_hand_off', { id, toAgentId, phase, note, version });
/** The cases a task belongs to, for its panel. */
export const taskCases = (taskId: Id) => invoke<Case[]>('rust_org_task_cases', { taskId });
/** The org's status cards, live or archived. */
export const listStatusCards = (orgId: Id, archived: boolean) => invoke<StatusCard[]>('rust_org_status_cards', { orgId, archived });
/** A card's past refreshes, newest first, with what each looked at. */
export const statusCardUpdates = (id: Id) => invoke<CardUpdate[]>('rust_org_status_card_updates', { id });
/** Save a new card. This spends nothing until it's refreshed. */
export const createStatusCard = (orgId: Id, input: CardInput) => invoke<StatusCard>('rust_org_status_card_create', { orgId, input });
/** Change a card. Its summary stays until the next refresh. */
export const updateStatusCard = (id: Id, input: CardInput) => invoke<StatusCard>('rust_org_status_card_update', { id, input });
/** Archive or restore a card. */
export const archiveStatusCard = (id: Id, archived: boolean) => invoke<StatusCard>('rust_org_status_card_archive', { id, archived });
/** Refresh a card now: one paid agent run. */
export const refreshStatusCard = (id: Id) => invoke<Task>('rust_org_status_card_refresh', { id });
/** Give up on a refresh that hasn't started. */
export const cancelCardRefresh = (id: Id) => invoke<void>('rust_org_status_card_cancel', { id });

/** The Connectors page: the connection, apps as last checked, action settings. */
export const connectorsView = (orgId: Id) => invoke<ConnectorsView>('rust_org_connectors', { orgId });
/** Check a Composio key and keep it in the Keychain. A bad key leaves nothing behind. */
export const connectComposio = (orgId: Id, key: string) => invoke<AppConnection>('rust_org_composio_connect', { orgId, key });
/** Remove the connection and its key from Kite. Accounts stay in Composio. */
export const disconnectComposio = (id: Id) => invoke<void>('rust_org_composio_disconnect', { id });
/** Check an app's accounts at Composio. */
export const checkApp = (orgId: Id, toolkit: string) => invoke<void>('rust_org_app_check', { orgId, toolkit });
/** Start connecting an app: already connected, or a sign-in link to open. */
export const setUpApp = (orgId: Id, toolkit: string) => invoke<AppSetup>('rust_org_app_set_up', { orgId, toolkit });
/** Give or take an agent's access to an app. */
export const grantApp = (connectionId: Id, agentId: Id, toolkit: string, granted: boolean) => invoke<void>('rust_org_app_grant', { connectionId, agentId, toolkit, granted });
/** Set an action to off, ask or allow; `null` returns it to unreviewed. */
export const setActionPolicy = (connectionId: Id, action: string, policy: ActionPolicy | null) => invoke<void>('rust_org_action_policy', { connectionId, action, policy });
/** Run one real action as the Board, to see that it works. The result isn't kept. */
export const testAppAction = (orgId: Id, action: string, args: Record<string, unknown>) => invoke<unknown>('rust_org_app_test', { orgId, action, arguments: args });

/** The org's flows, by name. */
export const listFlows = (orgId: Id) => invoke<Flow[]>('rust_org_flows', { orgId });
/** A flow's runs, newest first. Names, statuses, timings and failures only. */
export const flowRuns = (id: Id) => invoke<FlowRun[]>('rust_org_flow_runs', { id });
/** Save a new flow. Saving runs nothing. */
export const createFlow = (orgId: Id, input: FlowInput) => invoke<Flow>('rust_org_flow_create', { orgId, input });
/** Change a flow. Its schedule starts over from now. */
export const updateFlow = (id: Id, input: FlowInput) => invoke<Flow>('rust_org_flow_update', { id, input });
/** Delete a flow and its runs. A task it opened stays. */
export const deleteFlow = (id: Id) => invoke<void>('rust_org_flow_delete', { id });
/** Run a flow now. Failing is a normal result, not an error. */
export const runFlow = (id: Id) => invoke<Flow>('rust_org_flow_run', { id });
/** Save an hourly status check for a vendor on the Map, if Kite knows its status page. */
export const addVendorCheck = (orgId: Id, repoPath: string, nodeId: string, label: string) => invoke<Flow>('rust_org_flow_add_vendor', { orgId, repoPath, nodeId, label });

/** A document as Markdown and rich blocks, ready to draw. */
export const documentBlocks = (id: Id) => invoke<RichBlock[]>('rust_org_document_blocks', { id });
/** What pausing or resuming a task's tree would do (`rust_org_tree_preview`). */
export const treePreview = (taskId: Id, mode: TreeMode) => invoke<TreePreview>('rust_org_tree_preview', { taskId, mode });
/** Pause a task and its subtree; resolves with how many runs were stopped (`rust_org_pause_tree`). */
export const pauseTree = (taskId: Id) => invoke<number>('rust_org_pause_tree', { taskId });
/** Cancel a task tree's unfinished tasks (snapshot kept); resolves with tasks cancelled (`rust_org_cancel_tree`). */
export const cancelTree = (taskId: Id) => invoke<number>('rust_org_cancel_tree', { taskId });
/** Restore the latest tree cancel; resolves with tasks restored (`rust_org_restore_tree`). */
export const restoreTree = (taskId: Id) => invoke<number>('rust_org_restore_tree', { taskId });
/** Resume a paused tree from its root; resolves with holds released (`rust_org_resume_tree`). */
export const resumeTree = (taskId: Id) => invoke<number>('rust_org_resume_tree', { taskId });
/** Fill in unpriced costs from what runs reported later; resolves with [checked, recovered] (`rust_org_recover_costs`). */
export const recoverCosts = (orgId: Id) => invoke<[number, number]>('rust_org_recover_costs', { orgId });
/** Chat channel providers for the setup form (`rust_org_channel_providers`). */
export const channelProviders = () => invoke<ChannelProviderInfo[]>('rust_org_channel_providers');
/** The company's chat channels (`rust_org_channels`). */
export const listChannels = (orgId: Id) => invoke<Channel[]>('rust_org_channels', { orgId });
/** Add a chat channel (`rust_org_create_channel`). */
export const createChannel = (newChannel: NewChannel) => invoke<Channel>('rust_org_create_channel', { new: newChannel });
/** Change a channel (`rust_org_update_channel`). */
export const updateChannel = (channelId: Id, patch: ChannelPatch) => invoke<Channel>('rust_org_update_channel', { channelId, patch });
/** Remove a channel (`rust_org_delete_channel`). */
export const deleteChannel = (channelId: Id) => invoke<void>('rust_org_delete_channel', { channelId });
/** A channel's senders (`rust_org_channel_senders`). */
export const channelSenders = (channelId: Id) => invoke<ChannelSender[]>('rust_org_channel_senders', { channelId });
/** Allow, block or reset a sender; resolves with messages delivered (`rust_org_set_channel_sender`). */
export const setChannelSender = (channelId: Id, senderId: string, status: SenderStatus) => invoke<number>('rust_org_set_channel_sender', { channelId, senderId, status });
/** A channel's latest messages (`rust_org_channel_activity`). */
export const channelActivity = (channelId: Id) => invoke<ChannelMessage[]>('rust_org_channel_activity', { channelId });
/** Poll a channel now (`rust_org_poll_channel`). */
export const pollChannel = (channelId: Id) => invoke<PollReport>('rust_org_poll_channel', { channelId });
/** Retry a failed reply (`rust_org_retry_channel_reply`). */
export const retryChannelReply = (channelId: Id, messageId: Id) => invoke<void>('rust_org_retry_channel_reply', { channelId, messageId });
/** This Mac plus saved environments (`rust_org_environments`). */
export const listEnvironments = (orgId: Id) => invoke<EnvironmentView[]>('rust_org_environments', { orgId });
/** Save an SSH environment (`rust_org_save_environment`). */
export const saveEnvironment = (orgId: Id, id: Id | null, name: string, kind: 'ssh' | 'sandbox', target: SshTarget) => invoke<ExecEnvironment>('rust_org_save_environment', { orgId, id, name, kind, target });
/** Delete an environment (`rust_org_delete_environment`). */
export const deleteEnvironment = (id: Id) => invoke<void>('rust_org_delete_environment', { id });
/** Probe an environment; `null` = this Mac (`rust_org_probe_environment`). */
export const probeEnvironment = (id: Id | null) => invoke<ProbeResult>('rust_org_probe_environment', { id });
/** Assign an agent or project to an environment, `null` = this Mac (`rust_org_assign_environment`). */
export const assignEnvironment = (target: 'agent' | 'project', targetId: Id, environmentId: Id | null) => invoke<void>('rust_org_assign_environment', { target, targetId, environmentId });
/** The environment assigned to an agent or project (`rust_org_assigned_environment`). */
export const assignedEnvironment = (target: 'agent' | 'project', targetId: Id) => invoke<ExecEnvironment | null>('rust_org_assigned_environment', { target, targetId });
/** Observability destination (`rust_org_observability`). */
export const getObservability = (orgId: Id) => invoke<ObservabilitySettings>('rust_org_observability', { orgId });
/** Save observability (`rust_org_set_observability`). */
export const setObservability = (orgId: Id, settings: ObservabilitySettings) => invoke<ObservabilitySettings>('rust_org_set_observability', { orgId, settings });
/** Send a test event (`rust_org_test_observability`). */
export const testObservability = (orgId: Id) => invoke<number>('rust_org_test_observability', { orgId });
/** Guard settings (`rust_org_guard_settings`). */
export const getGuardSettings = (orgId: Id) => invoke<GuardSettings>('rust_org_guard_settings', { orgId });
/** Save guard settings (`rust_org_set_guard_settings`). */
export const setGuardSettings = (orgId: Id, settings: GuardSettings) => invoke<GuardSettings>('rust_org_set_guard_settings', { orgId, settings });
/** The company's OS sandbox switch (`rust_org_sandbox_settings`). */
export const getSandboxSettings = (orgId: Id) => invoke<SandboxSettings>('rust_org_sandbox_settings', { orgId });
/** Turn the OS sandbox on or off (`rust_org_set_sandbox_settings`). */
export const setSandboxSettings = (orgId: Id, settings: SandboxSettings) => invoke<SandboxSettings>('rust_org_set_sandbox_settings', { orgId, settings });
/** The company's automation switch (`rust_org_automation`). */
export const getAutomation = (orgId: Id) => invoke<AutomationSettings>('rust_org_automation', { orgId });
/** Turn full automation on or off (`rust_org_set_automation`). */
export const setAutomation = (orgId: Id, settings: AutomationSettings) => invoke<AutomationSettings>('rust_org_set_automation', { orgId, settings });
/** Run the guard's samples (`rust_org_test_guard`). */
export const testGuard = () => invoke<[string, string[], boolean][]>('rust_org_test_guard');
/** Recent detections (`rust_org_guard_events`). */
export const guardEvents = (orgId: Id) => invoke<GuardEvent[]>('rust_org_guard_events', { orgId });
/** Import vault-reference secrets (`rust_org_import_vault_secrets`). */
export const importVaultSecrets = (orgId: Id, text: string) => invoke<Secret[]>('rust_org_import_vault_secrets', { orgId, text });
/** Try reading a vault secret (`rust_org_test_vault_secret`). */
export const testVaultSecret = (secretId: Id) => invoke<VaultCheck>('rust_org_test_vault_secret', { secretId });
/** A task's services (`rust_org_task_services`). */
export const taskServices = (taskId: Id) => invoke<WorkspaceService[]>('rust_org_task_services', { taskId });
/** Start a service in the task's worktree (`rust_org_start_service`). */
export const startService = (taskId: Id, name: string, command: string) => invoke<WorkspaceService>('rust_org_start_service', { taskId, name, command });
/** Stop a service (`rust_org_stop_service`). */
export const stopService = (id: Id) => invoke<WorkspaceService>('rust_org_stop_service', { id });
/** A service's output (`rust_org_service_logs`). */
export const serviceLogs = (id: Id) => invoke<string[]>('rust_org_service_logs', { id });
/** Agent harnesses on this Mac (`rust_org_runtime_setup`). */
export const runtimeSetup = () => invoke<RuntimeStatus[]>('rust_org_runtime_setup');
/** A company's tool profiles (`rust_org_tool_profiles`). */
export const toolProfiles = (orgId: Id) => invoke<ToolProfile[]>('rust_org_tool_profiles', { orgId });
/** Create or replace a tool profile (`rust_org_save_tool_profile`). */
export const saveToolProfile = (orgId: Id, id: Id | null, name: string, actions: string[]) => invoke<ToolProfile>('rust_org_save_tool_profile', { orgId, id, name, actions });
/** Delete an unused tool profile (`rust_org_delete_tool_profile`). */
export const deleteToolProfile = (id: Id) => invoke<void>('rust_org_delete_tool_profile', { id });
/** A company's gateways (`rust_org_gateways`). */
export const listGateways = (orgId: Id) => invoke<ToolGateway[]>('rust_org_gateways', { orgId });
/** Create a gateway (`rust_org_create_gateway`). */
export const createGateway = (orgId: Id, name: string, profileId: Id) => invoke<ToolGateway>('rust_org_create_gateway', { orgId, name, profileId });
/** Turn a gateway on or off (`rust_org_set_gateway_enabled`). */
export const setGatewayEnabled = (id: Id, enabled: boolean) => invoke<ToolGateway>('rust_org_set_gateway_enabled', { id, enabled });
/** Delete a gateway (`rust_org_delete_gateway`). */
export const deleteGateway = (id: Id) => invoke<void>('rust_org_delete_gateway', { id });
/** Add a client to a gateway; returns the MCP config (`rust_org_gateway_client`). */
export const addGatewayClient = (gatewayId: Id, name: string) => invoke<AssistantConnected>('rust_org_gateway_client', { gatewayId, name });
/** A gateway's clients (`rust_org_gateway_clients`). */
export const gatewayClients = (gatewayId: Id) => invoke<CliToken[]>('rust_org_gateway_clients', { gatewayId });
/** A gateway's activity (`rust_org_gateway_activity`). */
export const gatewayActivity = (gatewayId: Id) => invoke<GatewayActivity[]>('rust_org_gateway_activity', { gatewayId });
/** Connect an outside assistant to one company (`rust_org_assistant_connect`). */
export const connectAssistant = (name: string, orgId: Id, scope: 'read' | 'write') => invoke<AssistantConnected>('rust_org_assistant_connect', { name, orgId, scope });
/** Connected assistants (`rust_org_assistant_connections`). */
export const assistantConnections = () => invoke<CliToken[]>('rust_org_assistant_connections');
/** CLI logins waiting for approval (`rust_org_cli_logins`). */
export const cliLogins = () => invoke<CliLogin[]>('rust_org_cli_logins');
/** Approve or deny a CLI login by its code (`rust_org_cli_decide`). */
export const cliDecide = (code: string, approve: boolean) => invoke<CliLogin>('rust_org_cli_decide', { code, approve });
/** CLI tokens (`rust_org_cli_tokens`). */
export const cliTokens = () => invoke<CliToken[]>('rust_org_cli_tokens');
/** Revoke a CLI token (`rust_org_cli_revoke`). */
export const cliRevoke = (id: Id) => invoke<CliToken>('rust_org_cli_revoke', { id });
/** Vote on an agent's comment, or clear it with `null` (`rust_org_vote_feedback`). */
export const voteFeedback = (commentId: Id, vote: FeedbackVoteValue | null, reason: string | null) => invoke<FeedbackVote | null>('rust_org_vote_feedback', { commentId, vote, reason });
/** Your votes on a task's comments (`rust_org_task_feedback`). */
export const taskFeedback = (taskId: Id) => invoke<[Id, FeedbackVoteValue][]>('rust_org_task_feedback', { taskId });
/** Feedback report (`rust_org_feedback_report`). */
export const feedbackReport = (orgId: Id, filter: FeedbackFilter) => invoke<FeedbackReport>('rust_org_feedback_report', { orgId, filter });
/** One vote's trace (`rust_org_feedback_trace`). */
export const feedbackTrace = (voteId: Id) => invoke<FeedbackTrace>('rust_org_feedback_trace', { voteId });
/** Export feedback to a new local folder (`rust_org_export_feedback`). */
export const exportFeedback = (orgId: Id, filter: FeedbackFilter, outDir: string) => invoke<FeedbackExport>('rust_org_export_feedback', { orgId, filter, outDir });
/** The conference room (`rust_org_room`). */
export const conferenceRoom = (orgId: Id) => invoke<RoomView>('rust_org_room', { orgId });
/** Post in the conference room (`rust_org_room_send`). */
export const roomSend = (orgId: Id, body: string) => invoke<RoomMessage>('rust_org_room_send', { orgId, body });
/** A company's AI services settings (`rust_org_ai_settings`). */
export const aiSettings = (orgId: Id) => invoke<AiSettings>('rust_org_ai_settings', { orgId });
/** Save AI services settings (`rust_org_set_ai_settings`). */
export const setAiSettings = (orgId: Id, settings: AiSettings) => invoke<AiSettings>('rust_org_set_ai_settings', { orgId, settings });
/** Run the decision model's test (`rust_org_test_decision_model`). */
export const testDecisionModel = (orgId: Id) => invoke<AiInvocation>('rust_org_test_decision_model', { orgId });
/** Try the fast-response model (`rust_org_test_fast_response`). */
export const testFastResponse = (orgId: Id) => invoke<AiInvocation>('rust_org_test_fast_response', { orgId });
/** Recent calls of one service (`rust_org_ai_history`). */
export const aiHistory = (orgId: Id, service: 'decision' | 'fast') => invoke<AiInvocation[]>('rust_org_ai_history', { orgId, service });
/** Today's announcement for this person, or null (`rust_org_announcement`). */
export const currentAnnouncement = () => invoke<Announcement | null>('rust_org_announcement');
/** Dismiss an announcement in every company (`rust_org_dismiss_announcement`). */
export const dismissAnnouncement = (id: string) => invoke<void>('rust_org_dismiss_announcement', { id });
/** Experimental flags on this Mac (`rust_org_flags`). */
export const listFlags = () => invoke<FlagState[]>('rust_org_flags');
/** Turn a flag on or off (`rust_org_set_flag`). */
export const setFlag = (id: string, enabled: boolean) => invoke<FlagState>('rust_org_set_flag', { id, enabled });
/** Request cards in every state, made-up data (`rust_org_lab_interactions`). */
export const labInteractions = () => invoke<LabCase[]>('rust_org_lab_interactions');
/** A long made-up thread (`rust_org_lab_thread`). */
export const labThread = (count: number) => invoke<LabThread>('rust_org_lab_thread', { count });
/** Kite's built-in team catalog (`rust_org_team_catalog`). */
export const teamCatalog = () => invoke<TeamSummary[]>('rust_org_team_catalog');
/** One team's contents (`rust_org_team_detail`). */
export const teamDetail = (slug: string) => invoke<TeamDetail>('rust_org_team_detail', { slug });
/** What installing a team here would create; writes nothing (`rust_org_preview_team`). */
export const previewTeam = (orgId: Id, slug: string, options: TeamOptions) => invoke<TeamPreview>('rust_org_preview_team', { orgId, slug, options });
/** Install a team as previewed (`rust_org_install_team`). */
export const installTeam = (orgId: Id, slug: string, options: TeamOptions) => invoke<TeamInstall>('rust_org_install_team', { orgId, slug, options });
/** Setup check for each agent (`rust_org_team_setup`). */
export const teamSetup = (agentIds: Id[]) => invoke<AgentReadiness[]>('rust_org_team_setup', { agentIds });
/** Open a library skill in Skill Studio (`rust_org_open_skill`). */
export const openSkill = (skillId: Id) => invoke<SkillDraft>('rust_org_open_skill', { skillId });
/** Create a library skill (`rust_org_create_skill`). */
export const createSkill = (orgId: Id, name: string, description: string | null, instructions: string) => invoke<SkillDraft>('rust_org_create_skill', { orgId, name, description, instructions });
/** Fork a read-only catalog skill folder into the library as `name` (`rust_org_fork_skill`). */
export const forkSkill = (orgId: Id, from: string, name: string) => invoke<SkillDraft>('rust_org_fork_skill', { orgId, from, name });
/** Save an edit as a new version from `baseVersion` (`rust_org_save_skill`). */
export const saveSkill = (skillId: Id, baseVersion: number, files: SkillFile[], note: string | null) => invoke<SkillDraft>('rust_org_save_skill', { skillId, baseVersion, files, note });
/** A skill's versions, newest first (`rust_org_skill_versions`). */
export const skillVersions = (skillId: Id) => invoke<SkillVersionMeta[]>('rust_org_skill_versions', { skillId });
/** Diff between two versions (`rust_org_diff_skill_versions`). */
export const diffSkillVersions = (skillId: Id, from: number, to: number) => invoke<FileDiff[]>('rust_org_diff_skill_versions', { skillId, from, to });
/** Restore an older version as a new one (`rust_org_restore_skill_version`). */
export const restoreSkillVersion = (skillId: Id, version: number, baseVersion: number) => invoke<SkillDraft>('rust_org_restore_skill_version', { skillId, version, baseVersion });
/** The update waiting in the source folder (`rust_org_skill_source_update`). */
export const skillSourceUpdate = (skillId: Id) => invoke<SourceUpdate>('rust_org_skill_source_update', { skillId });
/** Take the source folder's update (`rust_org_accept_skill_update`). */
export const acceptSkillUpdate = (skillId: Id, baseVersion: number) => invoke<SkillDraft>('rust_org_accept_skill_update', { skillId, baseVersion });
/** Start a bounded test with one agent (`rust_org_test_skill`). */
export const testSkill = (skillId: Id, agentId: Id, input: string) => invoke<SkillTestRun>('rust_org_test_skill', { skillId, agentId, input });
/** A skill's newest tests (`rust_org_skill_tests`). */
export const skillTests = (skillId: Id) => invoke<SkillTestRun[]>('rust_org_skill_tests', { skillId });
/** The engine's health report (`rust_org_doctor`). */
export const orgDoctor = () => invoke<DoctorReport>('rust_org_doctor');
/** Kite's data folder and what's in it (`rust_org_storage`). */
export const orgStorage = () => invoke<StorageReport>('rust_org_storage');

/** Local workspace folders (task checkouts and Map copies) and their size. */
export const orgWorkspaces = () => invoke<WorkspaceReport>('rust_org_workspaces');
/** Delete every local workspace folder; tasks start with a fresh worktree and repositories are untouched. */
export const cleanWorkspaces = () => invoke<WorkspaceClean>('rust_org_clean_workspaces');
/** Back up every Kite database into a new folder under `destDir`, each copy checked (`rust_org_backup`). */
export const backupKite = (destDir: string) => invoke<BackupReport>('rust_org_backup', { destDir });
/** Check a company-database backup in a throwaway copy (`rust_org_verify_backup`). */
export const verifyBackup = (path: string) => invoke<BackupCheck>('rust_org_verify_backup', { path });
/** Export a company's setup to a JSON file at `path` (`rust_org_export_company`). */
export const exportCompany = (orgId: Id, path: string) => invoke<ExportSummary>('rust_org_export_company', { orgId, path });
/** What importing the package at `path` into `target` would do; writes nothing (`rust_org_preview_import`). */
export const previewImport = (path: string, target: ImportTarget) => invoke<ImportPlan>('rust_org_preview_import', { path, target });
/** Import the package at `path` as previewed (`rust_org_import_company`). */
export const importCompany = (path: string, target: ImportTarget) => invoke<ImportReport>('rust_org_import_company', { path, target });
/** Archive (`true`) or restore a company; data is kept and nothing new starts while archived. */
export const setOrgArchived = (orgId: Id, archived: boolean) => invoke<Org>('rust_org_set_org_archived', { orgId, archived });
/** Change a company's name, description or settings (`rust_org_update_org`). */
export const updateOrg = (orgId: Id, patch: OrgPatch) => invoke<Org>('rust_org_update_org', { orgId, patch });
/** Set the company logo from an image file, or clear it with null; resolves with its data URL (`rust_org_set_logo`). */
export const setOrgLogo = (orgId: Id, path: string | null) => invoke<string | null>('rust_org_set_logo', { orgId, path });
/** The company logo as a data URL, or null (`rust_org_logo`). */
export const orgLogo = (orgId: Id) => invoke<string | null>('rust_org_logo', { orgId });
/** A task worktree's branch and changed files (`rust_org_worktree_status`). */
export const worktreeStatus = (taskId: Id) => invoke<WorktreeStatus>('rust_org_worktree_status', { taskId });
/** One folder of a task worktree, `""` = root (`rust_org_worktree_dir`). */
export const worktreeDir = (taskId: Id, dir: string) => invoke<WorktreeEntry[]>('rust_org_worktree_dir', { taskId, dir });
/** A text preview of one worktree file (`rust_org_worktree_file`). */
export const worktreeFile = (taskId: Id, path: string) => invoke<WorktreeFile>('rust_org_worktree_file', { taskId, path });
/** Starred and Recent sidebar links (`rust_org_nav_links`). */
export const navLinks = (orgId: Id) => invoke<NavLinks>('rust_org_nav_links', { orgId });
/** Star or unstar a task, agent or project; resolves with the new lists (`rust_org_toggle_star`). */
export const toggleStar = (orgId: Id, kind: NavLink['kind'], id: Id) => invoke<NavLinks>('rust_org_toggle_star', { orgId, kind, id });
/** The Board's primary agent in an org, or null (`rust_org_primary_agent`). */
export const primaryAgent = (orgId: Id) => invoke<Id | null>('rust_org_primary_agent', { orgId });
/** Set or clear the Board's primary agent (`rust_org_set_primary_agent`). */
export const setPrimaryAgent = (orgId: Id, agentId: Id | null) => invoke<Id | null>('rust_org_set_primary_agent', { orgId, agentId });
/** Check an agent's CLI, sign-in and model (`rust_org_check_agent`). */
export const checkAgent = (agentId: Id) => invoke<AgentCheck>('rust_org_check_agent', { agentId });
/** Start the task's next run in a fresh CLI session (`rust_org_reset_task_session`). */
export const resetTaskSession = (taskId: Id) => invoke<void>('rust_org_reset_task_session', { taskId });
/** The hold pausing a task, or null (`rust_org_task_hold`). */
export const taskHold = (taskId: Id) => invoke<TaskHold | null>('rust_org_task_hold', { taskId });
/** One personal Inbox view with every tab's count (`rust_org_inbox_tasks`). */
export const inboxTasks = (orgId: Id, view: InboxView) => invoke<InboxTasksView>('rust_org_inbox_tasks', { orgId, view });
/** Mark a task read or unread for the Board (`rust_org_inbox_set_read`); no Ledger entry. */
export const setTaskRead = (taskId: Id, read: boolean) => invoke<void>('rust_org_inbox_set_read', { taskId, read });
/** Archive a task out of the Inbox, or snooze it until a preset time (`rust_org_inbox_archive`). */
export const archiveInboxTask = (taskId: Id, snooze?: SnoozePreset) => invoke<void>('rust_org_inbox_archive', { taskId, snooze: snooze ?? null });
/** Bring an archived or snoozed task back (`rust_org_inbox_restore`). */
export const restoreInboxTask = (taskId: Id) => invoke<void>('rust_org_inbox_restore', { taskId });
/** The Office building for an org: rooms, each agent's place and state, current meetings (`rust_org_office`). */
export const officeView = (orgId: Id) => invoke<OfficeView>('rust_org_office', { orgId });
/** An agent-drawn diagram drawn as SVG in Rust (`rust_org_diagram_scene`); refuses a text document. */
export const diagramScene = (orgId: Id, documentId: Id) => invoke<DiagramScene>('rust_org_diagram_scene', { orgId, documentId });
/** Generate/refresh the task tree's dependency map (a `dependencies` diagram). */
export const dependencyMap = (orgId: Id, taskId: Id, summary?: string) =>
  invoke<Document>('rust_org_dependency_map', { orgId, taskId, summary: summary ?? null });
/** Diagrams that show a linked record (task, agent, project, …). */
export const diagramLinks = (orgId: Id, entityType: string, entityId: Id) =>
  invoke<DiagramLink[]>('rust_org_diagram_links', { orgId, entityType, entityId });
/** A diagram document's latest picture as SVG (drawn in Rust), or null for a text document. */
export const documentPreview = (orgId: Id, documentId: Id, revision = 0) =>
  invoke<string | null>('rust_org_document_preview', { orgId, documentId, revision });
/** Compile plan items into a transient scene for the Inbox preview. */
export const planScene = (items: { title: string; dependsOn: number[] }[]) =>
  invoke<ScenePreview>('rust_plan_scene', { items });
/** A transient case journey (handoff chain + linked tasks). */
export const caseScene = (orgId: Id, caseId: Id) =>
  invoke<ScenePreview>('rust_org_case_scene', { orgId, caseId });
/** A transient snapshot of the generated Map. */
export const mapScene = (orgId: Id) => invoke<ScenePreview>('rust_org_map_scene', { orgId });
