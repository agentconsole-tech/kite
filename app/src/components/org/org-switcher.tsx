// The company switcher at the top of the sidebar: pick a company, open all
// companies, company settings, start a new one, or import one.

import { useState } from 'react';
import { ChevronsUpDown, FileUp, LayoutDashboard, Plus, Settings2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { listOrgs } from '../../lib/org-api';
import { useAppStore } from '../../stores/app-store';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { CompanySettings, OrgMark } from './company-settings';
import { ImportCompanyDialog } from './portability';

/** Company switcher + its settings/import dialogs. */
export function OrgSwitcher({ onNew }: { onNew: () => void }) {
  const orgs = useOrgData(() => listOrgs(), []);
  const { activeOrgId, setActiveOrg } = useOrgUiStore();
  const [open, setOpen] = useState(false);
  const [settings, setSettings] = useState(false);
  const [importing, setImporting] = useState(false);
  const current = orgs.data?.find((o) => o.id === activeOrgId);
  return (
    <div className="relative px-3 pt-2">
      <button onClick={() => setOpen((v) => !v)} className="w-full flex items-center gap-2.5 px-2 py-1.5 rounded-lg hover:bg-surface-hover">
        <OrgMark org={current} />
        <span className="flex-1 text-left text-[14px] font-semibold text-foreground truncate">{current?.name ?? 'Company'}</span>
        <ChevronsUpDown size={14} className="text-muted-foreground" />
      </button>
      {open && (
        <div className="absolute left-3 right-3 mt-1 z-30 rounded-xl border border-border bg-surface shadow-xl p-1">
          <button
            onClick={() => {
              useAppStore.getState().setActiveMode('dashboard');
              setOpen(false);
            }}
            className="w-full flex items-center gap-1.5 text-left text-[12px] px-3 py-2 rounded-md text-muted-foreground hover:bg-surface-hover hover:text-foreground"
          >
            <LayoutDashboard size={12} /> All companies
          </button>
          <div className="my-1 border-t border-border" />
          {(orgs.data ?? []).map((o) => (
            <button
              key={o.id}
              onClick={() => {
                setActiveOrg(o.id);
                setOpen(false);
              }}
              className={cn('w-full text-left text-[12px] px-3 py-2 rounded-md hover:bg-surface-hover', o.id === activeOrgId && 'text-accent')}
            >
              {o.name} <span className="text-muted-foreground font-mono">{o.taskPrefix}</span>
              {o.archivedAt && <span className="ml-1 text-[11px] text-muted-foreground">archived</span>}
            </button>
          ))}
          {current && (
            <button
              onClick={() => {
                setSettings(true);
                setOpen(false);
              }}
              className="w-full flex items-center gap-1.5 text-left text-[12px] px-3 py-2 rounded-md text-muted-foreground hover:bg-surface-hover hover:text-foreground"
            >
              <Settings2 size={12} /> Company settings…
            </button>
          )}
          <button
            onClick={() => {
              onNew();
              setOpen(false);
            }}
            className="w-full flex items-center gap-1.5 text-left text-[12px] px-3 py-2 rounded-md text-muted-foreground hover:bg-surface-hover hover:text-foreground"
          >
            <Plus size={12} /> New company
          </button>
          <button
            onClick={() => {
              setImporting(true);
              setOpen(false);
            }}
            className="w-full flex items-center gap-1.5 text-left text-[12px] px-3 py-2 rounded-md text-muted-foreground hover:bg-surface-hover hover:text-foreground"
          >
            <FileUp size={12} /> Import a company…
          </button>
        </div>
      )}
      {settings && current && <CompanySettings org={current} onClose={() => setSettings(false)} />}
      {importing && <ImportCompanyDialog current={current} onClose={() => setImporting(false)} onImported={(id) => setActiveOrg(id)} />}
    </div>
  );
}
