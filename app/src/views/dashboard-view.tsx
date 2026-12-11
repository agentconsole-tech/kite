// Dashboard: the app-level overview, not a company dashboard. Two halves:
// - the whole workspace (every company's headline numbers, one row each) and
// - agent usage (tokens, turns, account limits) from agent-store.
// A company's tasks, review queue, agents and budget stay in Company →
// Dashboard; the app level only aggregates so you can see which company needs
// you and open it. No task, project or per-company chart belongs here.

import { useOrgData } from '../hooks/use-org-data';
import { listOrgs, orgDashboard } from '../lib/org-api';
import { useAppStore } from '../stores/app-store';
import { useOrgUiStore } from '../stores/org-ui-store';
import { Button, Card, ErrorNote } from '../components/org/ui';
import { UsagePanel } from '../components/dashboard/usage';
import { WorkspaceOverview } from '../components/dashboard/workspace';

export function DashboardView() {
  const portfolio = useOrgData(async () => {
    const orgs = await listOrgs();
    return Promise.all(
      orgs
        .filter((org) => !org.archivedAt)
        .map(async (org) => ({ org, dash: await orgDashboard(org.id) })),
    );
  }, []);
  const setActiveOrg = useOrgUiStore((s) => s.setActiveOrg);
  const setSection = useOrgUiStore((s) => s.setSection);
  const setActiveMode = useAppStore((s) => s.setActiveMode);

  const openCompany = (orgId: string) => {
    setActiveOrg(orgId);
    setSection('dashboard');
    setActiveMode('org');
  };

  const companies = portfolio.data ?? [];

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto max-w-6xl px-8 py-6">
        <header className="mb-5">
          <h1 className="text-lg font-semibold text-foreground">Dashboard</h1>
          <p className="text-[12px] text-muted-foreground">
            Your workspace at a glance: which company needs you, and what agent usage costs.
          </p>
        </header>

        <div className="space-y-6">
          {portfolio.error && <ErrorNote message={portfolio.error} />}
          {portfolio.data ? (
            companies.length > 0 ? (
              <WorkspaceOverview companies={companies} onOpen={openCompany} />
            ) : (
              <Card title="Companies">
                <div className="flex flex-wrap items-center gap-3">
                  <p className="flex-1 text-[12px] text-muted-foreground">
                    Agents, tasks, the Inbox and budgets live in a company. Set one up here, or open Company → Team if your
                    work is on a team server.
                  </p>
                  <Button kind="primary" onClick={() => setActiveMode('org')}>
                    Set up a company
                  </Button>
                </div>
              </Card>
            )
          ) : portfolio.error ? null : (
            <p className="text-[12px] text-muted-foreground">Reading your companies…</p>
          )}

          <UsagePanel />
        </div>
      </div>
    </div>
  );
}
