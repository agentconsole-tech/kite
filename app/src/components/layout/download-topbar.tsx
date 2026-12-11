// First-launch ONNX runtime/model download, visible above every page.
// Kite starts on the built-in local vectors immediately; this only reports the
// optional model download and disappears when it is ready or has fallen back.

import { useEffect, useState } from 'react';
import { codegraphDownload } from '../../lib/org-api';
import type { DownloadProgress } from '../../types/org';

const POLL_MS = 750;

const LABEL: Record<string, string> = {
  runtime: 'Downloading ONNX Runtime',
  model: 'Downloading semantic model',
  ready: 'Semantic model ready',
  fallback: 'Using local fallback vectors',
};

export function DownloadTopBar() {
  const [progress, setProgress] = useState<DownloadProgress | null>(null);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;

    const schedule = () => {
      if (cancelled) return;
      timer = setTimeout(poll, POLL_MS);
    };

    const poll = async () => {
      timer = null;
      try {
        const next = await codegraphDownload();
        if (cancelled) return;
        setProgress(next);
        // Only keep polling while bytes are moving. `ready`/`fallback` are
        // terminal, and an inactive snapshot means nothing is downloading.
        if (next.active) schedule();
      } catch {
        // Older builds have no command; the bar simply stays hidden (and we
        // stop polling rather than retrying forever).
      }
    };

    void poll();
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
    };
  }, []);

  if (!progress?.active) return null;

  return (
    <div className="shrink-0 border-b border-border bg-muted/30 px-4 py-1.5" role="status" aria-live="polite">
      <div className="flex items-center gap-3 text-[11px]">
        <span className="font-medium text-foreground">{LABEL[progress.phase] ?? progress.phase}</span>
        <div className="h-1.5 w-48 overflow-hidden rounded-full bg-muted/70">
          <div className="h-full rounded-full bg-accent transition-[width] duration-300" style={{ width: `${progress.percent}%` }} />
        </div>
        <span className="w-9 tabular-nums text-foreground">{progress.percent}%</span>
        <span className="truncate text-muted-foreground">{progress.detail}</span>
      </div>
    </div>
  );
}
