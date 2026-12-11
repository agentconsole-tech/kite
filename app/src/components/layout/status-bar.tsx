import { useEffect, useState } from 'react';
import { Download, Loader2 } from 'lucide-react';
import { getVersion } from '@tauri-apps/api/app';
import { useUpdater } from '../../hooks/use-updater';
import { useOrgUiStore } from '../../stores/org-ui-store';

export function StatusBar() {
  const [appVersion, setAppVersion] = useState('');
  useEffect(() => { getVersion().then(setAppVersion); }, []);
  const { updateAvailable, updating, version: newVersion, installUpdate } = useUpdater();

  return (
    <div className="flex items-center justify-between h-[26px] px-3 bg-muted border-t border-border text-[11px] text-muted-foreground/60 shrink-0">
      <div className="flex items-center gap-4">
        <button onClick={() => useOrgUiStore.getState().toggleAsk()} className="hover:text-foreground">Brain ⌘L</button>
      </div>

      <div className="flex items-center gap-3">
        <span className="text-muted-foreground/25">
          <kbd className="font-mono">⌘K</kbd> commands
        </span>
        {updateAvailable ? (
          <button
            onClick={installUpdate}
            disabled={updating}
            className="flex items-center gap-1 text-accent hover:text-accent/80 transition-colors"
            title={`Update to v${newVersion}`}
          >
            {updating ? <Loader2 size={9} className="animate-spin" /> : <Download size={9} />}
            <span>{updating ? 'Updating...' : `v${newVersion} available`}</span>
          </button>
        ) : (
          <span className="text-muted-foreground/15">v{appVersion}</span>
        )}
      </div>
    </div>
  );
}
