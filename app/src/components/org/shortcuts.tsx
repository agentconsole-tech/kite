// Company page keyboard shortcuts ("palette-shortcuts"): `/` focuses the page's
// search box (an input marked `data-page-search`) or opens ⌘K when the page has
// none,
// `?` opens the shortcut sheet, `c` starts a new task, and `g` then a letter
// goes to a section (`g i` Inbox). Keys never fire while typing in an input,
// textarea, select or editable text, inside an open dialog, or with ⌘/Ctrl/Alt
// held, so they can't navigate or create work by accident. Mounted only on the
// Company page: other screens keep their own single-key shortcuts.

import { useEffect, useState } from 'react';
import { X } from 'lucide-react';
import { useAppStore } from '../../stores/app-store';
import { type OrgSection, useOrgUiStore } from '../../stores/org-ui-store';

/** Sections reachable with `g` then a letter. */
const GO_TO: Record<string, { section: OrgSection; label: string }> = {
  i: { section: 'inbox', label: 'Inbox' },
  d: { section: 'dashboard', label: 'Dashboard' },
  c: { section: 'code', label: 'Code' },
  t: { section: 'tasks', label: 'Tasks' },
  a: { section: 'agents', label: 'Agents' },
  p: { section: 'projects', label: 'Projects' },
  g: { section: 'goals', label: 'Goals' },
  r: { section: 'routines', label: 'Routines' },
  s: { section: 'search', label: 'Search' },
};

/** Rows of the shortcut sheet, in the order shown. */
const SHEET: { keys: string[]; what: string }[] = [
  { keys: ['⌘', 'K'], what: 'Quick search and actions (⌘↵ in it: Search all)' },
  { keys: ['/'], what: "Focus this page's search, or open quick search" },
  { keys: ['?'], what: 'Show these shortcuts' },
  { keys: ['c'], what: 'New task' },
  { keys: ['⌘', 'N'], what: 'New task, from any screen' },
  ...Object.entries(GO_TO).map(([k, v]) => ({ keys: ['g', k], what: `Go to ${v.label}` })),
  { keys: ['⌘', 'L'], what: 'Ask an agent' },
  { keys: ['⌘', '⇧', '.'], what: 'Pause every agent' },
  { keys: ['J', 'K'], what: 'Next / previous item in the Inbox' },
  { keys: ['⌘', '↵'], what: 'Approve / answer the open Inbox item (also while typing a note)' },
];

/** How long after `g` the second key still counts. */
const CHORD_MS = 1200;

/** True when the key press belongs to whatever has focus (typing, a dialog). */
function typingOrModal(e: KeyboardEvent): boolean {
  const el = e.target instanceof HTMLElement ? e.target : null;
  if (el) {
    const tag = el.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable) return true;
    if (el.closest('[role="dialog"],[aria-modal="true"]')) return true;
  }
  return !!document.querySelector('[aria-modal="true"],[role="dialog"][data-state="open"]');
}

/**
 * Installs the Company page shortcuts and returns the shortcut sheet's open
 * state (`?` toggles it). Does nothing while `enabled` is false.
 */
export function useOrgShortcuts(enabled: boolean): [boolean, (open: boolean) => void] {
  const [sheet, setSheet] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    let gAt = 0;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || typingOrModal(e)) return;
      const ui = useOrgUiStore.getState();
      if (gAt && Date.now() - gAt < CHORD_MS) {
        gAt = 0;
        const go = GO_TO[e.key.toLowerCase()];
        if (go) {
          e.preventDefault();
          ui.setSection(go.section);
        }
        return;
      }
      gAt = 0;
      switch (e.key) {
        case 'g':
          gAt = Date.now();
          return;
        case 'c':
          e.preventDefault();
          ui.newTask();
          return;
        case '?':
          e.preventDefault();
          setSheet((s) => !s);
          return;
        case '/': {
          e.preventDefault();
          const box = document.querySelector<HTMLInputElement>('input[data-page-search]');
          if (box) {
            box.focus();
            box.select();
          } else if (!useAppStore.getState().commandPaletteOpen) {
            useAppStore.getState().toggleCommandPalette();
          }
          return;
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [enabled]);
  return [sheet, setSheet];
}

/** The `?` sheet: every Company page shortcut. Esc or a click outside closes it. */
export function ShortcutSheet({ onClose }: { onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' || e.key === '?') {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6" onClick={onClose}>
      <div role="dialog" aria-modal="true" aria-label="Keyboard shortcuts" className="w-full max-w-md rounded-xl border border-border bg-surface p-5 shadow-xl" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-between mb-3">
          <h2 className="text-[14px] font-semibold text-foreground">Keyboard shortcuts</h2>
          <button onClick={onClose} aria-label="Close" className="p-1 rounded-md text-muted-foreground hover:text-foreground hover:bg-surface-hover">
            <X size={15} />
          </button>
        </div>
        <ul className="space-y-1.5">
          {SHEET.map((row) => (
            <li key={row.keys.join('+') + row.what} className="flex items-center justify-between gap-4 text-[12.5px]">
              <span className="text-muted-foreground">{row.what}</span>
              <span className="flex gap-1 shrink-0">
                {row.keys.map((k, i) => (
                  <kbd key={i} className="min-w-[22px] text-center rounded border border-border bg-background px-1.5 py-0.5 text-[11px] font-mono text-foreground">{k}</kbd>
                ))}
              </span>
            </li>
          ))}
        </ul>
        <p className="mt-3 text-[11px] text-muted-foreground">Single keys don't work while you're typing or a dialog is open.</p>
      </div>
    </div>
  );
}
