// The app-level dashboard: every company as one portfolio, not any one
// company's work. A company's tasks, review queue and budget live in Company →
// Dashboard (org/home.tsx); here we only aggregate them so you can see which
// company needs you and jump there. Nothing in this file drills into tasks or
// projects — that would make the app dashboard a second company dashboard.

import { ChevronRight } from 'lucide-react';
import type { Dashboard, Org } from '../../types/org';
import { Card, formatMoney } from '../org/ui';
import { Tile } from './tile';

export interface PortfolioCompany {
  org: Org;
  dash: Dashboard;
}

/** An org's open work: everything not done, cancelled or still in the backlog. */
function openTasks(d: Dashboard): number {
  return d.tasks.todo + d.tasks.in_progress + d.tasks.in_review + d.tasks.blocked;
}

function agentsTotal(d: Dashboard): number {
  return d.agents.running + d.agents.idle + d.agents.paused + d.agents.error + d.agents.pending_approval;
}

/**
 * Cross-company numbers, then one row per company. The row is the only action
 * here: it opens that company's dashboard, where the work itself lives.
 */
export function WorkspaceOverview({
  companies,
  onOpen,
}: {
  companies: PortfolioCompany[];
  onOpen: (orgId: string) => void;
}) {
  const pausedCompanies = companies.filter((c) => c.org.pausedAt).length;
  const agents = companies.reduce((n, c) => n + agentsTotal(c.dash), 0);
  const working = companies.reduce((n, c) => n + c.dash.agents.running, 0);
  const pausedAgents = companies.reduce((n, c) => n + c.dash.agents.paused, 0);
  const errorAgents = companies.reduce((n, c) => n + c.dash.agents.error, 0);
  const needs = companies.reduce((n, c) => n + c.dash.needsYou, 0);
  const spend = companies.reduce((n, c) => n + c.dash.monthSpend, 0);
  const needing = companies.filter((c) => c.dash.needsYou > 0).length;
  // The company that needs you most comes first; ties read alphabetically.
  const rows = [...companies].sort((a, b) => b.dash.needsYou - a.dash.needsYou || a.org.name.localeCompare(b.org.name));

  return (
    <div className="space-y-3">
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <Tile
          label="Companies"
          value={companies.length}
          sub={pausedCompanies > 0 ? `${pausedCompanies} paused` : 'None paused'}
        />
        <Tile
          label="Agents"
          value={agents}
          sub={`${working} working · ${pausedAgents} paused · ${errorAgents} need attention`}
        />
        <Tile
          label="Needs you"
          value={needs}
          sub={needs > 0 ? `In ${needing} compan${needing === 1 ? 'y' : 'ies'}` : 'Nothing waiting'}
          accent={needs > 0}
        />
        <Tile
          label="Spend this month"
          value={formatMoney(spend)}
          sub={`Across ${companies.length} compan${companies.length === 1 ? 'y' : 'ies'}`}
        />
      </div>

      <Card
        title="Companies"
        action={<span className="text-[11px] text-muted-foreground">Open a company to see its work</span>}
      >
        <table className="w-full text-[12px]">
          <thead>
            <tr className="text-left text-[11px] uppercase tracking-wider text-muted-foreground">
              <th className="pb-2 font-medium">Company</th>
              <th className="hidden pb-2 font-medium sm:table-cell">Agents</th>
              <th className="hidden pb-2 font-medium md:table-cell">Open tasks</th>
              <th className="pb-2 font-medium">Needs you</th>
              <th className="hidden pb-2 text-right font-medium sm:table-cell">Spend</th>
              <th className="w-6 pb-2">
                <span className="sr-only">Open</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ org, dash }) => {
              const active = agentsTotal(dash);
              return (
                <tr
                  key={org.id}
                  role="button"
                  tabIndex={0}
                  onClick={() => onOpen(org.id)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      onOpen(org.id);
                    }
                  }}
                  className="cursor-pointer border-t border-border/60 transition-colors hover:bg-surface-hover focus-visible:bg-surface-hover focus-visible:outline-none"
                >
                  <td className="py-2 pr-3">
                    <span className="flex items-center gap-2">
                      <span className="truncate font-medium text-foreground">{org.name}</span>
                      {org.pausedAt && (
                        <span className="rounded bg-warning/10 px-1.5 py-0.5 text-[10px] font-medium text-warning">Paused</span>
                      )}
                    </span>
                  </td>
                  <td className="hidden py-2 pr-3 text-muted-foreground tabular-nums sm:table-cell">
                    {active} agent{active === 1 ? '' : 's'} · {dash.agents.running} working
                  </td>
                  <td className="hidden py-2 pr-3 text-muted-foreground tabular-nums md:table-cell">{openTasks(dash)}</td>
                  <td className="py-2 pr-3 tabular-nums">
                    <span className={dash.needsYou > 0 ? 'font-medium text-accent' : 'text-muted-foreground'}>
                      {dash.needsYou}
                    </span>
                  </td>
                  <td className="hidden py-2 pr-3 text-right tabular-nums sm:table-cell">
                    <span
                      className={
                        dash.budgetState.state === 'exceeded'
                          ? 'text-error'
                          : dash.budgetState.state === 'warn'
                            ? 'text-warning'
                            : 'text-muted-foreground'
                      }
                    >
                      {formatMoney(dash.monthSpend)}
                    </span>
                  </td>
                  <td className="py-2 text-right text-muted-foreground">
                    <ChevronRight size={13} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </Card>
    </div>
  );
}
