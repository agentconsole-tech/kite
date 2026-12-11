// Company → Map's agent-built tabs: **System design** (one map per repo) and
// **Data flow** (one map per service). The Board picks a company agent (its
// harness, e.g. Claude Code or Codex, does the reading), Kite runs it as a
// hidden task, and the agent saves the drawing with diagram_put. Rust decides
// everything shown here (states, staleness, services, agent labels:
// `rust_org_map_builds`); this file draws it. A drawn map shows read-only.
// Agent content is a Rust-drawn SVG shown as an <img>, never as page DOM.

import { useEffect, useMemo, useRef, useState } from 'react';
import { GitCommitHorizontal, Loader2, Network, RefreshCw, Square, Workflow } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { diagramScene, mapBuilds, orgErrorMessage, redrawMapBuild, startMapBuild, stopMapBuild } from '../../lib/org-api';
import type { BuildAgent, DiagramScene, MapCard, MapRepo } from '../../types/org';
import { PanZoom, svgDataUrl } from './pan-zoom';
import { ago, Button, Empty, ErrorNote, inputCls } from './ui';

/** Which agent-built map a tab shows. */
export type MapBuildMode = 'system' | 'flow';

/** Pick the agent that builds; unavailable agents are listed but can't be chosen. */
function AgentPicker({ agents, value, onChange }: { agents: BuildAgent[]; value: string; onChange: (id: string) => void }) {
  return (
    <select className={cn(inputCls, 'w-[190px] min-w-0 truncate')} value={value} onChange={(e) => onChange(e.target.value)} aria-label="Agent that builds the map">
      {agents.map((a) => (
        <option key={a.id} value={a.id} disabled={!a.available} title={a.whyNot ?? undefined}>
          {a.name} · {a.harness}{a.model ? ` · ${a.model}` : ''}{a.available ? '' : ' (unavailable)'}
        </option>
      ))}
    </select>
  );
}

/** A stored diagram document as a pannable picture, refetched when its revision changes. */
function SceneViewer({ orgId, documentId, revisionHint, onScene }: { orgId: string; documentId: string; revisionHint: number | null; onScene: (s: DiagramScene) => void }) {
  const [scene, setScene] = useState<DiagramScene | null>(null);
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const onSceneRef = useRef(onScene);
  onSceneRef.current = onScene;
  useEffect(() => {
    let live = true;
    setScene(null);
    setSize(null);
    setError(null);
    diagramScene(orgId, documentId)
      .then((s) => {
        if (!live) return;
        onSceneRef.current(s);
        setScene(s);
      })
      .catch((e) => live && setError(orgErrorMessage(e)));
    return () => {
      live = false;
    };
  }, [orgId, documentId, revisionHint]);
  const src = useMemo(() => (scene ? svgDataUrl(scene.svg) : null), [scene]);
  if (error) return <ErrorNote message={error} />;
  if (!src) return <p className="p-6 text-center text-[12px] text-muted-foreground">Drawing…</p>;
  // The image's own size (the SVG's width/height) sets the drawing's size.
  const probe = !size && (
    <img src={src} alt="" className="hidden" onLoad={(e) => setSize({ width: e.currentTarget.naturalWidth, height: e.currentTarget.naturalHeight })} />
  );
  if (!size) return <>{probe}<p className="p-6 text-center text-[12px] text-muted-foreground">Drawing…</p></>;
  return (
    <PanZoom width={size.width} height={size.height} resetKey={`${documentId}:${revisionHint ?? 0}`}>
      <img src={src} alt={scene?.title ?? 'Map'} width={size.width} height={size.height} draggable={false} />
    </PanZoom>
  );
}

/** One map: building / failed / drawn states, and Build or Rebuild with an agent. */
function MapPane({
  orgId,
  card,
  agents,
  what,
  onBuild,
}: {
  orgId: string;
  card: MapCard | null;
  agents: BuildAgent[];
  /** "the system design of Zero260", "how data flows through API". */
  what: string;
  onBuild: (agentId: string) => Promise<void>;
}) {
  const firstAvailable = agents.find((a) => a.available)?.id ?? '';
  const [agentId, setAgentId] = useState(card?.latest.agentId && agents.some((a) => a.id === card.latest.agentId && a.available) ? card.latest.agentId : firstAvailable);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [scene, setScene] = useState<DiagramScene | null>(null);
  useEffect(() => {
    if (!agents.some((a) => a.id === agentId && a.available)) setAgentId(firstAvailable);
  }, [agents, agentId, firstAvailable]);

  const building = card?.latest.state === 'building';
  const failed = card?.latest.state === 'failed';
  const shown = card?.shown ?? null;
  const build = async () => {
    if (!agentId) return;
    setBusy(true);
    setError(null);
    try {
      await onBuild(agentId);
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const controls = (label: string) =>
    agents.length === 0 ? (
      <span className="text-[12px] text-muted-foreground">Hire an agent first: a map is built by one of your agents.</span>
    ) : (
      <div className="flex shrink-0 items-center gap-1.5 whitespace-nowrap">
        <AgentPicker agents={agents} value={agentId} onChange={setAgentId} />
        <Button kind={shown ? 'secondary' : 'primary'} disabled={!agentId || busy || building} onClick={build}>
          {busy ? <Loader2 size={13} className="animate-spin" /> : <Network size={13} />} {label}
        </Button>
      </div>
    );

  return (
    <div className="flex-1 min-w-0 flex flex-col min-h-0">
      <ErrorNote message={error} />
      {building && card && (
        <div role="status" className="flex items-center gap-3 px-6 py-2 text-[12px] border-b border-border">
          <Loader2 size={13} className="animate-spin text-accent" />
          <span className="min-w-0 flex-1 truncate text-foreground" title={`${card.latestAgent} is reading the code to draw ${what}`}>
            {card.latestAgent} is reading the code to draw {what} · started {ago(card.latest.createdAt)}
          </span>
          <Button
            kind="ghost"
            className="shrink-0 px-2 py-0.5"
            onClick={() => stopMapBuild(orgId, card.latest.id).catch((e) => setError(orgErrorMessage(e)))}
          >
            <Square size={11} /> Stop
          </Button>
        </div>
      )}
      {failed && card && (
        <p role="alert" className="px-6 py-2 text-[12px] text-warning border-b border-border">
          {card.latestAgent}'s last build didn't finish: {card.latest.error ?? 'it stopped'}.{shown ? ' Showing the previous map.' : ''}
        </p>
      )}
      {shown?.documentId ? (
        <>
          {/* One row that never wraps: who/when/commit truncate on the left, actions keep their size on the right. */}
          <div className="flex h-11 shrink-0 items-center gap-3 px-4 border-b border-border text-[12px] text-muted-foreground">
            <div className="flex min-w-0 flex-1 items-center gap-2 whitespace-nowrap">
              <Workflow size={13} className="shrink-0" />
              <span className="truncate" title={`Drawn by ${card?.shownAgent ?? 'an agent'}`}>
                {card?.shownAgent} · {ago(shown.finishedAt ?? shown.createdAt)}
              </span>
              {card?.shownCommit && (
                <span className="inline-flex shrink-0 items-center gap-1 font-mono text-[11px]" title="Commit the map was drawn from">
                  <GitCommitHorizontal size={12} /> {card.shownCommit}
                </span>
              )}
              {card?.stale && (
                <span className="shrink-0 rounded-full bg-warning/15 px-2 py-0.5 text-[11px] text-warning" title="The code changed after this map was drawn. Rebuild to catch up.">
                  Code changed
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-1.5 whitespace-nowrap">
              <Button
                kind="ghost"
                disabled={!scene || scene.editedByBoard || busy}
                title={scene?.editedByBoard ? 'Edited by hand: rebuild instead, so the edits are kept' : "Redraw with Kite's current layout (no agent run)"}
                aria-label="Redraw"
                onClick={() => {
                  if (!shown) return;
                  setBusy(true);
                  redrawMapBuild(orgId, shown.id)
                    .catch((e) => setError(orgErrorMessage(e)))
                    .finally(() => setBusy(false));
                }}
              >
                <RefreshCw size={13} /> <span className="hidden xl:inline">Redraw</span>
              </Button>
              {controls('Rebuild')}
            </div>
          </div>
          <div className="flex-1 min-h-0">
            <SceneViewer orgId={orgId} documentId={shown.documentId} revisionHint={shown.revision} onScene={setScene} />
          </div>
        </>
      ) : building ? (
        <Empty>The map appears here when {card?.latestAgent ?? 'the agent'} has drawn it.</Empty>
      ) : (
        (
          <div className="flex-1 flex flex-col items-center justify-center gap-4 p-8 text-center">
            <p className="max-w-md text-[13px] text-muted-foreground">
              Have one of your agents read the code and draw {what}. It runs once as a hidden task with that agent's budget and permissions, only
              reads (no edits), and saves the drawing here.
            </p>
            {controls('Build with agent')}
          </div>
        )
      )}
    </div>
  );
}

/** The System design or Data flow tab for the company's repos. */
export function MapBuildsSection({ orgId, repos, mode }: { orgId: string; repos: MapRepo[]; mode: MapBuildMode }) {
  const [repo, setRepo] = useState(repos[0]?.path ?? '');
  const [service, setService] = useState<string | null>(null);
  useEffect(() => {
    if (!repos.some((r) => r.path === repo)) setRepo(repos[0]?.path ?? '');
  }, [repos, repo]);
  const view = useOrgData(() => (repo ? mapBuilds(orgId, repo) : Promise.resolve(null)), [orgId, repo]);
  const v = view.data;
  const selected = useMemo(() => v?.services.find((s) => s.serviceId === service) ?? v?.services[0] ?? null, [v, service]);

  if (repos.length === 0) return <Empty>This company has no repository yet. Add one to a project, then an agent can map it.</Empty>;

  const repoPicker = repos.length > 1 && (
    <div className="flex items-center gap-2 px-6 py-2 border-b border-border text-[12px] text-muted-foreground">
      Repository
      <select className={inputCls} value={repo} onChange={(e) => { setRepo(e.target.value); setService(null); }} aria-label="Repository">
        {repos.map((r) => (
          <option key={r.path} value={r.path}>{r.name}</option>
        ))}
      </select>
    </div>
  );

  return (
    <div className="flex-1 min-h-0 flex flex-col">
      {repoPicker}
      <ErrorNote message={view.error} />
      {!v ? (
        <p className="p-6 text-[12px] text-muted-foreground">Loading…</p>
      ) : mode === 'system' ? (
        <MapPane
          key={`system:${repo}`}
          orgId={orgId}
          card={v.system}
          agents={v.agents}
          what={`the system design of ${v.repoName}`}
          onBuild={async (agentId) => {
            await startMapBuild(orgId, repo, agentId, 'system');
            view.reload();
          }}
        />
      ) : (
        <div className="flex-1 min-h-0 flex">
          <aside className="w-56 shrink-0 border-r border-border overflow-y-auto py-2">
            <p className="px-4 pb-1 text-[11px] font-semibold uppercase tracking-[0.14em] text-muted-foreground/70">Services</p>
            {v.services.length === 0 && (
              <p className="px-4 py-2 text-[12px] text-muted-foreground">No services yet. Scan the repository, or build its system design first.</p>
            )}
            {v.services.map((s) => {
              const state = s.card?.latest.state;
              return (
                <button
                  key={s.serviceId}
                  onClick={() => setService(s.serviceId)}
                  className={cn(
                    'w-full flex items-center gap-2 px-4 py-1.5 text-left text-[13px]',
                    selected?.serviceId === s.serviceId ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:text-foreground hover:bg-surface-hover',
                  )}
                >
                  <span
                    className={cn(
                      'w-1.5 h-1.5 rounded-full shrink-0',
                      state === 'building' ? 'bg-accent animate-pulse' : s.card?.shown ? (s.card.stale ? 'bg-warning' : 'bg-success') : state === 'failed' ? 'bg-error' : 'bg-border',
                    )}
                  />
                  <span className="flex-1 truncate">{s.label}</span>
                </button>
              );
            })}
          </aside>
          {selected ? (
            <MapPane
              key={`flow:${repo}:${selected.serviceId}`}
              orgId={orgId}
              card={selected.card}
              agents={v.agents}
              what={`how data flows through ${selected.label}`}
              onBuild={async (agentId) => {
                await startMapBuild(orgId, repo, agentId, 'service', selected.serviceId, selected.label);
                view.reload();
              }}
            />
          ) : (
            <Empty>Pick a service to map how data flows through it.</Empty>
          )}
        </div>
      )}
    </div>
  );
}
