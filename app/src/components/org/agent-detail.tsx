// Agent page (Company → Agents → one agent): breadcrumb, actions (Assign task,
// Run now, Finish setup, pause/resume) and grouped Agent · Runtime · Governance ·
// Audit sections. All data and checks come from Rust (`rust_org_*`).

import { AgentEnvironment } from './runtime';
import { RepoAgentPanel, useRepoAgent } from './repo-agents';
import { AgentMemoryPanel } from './agent-memory';
import { AgentPoolPicker } from './account-pools';
import { LinkedDiagrams } from './diagram-links';
import { DocumentViewer } from './documents';
import { useEffect, useState } from 'react';
import {
  FolderGit2,
  Brain,
  Activity,
  BookOpen,
  ChevronRight,
  CircleDollarSign,
  History,
  KeyRound,
  Library,
  ListChecks,
  MessageSquare,
  MoreHorizontal,
  Play,
  PlayCircle,
  Plus,
  Receipt,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Star,
  Wrench,
  MessagesSquare,
  X,
} from 'lucide-react';
import { cn } from '../../lib/cn';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import { useOrgData } from '../../hooks/use-org-data';
import {
  navLinks,
  toggleStar,
  primaryAgent,
  setPrimaryAgent,
  checkAgent,
  agentRevisions,
  agentSetup,
  ledger,
  listAgents,
  listBudgets,
  listRecoveries,
  listRuns,
  listChannels,
  listTasks,
  orgErrorMessage,
  pauseAgent,
  policyRules,
  removePolicyRule,
  restoreRevision,
  resumeAgent,
  runNow,
  setBudget,
  terminateAgent,
  updateAgent,
} from '../../lib/org-api';
import { providerOptions } from '../../lib/agent-api';
import { type AgentTab, useOrgUiStore } from '../../stores/org-ui-store';
import { useToastStore } from '../../stores/toast-store';
import type { Agent, AgentCheck, AgentPatch } from '../../types/org';
import { connectionLabel, harnessChoices, ROLE_LABEL, useAccounts, useHarnesses, useModels } from './agents';
import { describeEntry } from './describe';
import { AgentApiKeys, SecretBindings } from './secrets';
import { AgentSkills } from './skills';
import { ChatPane } from './chats';
import { AUTONOMY } from './first-run';
import {
  NotFound,
  actorName,
  AgentAvatar,
  AgentStatusPill,
  ago,
  Button,
  Card,
  Empty,
  ErrorNote,
  formatMoney,
  HARNESS_LABEL,
  inputCls, inputFull,
  RunStatusPill,
  TaskStatusPill,
} from './ui';

const NAV: { group: string; items: { tab: AgentTab; label: string; icon: typeof Star }[] }[] = [
  {
    group: 'Agent',
    items: [
      { tab: 'overview', label: 'Overview', icon: Sparkles },
      { tab: 'chat', label: 'Chat', icon: MessagesSquare },
      { tab: 'instructions', label: 'Instructions', icon: BookOpen },
      { tab: 'memory', label: 'Memory', icon: Brain },
      { tab: 'skills', label: 'Skills', icon: Library },
    ],
  },
  {
    group: 'Runtime',
    items: [
      { tab: 'runtime', label: 'Harness / Runtime', icon: SlidersHorizontal },
      { tab: 'secrets', label: 'Secrets', icon: ShieldCheck },
      { tab: 'tools', label: 'Tools', icon: Wrench },
      { tab: 'channels', label: 'Channels', icon: MessageSquare },
    ],
  },
  {
    group: 'Governance',
    items: [
      { tab: 'permissions', label: 'Permissions / Trust', icon: ShieldCheck },
      { tab: 'api-keys', label: 'API Keys', icon: KeyRound },
      { tab: 'revisions', label: 'Revisions', icon: History },
    ],
  },
  {
    group: 'Audit',
    items: [
      { tab: 'activity', label: 'Activity', icon: Activity },
      { tab: 'runs', label: 'Runs', icon: PlayCircle },
      { tab: 'costs', label: 'Costs', icon: Receipt },
      { tab: 'budgets', label: 'Budgets', icon: CircleDollarSign },
    ],
  },
];

/** The channels whose messages become this agent's tasks; they're set up in Org → Channels. */
function AgentChannels({ agent }: { agent: Agent }) {
  const setSection = useOrgUiStore((s) => s.setSection);
  const channels = useOrgData(() => listChannels(agent.orgId), [agent.orgId]);
  const mine = (channels.data ?? []).filter((c) => c.agentId === agent.id);
  const manage = () => setSection('channels');
  return (
    <Card title="Channels" action={<Button kind="ghost" className="px-2 py-1" onClick={manage}>Manage channels</Button>}>
      <ErrorNote message={channels.error} />
      {channels.data && mine.length === 0 ? (
        <Empty action={{ label: 'Connect a channel', onClick: manage }}>
          {agent.name} isn't on any channel yet. Connect Slack, email, Telegram, Discord or GitHub, and messages there become {agent.name}'s tasks.
        </Empty>
      ) : (
        <ul className="divide-y divide-border/60">
          {mine.map((c) => (
            <li key={c.id} className="flex items-center gap-3 py-2 text-[12px]">
              <span className="w-20 shrink-0 capitalize text-muted-foreground">{c.provider}</span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-foreground">{c.name}</span>
                <span className={cn('block truncate text-[11px]', c.lastError ? 'text-error' : 'text-muted-foreground')}>{c.lastError ?? c.target}</span>
              </span>
              <span className={cn('shrink-0 text-[11px]', c.lastError ? 'text-error' : c.enabled ? 'text-success' : 'text-muted-foreground')}>
                {c.lastError ? 'Needs attention' : c.enabled ? (c.lastPolledAt ? `On · checked ${ago(c.lastPolledAt)}` : 'On') : 'Off'}
              </span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 py-2 text-[13px]">
      <span className="text-muted-foreground">{label}</span>
      <span className="text-foreground text-right min-w-0 truncate">{children}</span>
    </div>
  );
}

function Overview({ agent, all }: { agent: Agent; all: Agent[] }) {
  const { setAgentTab, openTask, setSection } = useOrgUiStore();
  const accounts = useAccounts();
  const lastRun = useOrgData(() => listRuns(agent.orgId, { agentId: agent.id, limit: 1 }), [agent.id]);
  const tasks = useOrgData(() => listTasks({ orgId: agent.orgId, assigneeAgentId: agent.id, limit: 5 }), [agent.id]);
  const recoveries = useOrgData(() => listRecoveries(agent.orgId, true), [agent.id]);
  const waiting = (recoveries.data ?? []).filter((r) => r.agentId === agent.id).length;
  const manager = all.find((a) => a.id === agent.reportsTo);
  const reports = all.filter((a) => a.reportsTo === agent.id && a.status !== 'terminated').length;
  const [diagramDoc, setDiagramDoc] = useState<string | null>(null);
  const run = lastRun.data?.[0];
  const runningTask = run && (run.status === 'running' || run.status === 'queued')
    ? (tasks.data?.tasks ?? []).find((t) => t.id === run.taskId)
    : undefined;
  return (
    <div className="space-y-5">
      <h2 className="text-[18px] font-semibold text-foreground">Overview</h2>
      <div className="grid grid-cols-2 gap-4">
        <Card title="Identity" action={<AgentStatusPill status={agent.status} />}>
          <Row label="Role">{ROLE_LABEL[agent.role]}</Row>
          <Row label="Title">{agent.title || 'Not set'}</Row>
          <Row label="Reports to">{manager?.name ?? 'Board'}</Row>
          <Row label="Direct reports">{reports}</Row>
          {waiting > 0 && (
            <Row label="Waiting on">
              <button className="text-warning hover:underline" onClick={() => setSection('inbox')}>
                {waiting} recovery item{waiting === 1 ? '' : 's'} in the Inbox
              </button>
            </Row>
          )}
          {run && (run.status === 'running' || run.status === 'queued') && (
            <Row label="Working on">
              <button
                className="text-accent hover:underline"
                onClick={() => run.taskId && openTask(run.taskId)}
                title={runningTask?.title}
              >
                {runningTask ? `${runningTask.identifier} — ${runningTask.title}` : `run ${run.id.slice(0, 8)}`}
              </button>
            </Row>
          )}
          <Row label="Public key">
            <span className="text-muted-foreground">Issued in M2</span>
          </Row>
        </Card>
        <Card title="Harness / Runtime" action={<button className="text-[11px] text-muted-foreground hover:text-foreground" onClick={() => setAgentTab('runtime')}>Configure</button>}>
          <Row label="Adapter">{HARNESS_LABEL[agent.provider] ?? agent.provider}</Row>
      <SetupCheck agentId={agent.id} />
          <Row label="Model">
            <span className="font-mono text-[12px]">{agent.model ?? 'CLI default'}</span>
          </Row>
          <Row label="Connection">{connectionLabel(agent, accounts)}</Row>
          <Row label="Session">
            <span className="font-mono text-[12px]">{run?.chatId ? run.chatId.slice(0, 8) : 'No session'}</span>
          </Row>
          <Row label="Last run">{run ? ago(run.createdAt) : 'No runs'}</Row>
        </Card>
        <Card title="Capabilities" action={<button className="text-[11px] text-muted-foreground hover:text-foreground" onClick={() => setAgentTab('instructions')}>Edit</button>}>
          <p className="text-[13px] text-muted-foreground">{agent.capabilities || 'No capability summary has been added.'}</p>
        </Card>
        <Card title="Skills" action={<button className="text-[11px] text-muted-foreground hover:text-foreground" onClick={() => setAgentTab('skills')}>Manage</button>}>
          <p className="text-[13px] text-muted-foreground">No skills enabled.</p>
        </Card>
      </div>
      <LinkedDiagrams orgId={agent.orgId} entityType="agent" entityId={agent.id} onOpen={setDiagramDoc} />
      <section className="space-y-2">
        <div className="flex items-center justify-between">
          <h3 className="text-[14px] font-semibold text-foreground">Recent Tasks</h3>
          <button className="text-[12px] text-muted-foreground hover:text-foreground" onClick={() => setSection('tasks')}>
            See All →
          </button>
        </div>
        {(tasks.data?.tasks ?? []).length === 0 ? (
          <p className="text-[13px] text-muted-foreground">No recent tasks.</p>
        ) : (
          <ul className="space-y-1">
            {tasks.data!.tasks.map((t) => (
              <li key={t.id}>
                <button onClick={() => openTask(t.id)} className="w-full flex items-center gap-3 text-left text-[13px] py-1.5 px-2 rounded-md hover:bg-surface-hover">
                  <span className="font-mono text-[11px] text-muted-foreground">{t.identifier}</span>
                  <span className="text-foreground truncate flex-1">{t.title}</span>
                  <TaskStatusPill status={t.status} />
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
      {diagramDoc && <DocumentViewer documentId={diagramDoc} onClose={() => setDiagramDoc(null)} />}
    </div>
  );
}

function SaveBar({ busy, dirty, onSave, error }: { busy: boolean; dirty: boolean; onSave: () => void; error: string | null }) {
  return (
    <div className="space-y-2">
      <ErrorNote message={error} />
      <Button kind="primary" disabled={busy || !dirty} onClick={onSave}>
        Save
      </Button>
    </div>
  );
}

function useSave() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, save };
}

function Instructions({ agent }: { agent: Agent }) {
  const [text, setText] = useState(agent.instructions);
  const [caps, setCaps] = useState(agent.capabilities ?? '');
  const { busy, error, save } = useSave();
  useEffect(() => {
    setText(agent.instructions);
    setCaps(agent.capabilities ?? '');
  }, [agent.id, agent.instructions, agent.capabilities]);
  const dirty = text !== agent.instructions || caps !== (agent.capabilities ?? '');
  return (
    <div className="space-y-4 max-w-3xl">
      <h2 className="text-[18px] font-semibold text-foreground">Instructions</h2>
      <p className="text-[12px] text-muted-foreground">Given to {agent.name} at the start of every task. Every change is saved as a revision you can restore.</p>
      <textarea className={cn(inputFull, 'min-h-[260px] font-mono text-[12px] leading-relaxed')} value={text} onChange={(e) => setText(e.target.value)} placeholder={`How ${agent.name} should work: standards, tools, what to ask about…`} />
      <label className="block space-y-1">
        <span className="text-[12px] text-foreground">Good at (other agents read this to decide who to ask)</span>
        <input className={inputFull} value={caps} onChange={(e) => setCaps(e.target.value)} placeholder="Backend, Postgres, Stripe billing" />
      </label>
      <SaveBar busy={busy} dirty={dirty} error={error} onSave={() => save(() => updateAgent(agent.id, { instructions: text, capabilities: caps.trim() || null }))} />
    </div>
  );
}

function Runtime({ agent }: { agent: Agent }) {
  const harnesses = useHarnesses();
  const [provider, setProvider] = useState(agent.provider);
  const models = useModels(provider);
  const [efforts, setEfforts] = useState<string[]>([]);
  const [model, setModel] = useState(agent.model ?? '');
  const [effort, setEffort] = useState(agent.effort ?? '');
  const { busy, error, save } = useSave();
  useEffect(() => {
    providerOptions(provider).then((o) => setEfforts(o.efforts)).catch(() => setEfforts([]));
  }, [provider]);
  useEffect(() => {
    setProvider(agent.provider);
    setModel(agent.model ?? '');
    setEffort(agent.effort ?? '');
  }, [agent.id, agent.provider, agent.model, agent.effort]);
  const switched = provider !== agent.provider;
  const dirty = switched || model !== (agent.model ?? '') || effort !== (agent.effort ?? '');
  // Keep a saved/custom model selectable even if the CLI's catalog changed.
  const modelOptions = model && !models.some((m) => m.id === model) ? [{ id: model, label: model, note: null }, ...models] : models;
  const saveRuntime = () => {
    const patch: AgentPatch = { model: model || null, effort: effort || null };
    if (switched) {
      patch.provider = provider;
      // A Claude config dir isn't an OpenCode login (or vice versa): use the
      // new harness's own default login for the next run.
      patch.accountId = null;
    }
    return save(() => updateAgent(agent.id, patch));
  };
  return (
    <div className="space-y-4 max-w-md">
      <h2 className="text-[18px] font-semibold text-foreground">Harness / Runtime</h2>
      <label className="block space-y-1">
        <span className="text-[12px] text-foreground">Adapter</span>
        <select
          className={inputFull}
          value={provider}
          onChange={(e) => {
            const next = e.target.value;
            setProvider(next);
            // Coming back to the saved harness restores its model and effort;
            // a different one starts from that CLI's defaults.
            setModel(next === agent.provider ? agent.model ?? '' : '');
            setEffort(next === agent.provider ? agent.effort ?? '' : '');
          }}
        >
          {harnessChoices(harnesses, agent.provider).map((h) => (
            <option key={h.provider} value={h.provider}>
              {h.name}
            </option>
          ))}
        </select>
      </label>
      {switched && <p className="text-[11px] text-muted-foreground">Saving starts a new session on {HARNESS_LABEL[provider] ?? provider} and uses its default login. Earlier messages stay and are included in the next prompt.</p>}
      <label className="block space-y-1">
        <span className="text-[12px] text-foreground">Default model</span>
        <select className={inputFull} value={model} onChange={(e) => setModel(e.target.value)}>
          <option value="">{provider === 'opencode' ? 'Default: DeepSeek V4.1 Flash' : `${HARNESS_LABEL[provider] ?? provider} default`}</option>
          {modelOptions.map((m) => (
            <option key={m.id} value={m.id}>
              {m.label}
            </option>
          ))}
        </select>
      </label>
      <label className="block space-y-1">
        <span className="text-[12px] text-foreground">Effort</span>
        <select className={inputFull} value={effort} onChange={(e) => setEffort(e.target.value)}>
          <option value="">CLI default</option>
          {efforts.map((e) => (
            <option key={e} value={e}>
              {e}
            </option>
          ))}
        </select>
      </label>
      <SaveBar busy={busy} dirty={dirty} error={error} onSave={saveRuntime} />
    </div>
  );
}

function Permissions({ agent, all }: { agent: Agent; all: Agent[] }) {
  const { busy, error, save } = useSave();
  return (
    <div className="space-y-5 max-w-2xl">
      <h2 className="text-[18px] font-semibold text-foreground">Permissions / Trust</h2>
      <div className="space-y-2" role="radiogroup" aria-label="Autonomy">
        {AUTONOMY.map((a) => (
          <button
            key={a.value}
            role="radio"
            aria-checked={agent.autonomy === a.value}
            disabled={busy}
            onClick={() => save(() => updateAgent(agent.id, { autonomy: a.value }))}
            className={cn('w-full text-left rounded-xl border px-4 py-3', agent.autonomy === a.value ? 'border-accent/50 bg-accent-subtle' : 'border-border hover:bg-surface-hover')}
          >
            <span className="block text-[13px] font-medium text-foreground">
              {a.value} · {a.label}
            </span>
            <span className="block text-[12px] text-muted-foreground">{a.hint}</span>
          </button>
        ))}
      </div>
      <p className="text-[12px] text-muted-foreground">Destructive commands (sudo, rm -rf /, …) are never allowed at any level. Only you can change this.</p>
      <label className="block space-y-1 max-w-xs">
        <span className="text-[12px] text-foreground">Reports to</span>
        <select className={inputFull} value={agent.reportsTo ?? ''} disabled={busy} onChange={(e) => save(() => updateAgent(agent.id, { reportsTo: e.target.value || null }))}>
          <option value="">Board</option>
          {all
            .filter((a) => a.id !== agent.id && a.status !== 'terminated')
            .map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
        </select>
      </label>
      <ErrorNote message={error} />
    </div>
  );
}

function Tools({ agent }: { agent: Agent }) {
  const rules = useOrgData(() => policyRules(agent.id), [agent.id]);
  const [error, setError] = useState<string | null>(null);
  return (
    <div className="space-y-4 max-w-2xl">
      <h2 className="text-[18px] font-semibold text-foreground">Tools</h2>
      <p className="text-[12px] text-muted-foreground">
        {agent.name} reads freely and edits only its own workspace. Anything else goes through Kite's policy gate, which asks you in the Inbox. Rules saved with "Always
        allow" are listed here.
      </p>
      <ErrorNote message={error ?? rules.error} />
      {(rules.data ?? []).length === 0 ? (
        <Empty>No always-allow rules yet.</Empty>
      ) : (
        <ul className="divide-y divide-border rounded-xl border border-border">
          {rules.data!.map((r) => (
            <li key={r.id} className="flex items-center gap-3 px-4 py-2.5 text-[13px]">
              <span className="font-mono text-foreground">{r.tool}</span>
              {r.pattern && <span className="font-mono text-muted-foreground">{r.pattern} …</span>}
              <span className="ml-auto text-[11px] text-muted-foreground">{ago(r.createdAt)}</span>
              <Button kind="ghost" className="px-2 py-1" onClick={() => removePolicyRule(r.id, agent.id).catch((e) => setError(orgErrorMessage(e)))}>
                Remove
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Revisions({ agent, all }: { agent: Agent; all: Agent[] }) {
  const revisions = useOrgData(() => agentRevisions(agent.id), [agent.id]);
  const [error, setError] = useState<string | null>(null);
  return (
    <div className="space-y-4 max-w-3xl">
      <h2 className="text-[18px] font-semibold text-foreground">Revisions</h2>
      <ErrorNote message={error ?? revisions.error} />
      {(revisions.data ?? []).length === 0 ? (
        <Empty>No changes yet.</Empty>
      ) : (
        <ul className="space-y-2">
          {revisions.data!.map((r) => (
            <li key={r.id} className="rounded-xl border border-border px-4 py-3 space-y-1">
              <div className="flex items-center gap-2 text-[12px]">
                <span className="text-foreground font-medium">{actorName(r.actor, all)}</span>
                <span className="text-muted-foreground">{r.source === 'rollback' ? 'restored an earlier setup' : `changed ${r.changedKeys.join(', ')}`}</span>
                <span className="ml-auto text-muted-foreground">{ago(r.createdAt)}</span>
                <Button kind="ghost" className="px-2 py-1" onClick={() => confirm('Restore the setup from before this change?') && restoreRevision(r.id).catch((e) => setError(orgErrorMessage(e)))}>
                  Restore before
                </Button>
              </div>
              {r.changedKeys.map((k) => (
                <p key={k} className="text-[11px] font-mono text-muted-foreground truncate">
                  {k}: <span className="line-through">{String(r.before[k] ?? '—').slice(0, 80)}</span> → <span className="text-foreground">{String(r.after[k] ?? '—').slice(0, 80)}</span>
                </p>
              ))}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function AgentActivity({ agent, all }: { agent: Agent; all: Agent[] }) {
  const page = useOrgData(() => ledger({ orgId: agent.orgId, agentId: agent.id, limit: 100 }), [agent.id]);
  return (
    <div className="space-y-4">
      <h2 className="text-[18px] font-semibold text-foreground">Activity</h2>
      {(page.data?.rows ?? []).length === 0 ? (
        <Empty>No activity yet.</Empty>
      ) : (
        <ul className="space-y-1.5">
          {page.data!.rows.map((r) => (
            <li key={r.seq} className="flex gap-3 text-[13px]">
              <span className="text-muted-foreground w-28 shrink-0">{ago(r.createdAt)}</span>
              <span className="text-foreground">{describeEntry(r, all)}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function AgentRuns({ agent, showCost }: { agent: Agent; showCost: boolean }) {
  const runs = useOrgData(() => listRuns(agent.orgId, { agentId: agent.id, limit: 100 }), [agent.id]);
  const list = runs.data ?? [];
  const total = list.reduce((s, r) => s + r.cost, 0);
  const [detail, setDetail] = useState<(typeof list)[number] | null>(null);
  return (
    <div className="space-y-4 max-w-3xl">
      <h2 className="text-[18px] font-semibold text-foreground">{showCost ? 'Costs' : 'Runs'}</h2>
      {showCost && <p className="text-[13px] text-foreground">{formatMoney(total)} across the last {list.length} runs</p>}
      {list.length === 0 ? (
        <Empty>No runs yet.</Empty>
      ) : (
        <table className="w-full text-[12px]">
          <thead>
            <tr className="text-left text-muted-foreground border-b border-border">
              <th className="py-2 font-normal">Status</th>
              <th className="py-2 font-normal">Started</th>
              <th className="py-2 font-normal text-right">Tokens in / out</th>
              <th className="py-2 font-normal text-right">Cost</th>
              <th className="py-2 font-normal"></th>
            </tr>
          </thead>
          <tbody>
            {list.map((r) => (
              <tr key={r.id} className="border-b border-border/50">
                <td className="py-2">
                  <RunStatusPill status={r.status} />
                </td>
                <td className="py-2 text-muted-foreground">{ago(r.createdAt)}</td>
                <td className="py-2 text-right tabular-nums">
                  {r.inputTokens.toLocaleString()} / {r.outputTokens.toLocaleString()}
                </td>
                <td className="py-2 text-right tabular-nums">{formatMoney(r.cost)}</td>
                <td className="py-2 text-right whitespace-nowrap">
                  <button onClick={() => setDetail(r)} className="text-[11px] text-muted-foreground hover:text-foreground hover:underline mr-2">
                    Details
                  </button>
                  {r.taskId && (
                    <button
                      onClick={() => useOrgUiStore.getState().openTask(r.taskId)}
                      className="text-[11px] text-muted-foreground hover:text-foreground hover:underline mr-2"
                      title="Open the source task"
                    >
                      Task
                    </button>
                  )}
                  <button
                    disabled={!r.chatId}
                    onClick={() => r.chatId && useAgentUiStore.getState().openChat(r.chatId)}
                    className="text-[11px] text-accent hover:underline disabled:text-muted-foreground disabled:no-underline"
                    title={r.error ?? 'Open this run’s transcript'}
                  >
                    {r.error ? 'Error · open' : 'Open'}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {detail && (
        <div className="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-8" onClick={() => setDetail(null)}>
          <div className="bg-background border border-border rounded-xl w-full max-w-lg p-5 space-y-3" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center gap-2">
              <h2 className="text-[14px] font-semibold text-foreground flex-1">Run {detail.id.slice(0, 8)}</h2>
              <button onClick={() => setDetail(null)} aria-label="Close" className="p-1 rounded text-muted-foreground hover:text-foreground"><X size={15} /></button>
            </div>
            <div className="grid grid-cols-2 gap-2 text-[12px]">
              <p><span className="text-muted-foreground">Status</span><br /><RunStatusPill status={detail.status} /></p>
              <p><span className="text-muted-foreground">Cost</span><br /><span className="tabular-nums">{formatMoney(detail.cost)}</span></p>
              <p><span className="text-muted-foreground">Started</span><br />{detail.startedAt ? ago(detail.startedAt) : '—'}</p>
              <p><span className="text-muted-foreground">Finished</span><br />{detail.finishedAt ? ago(detail.finishedAt) : '—'}</p>
              <p><span className="text-muted-foreground">Tokens in / out</span><br /><span className="tabular-nums">{detail.inputTokens.toLocaleString()} / {detail.outputTokens.toLocaleString()}</span></p>
              <p><span className="text-muted-foreground">Source task</span><br />{detail.taskId ? <button className="text-accent hover:underline" onClick={() => { setDetail(null); useOrgUiStore.getState().openTask(detail.taskId!); }}>Open task</button> : '—'}</p>
            </div>
            {detail.error && <p className="text-[12px] text-error whitespace-pre-wrap">{detail.error}</p>}
            <div className="flex gap-2">
              <Button disabled={!detail.chatId} onClick={() => { setDetail(null); if (detail.chatId) useAgentUiStore.getState().openChat(detail.chatId); }}>Open transcript</Button>
              <Button kind="ghost" onClick={() => setDetail(null)}>Close</Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function AgentBudget({ agent }: { agent: Agent }) {
  const lines = useOrgData(() => listBudgets(agent.orgId), [agent.id]);
  const mine = lines.data?.find((l) => l.policy.scope === 'agent' && l.policy.scopeId === agent.id);
  const [amount, setAmount] = useState('');
  const { busy, error, save } = useSave();
  useEffect(() => setAmount(mine ? String(mine.policy.amount / 1_000_000) : ''), [mine?.policy.amount]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="space-y-4 max-w-md">
      <h2 className="text-[18px] font-semibold text-foreground">Budgets</h2>
      {mine ? (
        <p className="text-[13px] text-foreground">
          {formatMoney(mine.spent)} spent this month of {formatMoney(mine.policy.amount)}
          {mine.reserved > 0 && <span className="text-muted-foreground"> · {formatMoney(mine.reserved)} reserved by running work</span>}
        </p>
      ) : (
        <p className="text-[13px] text-muted-foreground">No budget yet. {agent.name} is limited only by the company budget.</p>
      )}
      <label className="flex items-center gap-2 text-[12px] text-foreground">
        Monthly limit $
        <input className={cn(inputCls, 'w-32')} inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} placeholder="50" />
      </label>
      <p className="text-[11px] text-muted-foreground">Warns at 80%. At the limit {agent.name} pauses and asks you in the Inbox.</p>
      <SaveBar busy={busy} dirty={!!amount.trim()} error={error} onSave={() => save(() => setBudget(agent.orgId, 'agent', agent.id, Math.round(parseFloat(amount) * 1_000_000)))} />
    </div>
  );
}

function FinishSetup({ agent }: { agent: Agent }) {
  const items = useOrgData(() => agentSetup(agent.id), [agent.id, agent.updatedAt, agent.status]);
  const [open, setOpen] = useState(false);
  const setAgentTab = useOrgUiStore((s) => s.setAgentTab);
  const left = (items.data ?? []).filter((i) => !i.done);
  if (items.data && left.length === 0) return null;
  const go: Record<string, AgentTab> = { instructions: 'instructions', capabilities: 'instructions', budget: 'budgets', resumed: 'overview' };
  return (
    <div className="relative">
      <Button onClick={() => setOpen((v) => !v)}>
        <ListChecks size={14} /> Finish setup
      </Button>
      {open && (
        <div className="absolute right-0 mt-2 w-72 z-20 rounded-xl border border-border bg-surface shadow-xl p-3 space-y-1">
          {(items.data ?? []).map((i) => (
            <button
              key={i.key}
              disabled={i.done}
              onClick={() => {
                if (i.key === 'resumed') resumeAgent(agent.id).catch(() => {});
                else setAgentTab(go[i.key]);
                setOpen(false);
              }}
              className="w-full flex items-center gap-2 text-left text-[12px] px-2 py-1.5 rounded-md hover:bg-surface-hover disabled:hover:bg-transparent"
            >
              <span className={cn('w-3.5 h-3.5 rounded-full border', i.done ? 'bg-success border-success' : 'border-border-bright')} />
              <span className={i.done ? 'text-muted-foreground line-through' : 'text-foreground'}>{i.label}</span>
            </button>
          ))}
          <p className="text-[11px] text-muted-foreground px-2 pt-1">Advisory — you can resume without finishing.</p>
        </div>
      )}
    </div>
  );
}

function Header({ agent }: { agent: Agent }) {
  const assignTo = useOrgUiStore((s) => s.assignTo);
  // Stars are saved in Rust (`rust_org_toggle_star`) and listed in the sidebar's Starred group.
  const nav = useOrgData(() => navLinks(agent.orgId), [agent.orgId]);
  const star = (nav.data?.starred ?? []).some((l) => l.kind === 'agent' && l.id === agent.id);
  const [menu, setMenu] = useState(false);
  // Saved per person and company in Rust (`rust_org_primary_agent`): "ask anyone" and new tasks default to it.
  const primaryOf = useOrgData(() => primaryAgent(agent.orgId), [agent.orgId]);
  const primary = primaryOf.data === agent.id;
  // Open recoveries hold the agent's tasks until the Board retries, reassigns or resolves them.
  const recoveries = useOrgData(() => listRecoveries(agent.orgId, true), [agent.id]);
  const waiting = (recoveries.data ?? []).filter((r) => r.agentId === agent.id).length;
  const [error, setError] = useState<string | null>(null);
  const act = (fn: () => Promise<unknown>) => {
    setError(null);
    setMenu(false);
    fn().catch((e) => setError(orgErrorMessage(e)));
  };
  const paused = agent.status === 'paused' || agent.status === 'error';
  return (
    <div className="space-y-2 pb-6 border-b border-border">
      <div className="flex items-start gap-5">
        <AgentAvatar seed={agent.id} size={88} />
        <div className="flex-1 min-w-0 space-y-1 pt-1">
          <h1 className="text-[26px] font-semibold text-foreground leading-tight">{agent.name}</h1>
          <p className="text-[13px] text-muted-foreground">
            {HARNESS_LABEL[agent.provider] ?? agent.provider} · {agent.title || ROLE_LABEL[agent.role]}
          </p>
          <button className="text-[13px] text-muted-foreground hover:text-foreground" onClick={() => act(() => setPrimaryAgent(agent.orgId, primary ? null : agent.id).then(() => primaryOf.reload()))}>
            {primary ? '✓ Your primary agent' : 'Set as my primary'}
          </button>
        </div>
        <div className="flex items-center gap-2">
          <button aria-label={star ? 'Unstar' : 'Star'} onClick={() => act(() => toggleStar(agent.orgId, 'agent', agent.id).then(() => nav.reload()))} className="p-2 rounded-lg hover:bg-surface-hover">
            <Star size={17} className={star ? 'fill-warning text-warning' : 'text-muted-foreground'} />
          </button>
          <Button onClick={() => assignTo(agent.id)}>
            <Plus size={14} /> Assign Task
          </Button>
          <Button
            onClick={() => act(async () => {
              if (paused) await resumeAgent(agent.id);
              await runNow();
              if (waiting > 0) {
                useToastStore.getState().show({
                  kind: 'warning',
                  title: `${agent.name} has ${waiting} item${waiting === 1 ? '' : 's'} waiting in the Inbox`,
                  body: 'Run now only looks for ready work. Retry, reassign or resolve the recovery first.',
                  action: { label: 'Open the Inbox', run: () => useOrgUiStore.getState().setSection('inbox') },
                });
              }
            })}
            title={paused ? 'Resumes the agent and looks for its next ready task' : 'Looks for its next ready task now; Inbox recoveries and holds still block it'}
          >
            <Play size={14} /> Run now
          </Button>
          <FinishSetup agent={agent} />
          <div className="relative">
            <button aria-label="More" onClick={() => setMenu((v) => !v)} className="p-2 rounded-lg hover:bg-surface-hover text-muted-foreground">
              <MoreHorizontal size={17} />
            </button>
            {menu && (
              <div className="absolute right-0 mt-2 w-48 z-20 rounded-xl border border-border bg-surface shadow-xl p-1">
                {agent.status === 'paused' || agent.status === 'error' ? (
                  <button className="w-full text-left text-[12px] px-3 py-2 rounded-md hover:bg-surface-hover" onClick={() => act(() => resumeAgent(agent.id))}>
                    Resume
                  </button>
                ) : (
                  <button className="w-full text-left text-[12px] px-3 py-2 rounded-md hover:bg-surface-hover" onClick={() => act(() => pauseAgent(agent.id))}>
                    Pause
                  </button>
                )}
                {!agent.builtIn && agent.status !== 'terminated' && (
                  <button
                    className="w-full text-left text-[12px] px-3 py-2 rounded-md text-error hover:bg-error/10"
                    onClick={() => confirm(`Terminate ${agent.name}? This can't be undone; its history is kept.`) && act(() => terminateAgent(agent.id))}
                  >
                    Terminate
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      </div>
      <ErrorNote message={error} />
      {agent.status === 'error' && agent.errorReason && <p className="text-[12px] text-error">Last run failed: {agent.errorReason}</p>}
      {agent.status === 'paused' && agent.pauseReason && <p className="text-[12px] text-warning">Paused — {agent.pauseReason}</p>}
    </div>
  );
}

/** One agent's page; `agentId` must belong to `orgId`. */
export function AgentDetail({ agentId, orgId }: { agentId: string; orgId: string }) {
  const { agentTab, setAgentTab, setSection } = useOrgUiStore();
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const all = agents.data ?? [];
  const agent = all.find((a) => a.id === agentId);
  // A repo agent gets a Repository tab (repo-agents.tsx); ordinary agents don't. Every agent has Memory (agent-memory.tsx).
  const repo = useRepoAgent(agentId);

  const nav = repo.data ? NAV.map((g, i) => (i === 0 ? { ...g, items: [g.items[0], { tab: 'repository' as AgentTab, label: 'Repository', icon: FolderGit2 }, ...g.items.slice(1)] } : g)) : NAV;

  if (!agent) return <NotFound what="agent" error={agents.error} loading={!agents.data && !agents.error} onBack={() => setSection('agents')} backLabel="Back to agents" />;
  const body = (() => {
    switch (agentTab) {
      case 'overview':
        return <Overview agent={agent} all={all} />;
      case 'repository':
        return repo.data ? <RepoAgentPanel agentId={agent.id} /> : <Overview agent={agent} all={all} />;
      case 'instructions':
        return <Instructions agent={agent} />;
      case 'memory':
        return <AgentMemoryPanel agentId={agent.id} />;
      case 'runtime':
        return (
          <div className="space-y-4">
            <AgentEnvironment orgId={agent.orgId} agentId={agent.id} />
            <AgentPoolPicker orgId={agent.orgId} agentId={agent.id} />
            <Runtime agent={agent} />
          </div>
        );
      case 'permissions':
        return <Permissions agent={agent} all={all} />;
      case 'tools':
        return <Tools agent={agent} />;
      case 'revisions':
        return <Revisions agent={agent} all={all} />;
      case 'activity':
        return <AgentActivity agent={agent} all={all} />;
      case 'runs':
        return <AgentRuns agent={agent} showCost={false} />;
      case 'costs':
        return <AgentRuns agent={agent} showCost />;
      case 'budgets':
        return <AgentBudget agent={agent} />;
      case 'chat':
        return <ChatPane agentId={agent.id} orgId={agent.orgId} />;
      case 'skills':
        return <AgentSkills agent={agent} />;
      case 'secrets':
        return <SecretBindings orgId={agent.orgId} targetType="agent" targetId={agent.id} targetName={agent.name} />;
      case 'channels':
        return <AgentChannels agent={agent} />;
      case 'api-keys':
        return <AgentApiKeys agent={agent} />;
    }
  })();

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center gap-2 px-6 border-b border-border text-[12px] tracking-[0.12em] uppercase">
        <button className="text-muted-foreground hover:text-foreground font-semibold" onClick={() => setSection('agents')}>
          Agents
        </button>
        <ChevronRight size={14} className="text-muted-foreground" />
        <span className="text-foreground font-semibold normal-case tracking-normal text-[13px]">{agent.name}</span>
      </header>
      <div className="flex flex-1 min-h-0">
        <nav className="w-60 shrink-0 border-r border-border overflow-y-auto p-3 space-y-4">
          {nav.map((g) => (
            <div key={g.group} className="space-y-0.5 border-t border-border/60 pt-3 first:border-t-0 first:pt-0">
              <p className="px-3 pb-1 text-[11px] font-semibold uppercase tracking-[0.12em] text-muted-foreground">{g.group}</p>
              {g.items.map((it) => (
                <button
                  key={it.tab}
                  onClick={() => setAgentTab(it.tab)}
                  className={cn(
                    'w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-[13px]',
                    agentTab === it.tab ? 'bg-surface-active text-foreground font-medium' : 'text-muted-foreground hover:text-foreground hover:bg-surface-hover',
                  )}
                >
                  <it.icon size={15} />
                  {it.label}
                </button>
              ))}
            </div>
          ))}
        </nav>
        <div className="flex-1 overflow-y-auto px-8 py-6 space-y-6">
          <Header agent={agent} />
          {body}
        </div>
      </div>
    </div>
  );
}

/** Harness tab: "Test setup" checks the CLI, the account's sign-in and the model before the agent runs. */
function SetupCheck({ agentId }: { agentId: string }) {
  const setAgentTab = useOrgUiStore((s) => s.setAgentTab);
  const [check, setCheck] = useState<AgentCheck | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setError(null);
    try {
      setCheck(await checkAgent(agentId));
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const modelNeedsPicking = check?.steps.some((s) => s.label === 'Model' && !s.ok);
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap gap-2">
        <Button kind="secondary" disabled={busy} onClick={run}>
          {busy ? 'Checking…' : 'Test setup'}
        </Button>
        {modelNeedsPicking && (
          <Button kind="secondary" onClick={() => setAgentTab('runtime')}>
            Pick a model
          </Button>
        )}
      </div>
      <ErrorNote message={error} />
      {check && (
        <ul className="rounded-lg border border-border divide-y divide-border/60 text-[12px]">
          {check.steps.map((s) => (
            <li key={s.label} className="flex gap-2 px-3 py-2">
              <span className={s.ok ? 'text-success' : 'text-error'}>{s.ok ? '✓' : '✗'}</span>
              <span className="text-foreground w-36 shrink-0">{s.label}</span>
              <span className="text-muted-foreground break-all">{s.detail}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
