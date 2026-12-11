// Onboarding tour: walks the latest Map node by node, with the narration Rust
// assembled from kind, tech, routes, anchors, neighbours and owner. The Speak
// button reads that narration aloud; nothing here calls a model.

import { useEffect, useState } from 'react';
import { ChevronLeft, ChevronRight, Compass, Volume2, VolumeX, X } from 'lucide-react';
import { mapTour, orgErrorMessage } from '../../lib/org-api';
import type { TourStop } from '../../types/org';
import { Button, Empty, ErrorNote } from './ui';

const KIND: Record<TourStop['kind'], { label: string; tone: string }> = {
  service: { label: 'Service', tone: 'text-info bg-info/10' },
  store: { label: 'Data store', tone: 'text-warning bg-warning/10' },
  vendor: { label: 'Vendor', tone: 'text-accent bg-accent-subtle' },
};

/** The Map's onboarding tour modal. */
export function MapTour({ orgId, onClose }: { orgId: string; onClose: () => void }) {
  const [stops, setStops] = useState<TourStop[] | null>(null);
  const [index, setIndex] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [speaking, setSpeaking] = useState(false);

  useEffect(() => {
    mapTour(orgId)
      .then(setStops)
      .catch((e) => setError(orgErrorMessage(e)));
  }, [orgId]);

  useEffect(() => {
    window.speechSynthesis?.cancel();
    setSpeaking(false);
  }, [index]);

  const stop = stops?.[index] ?? null;
  const speak = () => {
    if (!stop || !('speechSynthesis' in window)) return;
    if (speaking) {
      window.speechSynthesis.cancel();
      setSpeaking(false);
      return;
    }
    const utterance = new SpeechSynthesisUtterance(stop.narration);
    utterance.onend = () => setSpeaking(false);
    utterance.onerror = () => setSpeaking(false);
    window.speechSynthesis.cancel();
    window.speechSynthesis.speak(utterance);
    setSpeaking(true);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6">
      <div className="w-[620px] max-h-[85vh] flex flex-col rounded-xl border border-border bg-background shadow-2xl">
        <header className="flex items-center gap-2 px-4 py-3 border-b border-border">
          <Compass size={14} className="text-muted-foreground" />
          <span className="text-sm font-medium text-foreground">Map tour</span>
          {stops && <span className="text-[11px] text-muted-foreground">{index + 1} of {stops.length}</span>}
          <div className="ml-auto flex items-center gap-1.5">
            {stop && <Button kind="ghost" onClick={speak}>{speaking ? <VolumeX size={12} /> : <Volume2 size={12} />} {speaking ? 'Stop' : 'Speak'}</Button>}
            <button onClick={onClose} aria-label="Close tour" className="p-1 rounded text-muted-foreground hover:text-foreground hover:bg-surface-hover"><X size={14} /></button>
          </div>
        </header>

        <div className="flex-1 overflow-y-auto px-5 py-4">
          {error ? <ErrorNote message={error} /> : !stops ? (
            <p className="text-[12px] text-muted-foreground">Building the tour…</p>
          ) : stops.length === 0 ? (
            <Empty>Scan the Map first; the tour walks the parts the scan found.</Empty>
          ) : stop ? (
            <div className="space-y-4">
              <div className="space-y-1">
                <span className={`inline-block rounded px-1.5 py-0.5 text-[11px] font-medium ${KIND[stop.kind].tone}`}>{KIND[stop.kind].label}</span>
                <h2 className="text-[16px] font-semibold text-foreground">{stop.label}</h2>
                <p className="text-[11px] text-muted-foreground">{stop.tech}{stop.path && stop.path !== '.' ? ` · ${stop.path}` : ''}{stop.ownerName ? ` · owned by ${stop.ownerName}` : ''}</p>
              </div>

              <p className="rounded-lg border border-border bg-surface/50 px-3 py-2 text-[13px] leading-relaxed text-foreground">{stop.narration}</p>

              {stop.routes.length > 0 && (
                <section>
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Routes</h3>
                  <ul className="mt-1 space-y-0.5">
                    {stop.routes.slice(0, 12).map((r, i) => (
                      <li key={i} className="text-[11px] font-mono text-foreground"><span className="text-muted-foreground">{r.method}</span> {r.path}</li>
                    ))}
                    {stop.routes.length > 12 && <li className="text-[11px] text-muted-foreground">…and {stop.routes.length - 12} more</li>}
                  </ul>
                </section>
              )}

              <div className="grid grid-cols-2 gap-3">
                <section>
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Uses</h3>
                  <p className="mt-1 text-[11px] text-foreground">{stop.outgoing.length ? stop.outgoing.join(', ') : 'Nothing else in the scan'}</p>
                </section>
                <section>
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Used by</h3>
                  <p className="mt-1 text-[11px] text-foreground">{stop.incoming.length ? stop.incoming.join(', ') : 'Nothing else in the scan'}</p>
                </section>
              </div>

              {stop.anchors.length > 0 && (
                <section>
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Where it is</h3>
                  <ul className="mt-1 space-y-0.5">
                    {stop.anchors.slice(0, 8).map((a, i) => <li key={i} className="text-[11px] font-mono text-muted-foreground">{a.file}:{a.line}</li>)}
                  </ul>
                </section>
              )}
            </div>
          ) : null}
        </div>

        {stops && stops.length > 0 && (
          <footer className="flex items-center gap-2 px-4 py-2 border-t border-border">
            <Button kind="secondary" disabled={index === 0} onClick={() => setIndex((i) => i - 1)}><ChevronLeft size={12} /> Back</Button>
            <span className="text-[11px] text-muted-foreground">{stop?.repoPath ?? ''}</span>
            <span className="flex-1" />
            <Button kind="primary" disabled={index >= stops.length - 1} onClick={() => setIndex((i) => i + 1)}>Next <ChevronRight size={12} /></Button>
          </footer>
        )}
      </div>
    </div>
  );
}
