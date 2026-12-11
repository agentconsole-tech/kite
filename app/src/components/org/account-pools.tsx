// Account pools: a company's named
// sets of the agent CLI's accounts, and which agents use one. Rust checks a
// pool, picks the account at each run start (a task keeps its account;
// round-robin, or usage-aware skipping accounts over the threshold) and logs
// `run.account_routed`; this is the form. `AccountPoolsCard` sits in
// Org → Runtime, `AgentPoolPicker` on Agent → Runtime.

import { useState } from 'react';
import { Layers, Plus, Trash2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { listAccounts } from '../../lib/agent-api';
import { createAccountPool, deleteAccountPool, listAccountPools, orgErrorMessage, setAgentPool, updateAccountPool } from '../../lib/org-api';
import type { AccountPool, PoolConfig, PoolMode } from '../../types/org';
import { Button, Card, Empty, ErrorNote, inputCls, inputFull } from './ui';

const MODE_LABEL: Record<PoolMode, string> = { round_robin: 'Take turns', usage_aware: 'Skip busy accounts' };

/** Edit one pool's settings (new or existing). */
function PoolForm({ initial, onSave, onCancel }: { initial: PoolConfig; onSave: (c: PoolConfig) => Promise<boolean>; onCancel?: () => void }) {
  const accounts = useOrgData(() => listAccounts(), []);
  const [cfg, setCfg] = useState<PoolConfig>(initial);
  const has = (id: string) => cfg.members.some((m) => m.accountId === id);
  const toggle = (id: string) => setCfg((c) => ({ ...c, members: has(id) ? c.members.filter((m) => m.accountId !== id) : [...c.members, { accountId: id, model: null }] }));
  const setModel = (id: string, model: string) => setCfg((c) => ({ ...c, members: c.members.map((m) => (m.accountId === id ? { ...m, model: model || null } : m)) }));
  return (
    <div className="space-y-2 text-[12px]">
      <div className="flex items-center gap-2">
        <input className={cn(inputCls, 'flex-1')} value={cfg.name} onChange={(e) => setCfg({ ...cfg, name: e.target.value })} placeholder="Pool name, e.g. Max plans" />
        <select className={inputCls} value={cfg.mode} onChange={(e) => setCfg({ ...cfg, mode: e.target.value as PoolMode })} aria-label="How it picks">
          {(Object.keys(MODE_LABEL) as PoolMode[]).map((m) => (
            <option key={m} value={m}>{MODE_LABEL[m]}</option>
          ))}
        </select>
        {cfg.mode === 'usage_aware' && (
          <label className="flex items-center gap-1 text-muted-foreground">
            over <input className={cn(inputCls, 'w-14')} type="number" min={1} max={100} value={cfg.thresholdPercent} onChange={(e) => setCfg({ ...cfg, thresholdPercent: Number(e.target.value) })} />%
          </label>
        )}
      </div>
      <ul className="space-y-1">
        {(accounts.data ?? []).map((a) => (
          <li key={a.id} className="flex items-center gap-2">
            <input type="checkbox" checked={has(a.id)} onChange={() => toggle(a.id)} aria-label={`Use ${a.label}`} />
            <span className="flex-1 text-foreground">{a.label}{a.email ? ` · ${a.email}` : ''}{a.plan ? ` · ${a.plan}` : ''}{!a.loggedIn && <span className="text-warning"> · signed out</span>}</span>
            {has(a.id) && <input className={cn(inputCls, 'w-36 py-0.5')} value={cfg.members.find((m) => m.accountId === a.id)?.model ?? ''} onChange={(e) => setModel(a.id, e.target.value)} placeholder="Model (agent's own)" />}
          </li>
        ))}
      </ul>
      <div className="flex gap-2">
        <Button kind="primary" disabled={!cfg.name.trim() || cfg.members.length === 0} onClick={() => onSave(cfg)}>Save pool</Button>
        {onCancel && <Button kind="ghost" onClick={onCancel}>Cancel</Button>}
      </div>
    </div>
  );
}

/** Org → Runtime: the company's account pools. */
export function AccountPoolsCard({ orgId }: { orgId: string }) {
  const pools = useOrgData(() => listAccountPools(orgId), [orgId]);
  const accounts = useOrgData(() => listAccounts(), []);
  const [editing, setEditing] = useState<string | 'new' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const label = (id: string) => accounts.data?.find((a) => a.id === id)?.label ?? id;
  const save = async (fn: () => Promise<unknown>) => {
    setError(null);
    try {
      await fn();
      setEditing(null);
      pools.reload();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    }
  };
  return (
    <Card title={<span className="flex items-center gap-1.5"><Layers size={12} /> Account pools</span>} action={editing === null && <Button onClick={() => setEditing('new')}><Plus size={12} /> New pool</Button>}>
      <div className="space-y-3">
        <p className="text-[12px] text-muted-foreground">Spread an agent's runs over several accounts. A task stays on the account it started with; "Skip busy accounts" passes over one whose last reported use is over the threshold, and waits for a reset when all are.</p>
        <ErrorNote message={error} />
        {editing === 'new' && <PoolForm initial={{ name: '', mode: 'round_robin', thresholdPercent: 90, members: [] }} onSave={(c) => save(() => createAccountPool(orgId, c))} onCancel={() => setEditing(null)} />}
        {(pools.data ?? []).length === 0 && editing !== 'new' && <Empty>No pools. Agents use their own account.</Empty>}
        {(pools.data ?? []).map((p: AccountPool) =>
          editing === p.id ? (
            <PoolForm key={p.id} initial={p} onSave={(c) => save(() => updateAccountPool(p.id, c))} onCancel={() => setEditing(null)} />
          ) : (
            <div key={p.id} className="flex items-center gap-2 rounded-lg border border-border px-3 py-2 text-[12px]">
              <div className="flex-1 min-w-0">
                <p className="text-foreground">{p.name} · <span className="text-muted-foreground">{MODE_LABEL[p.mode]}{p.mode === 'usage_aware' ? ` over ${p.thresholdPercent}%` : ''}</span></p>
                <p className="text-[11px] text-muted-foreground truncate">{p.members.map((m) => label(m.accountId) + (m.model ? ` (${m.model})` : '')).join(', ')} · {p.agentIds.length} agent{p.agentIds.length === 1 ? '' : 's'}</p>
              </div>
              <Button kind="ghost" onClick={() => setEditing(p.id)}>Edit</Button>
              <button aria-label="Delete pool" onClick={() => confirm(`Delete ${p.name}? Its agents go back to their own account.`) && save(() => deleteAccountPool(p.id))} className="p-1 rounded hover:bg-surface-hover text-error">
                <Trash2 size={13} />
              </button>
            </div>
          ),
        )}
      </div>
    </Card>
  );
}

/** Agent → Runtime: run on its own account, or on a pool. */
export function AgentPoolPicker({ orgId, agentId }: { orgId: string; agentId: string }) {
  const pools = useOrgData(() => listAccountPools(orgId), [orgId]);
  const [error, setError] = useState<string | null>(null);
  const current = pools.data?.find((p) => p.agentIds.includes(agentId))?.id ?? '';
  if ((pools.data ?? []).length === 0) return null;
  return (
    <div className="space-y-1 text-[12px]">
      <label className="flex items-center gap-2">
        <span className="text-foreground">Account</span>
        <select className={cn(inputFull, 'w-56 py-1')} value={current} onChange={(e) => setAgentPool(agentId, e.target.value || null).then(pools.reload).catch((x) => setError(orgErrorMessage(x)))} aria-label="Account pool">
          <option value="">Its own account</option>
          {pools.data!.map((p) => (
            <option key={p.id} value={p.id}>Pool: {p.name}</option>
          ))}
        </select>
      </label>
      <ErrorNote message={error} />
    </div>
  );
}
