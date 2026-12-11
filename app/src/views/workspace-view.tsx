// The app's main UX: one company-led sidebar, one main area. The company
// sections and the app areas (Overview, Office, Settings) all render
// here (Brain is the ⌘L Ask bar, not a page), so the app is
// no longer a set of separate module shells. People is a separate personal app
// (`people-app/`).

import { useEffect } from 'react';
import { AppNav, SetupNav } from '../components/org/app-nav';
import { DocumentViewer } from '../components/org/documents';
import { FirstRun } from '../components/org/first-run';
import { ShortcutSheet, useOrgShortcuts } from '../components/org/shortcuts';
import { ErrorNote } from '../components/org/ui';
import { useOrgData } from '../hooks/use-org-data';
import { firstRunBegin, firstRunState, listOrgs, pauseAll } from '../lib/org-api';
import { useAppStore } from '../stores/app-store';
import { useOrgUiStore } from '../stores/org-ui-store';
import { DashboardView } from './dashboard-view';
import { OfficeView } from './office-view';
import { OrgMain } from './org-view';
import { SettingsView } from './settings-view';

/** A workspace area (everything that is not a company section). */
function ModuleArea() {
  const activeMode = useAppStore((s) => s.activeMode);
  switch (activeMode) {
    case 'settings':
      return <SettingsView />;
    case 'dashboard':
      return <DashboardView />;
    case 'office':
      return <OfficeView />;
    default:
      return null;
  }
}

export function WorkspaceView() {
  const orgs = useOrgData(() => listOrgs(), []);
  // Boxed, so "loading" (null) and "nothing to resume" ({ state: null }) stay apart.
  const firstRun = useOrgData(() => firstRunState().then((state) => ({ state })), []);
  const { activeOrgId, setActiveOrg, openDocumentId, openDocument } = useOrgUiStore();
  const activeMode = useAppStore((s) => s.activeMode);
  const list = orgs.data;
  const current = list?.find((o) => o.id === activeOrgId) ?? null;
  const ready = !!current && !firstRun.data?.state;
  const [sheet, setSheet] = useOrgShortcuts(ready && activeMode === 'org');

  // Fall back to the first org when the remembered one is gone.
  useEffect(() => {
    if (list && list.length && !current) setActiveOrg(list[0].id);
  }, [list, current, setActiveOrg]);

  // Kill switch: ⌘⇧. pauses every agent in the company.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (current && e.metaKey && e.shiftKey && e.key === '.') {
        e.preventDefault();
        pauseAll(current.id).catch(() => {});
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [current]);

  if (!list || !firstRun.data) {
    return (
      <div className="p-6">
        <ErrorNote message={orgs.error ?? firstRun.error} />
      </div>
    );
  }

  // No company yet: keep the workspace reachable while setup leads the page.
  if (!ready) {
    return (
      <div className="flex h-full w-full min-w-0">
        <SetupNav />
        <main className="flex-1 min-w-0 h-full">
          {activeMode === 'org' ? <FirstRun state={firstRun.data.state} onChanged={firstRun.reload} /> : <ModuleArea />}
        </main>
      </div>
    );
  }

  return (
    <div className="flex h-full w-full min-w-0">
      <AppNav orgId={current.id} onNew={() => { firstRunBegin().then(firstRun.reload).catch(() => {}); }} />
      <main className="flex-1 min-w-0 h-full">
        {activeMode === 'org' ? (
          <OrgMain orgId={current.id} />
        ) : (
          <ModuleArea />
        )}
      </main>
      {openDocumentId && <DocumentViewer documentId={openDocumentId} onClose={() => openDocument(null)} />}
      {sheet && <ShortcutSheet onClose={() => setSheet(false)} />}
    </div>
  );
}
