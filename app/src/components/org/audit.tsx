// Audit (Company → Audit): Ledger activity with CSV export, timeline, runs,
// costs, budgets, agent commentary and feedback (feedback.tsx). Sentences come from `describe.ts`.

import { FeedbackTab } from './feedback';
import { useState } from 'react';
import { Download, FileText } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { createTask, ledger, ledgerCsv, linkSubscription, listAgents, listBudgets, listCommentary, listIncidents, listProjects, listRuns, listSubscriptions, orgErrorMessage, recoverCosts, saveSubscription, setBudget, setSubscriptionStatus, spendBy, timeline } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { LedgerRow, NewSubscription, Subscription, SubscriptionInterval, SubscriptionStatus } from '../../types/org';
import { describeEntry } from './describe';
import { DiligencePackModal } from './diligence';
import { agentName, ago, Button, Card, Empty, ErrorNote, formatMoney, inputCls, RunStatusPill } from './ui';

type Tab = 'activity' | 'timeline' | 'commentary' | 'runs' | 'costs' | 'budgets' | 'feedback';

function ActivityTab({ orgId }: { orgId: string }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [actorType, setActorType] = useState<'' | 'board' | 'agent' | 'system'>('');
  const [agentId, setAgentId] = useState('');
  const [prefix, setPrefix] = useState('');
  const [older, setOlder] = useState<LedgerRow[]>([]);
  const query = { orgId, actorType: actorType || undefined, agentId: agentId || undefined, actionPrefix: prefix || undefined, limit: 100 };
  const page = useOrgData(() => ledger(query), [orgId, actorType, agentId, prefix]);
  const [cursor, setCursor] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const rows = [...(page.data?.rows ?? []), ...older];
  const next = older.length ? cursor : page.data?.nextBeforeSeq ?? null;

  const loadMore = async () => {
    if (!next) return;
    try {
      const p = await ledger({ ...query, beforeSeq: next });
      setOlder((o) => [...o, ...p.rows]);
      setCursor(p.nextBeforeSeq);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };

  const exportCsv = async () => {
    try {
      const csv = await ledgerCsv(query);
      const { save } = await import('@tauri-apps/plugin-dialog');
      const path = await save({ defaultPath: 'kite-ledger.csv', filters: [{ name: 'CSV', extensions: ['csv'] }] });
      if (path) {
        const { writeTextFile } = await import('@tauri-apps/plugin-fs');
        await writeTextFile(path, csv);
      }
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };

  const reset = (fn: () => void) => {
    setOlder([]);
    setCursor(null);
    fn();
  };

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <select className={cn(inputCls, 'w-36')} value={actorType} onChange={(e) => reset(() => setActorType(e.target.value as never))}>
          <option value="">Anyone</option>
          <option value="board">You</option>
          <option value="agent">Agents</option>
          <option value="system">Kite</option>
        </select>
        <select className={cn(inputCls, 'w-44')} value={agentId} onChange={(e) => reset(() => setAgentId(e.target.value))}>
          <option value="">All agents</option>
          {(agents.data ?? []).map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
            </option>
          ))}
        </select>
        <select className={cn(inputCls, 'w-40')} value={prefix} onChange={(e) => reset(() => setPrefix(e.target.value))}>
          <option value="">All events</option>
          <option value="task.">Tasks</option>
          <option value="agent.">Agents</option>
          <option value="run.">Runs</option>
          <option value="approval.">Approvals</option>
          <option value="budget.">Budgets</option>
          <option value="cost.">Costs</option>
          <option value="policy.">Policy</option>
          <option value="tool.">Tool calls</option>
          <option value="routine.">Routines</option>
          <option value="document.">Documents</option>
          <option value="annotation.">Doc comments</option>
          <option value="interaction.">Questions</option>
          <option value="message.">Follow-ups</option>
          <option value="recovery.">Recovery</option>
        </select>
        <Button className="ml-auto" onClick={exportCsv}>
          <Download size={13} /> Export CSV
        </Button>
      </div>
      <ErrorNote message={error ?? page.error} />
      {rows.length === 0 ? (
        <Empty>No activity matches.</Empty>
      ) : (
        <table className="w-full text-[12px]">
          <tbody>
            {rows.map((r) => (
              <tr key={r.seq} className="border-b border-border/50 align-top">
                <td className="py-2 pr-4 text-muted-foreground whitespace-nowrap w-32" title={r.createdAt}>
                  {ago(r.createdAt)}
                </td>
                <td className="py-2 text-foreground">{describeEntry(r, agents.data)}</td>
                <td className="py-2 pl-4 font-mono text-[11px] text-muted-foreground whitespace-nowrap">{r.action}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {next && (
        <Button kind="ghost" onClick={loadMore}>
          Load older
        </Button>
      )}
    </div>
  );
}

function TimelineTab({ orgId }: { orgId: string }) {
  const days = useOrgData(() => timeline(orgId, 60), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const label = (date: string) =>
    new Date(`${date}T12:00:00`).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });
  if ((days.data ?? []).length === 0) return <Empty>Nothing in the last 60 days.</Empty>;
  return (
    <ol className="relative border-l border-border ml-2 space-y-6 max-w-3xl">
      {days.data!.map((d) => (
        <li key={d.date} className="pl-5">
          <span className="absolute -left-[5px] mt-1.5 w-2.5 h-2.5 rounded-full bg-accent" aria-hidden />
          <p className="text-[13px] font-semibold text-foreground">{label(d.date)}</p>
          <p className="text-[11px] text-muted-foreground">
            {d.tasksCreated} created · {d.tasksDone} done · {d.runs} runs{d.failedRuns ? ` (${d.failedRuns} failed)` : ''} · {d.decisions} decisions · {formatMoney(d.spend)}
          </p>
          {d.highlights.length > 0 && (
            <ul className="mt-2 space-y-1">
              {d.highlights.map((h) => (
                <li key={h.seq} className="text-[12px] text-foreground">
                  <span className="text-muted-foreground tabular-nums mr-2">{new Date(h.createdAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}</span>
                  {describeEntry(h, agents.data)}
                </li>
              ))}
            </ul>
          )}
        </li>
      ))}
    </ol>
  );
}

function CommentaryTab({ orgId }: { orgId: string }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [kind, setKind] = useState<'' | 'complaint' | 'suggestion'>('');
  const [agentId, setAgentId] = useState('');
  const [search, setSearch] = useState('');
  const items = useOrgData(() => listCommentary(orgId, { kind: kind || undefined, agentId: agentId || undefined, search: search || undefined }), [orgId, kind, agentId, search]);
  const [error, setError] = useState<string | null>(null);
  const toTask = async (body: string, kindLabel: string) => {
    try {
      const firstLine = body.split('\n')[0].slice(0, 80);
      const created = await createTask({ orgId, title: `${kindLabel}: ${firstLine}`, description: body });
      openTask(created.task.id);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <div className="space-y-3 max-w-4xl">
      <p className="text-[12px] text-muted-foreground">Suggestions and complaints your agents filed about their tools, instructions and setup.</p>
      <div className="flex flex-wrap items-center gap-2">
        <select className={cn(inputCls, 'w-36')} value={kind} onChange={(e) => setKind(e.target.value as never)}>
          <option value="">All kinds</option>
          <option value="suggestion">Suggestions</option>
          <option value="complaint">Complaints</option>
        </select>
        <select className={cn(inputCls, 'w-44')} value={agentId} onChange={(e) => setAgentId(e.target.value)}>
          <option value="">All agents</option>
          {(agents.data ?? []).map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
            </option>
          ))}
        </select>
        <input data-page-search className={cn(inputCls, 'w-64')} value={search} onChange={(e) => setSearch(e.target.value)} placeholder="Search text" />
      </div>
      <ErrorNote message={error ?? items.error} />
      {(items.data ?? []).length === 0 ? (
        <Empty>No agent commentary yet. Suggestions and complaints appear here when agents submit them.</Empty>
      ) : (
        <ul className="space-y-2">
          {items.data!.map((c) => (
            <li key={c.id} className="rounded-xl border border-border px-4 py-3 space-y-1.5">
              <p className="flex items-center gap-2 text-[11px] text-muted-foreground">
                <span className={cn('px-1.5 py-0.5 rounded-md font-medium', c.kind === 'complaint' ? 'bg-error/10 text-error' : 'bg-info/10 text-info')}>
                  {c.kind === 'complaint' ? 'Complaint' : 'Suggestion'}
                </span>
                <span className="text-foreground">{agentName(c.agentId, agents.data, 'Agent')}</span> · {ago(c.createdAt)}
                {c.taskId && (
                  <button className="text-accent hover:underline" onClick={() => openTask(c.taskId)}>
                    from a task
                  </button>
                )}
                <Button kind="ghost" className="ml-auto px-2 py-0.5" onClick={() => toTask(c.body, c.kind === 'complaint' ? 'Fix' : 'Consider')}>
                  Turn into task
                </Button>
              </p>
              <p className="text-[13px] text-foreground whitespace-pre-wrap break-words">{c.body.length > 2000 ? `${c.body.slice(0, 2000)}…` : c.body}</p>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function RunsTab({ orgId }: { orgId: string }) {
  const runs = useOrgData(() => listRuns(orgId, { limit: 200 }), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const list = runs.data ?? [];
  return list.length === 0 ? (
    <Empty>No runs yet.</Empty>
  ) : (
    <table className="w-full text-[12px]">
      <thead>
        <tr className="text-left text-muted-foreground border-b border-border">
          <th className="py-2 font-normal">Agent</th>
          <th className="py-2 font-normal">Status</th>
          <th className="py-2 font-normal">Started</th>
          <th className="py-2 font-normal">Note</th>
          <th className="py-2 font-normal text-right">Cost</th>
        </tr>
      </thead>
      <tbody>
        {list.map((r) => (
          <tr key={r.id} className="border-b border-border/50">
            <td className="py-2 text-foreground">{agentName(r.agentId, agents.data, 'Agent')}</td>
            <td className="py-2">
              <RunStatusPill status={r.status} />
            </td>
            <td className="py-2 text-muted-foreground">{ago(r.createdAt)}</td>
            <td className="py-2 text-muted-foreground truncate max-w-xs">{r.error ?? ''}</td>
            <td className="py-2 text-right tabular-nums">{formatMoney(r.cost)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** Paid accounts/seats: price, monthly equivalent, duplicate links, end/exclude. */
function SubscriptionsCard({ orgId }: { orgId: string }) {
  const subs = useOrgData(() => listSubscriptions(orgId), [orgId]);
  const [editing, setEditing] = useState<string | null>(null);
  const [label, setLabel] = useState('');
  const [provider, setProvider] = useState('claude');
  const [plan, setPlan] = useState('');
  const [price, setPrice] = useState('');
  const [interval, setInterval] = useState<SubscriptionInterval>('monthly');
  const [error, setError] = useState<string | null>(null);
  const reset = () => {
    setEditing(null);
    setLabel('');
    setProvider('claude');
    setPlan('');
    setPrice('');
    setInterval('monthly');
  };
  const edit = (s: Subscription) => {
    setEditing(s.id);
    setLabel(s.label);
    setProvider(s.provider);
    setPlan(s.plan ?? '');
    setPrice(String(s.price / 1_000_000));
    setInterval(s.interval);
  };
  const save = async () => {
    const body: NewSubscription = {
      id: editing,
      orgId,
      label,
      provider,
      plan: plan || null,
      price: Math.round(Number(price) * 1_000_000),
      currency: 'USD',
      interval,
      status: 'active',
      linkedTo: null,
    };
    try {
      await saveSubscription(body);
      reset();
      subs.reload();
      setError(null);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const act = (p: Promise<unknown>) => p.then(() => { setError(null); subs.reload(); }).catch((e) => setError(orgErrorMessage(e)));
  const monthly = (s: Subscription) => (s.interval === 'annual' ? Math.round(s.price / 12) : s.price);
  const counted = (subs.data ?? []).filter((s) => s.status === 'active' && !s.linkedTo);
  const total = counted.reduce((sum, s) => sum + monthly(s), 0);
  return (
    <Card title="Subscriptions">
      <div className="space-y-3 text-[12px]">
        <p className="text-muted-foreground">Fees for paid accounts and seats, separate from per-token API spend. An annual price is shown per month. Link a duplicate record for the same seat so it counts once.</p>
        {(subs.data ?? []).length > 0 && (
          <table className="w-full">
            <tbody>
              {(subs.data ?? []).map((s) => (
                <tr key={s.id} className="border-b border-border/50">
                  <td className="py-2">
                    <p className="text-foreground">{s.label}</p>
                    <p className="text-[11px] text-muted-foreground">{s.provider}{s.plan ? ` · ${s.plan}` : ''}{s.linkedTo ? ' · duplicate' : ''}</p>
                  </td>
                  <td className="py-2 text-right tabular-nums">{formatMoney(s.price)}<span className="text-muted-foreground">/{s.interval === 'annual' ? 'yr' : 'mo'}</span></td>
                  <td className="py-2 text-right tabular-nums text-muted-foreground">{formatMoney(monthly(s))}/mo</td>
                  <td className="py-2 text-right">
                    <select className={cn(inputCls, 'w-24')} value={s.status} onChange={(e) => act(setSubscriptionStatus(s.id, e.target.value as SubscriptionStatus))} aria-label={`Status for ${s.label}`}>
                      <option value="active">Active</option>
                      <option value="ended">Ended</option>
                      <option value="excluded">Excluded</option>
                    </select>
                  </td>
                  <td className="py-2 text-right">
                    <select className={cn(inputCls, 'w-32')} value={s.linkedTo ?? ''} onChange={(e) => act(linkSubscription(s.id, e.target.value || null))} aria-label={`Duplicate link for ${s.label}`}>
                      <option value="">Not a duplicate</option>
                      {(subs.data ?? []).filter((x) => x.id !== s.id).map((x) => <option key={x.id} value={x.id}>Same as {x.label}</option>)}
                    </select>
                  </td>
                  <td className="py-2 text-right"><button className="text-accent hover:underline" onClick={() => edit(s)}>Edit</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <p className="text-foreground">Monthly subscription fees: <span className="tabular-nums">{formatMoney(total)}</span></p>
        <div className="flex flex-wrap items-center gap-2">
          <input className={cn(inputCls, 'w-40')} value={label} onChange={(e) => setLabel(e.target.value)} placeholder="Claude Max · me" aria-label="Subscription name" />
          <input className={cn(inputCls, 'w-24')} value={provider} onChange={(e) => setProvider(e.target.value)} placeholder="claude" aria-label="Provider" />
          <input className={cn(inputCls, 'w-28')} value={plan} onChange={(e) => setPlan(e.target.value)} placeholder="Plan (optional)" aria-label="Plan" />
          <input className={cn(inputCls, 'w-24')} type="number" min={0} value={price} onChange={(e) => setPrice(e.target.value)} placeholder="Price" aria-label="Price in dollars" />
          <select className={cn(inputCls, 'w-28')} value={interval} onChange={(e) => setInterval(e.target.value as SubscriptionInterval)} aria-label="Billing interval">
            <option value="monthly">Monthly</option>
            <option value="annual">Annual</option>
          </select>
          <Button disabled={!label.trim() || !price} onClick={save}>{editing ? 'Save' : 'Add'}</Button>
          {editing && <Button kind="ghost" onClick={reset}>Cancel</Button>}
        </div>
        <ErrorNote message={error ?? subs.error} />
      </div>
    </Card>
  );
}

function CostsTab({ orgId }: { orgId: string }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const byAgent = useOrgData(() => spendBy(orgId, 'agent'), [orgId]);
  const byModel = useOrgData(() => spendBy(orgId, 'model'), [orgId]);
  const byBilling = useOrgData(() => spendBy(orgId, 'billing'), [orgId]);
  const byProject = useOrgData(() => spendBy(orgId, 'project'), [orgId]);
  const byCode = useOrgData(() => spendBy(orgId, 'code'), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const [recovery, setRecovery] = useState<string | null>(null);
  const recover = async () => {
    try {
      const [checked, recovered] = await recoverCosts(orgId);
      setRecovery(checked === 0 ? 'No unpriced costs.' : `Recovered ${recovered} of ${checked} unpriced cost${checked === 1 ? '' : 's'}.`);
      byAgent.reload();
      byModel.reload();
      byBilling.reload();
      byProject.reload();
      byCode.reload();
    } catch (e) {
      setRecovery(orgErrorMessage(e));
    }
  };
  const table = (rows: typeof byAgent.data, label: (k: string | null) => string) =>
    (rows ?? []).length === 0 ? (
      <Empty>No spend this month.</Empty>
    ) : (
      <table className="w-full text-[12px]">
        <tbody>
          {rows!.map((r) => (
            <tr key={r.key ?? 'none'} className="border-b border-border/50">
              <td className="py-2 text-foreground">{label(r.key)}</td>
              <td className="py-2 text-right text-muted-foreground tabular-nums">
                {r.inputTokens.toLocaleString()} in · {r.outputTokens.toLocaleString()} out
              </td>
              <td className="py-2 text-right tabular-nums w-24">{formatMoney(r.cost)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    );
  return (
    <div className="grid grid-cols-2 gap-4">
      <Card title="This month by agent">{table(byAgent.data, (k) => agentName(k, agents.data, 'Unknown'))}</Card>
      <Card title="This month by model">{table(byModel.data, (k) => k ?? 'Unknown')}</Card>
      <Card title="This month by project">{table(byProject.data, (k) => (k ? projects.data?.find((p) => p.id === k)?.name ?? 'Deleted project' : 'No project'))}</Card>
      <Card title="This month by billing code">{table(byCode.data, (k) => k ?? 'No billing code')}</Card>
      <Card title="Billed vs included in plans">
        {table(byBilling.data, (k) => (k === 'subscription' ? 'Included in a plan (what it would have cost)' : 'Billed per token (API)'))}
      </Card>
      <Card title="Missing costs">
        <div className="space-y-2 text-[12px]">
          <p className="text-muted-foreground">A run that reported tokens without a price can be filled in later from what its chat reported. Nothing is run again.</p>
          <button className="text-accent hover:underline" onClick={recover}>
            Recover missing costs
          </button>
          {recovery && <p className="text-foreground">{recovery}</p>}
        </div>
      </Card>
      <SubscriptionsCard orgId={orgId} />
    </div>
  );
}

function BudgetsTab({ orgId }: { orgId: string }) {
  const lines = useOrgData(() => listBudgets(orgId), [orgId]);
  const incidents = useOrgData(() => listIncidents(orgId, true), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const company = lines.data?.find((l) => l.policy.scope === 'org');
  const [amount, setAmount] = useState('');
  const [error, setError] = useState<string | null>(null);
  const scopeName = (scope: string, id: string) => (scope === 'org' ? 'Company' : scope === 'agent' ? agentName(id, agents.data) : 'Project');
  return (
    <div className="space-y-4 max-w-3xl">
      <Card title="Company budget">
        <div className="space-y-2">
          <p className="text-[13px] text-foreground">
            {company ? `${formatMoney(company.spent)} spent this month of ${formatMoney(company.policy.amount)}` : 'No company budget yet — every agent is limited only by its own budget.'}
          </p>
          <div className="flex items-center gap-2">
            <span className="text-[12px] text-foreground">Monthly limit $</span>
            <input className={cn(inputCls, 'w-32')} inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} placeholder={company ? String(company.policy.amount / 1_000_000) : '300'} />
            <Button
              kind="primary"
              disabled={!amount.trim()}
              onClick={() =>
                setBudget(orgId, 'org', orgId, Math.round(parseFloat(amount) * 1_000_000), company?.policy.warnPercent, company?.policy.hardStop)
                  .then(() => setAmount(''))
                  .catch((e) => setError(orgErrorMessage(e)))
              }
            >
              Save
            </Button>
          </div>
          <p className="text-[11px] text-muted-foreground">Warns at 80%. At the limit every agent pauses and you get a request in the Inbox. Resets each calendar month (UTC).</p>
          <ErrorNote message={error} />
        </div>
      </Card>
      <Card title="All budgets">
        {(lines.data ?? []).length === 0 ? (
          <Empty>No budgets set.</Empty>
        ) : (
          <ul className="space-y-3">
            {lines.data!.map((l) => {
              const pct = l.state.state === 'unlimited' ? 0 : Math.min(100, l.state.percent);
              const color = l.state.state === 'exceeded' ? 'bg-error' : l.state.state === 'warn' ? 'bg-warning' : 'bg-success';
              return (
                <li key={l.policy.id} className="space-y-1">
                  <p className="flex justify-between text-[12px]">
                    <span className="text-foreground">{scopeName(l.policy.scope, l.policy.scopeId)}</span>
                    <span className="text-muted-foreground tabular-nums">
                      {formatMoney(l.spent)} / {formatMoney(l.policy.amount)} {l.state.state !== 'unlimited' && `· ${l.state.percent}%`}
                    </span>
                  </p>
                  <div className="h-1.5 rounded-full bg-surface-active overflow-hidden">
                    <div className={`h-full ${color}`} style={{ width: `${pct}%` }} />
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </Card>
      {(incidents.data ?? []).length > 0 && (
        <Card title="Open incidents">
          <ul className="space-y-1.5">
            {incidents.data!.map((i) => (
              <li key={i.id} className="text-[12px] text-foreground">
                {scopeName(i.scope, i.scopeId)} {i.threshold === 'hard_stop' ? 'hit its limit' : 'passed its warning'} — {formatMoney(i.amountObserved)} of {formatMoney(i.amountLimit)} · {ago(i.createdAt)}
              </li>
            ))}
          </ul>
        </Card>
      )}
    </div>
  );
}

/** Audit tabs for one org. */
export function AuditSection({ orgId }: { orgId: string }) {
  const [tab, setTab] = useState<Tab>(() => {
    // A link straight to a tab (Open budgets from a task's budget stop) is used once.
    const wanted = useOrgUiStore.getState().auditTab as Tab | null;
    if (wanted) useOrgUiStore.setState({ auditTab: null });
    return wanted ?? 'activity';
  });
  const [packOpen, setPackOpen] = useState(false);
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center gap-6 px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Audit</h1>
        <nav className="flex gap-1">
          {(['activity', 'timeline', 'commentary', 'runs', 'costs', 'budgets', 'feedback'] as Tab[]).map((t) => (
            <button key={t} onClick={() => setTab(t)} className={cn('px-3 py-1 rounded-lg text-[12px] capitalize', tab === t ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:text-foreground')}>
              {t}
            </button>
          ))}
        </nav>
        <Button kind="ghost" className="ml-auto" onClick={() => setPackOpen(true)}>
          <FileText size={12} /> Diligence Pack
        </Button>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5">
        {tab === 'activity' && <ActivityTab orgId={orgId} />}
        {tab === 'timeline' && <TimelineTab orgId={orgId} />}
        {tab === 'commentary' && <CommentaryTab orgId={orgId} />}
        {tab === 'runs' && <RunsTab orgId={orgId} />}
        {tab === 'costs' && <CostsTab orgId={orgId} />}
        {tab === 'budgets' && <BudgetsTab orgId={orgId} />}
        {tab === 'feedback' && <FeedbackTab orgId={orgId} />}
      </div>
      {packOpen && <DiligencePackModal orgId={orgId} onClose={() => setPackOpen(false)} />}
    </div>
  );
}
