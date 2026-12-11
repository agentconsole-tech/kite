// Agents list (Company → Agents): search, list / org-chart toggle, filters,
// bulk pause/resume, and the harness, connection and model of each agent; Teams
// and Templates open their catalogs (teams.tsx, templates.tsx); New repo agent
// crafts an agent for one repository of a project (repo-agents.tsx).

import { useEffect, useMemo, useState } from 'react';
import { Filter, FolderGit2, LayoutTemplate, List, Network, Plus, Search, Users, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { hireAgent, listAgents, orgChart, orgErrorMessage, pauseAgent, resumeAgent } from '../../lib/org-api';
import { listAccounts, listProviders, providerOptions } from '../../lib/agent-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Account, ModelOption, ProviderInfo } from '../../types/agent';
import type { Agent, AgentRole, AgentStatus, TreeNode } from '../../types/org';
import { AUTONOMY } from './first-run';
import { NewRepoAgentForm } from './repo-agents';
import { TemplatesPanel } from './templates';
import { TeamsPanel } from './teams';
import { AgentAvatar, AgentStatusPill, Button, Empty, ErrorNote, HARNESS_LABEL, inputCls, inputFull } from './ui';

/** Display name for each agent role. */
export const ROLE_LABEL: Record<AgentRole, string> = {
  ceo: 'CEO',
  cto: 'CTO',
  cmo: 'CMO',
  cfo: 'CFO',
  security: 'Security',
  engineer: 'Engineer',
  designer: 'Designer',
  pm: 'Product',
  qa: 'QA',
  devops: 'DevOps',
  researcher: 'Research',
  general: 'General',
};

/** Which login an agent uses, for display. */
export function connectionLabel(agent: Agent, accounts: Account[] | null): string {
  if (!agent.accountId) return "Responsible user's default";
  return accounts?.find((a) => a.id === agent.accountId)?.label ?? 'Local credentials';
}

/** The agent runtime's CLI accounts (`null` while loading). */
export function useAccounts(): Account[] | null {
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  useEffect(() => {
    listAccounts().then(setAccounts).catch(() => setAccounts([]));
  }, []);
  return accounts;
}

/** Models the selected harness offers (for model pickers). */
export function useModels(provider = 'claude'): ModelOption[] {
  const [models, setModels] = useState<ModelOption[]>([]);
  useEffect(() => {
    setModels([]);
    providerOptions(provider).then((o) => setModels(o.models)).catch(() => setModels([]));
  }, [provider]);
  return models;
}

/** Harnesses Kite has an adapter for, from the provider registry. */
export function useHarnesses(): ProviderInfo[] {
  const [rows, setRows] = useState<ProviderInfo[]>([]);
  useEffect(() => {
    listProviders().then(setRows).catch(() => setRows([]));
  }, []);
  return rows;
}

/** What to offer in a harness picker: every verified adapter, always including
 *  Claude Code and OpenCode (the list can be empty while it loads). */
export function harnessChoices(rows: ProviderInfo[], current?: string): { provider: string; name: string }[] {
  const out: { provider: string; name: string }[] = rows
    .filter((r) => r.verified)
    .map((r) => ({ provider: r.id, name: r.name }));
  const add = (provider: string, name: string) => {
    if (!out.some((h) => h.provider === provider)) out.unshift({ provider, name });
  };
  if (current) add(current, HARNESS_LABEL[current] ?? current);
  add('claude', 'Claude Code');
  if (!out.some((h) => h.provider === 'opencode')) out.push({ provider: 'opencode', name: 'OpenCode' });
  return out;
}

function NewAgentForm({ orgId, agents, onClose }: { orgId: string; agents: Agent[]; onClose: () => void }) {
  const harnesses = useHarnesses();
  const [provider, setProvider] = useState('claude');
  const models = useModels(provider);
  const [name, setName] = useState('');
  const [role, setRole] = useState<AgentRole>('engineer');
  const [reportsTo, setReportsTo] = useState('');
  const [model, setModel] = useState('');
  const [autonomy, setAutonomy] = useState(1);
  const [capabilities, setCapabilities] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await hireAgent({ orgId, name: name.trim(), role, provider, reportsTo: reportsTo || null, model: model || null, autonomy, capabilities: capabilities.trim() || undefined });
      onClose();
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form onSubmit={submit} className="rounded-xl border border-border bg-surface/50 p-4 space-y-3">
      <div className="flex items-center justify-between">
        <p className="text-[13px] font-semibold text-foreground">New agent</p>
        <button type="button" aria-label="Close" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>
      <div className="grid grid-cols-3 gap-3">
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Name</span>
          <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="CTO" required autoFocus />
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Role</span>
          <select className={inputFull} value={role} onChange={(e) => setRole(e.target.value as AgentRole)}>
            {Object.entries(ROLE_LABEL).map(([v, l]) => (
              <option key={v} value={v}>
                {l}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Harness</span>
          <select
            className={inputFull}
            value={provider}
            onChange={(e) => {
              setProvider(e.target.value);
              setModel('');
            }}
          >
            {harnessChoices(harnesses).map((h) => (
              <option key={h.provider} value={h.provider}>
                {h.name}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Reports to</span>
          <select className={inputFull} value={reportsTo} onChange={(e) => setReportsTo(e.target.value)}>
            <option value="">Board</option>
            {agents
              .filter((a) => a.status !== 'terminated')
              .map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Default model</span>
          <select className={inputFull} value={model} onChange={(e) => setModel(e.target.value)}>
            <option value="">{provider === 'opencode' ? 'Default: DeepSeek V4.1 Flash' : `${HARNESS_LABEL[provider] ?? provider} default`}</option>
            {models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Autonomy</span>
          <select className={inputFull} value={autonomy} onChange={(e) => setAutonomy(Number(e.target.value))}>
            {AUTONOMY.map((a) => (
              <option key={a.value} value={a.value}>
                {a.label}
              </option>
            ))}
          </select>
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Good at</span>
          <input className={inputFull} value={capabilities} onChange={(e) => setCapabilities(e.target.value)} placeholder="Backend, Postgres, Stripe" />
        </label>
      </div>
      <ErrorNote message={error} />
      <div className="flex items-center gap-3">
        <Button kind="primary" type="submit" disabled={busy || !name.trim()}>
          Hire agent
        </Button>
        <span className="text-[11px] text-muted-foreground">Starts paused. Resume it when you're ready.</span>
      </div>
    </form>
  );
}

function ChartNode({ node, agents, depth }: { node: TreeNode; agents: Agent[]; depth: number }) {
  const openAgent = useOrgUiStore((s) => s.openAgent);
  const agent = agents.find((a) => a.id === node.id);
  return (
    <li>
      <button
        onClick={() => openAgent(node.id)}
        className="flex items-center gap-2.5 rounded-xl border border-border bg-surface/60 px-3 py-2 hover:border-border-bright"
        style={{ marginLeft: depth * 28 }}
      >
        <AgentAvatar seed={node.id} size={26} />
        <span className="text-left">
          <span className="block text-[12px] font-medium text-foreground">{node.name}</span>
          <span className="block text-[11px] text-muted-foreground">
            {agent ? ROLE_LABEL[agent.role] : ''}
            {node.headcount ? ` · ${node.headcount} report${node.headcount === 1 ? '' : 's'}` : ''}
          </span>
        </span>
        <AgentStatusPill status={node.status} />
      </button>
      {node.children.length > 0 && (
        <ul className="mt-2 space-y-2 border-l border-border/60" style={{ marginLeft: depth * 28 + 14 }}>
          {node.children.map((c) => (
            <ChartNode key={c.id} node={c} agents={agents} depth={1} />
          ))}
        </ul>
      )}
    </li>
  );
}

/** The org's agents, as a table or the reporting tree. */
export function AgentsList({ orgId }: { orgId: string }) {
  const openAgent = useOrgUiStore((s) => s.openAgent);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const chart = useOrgData(() => orgChart(orgId), [orgId]);
  const accounts = useAccounts();
  const [query, setQuery] = useState('');
  const [view, setView] = useState<'list' | 'chart'>('list');
  const [status, setStatus] = useState<AgentStatus | ''>('');
  const [showFilter, setShowFilter] = useState(false);
  const [adding, setAdding] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [teams, setTeams] = useState(false);
  const [crafting, setCrafting] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);

  const all = agents.data ?? [];
  const rows = useMemo(
    () =>
      all.filter(
        (a) =>
          (status ? a.status === status : a.status !== 'terminated') &&
          (!query.trim() || `${a.name} ${a.title ?? ''} ${ROLE_LABEL[a.role]}`.toLowerCase().includes(query.trim().toLowerCase())),
      ),
    [all, query, status],
  );

  const bulk = async (fn: (id: string) => Promise<unknown>) => {
    setError(null);
    try {
      for (const id of selected) await fn(id);
      setSelected(new Set());
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const toggle = (id: string) =>
    setSelected((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Agents</h1>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4">
        <div className="flex items-center gap-3">
          <label className="relative w-80">
            <Search size={14} className="absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
            <input data-page-search className={cn(inputFull, 'pl-8 py-2')} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search agents..." />
          </label>
          <div className="flex rounded-lg border border-border overflow-hidden">
            <button aria-label="List" onClick={() => setView('list')} className={cn('p-2', view === 'list' ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:bg-surface-hover')}>
              <List size={15} />
            </button>
            <button aria-label="Org chart" onClick={() => setView('chart')} className={cn('p-2', view === 'chart' ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:bg-surface-hover')}>
              <Network size={15} />
            </button>
          </div>
          <Button className="ml-auto" onClick={() => setTeams((v) => !v)}>
            <Users size={14} /> Teams
          </Button>
          <Button onClick={() => setBrowsing((v) => !v)}>
            <LayoutTemplate size={14} /> Templates
          </Button>
          <Button onClick={() => setCrafting(true)}>
            <FolderGit2 size={14} /> New repo agent
          </Button>
          <Button onClick={() => setAdding(true)}>
            <Plus size={14} /> New Agent
          </Button>
        </div>

        {teams && <TeamsPanel orgId={orgId} onClose={() => setTeams(false)} />}
        {browsing && <TemplatesPanel orgId={orgId} onClose={() => setBrowsing(false)} />}
        {adding && <NewAgentForm orgId={orgId} agents={all} onClose={() => setAdding(false)} />}
        {crafting && <NewRepoAgentForm orgId={orgId} agents={all} onClose={() => setCrafting(false)} />}

        <div className="flex items-center gap-3 min-h-[28px]">
          <button aria-label="Filter" onClick={() => setShowFilter((v) => !v)} className={cn('p-1 rounded hover:bg-surface-hover', status ? 'text-accent' : 'text-muted-foreground')}>
            <Filter size={15} />
          </button>
          {showFilter && (
            <select className={cn(inputCls, 'w-48 py-1')} value={status} onChange={(e) => setStatus(e.target.value as AgentStatus | '')}>
              <option value="">All active agents</option>
              <option value="running">Working</option>
              <option value="idle">Idle</option>
              <option value="paused">Paused</option>
              <option value="error">Needs attention</option>
              <option value="pending_approval">Awaiting approval</option>
              <option value="terminated">Terminated</option>
            </select>
          )}
          {selected.size > 0 && (
            <span className="flex items-center gap-2 text-[12px] text-muted-foreground">
              {selected.size} selected
              <Button className="py-1" onClick={() => bulk((id) => resumeAgent(id))}>Resume</Button>
              <Button className="py-1" onClick={() => bulk((id) => pauseAgent(id, 'Paused from the agents list'))}>Pause</Button>
            </span>
          )}
          <span className="ml-auto text-[12px] text-muted-foreground">
            {rows.length} agent{rows.length === 1 ? '' : 's'}
          </span>
        </div>
        <ErrorNote message={error ?? agents.error} />

        {view === 'chart' ? (
          (chart.data ?? []).length === 0 ? (
            <Empty>No agents yet.</Empty>
          ) : (
            <div className="space-y-2">
              <p className="inline-flex items-center gap-2 rounded-xl border border-border px-3 py-2 text-[12px] font-medium text-foreground">Board</p>
              <ul className="space-y-2 border-l border-border/60 ml-4 pl-3">
                {chart.data!.map((n) => (
                  <ChartNode key={n.id} node={n} agents={all} depth={0} />
                ))}
              </ul>
            </div>
          )
        ) : rows.length === 0 ? (
          <Empty>{all.length ? 'No agents match.' : 'No agents yet. Hire your first one with New Agent.'}</Empty>
        ) : (
          <table className="w-full text-[13px]">
            <thead>
              <tr className="text-left text-[12px] text-muted-foreground border-b border-border">
                <th className="w-10 py-2.5 pl-2">
                  <input
                    type="checkbox"
                    aria-label="Select all"
                    checked={selected.size > 0 && selected.size === rows.length}
                    onChange={(e) => setSelected(e.target.checked ? new Set(rows.map((r) => r.id)) : new Set())}
                  />
                </th>
                <th className="py-2.5 font-normal">Agent</th>
                <th className="py-2.5 font-normal w-40" />
                <th className="py-2.5 font-normal">Harness</th>
                <th className="py-2.5 font-normal">Connection</th>
                <th className="py-2.5 font-normal">Default model</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((a) => (
                <tr key={a.id} onClick={() => openAgent(a.id)} className="border-b border-border/60 hover:bg-surface-hover cursor-pointer">
                  <td className="py-3 pl-2" onClick={(e) => e.stopPropagation()}>
                    <input type="checkbox" aria-label={`Select ${a.name}`} checked={selected.has(a.id)} onChange={() => toggle(a.id)} />
                  </td>
                  <td className="py-3">
                    <span className="flex items-center gap-3">
                      <AgentAvatar seed={a.id} size={34} />
                      <span>
                        <span className="block text-foreground">{a.name}</span>
                        <span className="block text-[12px] text-muted-foreground">{a.title || ROLE_LABEL[a.role]}</span>
                      </span>
                    </span>
                  </td>
                  <td className="py-3">
                    <AgentStatusPill status={a.status} />
                  </td>
                  <td className="py-3 text-foreground">{HARNESS_LABEL[a.provider] ?? a.provider}</td>
                  <td className="py-3 text-foreground">{connectionLabel(a, accounts)}</td>
                  <td className="py-3 font-mono text-[12px] text-foreground">{a.model ?? 'CLI default'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
