// Sidebar row primitives: the brand strip, search, Brain (⌘L), company sections, workspace
// pages and collapsible group labels. All presentational — AppNav decides what
// is active and where each row goes.

import { Brain, ChevronDown, ChevronRight, ChevronUp, Search } from 'lucide-react';
import { cn } from '../../lib/cn';
import type { ModeItem, NavItem } from './nav-items';

const ROW = 'w-full flex items-center gap-3 px-3 py-1.5 rounded-lg text-[13px]';
const ACTIVE = 'bg-surface-active text-foreground font-medium';
const IDLE = 'text-muted-foreground hover:text-foreground hover:bg-surface-hover';

/** Kite mark and name; also the window's drag region. */
export function Brand() {
  return (
    <div className="flex items-center gap-2 h-12 px-4 shrink-0" data-tauri-drag-region>
      <img src="/hookie-logo.png" alt="" className="w-5 h-5 object-contain" draggable={false} />
      <span className="text-[12px] font-semibold tracking-wide text-foreground">Kite</span>
    </div>
  );
}

/** Search opens the ⌘K palette. */
export function SearchRow({ onOpen }: { onOpen: () => void }) {
  return (
    <button onClick={onOpen} className={cn(ROW, IDLE)}>
      <Search size={16} />
      <span className="flex-1 text-left">Search</span>
      <kbd className="text-[11px] font-mono opacity-60">⌘K</kbd>
    </button>
  );
}

/** Opens Brain, which lives in the Ask bar (⌘L) rather than on a page. */
export function AskRow({ onOpen }: { onOpen: () => void }) {
  return (
    <button onClick={onOpen} className={cn(ROW, IDLE)}>
      <Brain size={16} />
      <span className="flex-1 text-left">Brain</span>
      <kbd className="text-[11px] font-mono opacity-60">⌘L</kbd>
    </button>
  );
}

/** One company section; `onMove` adds the hover reorder arrows. */
export function SectionRow({
  item,
  active,
  badge,
  onOpen,
  onMove,
}: {
  item: NavItem;
  active: boolean;
  badge?: number;
  onOpen: () => void;
  onMove?: (delta: -1 | 1) => void;
}) {
  return (
    <div className="group/nav relative">
      <button onClick={onOpen} className={cn(ROW, active ? ACTIVE : IDLE)}>
        <item.icon size={16} />
        <span className="flex-1 text-left">{item.label}</span>
        {!!badge && (
          <span className="min-w-[18px] h-[18px] px-1 rounded-full bg-accent text-accent-foreground text-[11px] font-semibold flex items-center justify-center">
            {badge}
          </span>
        )}
      </button>
      {onMove && (
        <span className="absolute right-1.5 top-1/2 -translate-y-1/2 hidden group-hover/nav:flex group-focus-within/nav:flex">
          <button aria-label={`Move ${item.label} up`} title="Move up" onClick={() => onMove(-1)} className="p-0.5 text-muted-foreground hover:text-foreground">
            <ChevronUp size={12} />
          </button>
          <button aria-label={`Move ${item.label} down`} title="Move down" onClick={() => onMove(1)} className="p-0.5 text-muted-foreground hover:text-foreground">
            <ChevronDown size={12} />
          </button>
        </span>
      )}
    </div>
  );
}

/** One workspace page (Office, Social, …). */
export function ModeRow({ item, active, onOpen }: { item: ModeItem; active: boolean; onOpen: () => void }) {
  return (
    <button onClick={onOpen} className={cn(ROW, active ? ACTIVE : IDLE)}>
      <item.icon size={16} />
      <span className="flex-1 text-left">{item.label}</span>
    </button>
  );
}

/** A collapsible group heading (Work, Org, Agents). */
export function GroupLabel({ label, collapsed, onToggle }: { label: string; collapsed: boolean; onToggle: () => void }) {
  return (
    <button
      onClick={onToggle}
      aria-expanded={!collapsed}
      className="w-full flex items-center gap-1 px-3 pb-1 text-[11px] font-semibold uppercase tracking-[0.14em] text-muted-foreground/70 hover:text-foreground"
    >
      {collapsed ? <ChevronRight size={10} /> : <ChevronDown size={10} />} {label}
    </button>
  );
}
