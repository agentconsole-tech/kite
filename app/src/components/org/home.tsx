// Company dashboard: the Spend & safety strip (budget, hard stop, what Kite
// held back this month, from Rust's `safety`), what needs you (Inbox count
// from Rust's `needsYou`), who is working, the Pause-all banner, and the
// announcement well.

import { useEffect, useState } from 'react';
import { CirclePause, Inbox, Play, ShieldCheck } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { StatusCards } from './status-cards';
import { AnnouncementWell } from './labs';
import { autonomySuggestions, dismissAutonomySuggestion, updateAgent, orgBrief, ledger, listAgents, listRuns, listTasks, orgDashboard, orgErrorMessage, pauseAgent, resumeAgent, setBudget } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { BudgetState, Dashboard } from '../../types/org';
import { describeEntry } from './describe';
import { agentName, ago, Avatar, Button, Card, Empty, ErrorNote, formatMoney, TaskStatusPill } from './ui';

function Tile({ label, value, sub, onClick, tone }: { label: string; value: string; sub: string; onClick?: () => void; tone?: 'accent' }) {
  return (
    <button
      onClick={onClick}
      disabled={!onClick}
      className="text-left rounded-xl border border-border bg-surface/50 px-4 py-3 hover:bg-surface-hover transition-colors disabled:hover:bg-surface/50"
    >
      <p className="text-[11px] text-muted-foreground">{label}</p>
      <p className={tone === 'accent' ? 'text-[22px] font-semibold text-accent' : 'text-[22px] font-semibold text-foreground'}>{value}</p>
      <p className="text-[11px] text-muted-foreground truncate">{sub}</p>
    </button>
  );
}

function BudgetMeter({ state }: { state: BudgetState }) {
  if (state.state === 'unlimited') return null;
  const pct = Math.min(100, state.percent);
  const color = state.state === 'exceeded' ? 'bg-error' : state.state === 'warn' ? 'bg-warning' : 'bg-success';
  return (
    <div className="h-1.5 rounded-full bg-surface-active mt-2 overflow-hidden" role="meter" aria-valuenow={state.percent} aria-valuemin={0} aria-valuemax={100}>
      <div className={`h-full ${color}`} style={{ width: `${pct}%` }} />
    </div>
  );
}

/** One number in the Spend & safety strip. */
function SafetyStat({ label, value, sub, onClick }: { label: string; value: string; sub: string; onClick?: () => void }) {
  return (
    <button onClick={onClick} disabled={!onClick} className="min-w-0 rounded-lg px-3 py-2 text-left transition-colors hover:bg-surface-hover disabled:hover:bg-transparent">
      <p className="text-[11px] text-muted-foreground">{label}</p>
      <p className="text-[17px] font-semibold text-foreground tabular-nums">{value}</p>
      <p className="truncate text-[11px] text-muted-foreground">{sub}</p>
    </button>
  );
}

/**
 * Home's Spend & safety strip: this month's spend against the company budget,
 * the hard-stop switch, runs stopped at the time limit, risky actions held for
 * the Board, and Rust's one-line "Kite stopped $X" summary.
 */
function SafetyStrip({ orgId, d, onChanged }: { orgId: string; d: Dashboard; onChanged: () => void }) {
  const { setSection, openAudit } = useOrgUiStore();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const s = d.safety;
  const toggle = async () => {
    if (!d.orgBudget) return;
    setBusy(true);
    setError(null);
    try {
      await setBudget(orgId, 'org', orgId, d.orgBudget, s.warnPercent ?? undefined, !s.hardStop);
      onChanged();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="rounded-xl border border-border bg-surface/50 px-2 pb-2 pt-3" aria-label="Spend and safety">
      <div className="flex items-center gap-2 px-3">
        <ShieldCheck size={14} className="shrink-0 text-success" />
        <p className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">Spend &amp; safety</p>
        <p className="ml-2 min-w-0 flex-1 truncate text-[12px] text-foreground">{s.summary}</p>
        <Button kind="ghost" className="px-2 py-1" onClick={() => openAudit('budgets')}>Budgets</Button>
      </div>
      <div className="mt-1 grid grid-cols-4 gap-1">
        <div className="min-w-0 px-3 py-2">
          <p className="text-[11px] text-muted-foreground">Spend this month</p>
          <p className="text-[17px] font-semibold text-foreground tabular-nums">{formatMoney(d.monthSpend)}</p>
          <p className="truncate text-[11px] text-muted-foreground">{d.orgBudget ? `of ${formatMoney(d.orgBudget)} budget` : 'No company budget set'}</p>
          <BudgetMeter state={d.budgetState} />
        </div>
        <div className="min-w-0 px-3 py-2">
          <p className="text-[11px] text-muted-foreground">Hard stop</p>
          {s.hasBudget ? (
            <>
              <div className="mt-1 flex items-center gap-2">
                <button
                  type="button"
                  role="switch"
                  aria-checked={s.hardStop}
                  aria-label="Pause every agent at the budget limit"
                  disabled={busy}
                  onClick={toggle}
                  className={`relative h-5 w-9 shrink-0 rounded-full transition-colors disabled:opacity-50 ${s.hardStop ? 'bg-accent' : 'bg-border'}`}
                >
                  <span className={`absolute top-0.5 h-4 w-4 rounded-full bg-background shadow transition-all ${s.hardStop ? 'left-[18px]' : 'left-0.5'}`} />
                </button>
                <span className="text-[13px] font-medium text-foreground">{s.hardStop ? 'On' : 'Off'}</span>
              </div>
              <p className="mt-1 truncate text-[11px] text-muted-foreground">{s.hardStop ? 'Every agent pauses at the limit' : 'Warns only, agents keep running'}</p>
            </>
          ) : (
            <Button kind="ghost" className="mt-1 px-2 py-1" onClick={() => openAudit('budgets')}>Set a budget</Button>
          )}
        </div>
        <SafetyStat
          label="Runs capped"
          value={String(s.runsCapped + s.runsRefused)}
          sub={`${s.runsCapped} hit the time limit · ${s.runsRefused} kept from starting`}
          onClick={() => openAudit('runs')}
        />
        <SafetyStat
          label="Actions held"
          value={String(s.actionsHeld)}
          sub={s.actionsHeld ? `${s.actionsWaiting} waiting · ${s.actionsRefused} turned down` : 'No risky actions this month'}
          onClick={() => setSection('inbox')}
        />
      </div>
      {error && <div className="px-3"><ErrorNote message={error} /></div>}
    </section>
  );
}

/** Live "12m" timer for a running run. */
function Elapsed({ since }: { since: string | null }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  if (!since) return <span>starting…</span>;
  const secs = Math.max(0, Math.floor((Date.now() - new Date(since).getTime()) / 1000));
  return <span>{secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`}</span>;
}

/** Dashboard for one org. */
export function Home({ orgId }: { orgId: string }) {
  const { setSection, openTask, openAgent, openSprint, newTask } = useOrgUiStore();
  const dash = useOrgData(() => orgDashboard(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const live = useOrgData(() => listRuns(orgId, { statuses: ['queued', 'running'] }), [orgId]);
  const review = useOrgData(() => listTasks({ orgId, statuses: ['in_review', 'blocked'], limit: 8 }), [orgId]);
  const activity = useOrgData(() => ledger({ orgId, limit: 12 }), [orgId]);
  const [error, setError] = useState<string | null>(null);
  const brief = useOrgData(() => orgBrief(orgId), [orgId]);
  const suggestions = useOrgData(() => autonomySuggestions(orgId), [orgId]);
  const d = dash.data;

  const resumeAll = async () => {
    setError(null);
    try {
      for (const a of agents.data ?? []) if (a.status === 'paused') await resumeAgent(a.id);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };

  if (!d) return <div className="p-6"><ErrorNote message={dash.error} /></div>;
  const needsYou = d.needsYou;

  return (
    <div className="p-6 space-y-5 max-w-5xl">
      <AnnouncementWell />
      {d.allAgentsPaused && (
        <div className="flex items-center gap-3 rounded-xl border border-warning/30 bg-warning/10 px-4 py-3">
          <CirclePause size={16} className="text-warning shrink-0" />
          <p className="text-[12px] text-foreground flex-1">All agents in this company are paused — nothing will run. Resume one to let assigned work start.</p>
          <Button kind="primary" onClick={resumeAll}>
            <Play size={12} /> Resume all
          </Button>
          <Button kind="ghost" onClick={() => setSection('agents')}>Review agents</Button>
        </div>
      )}
      <ErrorNote message={error} />

      <SafetyStrip orgId={orgId} d={d} onChanged={dash.reload} />

      {(d.redFindings > 0 || d.amberFindings > 0) && (
        <button onClick={() => setSection('map')} className="w-full text-left rounded-xl border border-border bg-surface/50 px-4 py-2.5 text-[12px] text-foreground hover:bg-surface-hover">
          Map health: {d.redFindings} serious, {d.amberFindings} to look at
        </button>
      )}

      {(() => {
        const active = d.activeSprint;
        if (!active) return null;
        return (
          <button onClick={() => openSprint(active.sprint.id)} className="w-full rounded-xl border border-info/30 bg-info/5 px-4 py-3 text-left transition-colors hover:bg-info/10">
            <div className="flex flex-wrap items-center gap-2">
              <p className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">Sprint</p>
              <p className="text-[13px] font-medium text-foreground">{active.sprint.name}</p>
              {active.ended && <span className="rounded-full border border-warning/40 bg-warning/10 px-2 py-0.5 text-[11px] text-warning">Ended — review</span>}
              <span className="ml-auto text-[11px] text-muted-foreground">
                {active.daysLeft >= 0 ? `${active.daysLeft} day${active.daysLeft === 1 ? '' : 's'} left` : `${-active.daysLeft} days past`}
              </span>
            </div>
            {active.sprint.goal && <p className="mt-0.5 truncate text-[11px] text-muted-foreground">{active.sprint.goal}</p>}
            <div className="mt-2 flex flex-wrap items-center gap-3 text-[11px] text-muted-foreground">
              <span><span className="font-medium text-foreground">{active.counts.done}</span> of {active.counts.total} done</span>
              <span>{formatMoney(active.spend)}{active.sprint.spendCap ? ` of ${formatMoney(active.sprint.spendCap)}` : ''}</span>
              {active.counts.blocked > 0 && <span className="text-error">{active.counts.blocked} blocked</span>}
            </div>
            <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-surface-active">
              <div className="h-full bg-accent" style={{ width: `${Math.min(100, active.percentDone)}%` }} />
            </div>
          </button>
        );
      })()}

      {brief.data && (
        <Card title="Last 24 hours">
          <p className="text-[13px] text-foreground">{brief.data.headline}{brief.data.spend > 0 ? ` ${formatMoney(brief.data.spend)} spent.` : ''}</p>
          {brief.data.done.length > 0 && (
            <ul className="mt-2 space-y-1">
              {brief.data.done.slice(0, 5).map((t) => (
                <li key={t.taskId} className="text-[12px]">
                  <button className="text-foreground hover:underline" onClick={() => openTask(t.taskId)}>
                    <span className="font-mono text-[11px] text-muted-foreground mr-2">{t.identifier}</span>{t.title}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </Card>
      )}

      {(suggestions.data ?? []).map((s) => (
        <div key={s.agentId} className="flex items-center gap-3 rounded-xl border border-border bg-surface/50 px-4 py-3 text-[12px]">
          <p className="flex-1 text-foreground"><span className="font-medium">{s.agentName}:</span> {s.reason}</p>
          <Button kind="primary" onClick={() => updateAgent(s.agentId, { autonomy: s.toLevel }).then(suggestions.reload).catch((e) => setError(orgErrorMessage(e)))}>Move to {s.toName}</Button>
          <Button kind="ghost" onClick={() => dismissAutonomySuggestion(s.agentId, s.toLevel).then(suggestions.reload).catch((e) => setError(orgErrorMessage(e)))}>Not now</Button>
        </div>
      ))}

      <div className="grid grid-cols-3 gap-3">
        <Tile label="Agents" value={String(d.agents.running + d.agents.idle + d.agents.paused + d.agents.error)} sub={`${d.agents.running} working · ${d.agents.paused} paused · ${d.agents.error} need attention`} onClick={() => setSection('agents')} />
        <Tile label="Tasks in progress" value={String(d.tasks.in_progress)} sub={`${d.tasks.todo} to do · ${d.tasks.blocked} blocked · ${d.tasks.in_review} in review`} onClick={() => setSection('tasks')} />
        <Tile label="Needs you" value={String(needsYou)} sub={needsYou ? 'Approvals and questions waiting' : 'Nothing waiting'} onClick={() => setSection('inbox')} tone={needsYou ? 'accent' : undefined} />
      </div>

      <StatusCards orgId={orgId} />

      <div className="grid grid-cols-2 gap-4">
        <Card title="Working now">
          {(live.data ?? []).length === 0 ? (
            (agents.data ?? []).length === 0 ? (
              <Empty action={{ label: 'Hire an agent', onClick: () => setSection('agents') }}>You have no agents yet.</Empty>
            ) : (
              <Empty action={{ label: 'New task', onClick: newTask }}>No agent is working right now.</Empty>
            )
          ) : (
            <ul className="space-y-2">
              {live.data!.map((r) => {
                const name = agentName(r.agentId, agents.data, 'Agent');
                return (
                  <li key={r.id} className="flex items-center gap-2 text-[12px]">
                    <Avatar name={name} />
                    <button className="text-foreground hover:underline" onClick={() => openAgent(r.agentId)}>{name}</button>
                    {r.taskId && (
                      <button className="text-muted-foreground hover:text-foreground truncate" onClick={() => openTask(r.taskId)}>
                        on a task
                      </button>
                    )}
                    <span className="ml-auto text-muted-foreground tabular-nums"><Elapsed since={r.startedAt} /></span>
                    <Button kind="ghost" className="px-2 py-1" onClick={() => pauseAgent(r.agentId, 'Paused from Home').catch((e) => setError(orgErrorMessage(e)))}>
                      Pause
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
        </Card>

        <Card title="Waiting on you" action={<Button kind="ghost" className="px-2 py-1" onClick={() => setSection('inbox')}><Inbox size={12} /> Inbox</Button>}>
          {(review.data?.tasks ?? []).length === 0 ? (
            <Empty action={{ label: 'See all tasks', onClick: () => setSection('tasks') }}>No results waiting for review.</Empty>
          ) : (
            <ul className="space-y-1.5">
              {review.data!.tasks.map((t) => (
                <li key={t.id}>
                  <button onClick={() => openTask(t.id)} className="w-full flex items-center gap-2 text-left text-[12px] hover:bg-surface-hover rounded-md px-1.5 py-1">
                    <span className="font-mono text-[11px] text-muted-foreground">{t.identifier}</span>
                    <span className="text-foreground truncate flex-1">{t.title}</span>
                    <TaskStatusPill status={t.status} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>

      <Card title="Recent activity" action={<Button kind="ghost" className="px-2 py-1" onClick={() => setSection('audit')}>Audit</Button>}>
        {(activity.data?.rows ?? []).length === 0 ? (
          <Empty action={{ label: 'Give an agent its first task', onClick: newTask }}>Nothing has happened yet.</Empty>
        ) : (
          <ul className="space-y-1.5">
            {activity.data!.rows.map((r) => (
              <li key={r.seq} className="flex items-baseline gap-3 text-[12px]">
                <span className="text-muted-foreground w-24 shrink-0 tabular-nums">{ago(r.createdAt)}</span>
                <span className="text-foreground">{describeEntry(r, agents.data)}</span>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
