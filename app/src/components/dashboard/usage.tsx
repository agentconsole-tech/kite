// Agent usage: the numbers agent-store computes over past turns. This is the
// session/account side of the Dashboard (tokens, turns, account limits), kept
// apart from the company's work state in `company-*.tsx`. The period and
// account controls only scope this panel — nothing above it.

import { useCallback, useEffect, useMemo, useState } from 'react';
import { cn } from '../../lib/cn';
import { agentRows, chatCounts, listAccounts, onChat, onUsage, quotas, usageStats, windowLabel } from '../../lib/agent-api';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import type { Account, AgentRow, ChatCounts, QuotaSnapshot, StatsPeriod, UsageStats } from '../../types/agent';
import { Card, Empty, ErrorNote } from '../org/ui';
import { ColumnChart, HBars, Meter, compact } from './charts';
import { Tile } from './tile';

const PERIODS: { value: StatsPeriod; label: string; heading: string }[] = [
  { value: 'week', label: '7 days', heading: 'Last 7 days' },
  { value: 'month', label: '30 days', heading: 'Last 30 days' },
  { value: 'all', label: 'All time', heading: 'All time' },
];

const hourLabel = (h: number) => (h === 0 ? '12a' : h < 12 ? `${h}a` : h === 12 ? '12p' : `${h - 12}p`);
const dayDetail = (d: string) =>
  new Date(`${d}T12:00:00`).toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short' });

export function UsagePanel() {
  const [period, setPeriod] = useState<StatsPeriod>('week');
  const [accountId, setAccountId] = useState<string | null>(null);
  const [stats, setStats] = useState<UsageStats | null>(null);
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [quota, setQuota] = useState<QuotaSnapshot[]>([]);
  const [chats, setChats] = useState<ChatCounts | null>(null);
  const [rows, setRows] = useState<AgentRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const openChat = useAgentUiStore((s) => s.openChat);

  const refresh = useCallback(() => {
    setLoading(true);
    Promise.all([usageStats(period, accountId), listAccounts(), quotas(), chatCounts(), agentRows(20)])
      .then(([s, a, q, c, r]) => {
        setStats(s);
        setAccounts(a);
        setQuota(q);
        setChats(c);
        setRows(r);
        setError(null);
      })
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoading(false));
  }, [period, accountId]);

  useEffect(() => {
    refresh();
    const subs = [onUsage(refresh), onChat(refresh)];
    return () => subs.forEach((p) => void p.then((u) => u()));
  }, [refresh]);

  const heading = PERIODS.find((p) => p.value === period)!.heading;
  const unreadChat = rows.find((r) => r.chat.unread)?.chat.id;
  const quotaAccounts = useMemo(
    () =>
      accounts
        .filter((a) => (accountId ? a.id === accountId : true))
        .map((account) => ({ account, windows: quota.filter((q) => q.accountId === account.id) })),
    [accounts, quota, accountId],
  );

  return (
    <section className="space-y-3">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h2 className="text-[13px] font-semibold text-foreground">Agent usage</h2>
          <p className="text-[11px] text-muted-foreground">{heading} · tokens, turns and account limits from every finished agent turn.</p>
        </div>
        <div className="flex items-center gap-2">
          <div className="flex rounded-lg bg-surface p-0.5" role="group" aria-label="Usage period">
            {PERIODS.map((p) => (
              <button
                key={p.value}
                type="button"
                onClick={() => setPeriod(p.value)}
                aria-pressed={period === p.value}
                className={cn(
                  'rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors',
                  period === p.value ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {p.label}
              </button>
            ))}
          </div>
          <select
            value={accountId ?? ''}
            onChange={(e) => setAccountId(e.target.value || null)}
            aria-label="Account"
            className="h-7 rounded-lg border border-border bg-background px-2 text-[11px] text-foreground focus:border-accent/50 focus:outline-none"
          >
            <option value="">All accounts</option>
            {accounts.map((a) => (
              <option key={a.id} value={a.id}>
                {a.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className={cn('space-y-4 transition-opacity', loading && stats && 'opacity-60')}>
        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
          <Tile
            label="Tokens"
            value={stats ? compact(stats.tokensIn + stats.tokensOut) : '…'}
            sub={stats ? `${compact(stats.tokensIn)} in · ${compact(stats.tokensOut)} out` : undefined}
          />
          <Tile
            label="Agent turns"
            value={stats?.turns ?? '…'}
            sub={
              stats
                ? `${stats.chats} chat${stats.chats === 1 ? '' : 's'}`
                : undefined
            }
          />
          <Tile label="Average turn" value={stats?.avgTurnMs != null ? `${Math.round(stats.avgTurnMs / 1000)}s` : '—'} sub={stats && stats.costUsd > 0 ? `$${stats.costUsd.toFixed(2)} spent` : undefined} />
          <Tile
            label="Unread answers"
            value={chats?.unread ?? '…'}
            sub={unreadChat ? 'Open the newest' : 'Nothing new'}
            accent={(chats?.unread ?? 0) > 0}
            onClick={unreadChat ? () => openChat(unreadChat) : undefined}
          />
        </div>

        <Card title="Usage limits" action={<span className="text-[11px] text-muted-foreground">From Claude Code, updated after each turn</span>}>
          {quotaAccounts.length === 0 ? (
            <Empty>No agent accounts yet.</Empty>
          ) : (
            <div className="space-y-4">
              {quotaAccounts.map(({ account, windows }) => (
                <div key={account.id} className="flex flex-col gap-2 sm:flex-row sm:gap-4">
                  <div className="w-full shrink-0 sm:w-44">
                    <div className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                      {account.label}
                      {account.plan && (
                        <span className="rounded bg-background px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                          {account.plan}
                        </span>
                      )}
                    </div>
                    <div className="truncate text-[11px] text-muted-foreground">{account.email ?? (account.loggedIn ? '' : 'Not signed in')}</div>
                  </div>
                  <div className="flex-1 space-y-2">
                    {windows.length === 0 ? (
                      <p className="text-[11px] text-muted-foreground">Limits appear after the next agent turn on this account.</p>
                    ) : (
                      windows.map((w) => (
                        <Meter
                          key={w.window}
                          label={windowLabel(w.window)}
                          value={w.utilization}
                          trailing={`Resets ${new Date(w.resetsAt * 1000).toLocaleString([], w.window === 'five_hour' ? { hour: 'numeric', minute: '2-digit' } : { weekday: 'short', hour: 'numeric' })}`}
                        />
                      ))
                    )}
                  </div>
                </div>
              ))}
            </div>
          )}
        </Card>

        {stats && (
          <div className="space-y-4">
            <Card
              title="Activity"
              action={<span className="text-[11px] text-muted-foreground">{compact(stats.tokensIn + stats.tokensOut)} tokens · {stats.daily.length} days</span>}
            >
              <ColumnChart
                valueLabel="tokens"
                labelEvery={Math.max(1, Math.ceil(stats.daily.length / 10))}
                points={stats.daily.map((d) => ({
                  key: d.day,
                  label: new Date(`${d.day}T12:00:00`).toLocaleDateString([], { day: 'numeric', month: 'short' }),
                  value: d.tokens,
                  detail: `${dayDetail(d.day)} · ${d.turns} turn${d.turns === 1 ? '' : 's'}`,
                }))}
              />
            </Card>
            <div className="grid gap-4 lg:grid-cols-3">
              <Card title="By model">
                <HBars valueLabel="tokens" items={stats.byModel.map((m) => ({ name: m.name, value: m.tokens, note: `${m.turns} turns` }))} />
              </Card>
              <Card title="Time of day" action={stats.peakHour != null ? <span className="text-[11px] text-muted-foreground">Busiest {hourLabel(stats.peakHour)}</span> : undefined}>
                <ColumnChart
                  valueLabel="turns"
                  height={100}
                  labelEvery={6}
                  emphasizeIndex={stats.peakHour}
                  points={stats.hourly.map((n, h) => ({ key: String(h), label: hourLabel(h), value: n, detail: `${hourLabel(h)}–${hourLabel((h + 1) % 24)}` }))}
                />
              </Card>
              <Card title="Turn length" action={stats.avgTurnMs != null ? <span className="text-[11px] text-muted-foreground">Avg {Math.round(stats.avgTurnMs / 1000)}s</span> : undefined}>
                <ColumnChart
                  valueLabel="turns"
                  height={100}
                  points={stats.turnLength.map((b) => ({ key: b.name, label: b.name, value: b.turns, detail: b.name }))}
                />
              </Card>
            </div>
          </div>
        )}
      </div>

      <ErrorNote message={error} />
    </section>
  );
}
