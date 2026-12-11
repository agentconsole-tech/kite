// Announcements, experimental flags and developer labs. The announcement well
// sits on Home; Settings → Experimental lists flags; turning a dev flag on shows
// its lab (design guide, interaction lab, performance fixture). Rust picks the
// announcement, keeps dismissals and flags, and builds the made-up lab data in a
// throwaway database; nothing here touches the company.

import { useLayoutEffect, useRef, useState } from 'react';
import { Megaphone, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { currentAnnouncement, dismissAnnouncement, labInteractions, labThread, listFlags, orgErrorMessage, setFlag } from '../../lib/org-api';
import { useOrgUiStore, type OrgSection } from '../../stores/org-ui-store';
import type { LabThread } from '../../types/org';
import { InteractionCard } from './interaction-card';
import { ago, Button, Card, Empty, ErrorNote, inputFull } from './ui';

/** Home's announcement well: the newest note not yet dismissed. */
export function AnnouncementWell() {
  const note = useOrgData(() => currentAnnouncement(), []);
  const setSection = useOrgUiStore((s) => s.setSection);
  const a = note.data;
  if (!a) return null;
  return (
    <div className="flex items-start gap-3 rounded-xl border border-accent/30 bg-accent/5 px-4 py-3">
      <Megaphone size={15} className="text-accent shrink-0 mt-0.5" />
      <div className="flex-1 min-w-0">
        <p className="text-[12px] font-medium text-foreground">{a.title}</p>
        <p className="text-[12px] text-muted-foreground">{a.body}</p>
      </div>
      {a.section && (
        <Button kind="ghost" onClick={() => setSection(a.section as OrgSection)}>
          Show me
        </Button>
      )}
      <button aria-label="Dismiss" title="Dismiss (for you, in every company)" onClick={() => dismissAnnouncement(a.id).then(note.reload)} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
        <X size={13} />
      </button>
    </div>
  );
}

function DesignGuide() {
  return (
    <Card title="Design guide">
      <div className="p-4 space-y-4 text-[12px]">
        <div className="flex flex-wrap gap-2">
          <Button kind="primary">Primary</Button>
          <Button kind="secondary">Secondary</Button>
          <Button kind="ghost">Ghost</Button>
          <Button kind="primary" disabled>
            Disabled
          </Button>
        </div>
        <input className={inputFull} placeholder="inputFull" />
        <ErrorNote message="An ErrorNote, as every failed action shows it." />
        <Empty>An Empty state, for a list with nothing in it.</Empty>
        <div className="flex flex-wrap gap-3">
          {['text-success', 'text-warning', 'text-error', 'text-info', 'text-accent', 'text-muted-foreground'].map((c) => (
            <span key={c} className={c}>
              {c}
            </span>
          ))}
        </div>
        <p className="text-muted-foreground">Times read like “{ago(new Date(Date.now() - 5 * 60_000).toISOString())}”.</p>
      </div>
    </Card>
  );
}

function InteractionLab() {
  const cases = useOrgData(() => labInteractions(), []);
  return (
    <Card title="Interaction lab">
      <div className="p-4 space-y-4">
        <p className="text-[11px] text-muted-foreground">Made-up data from a throwaway database. Buttons call the real commands, which won't find these requests: that's expected.</p>
        <ErrorNote message={cases.error} />
        {(cases.data ?? []).map((c) => (
          <div key={c.label} className="space-y-1">
            <p className="text-[11px] text-muted-foreground">{c.label}</p>
            <InteractionCard i={c.interaction} onChanged={() => {}} />
          </div>
        ))}
      </div>
    </Card>
  );
}

function PerformanceLab() {
  const [count, setCount] = useState(500);
  const [thread, setThread] = useState<LabThread | null>(null);
  const [renderMs, setRenderMs] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const started = useRef(0);
  useLayoutEffect(() => {
    if (thread) setRenderMs(Math.round(performance.now() - started.current));
  }, [thread]);
  const run = async () => {
    setError(null);
    setRenderMs(null);
    try {
      const t = await labThread(count);
      started.current = performance.now();
      setThread(t);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <Card title="Performance fixture">
      <div className="p-4 space-y-3 text-[12px]">
        <div className="flex items-center gap-2">
          <input type="number" min={1} max={2000} className={cn(inputFull, 'w-28')} value={count} onChange={(e) => setCount(Number(e.target.value))} aria-label="Comments" />
          <Button kind="secondary" onClick={run}>
            Build and render
          </Button>
          {thread && (
            <span className="text-muted-foreground">
              Rust built {thread.comments.length} comments in {thread.buildMs} ms{renderMs !== null && `, rendered in ${renderMs} ms`}
            </span>
          )}
        </div>
        <ErrorNote message={error} />
        {thread && (
          <ul className="max-h-96 overflow-y-auto space-y-2 rounded-lg border border-border p-2">
            {thread.comments.map((c) => (
              <li key={c.id} className="rounded bg-muted/30 p-2">
                <pre className="whitespace-pre-wrap text-[11px] text-foreground">{c.body}</pre>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Card>
  );
}

/** Settings → Experimental: flags for this Mac, and the developer labs they turn on. */
export function ExperimentalSettings() {
  const flags = useOrgData(() => listFlags(), []);
  const [error, setError] = useState<string | null>(null);
  const on = (id: string) => flags.data?.some((f) => f.id === id && f.enabled) ?? false;
  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-[15px] font-semibold text-foreground mb-1">Experimental</h2>
        <p className="text-[12px] text-muted-foreground mb-4">Things that aren't ready for everyone. Each is off until you turn it on, and only on this Mac. Developer items are for people working on Kite: they show made-up data.</p>
        <ErrorNote message={error ?? flags.error} />
        <ul className="space-y-2">
          {(flags.data ?? []).map((f) => (
            <li key={f.id} className="flex items-start gap-3 rounded-xl border border-border bg-surface/50 px-4 py-3">
              <div className="flex-1">
                <p className="text-[12px] text-foreground">
                  {f.label} <span className="text-[11px] uppercase tracking-wide text-muted-foreground">{f.stage === 'dev' ? 'developer' : 'experimental'}</span>
                </p>
                <p className="text-[11px] text-muted-foreground">{f.description}</p>
              </div>
              <input type="checkbox" checked={f.enabled} aria-label={f.label} onChange={(e) => setFlag(f.id, e.target.checked).then(flags.reload).catch((x) => setError(orgErrorMessage(x)))} />
            </li>
          ))}
        </ul>
      </div>
      {on('dev.design-guide') && <DesignGuide />}
      {on('dev.interaction-lab') && <InteractionLab />}
      {on('dev.performance') && <PerformanceLab />}
    </div>
  );
}
