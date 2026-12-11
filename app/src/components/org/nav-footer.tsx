// Bottom of the sidebar: the Board row with Pause all, plus the small tools
// (commands, Settings). Errors from loading the nav also surface here.

import { useState } from 'react';
import { Command, Settings, ShieldOff } from 'lucide-react';
import { orgErrorMessage, pauseAll } from '../../lib/org-api';
import { useAppStore } from '../../stores/app-store';
import { ErrorNote } from './ui';

/** Board identity, Pause all (⌘⇧.) and the footer tools. */
export function NavFooter({ orgId, error }: { orgId: string; error: string | null }) {
  const toggleCommandPalette = useAppStore((s) => s.toggleCommandPalette);
  const openSettings = useAppStore((s) => s.openSettings);
  const [pauseError, setPauseError] = useState<string | null>(null);

  return (
    <div className="border-t border-border px-4 py-2 space-y-1.5">
      <ErrorNote message={error ?? pauseError} />
      <div className="flex items-center gap-3">
        <span className="text-[11px] font-semibold text-muted-foreground">BO</span>
        <span className="flex-1 text-[13px] text-foreground">Board</span>
        <button
          title="Pause all agents (⌘⇧.)"
          aria-label="Pause all agents"
          onClick={() => {
            setPauseError(null);
            pauseAll(orgId).catch((e) => setPauseError(orgErrorMessage(e)));
          }}
          className="p-1.5 rounded-md text-muted-foreground hover:text-error hover:bg-error/10"
        >
          <ShieldOff size={15} />
        </button>
      </div>
      <div className="flex items-center gap-1">
        <button onClick={toggleCommandPalette} className="flex flex-1 items-center gap-2 px-2 py-1.5 rounded-md text-[11px] text-muted-foreground hover:text-foreground hover:bg-surface-hover">
          <Command size={12} /> Commands <span className="ml-auto font-mono opacity-60">⌘K</span>
        </button>
        <button
          onClick={() => {
            openSettings();
          }}
          title="Settings"
          aria-label="Settings"
          className="p-1.5 rounded-md text-muted-foreground hover:text-foreground hover:bg-surface-hover"
        >
          <Settings size={14} />
        </button>
      </div>
    </div>
  );
}
