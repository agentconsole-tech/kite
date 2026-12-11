// The app's one sidebar: the company shell leads every screen. Search and Brain (the ⌘L Ask bar) lead, then
// seven essentials (Home, Inbox, Map, Tasks, Task, Chats, Agents), then one **More**
// group, collapsed by default, with Rust-ordered Work / Records / Org, the
// Workspace page (Office) and Advanced (power features). A collapsed
// More still shows the row you're on.
//
// The file is only composition: catalog in `nav-items.ts`, row primitives in
// `nav-rows.tsx`, the company switcher in `org-switcher.tsx`, and the bottom
// Board/tools strip in `nav-footer.tsx`.

import { useState } from 'react';
import { Clock, Settings, Star, Users } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import {
  listAgents,
  navLinks,
  orgDashboard,
  orgErrorMessage,
  sidebarPrefs,
  updateSidebar,
} from '../../lib/org-api';
import type { SidebarChange } from '../../types/org';
import { useAppStore } from '../../stores/app-store';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { AgentAvatar } from './ui';
import { AskRow, Brand, GroupLabel, ModeRow, SearchRow, SectionRow } from './nav-rows';
import { NavFooter } from './nav-footer';
import { OrgSwitcher } from './org-switcher';
import { COMPANY_SURFACES, ESSENTIALS, NAV, SECONDARY, STATUS_DOT, type NavItem } from './nav-items';

/** Before the first company exists: the same workspace switches, no company list. */
export function SetupNav() {
  const activeMode = useAppStore((s) => s.activeMode);
  const setActiveMode = useAppStore((s) => s.setActiveMode);
  const toggleCommandPalette = useAppStore((s) => s.toggleCommandPalette);
  const openSettings = useAppStore((s) => s.openSettings);
  return (
    <aside className="w-60 shrink-0 border-r border-border bg-muted/30 flex flex-col">
      <Brand />
      <nav className="flex-1 overflow-y-auto px-3 py-2 space-y-0.5">
        <SearchRow onOpen={toggleCommandPalette} />
        <AskRow onOpen={() => useOrgUiStore.getState().openAsk()} />
        {[...SECONDARY, ...COMPANY_SURFACES].map((it) => (
          <ModeRow key={it.mode} item={it} active={activeMode === it.mode} onOpen={() => setActiveMode(it.mode)} />
        ))}
      </nav>
      <div className="border-t border-border px-4 py-2">
        <button
          onClick={() => {
            openSettings();
          }}
          className="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover"
        >
          <Settings size={12} /> Settings
        </button>
      </div>
    </aside>
  );
}

/** A small heading inside More (Work, Records, Org, Workspace, Advanced); not collapsible on its own. */
function SubLabel({ label }: { label: string }) {
  return <p className="px-3 pt-1 pb-0.5 text-[10px] font-medium uppercase tracking-[0.12em] text-muted-foreground/50">{label}</p>;
}

/** One Rust-ordered list inside More. While More is collapsed only the row you're on shows, without its heading. */
function MoreSections({
  label,
  ids,
  collapsed,
  isActive,
  go,
  change,
}: {
  label: string;
  ids: string[];
  collapsed: boolean;
  isActive: (it: NavItem) => boolean;
  go: (s: NavItem['section']) => void;
  change: (c: SidebarChange) => void;
}) {
  const items = ids.map((id) => NAV[id]).filter((it): it is NavItem => !!it && (!collapsed || isActive(it)));
  if (items.length === 0) return null;
  return (
    <div className="space-y-0.5 pt-1">
      {!collapsed && <SubLabel label={label} />}
      {items.map((item) => (
        <SectionRow
          key={item.section}
          item={item}
          active={isActive(item)}
          onOpen={() => go(item.section)}
          onMove={(delta) => change({ kind: 'move', item: item.section, delta })}
        />
      ))}
    </div>
  );
}

/** The company sidebar: the only navigation in the app. */
export function AppNav({ orgId, onNew }: { orgId: string; onNew: () => void }) {
  const { section, setSection, selectedAgentId, openAgent, openTask } = useOrgUiStore();
  const activeMode = useAppStore((s) => s.activeMode);
  const setActiveMode = useAppStore((s) => s.setActiveMode);
  const nav = useOrgData(() => navLinks(orgId), [orgId]);
  const prefs = useOrgData(() => sidebarPrefs(orgId), [orgId]);
  const dash = useOrgData(() => orgDashboard(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [error, setError] = useState<string | null>(null);
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated');
  const inboxCount = dash.data?.needsYou ?? 0;
  const collapsed = prefs.data?.collapsed ?? [];
  const moreCollapsed = collapsed.includes('more');

  const change = (c: SidebarChange) => updateSidebar(orgId, c).then(prefs.reload).catch((e) => setError(orgErrorMessage(e)));

  // Company navigation also brings the main area back to the company.
  const go = (next: Parameters<typeof setSection>[0]) => {
    setSection(next);
    setActiveMode('org');
  };
  // Sprints is a view inside Tasks, so the Tasks row stays lit there.
  const isActive = (it: NavItem) =>
    activeMode === 'org' && (section === it.section || (it.section === 'tasks' && section === 'sprints')) && !(it.section === 'agents' && selectedAgentId);

  return (
    <aside className="w-60 shrink-0 border-r border-border bg-muted/30 flex flex-col">
      {/* <Brand /> */}
      <OrgSwitcher onNew={onNew} />
      <nav className="flex-1 overflow-y-auto px-3 py-2 space-y-4">
        <div className="space-y-0.5">
          <SearchRow onOpen={() => useAppStore.getState().toggleCommandPalette()} />
          <AskRow onOpen={() => useOrgUiStore.getState().openAsk()} />
        </div>
        <div className="space-y-0.5">
          {ESSENTIALS.map((it) => (
            <SectionRow
              key={it.section}
              item={it}
              active={isActive(it)}
              badge={it.section === 'inbox' ? inboxCount : undefined}
              onOpen={() => go(it.section)}
            />
          ))}
        </div>
        {prefs.data && (
          <div className="space-y-0.5">
            <GroupLabel label="More" collapsed={moreCollapsed} onToggle={() => change({ kind: 'toggle', group: 'more' })} />
            {[
              { key: 'work', label: 'Work', items: prefs.data.work },
              { key: 'records', label: 'Records', items: prefs.data.records },
              { key: 'org', label: 'Org', items: prefs.data.org },
            ].map((g) => (
              <MoreSections key={g.key} label={g.label} ids={g.items} collapsed={moreCollapsed} isActive={isActive} go={go} change={change} />
            ))}
            {/* Workspace pages: hidden with More unless you're on one. */}
            {(!moreCollapsed || COMPANY_SURFACES.some((it) => activeMode === it.mode)) && (
              <div className="space-y-0.5 pt-1">
                {!moreCollapsed && <SubLabel label="Workspace" />}
                {COMPANY_SURFACES.filter((it) => !moreCollapsed || activeMode === it.mode).map((it) => (
                  <ModeRow key={it.mode} item={it} active={activeMode === it.mode} onOpen={() => setActiveMode(it.mode)} />
                ))}
              </div>
            )}
            <MoreSections label="Advanced" ids={prefs.data.more} collapsed={moreCollapsed} isActive={isActive} go={go} change={change} />
          </div>
        )}
        {[
          { key: 'starred', label: 'Starred', links: nav.data?.starred ?? [] },
          { key: 'recent', label: 'Recent', links: nav.data?.recent ?? [] },
        ].map(
          (g) =>
            g.links.length > 0 && (
              <div key={g.key} className="space-y-0.5">
                <p className="px-3 pb-1 text-[11px] font-semibold uppercase tracking-[0.14em] text-muted-foreground/70">{g.label}</p>
                {g.links.map((l) => (
                  <button
                    key={`${l.kind}:${l.id}`}
                    onClick={() => (l.kind === 'task' ? openTask(l.id) : l.kind === 'agent' ? openAgent(l.id) : go('projects'))}
                    className="w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-[13px] text-muted-foreground hover:text-foreground hover:bg-surface-hover"
                    title={l.label}
                  >
                    {g.key === 'starred' ? <Star size={13} className="shrink-0" /> : <Clock size={13} className="shrink-0" />}
                    <span className="flex-1 text-left truncate">{l.label}</span>
                  </button>
                ))}
              </div>
            ),
        )}
        <div className="space-y-0.5">
          <GroupLabel label="Agents" collapsed={collapsed.includes('agents')} onToggle={() => change({ kind: 'toggle', group: 'agents' })} />
          {!collapsed.includes('agents') &&
            live.slice(0, 8).map((a) => (
              <button
                key={a.id}
                onClick={() => openAgent(a.id)}
                className={
                  selectedAgentId === a.id && activeMode === 'org' && section === 'agents'
                    ? 'w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-[13px] bg-surface-active text-foreground'
                    : 'w-full flex items-center gap-2.5 px-3 py-1.5 rounded-lg text-[13px] text-muted-foreground hover:text-foreground hover:bg-surface-hover'
                }
              >
                <AgentAvatar seed={a.id} size={18} />
                <span className="flex-1 text-left truncate">{a.name}</span>
                <span className={`w-1.5 h-1.5 rounded-full ${STATUS_DOT[a.status] ?? 'bg-muted-foreground'}`} title={a.status} />
              </button>
            ))}
          {!collapsed.includes('agents') && (
            <button onClick={() => go('agents')} className="w-full flex items-center gap-3 px-3 py-1.5 rounded-lg text-[13px] text-muted-foreground hover:text-foreground hover:bg-surface-hover">
              <Users size={16} /> See all agents
            </button>
          )}
        </div>
      </nav>
      <NavFooter orgId={orgId} error={error} />
    </aside>
  );
}
