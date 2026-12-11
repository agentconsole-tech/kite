// The sidebar's catalog: which company sections and workspace pages exist,
// their labels/icons, and the agent status dots. Purely declarative — Rust
// owns which sections are essentials and the order inside More
// (`org_core::preferences`, read through `sidebarPrefs`).

import {
  Activity,
  Boxes,
  Building2,
  CircleCheck,
  Cpu,
  Database,
  FileStack,
  FolderOpen,
  PanelTop,
  History,
  Inbox,
  KeyRound,
  LayoutDashboard,
  LayoutGrid,
  MessagesSquare,
  Network,
  Package,
  Plug,
  Radio,
  Repeat,
  Target,
  Users,
  type LucideIcon,
} from 'lucide-react';
import type { ActiveMode } from '../../types/common';
import type { OrgSection } from '../../stores/org-ui-store';

/** A company section row. */
export type NavItem = { section: OrgSection; label: string; icon: LucideIcon };
/** A workspace page row (Office, Social, …). Brain has no page: it is the Ask bar (⌘L). */
export type ModeItem = { mode: ActiveMode; label: string; icon: LucideIcon };

/** Company pages that used to be separate app modules; same main area, no chrome swap. Shown under More → Workspace, and on the icon rail. */
export const COMPANY_SURFACES: ModeItem[] = [
  { mode: 'office', label: 'Office', icon: Building2 },
];

/** Secondary tools, reachable without a place in the company list. */
export const SECONDARY: ModeItem[] = [
  { mode: 'dashboard', label: 'All companies', icon: LayoutDashboard },
];

/** Names and icons for the Rust-ordered Work/Records/Org/More groups. */
export const NAV: Record<string, NavItem> = {
  tasks: { section: 'tasks', label: 'Tasks', icon: CircleCheck },
  task: { section: 'task', label: 'Task', icon: PanelTop },
  code: { section: 'code', label: 'Code', icon: Database },
  chats: { section: 'chats', label: 'Chats', icon: MessagesSquare },
  goals: { section: 'goals', label: 'Goals', icon: Target },
  cases: { section: 'cases', label: 'Cases', icon: FileStack },
  flows: { section: 'flows', label: 'Flows', icon: Activity },
  projects: { section: 'projects', label: 'Projects', icon: FolderOpen },
  routines: { section: 'routines', label: 'Routines', icon: Repeat },
  artifacts: { section: 'artifacts', label: 'Artifacts', icon: Package },
  agents: { section: 'agents', label: 'Agents', icon: Users },
  skills: { section: 'skills', label: 'Skills', icon: Boxes },
  connectors: { section: 'connectors', label: 'Connectors', icon: Plug },
  channels: { section: 'channels', label: 'Channels', icon: Radio },
  runtime: { section: 'runtime', label: 'Runtime', icon: Cpu },
  secrets: { section: 'secrets', label: 'Secrets', icon: KeyRound },
  audit: { section: 'audit', label: 'Audit', icon: History },
  dashboard: { section: 'dashboard', label: 'Home', icon: LayoutGrid },
  inbox: { section: 'inbox', label: 'Inbox', icon: Inbox },
  map: { section: 'map', label: 'Map', icon: Network },
};

/**
 * The essentials: always shown, top of the sidebar and on the icon rail, in
 * this fixed order. Mirrors `org_core::preferences::ESSENTIAL_ITEMS`, whose
 * normalizing keeps these out of the More groups. Everything else is in More.
 *
 * Map/Code (code intelligence) are intentionally NOT essentials: they are
 * experimental/stale power features (default off). They stay reachable via
 * command palette / direct navigation, and are reviewed at v+10 (A+C decision).
 */
export const ESSENTIALS: NavItem[] = [NAV.dashboard, NAV.inbox, NAV.tasks, NAV.task, NAV.chats, NAV.agents];

/** Agent status → dot colour. */
export const STATUS_DOT: Record<string, string> = {
  running: 'bg-info',
  idle: 'bg-success',
  paused: 'bg-warning',
  error: 'bg-error',
  pending_approval: 'bg-info',
};
