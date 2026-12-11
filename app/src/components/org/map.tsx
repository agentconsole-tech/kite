// Company → Map: one picture of the company. The Org layer is agents and who they
// report to; the System layer is what the scan found; dashed lines show who owns what;
// rings and the findings list come from Guard. FindingCard is also used by the Inbox.
// Shift-click selects several parts for ⌘↵; Build this proposes new parts as a form
// rather than by drawing, because this layer isn't a drawing surface.
// Rust scans and places everything (and draws the kit icons); MapCanvas draws
// the cards and lines as SVG and handles click / shift-click. The System design and Data flow tabs
// are agent-built maps (map-builds.tsx); Scan is the automatic picture.

import { useState } from 'react';
import { Camera, Compass, Hammer, Loader2, ScanSearch, ShieldAlert, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { addVendorCheck, buildThis, dismissFinding, fixFinding, mapTask, mapScene, reviewMap, listFindings, mapView, orgErrorMessage, reopenFinding, scanMap, setMapOwner } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Finding, MapHealth, MapNode, MapView, ScanReport, ScenePreview } from '../../types/org';
import { ago, Button, Empty, ErrorNote, inputFull } from './ui';
import { MapTour } from './tour';
import { StaticDiagram } from './diagram';
import { MapCanvas } from './map-canvas';
import { MapBuildsSection } from './map-builds';

const KIND_LABEL = { service: 'Service', store: 'Data store', vendor: 'Vendor' };

/** Propose a new part and what it connects to; it goes to the planner, then the Inbox. */
function BuildThis({ view, orgId, onClose }: { view: MapView; orgId: string; onClose: () => void }) {
  const repos = view.repos.filter((r) => r.scannedAt);
  const [repo, setRepo] = useState(repos[0]?.path ?? '');
  const [label, setLabel] = useState('');
  const [kind, setKind] = useState('vendor');
  const [from, setFrom] = useState('');
  const [request, setRequest] = useState('');
  const [error, setError] = useState<string | null>(null);
  const parts = view.nodes.filter((n) => n.repoPath === repo);
  const { openTask } = useOrgUiStore();
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const name = label.trim();
    const change = { addNodes: name ? [{ label: name, kind }] : [], addEdges: from && name ? [{ from, to: name }] : [] };
    buildThis(orgId, repo, change, request)
      .then((t) => {
        onClose();
        openTask(t.id);
      })
      .catch((err) => setError(orgErrorMessage(err)));
  };
  return (
    <aside className="w-80 shrink-0 border-l border-border overflow-y-auto p-4">
      <form onSubmit={submit} className="space-y-3 text-[12px]">
        <div className="flex items-start">
          <h2 className="flex-1 text-[14px] font-semibold text-foreground">Build this</h2>
          <button type="button" aria-label="Close" onClick={onClose} className="p-1 text-muted-foreground hover:text-foreground"><X size={14} /></button>
        </div>
        <p className="text-muted-foreground">Your lead agent plans it, and the plan comes to your Inbox. Nothing is built until you approve.</p>
        <ErrorNote message={error} />
        {repos.length > 1 && (
          <select className={inputFull} value={repo} onChange={(e) => setRepo(e.target.value)} aria-label="Repository">
            {repos.map((r) => <option key={r.path} value={r.path}>{r.name}</option>)}
          </select>
        )}
        <input autoFocus className={inputFull} value={label} onChange={(e) => setLabel(e.target.value)} placeholder="New part, like Stripe" aria-label="New part" />
        <select className={inputFull} value={kind} onChange={(e) => setKind(e.target.value)} aria-label="Kind of part">
          <option value="service">Service</option>
          <option value="store">Data store</option>
          <option value="vendor">Vendor</option>
        </select>
        <select className={inputFull} value={from} onChange={(e) => setFrom(e.target.value)} aria-label="Used by">
          <option value="">Not connected yet</option>
          {parts.map((n) => <option key={n.key} value={n.label}>Used by {n.label}</option>)}
        </select>
        <textarea className={cn(inputFull, 'min-h-[72px] resize-y')} value={request} onChange={(e) => setRequest(e.target.value)} placeholder="What it should do" aria-label="What it should do" />
        <Button kind="primary" type="submit" disabled={!label.trim()}><Hammer size={13} /> Plan it</Button>
      </form>
    </aside>
  );
}

const HEALTH: Record<MapHealth, { ring: string; dash?: string; word: string }> = {
  unchecked: { ring: 'stroke-muted-foreground', dash: '2 2', word: 'Not checked yet' },
  ok: { ring: 'stroke-success', word: "Guard's checks found nothing" },
  amber: { ring: 'stroke-warning', word: 'Worth a look' },
  red: { ring: 'stroke-error', word: 'Needs fixing' },
};

function summary(r: ScanReport): string {
  const parts = [`${r.newRed} serious`, `${r.newAmber} to look at`, `${r.resolved} fixed`];
  let out = `Scan finished: ${parts.join(', ')}.`;
  if (r.tasksStarted) out += ` ${r.tasksStarted} ${r.tasksStarted === 1 ? 'task' : 'tasks'} started for owners.`;
  if (r.tasksHeldBack) out += ` ${r.tasksHeldBack} more held back so one scan can't start too much; scan again or start them below.`;
  return out;
}

/** One finding: what's wrong, where, and what the Board can do about it. */
export function FindingCard({ f, onChanged }: { f: Finding; onChanged?: () => void }) {
  const { openTask } = useOrgUiStore();
  const [note, setNote] = useState('');
  const [dismissing, setDismissing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) =>
    p
      .then(() => {
        setError(null);
        onChanged?.();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  return (
    <div className="rounded-lg border border-border p-3 space-y-1.5 text-[12px]">
      <p className={cn('text-[11px] font-semibold uppercase tracking-wider', f.status === 'dismissed' ? 'text-muted-foreground' : f.severity === 'red' ? 'text-error' : 'text-warning')}>
        {f.status === 'dismissed' ? 'Accepted' : f.severity === 'red' ? 'Serious' : 'Worth a look'}
      </p>
      <p className="text-foreground font-medium break-words">{f.title}</p>
      <p className="text-muted-foreground">{f.detail}</p>
      <p className="font-mono text-[11px] text-muted-foreground break-all">{f.file}:{f.line}</p>
      {f.note && <p className="text-muted-foreground">Accepted because: {f.note}</p>}
      <ErrorNote message={error} />
      {f.status === 'dismissed' ? (
        <Button kind="ghost" className="px-2 py-0.5" onClick={() => run(reopenFinding(f.id))}>Reopen</Button>
      ) : dismissing ? (
        <form onSubmit={(e) => { e.preventDefault(); run(dismissFinding(f.id, note)); }} className="flex gap-2">
          <input autoFocus className={inputFull} value={note} onChange={(e) => setNote(e.target.value)} placeholder="Why is this acceptable?" aria-label="Why this is acceptable" />
          <Button type="submit" disabled={!note.trim()}>Accept</Button>
          <Button kind="ghost" onClick={() => setDismissing(false)}>Cancel</Button>
        </form>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          {f.taskId && <button className="text-accent hover:underline" onClick={() => openTask(f.taskId)}>{f.taskIdentifier}{f.needsBoard ? ' finished, but this is still here' : ' is on it'}</button>}
          {f.needsBoard && <Button className="px-2 py-0.5" onClick={() => run(fixFinding(f.id))}>{f.taskId ? 'Try again' : 'Create a task'}</Button>}
          <Button kind="ghost" className="px-2 py-0.5" onClick={() => setDismissing(true)}>Accept the risk</Button>
        </div>
      )}
    </div>
  );
}

function NodePanel({ node, view, orgId, findings, onClose, onError }: { node: MapNode; view: MapView; orgId: string; findings: Finding[]; onClose: () => void; onError: (m: string | null) => void }) {
  const uses = view.edges.filter((e) => e.fromKey === node.key);
  const nodeFlows = view.flows.filter((f) => f.toKey === node.key);
  const usedBy = view.edges.filter((e) => e.toKey === node.key);
  const label = (key: string) => view.nodes.find((n) => n.key === key)?.label ?? key;
  return (
    <aside className="w-80 shrink-0 border-l border-border overflow-y-auto p-4 space-y-4 text-[12px]">
      <div className="flex items-start gap-2">
        <div className="flex-1 min-w-0">
          <h2 className="text-[14px] font-semibold text-foreground truncate">{node.label}</h2>
          <p className="text-muted-foreground">{KIND_LABEL[node.kind]} · {node.tech}{node.path && node.path !== '.' ? ` · ${node.path}` : ''}</p>
        </div>
        <button aria-label="Close" onClick={onClose} className="p-1 text-muted-foreground hover:text-foreground"><X size={14} /></button>
      </div>
      <label className="block space-y-1">
        <span className="text-muted-foreground">Owner</span>
        <select
          className={inputFull}
          value={node.ownerAgentId ?? ''}
          onChange={(e) => setMapOwner(orgId, node.repoPath, node.id, e.target.value || null).then(() => onError(null)).catch((err) => onError(orgErrorMessage(err)))}
        >
          <option value="">Nobody yet</option>
          {view.agents.map((a) => (
            <option key={a.id} value={a.id}>{a.name}</option>
          ))}
        </select>
      </label>
      <p className="text-muted-foreground">Health: {HEALTH[node.health].word}</p>
      {nodeFlows.length > 0 && <p className="text-muted-foreground">Flows: {nodeFlows.map((f) => `${f.name} (${f.status === 'never' ? 'not run yet' : f.status})`).join(', ')}</p>}
      {node.kind === 'vendor' && !nodeFlows.some((f) => f.kind === 'vendor') && <Button kind="ghost" className="px-2 py-1" onClick={() => addVendorCheck(orgId, node.repoPath, node.id, node.label).catch((e) => onError(orgErrorMessage(e)))}>Watch its status page</Button>}
      {findings.map((f) => <FindingCard key={f.id} f={f} />)}
      {uses.length > 0 && (
        <section className="space-y-1">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Uses</h3>
          {uses.map((e) => (
            <p key={e.toKey} className="text-foreground">
              {label(e.toKey)} <span className="block font-mono text-[11px] text-muted-foreground truncate">{e.anchor.file}:{e.anchor.line}{e.evidence === 'declared' ? ' (declared, not imported)' : ''}</span>
            </p>
          ))}
        </section>
      )}
      {usedBy.length > 0 && (
        <section className="space-y-1">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Used by</h3>
          {usedBy.map((e) => <p key={e.fromKey} className="text-foreground">{label(e.fromKey)}</p>)}
        </section>
      )}
      {node.routes.length > 0 && (
        <section className="space-y-1">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Routes ({node.routes.length})</h3>
          {node.routes.slice(0, 100).map((r) => (
            <p key={`${r.method} ${r.path} ${r.anchor.file}:${r.anchor.line}`} title={`${r.anchor.file}:${r.anchor.line}`} className="font-mono text-[11px] text-foreground truncate">
              <span className="text-muted-foreground">{r.method}</span> {r.path}
            </p>
          ))}
          {node.routes.length > 100 && <p className="text-muted-foreground">and {node.routes.length - 100} more</p>}
        </section>
      )}
      <section className="space-y-1">
        <h3 className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Found in</h3>
        {node.anchors.map((a) => <p key={`${a.file}:${a.line}`} className="font-mono text-[11px] text-muted-foreground truncate">{a.file}:{a.line}</p>)}
      </section>
    </aside>
  );
}

/** The Map for one org. */
export function MapSection({ orgId }: { orgId: string }) {
  const view = useOrgData(() => mapView(orgId), [orgId]);
  const findings = useOrgData(() => listFindings(orgId), [orgId]);
  const [showFindings, setShowFindings] = useState(false);
  const [scanNote, setScanNote] = useState<string | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [request, setRequest] = useState('');
  const [building, setBuilding] = useState(false);
  const { openAgent, openTask } = useOrgUiStore();
  const [showOrg, setShowOrg] = useState(true);
  const [showSystem, setShowSystem] = useState(true);
  const [showFlows, setShowFlows] = useState(true);
  const [selected, setSelected] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [tourOpen, setTourOpen] = useState(false);
  const [snapshot, setSnapshot] = useState<ScenePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [problems, setProblems] = useState<string[]>([]);
  const [tab, setTab] = useState<'scan' | 'system' | 'flow'>('scan');
  const v = view.data;

  const openNode = (key: string) => {
    setSelected(key);
    setShowFindings(false);
    setBuilding(false);
    setPicked([key]);
  };
  const togglePick = (key: string) => setPicked((p) => (p.includes(key) ? p.filter((k) => k !== key) : [...p, key]));
  const pickedNodes = v?.nodes.filter((n) => picked.includes(n.key)) ?? [];
  const sameRepo = new Set(pickedNodes.map((n) => n.repoPath)).size === 1;
  const createTask = () => {
    if (!pickedNodes.length || !sameRepo) return;
    mapTask(orgId, pickedNodes[0].repoPath, pickedNodes.map((n) => n.id), request)
      .then((t) => {
        setRequest('');
        setPicked([]);
        setSelected(null);
        openTask(t.id);
      })
      .catch((e) => setError(orgErrorMessage(e)));
  };

  const scan = async () => {
    setScanning(true);
    try {
      const r = await scanMap(orgId);
      setProblems(r.problems);
      setScanNote(summary(r));
      setError(null);
      view.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setScanning(false);
    }
  };

  const node = v?.nodes.find((n) => n.key === selected) ?? null;
  const allFindings = findings.data ?? [];
  const open = allFindings.filter((f) => f.status === 'open');
  const nodeFindings = node ? allFindings.filter((f) => f.repoPath === node.repoPath && f.nodeId === node.id) : [];
  const scanned = v?.repos.some((r) => r.scannedAt) ?? false;
  const toggle = (on: boolean, set: (b: boolean) => void, label: string) => (
    <label className="flex items-center gap-1.5 whitespace-nowrap text-[11px] text-muted-foreground">
      <input type="checkbox" checked={on} onChange={(e) => set(e.target.checked)} /> {label}
    </label>
  );

  return (
    <div className="flex flex-col h-full min-h-0">
      {/* One row that never wraps: title and tabs on the left, the Scan tab's
          layer switches next, actions on the right. On narrower windows the
          actions drop to icons (their names stay in tooltips). */}
      <header className="h-12 shrink-0 flex items-center gap-3 px-4 border-b border-border whitespace-nowrap overflow-hidden">
        <h1 className="shrink-0 text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Map</h1>
        <div role="tablist" aria-label="Map views" className="flex shrink-0 items-center gap-0.5 rounded-lg bg-surface p-0.5">
          {([['scan', 'Scan'], ['system', 'System design'], ['flow', 'Data flow']] as const).map(([id, label]) => (
            <button
              key={id}
              role="tab"
              aria-selected={tab === id}
              onClick={() => setTab(id)}
              className={cn('px-2.5 py-1 rounded-md text-[12px] whitespace-nowrap', tab === id ? 'bg-background text-foreground shadow-sm' : 'text-muted-foreground hover:text-foreground')}
            >
              {label}
            </button>
          ))}
        </div>
        {tab === 'scan' && (
          <div className="flex shrink-0 items-center gap-3">
            {toggle(showOrg, setShowOrg, 'Org')}
            {toggle(showSystem, setShowSystem, 'System')}
            {toggle(showFlows, setShowFlows, 'Flows')}
          </div>
        )}
        <span className="min-w-0 flex-1" />
        {tab === 'scan' && (
          <div className="flex shrink-0 items-center gap-1">
            {open.length > 0 && (
              <Button kind="ghost" title={`${open.length} open findings`} aria-expanded={showFindings} onClick={() => { setShowFindings((x) => !x); setSelected(null); setBuilding(false); }}>
                <ShieldAlert size={13} /> {open.length}<span className="hidden xl:inline">{open.length === 1 ? ' finding' : ' findings'}</span>
              </Button>
            )}
            {v?.repos.find((r) => r.scannedAt)?.scannedAt && <span className="hidden 2xl:inline px-1 text-[11px] text-muted-foreground">Scanned {ago(v?.repos.find((r) => r.scannedAt)?.scannedAt)}</span>}
            {scanned && (
              <Button kind="ghost" title="Build this" aria-label="Build this" aria-expanded={building} onClick={() => { setBuilding((b) => !b); setSelected(null); setShowFindings(false); }}>
                <Hammer size={13} /> <span className="hidden xl:inline">Build this</span>
              </Button>
            )}
            {scanned && (
              <Button kind="ghost" title="Tour" aria-label="Tour" onClick={() => setTourOpen(true)}>
                <Compass size={13} /> <span className="hidden xl:inline">Tour</span>
              </Button>
            )}
            {scanned && (
              <Button
                kind="ghost"
                title="Snapshot"
                aria-label="Snapshot"
                onClick={async () => {
                  try {
                    setSnapshot(await mapScene(orgId));
                  } catch (e) {
                    setError(orgErrorMessage(e));
                  }
                }}
              >
                <Camera size={13} /> <span className="hidden xl:inline">Snapshot</span>
              </Button>
            )}
            <Button onClick={scan} disabled={scanning} title={v?.repos.find((r) => r.scannedAt)?.scannedAt ? `Scanned ${ago(v?.repos.find((r) => r.scannedAt)?.scannedAt)}` : 'Scan the repositories'}>
              {scanning ? <Loader2 size={13} className="animate-spin" /> : <ScanSearch size={13} />} {scanning ? 'Scanning…' : scanned ? 'Scan again' : 'Scan'}
            </Button>
          </div>
        )}
      </header>
      {tab !== 'scan' ? (
        <MapBuildsSection orgId={orgId} repos={v?.repos ?? []} mode={tab} />
      ) : (<>
      <ErrorNote message={error ?? view.error ?? findings.error} />
      {scanNote && <p role="status" className="px-6 py-1.5 text-[12px] text-muted-foreground border-b border-border">{scanNote}</p>}
      {v?.drift.map((d) => (
        <div key={d.repoPath} className="flex items-center gap-3 px-6 py-1.5 text-[12px] border-b border-border">
          <span className="flex-1 text-foreground">Since your last review of {d.repoName}: {d.lines.join(', ')}.</span>
          <Button kind="ghost" className="px-2 py-0.5" onClick={() => reviewMap(orgId, d.repoPath).catch((e) => setError(orgErrorMessage(e)))}>Mark reviewed</Button>
        </div>
      ))}
      {problems.map((p) => <p key={p} role="alert" className="px-6 py-1.5 text-[12px] text-warning border-b border-border">{p}</p>)}
      {v?.repos.filter((r) => r.truncated).map((r) => <p key={r.path} className="px-6 py-1.5 text-[12px] text-warning border-b border-border">{r.name} is very large, so its map may be missing parts.</p>)}
      <div className="flex flex-1 min-h-0">
        <div className="flex-1 min-w-0 flex flex-col">
        <div className="flex-1 min-h-0 overflow-hidden">
          {v && v.repos.length === 0 && <Empty>This company has no repository yet. Add one to a project, then scan it.</Empty>}
          {v && v.repos.length > 0 && !scanned && <Empty>Scan to draw your system: services, data stores and vendors, read from your code on this Mac. Scanning writes the map to Kite's own folder, not your repository.</Empty>}
          {v && scanned && (
            <div className="h-full">
              <MapCanvas
                view={v}
                showOrg={showOrg}
                showSystem={showSystem}
                showFlows={showFlows}
                selected={selected}
                picked={picked}
                onNode={openNode}
                onTogglePick={togglePick}
                onAgent={openAgent}
              />
            </div>
          )}
        </div>
        {pickedNodes.length > 0 && (
          <div className="flex items-center gap-2 p-3 border-t border-border">
            <span className="text-[11px] text-muted-foreground whitespace-nowrap">{pickedNodes.length === 1 ? pickedNodes[0].label : `${pickedNodes.length} parts`}</span>
            <input
              className={inputFull}
              value={request}
              onChange={(e) => setRequest(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  createTask();
                }
              }}
              disabled={!sameRepo}
              placeholder={sameRepo ? "What should be done here? ⌘↵ creates a task for the owner. Shift-click adds parts." : 'Pick parts from one repository'}
              aria-label="Task for the selected parts"
            />
            <Button kind="primary" disabled={!request.trim() || !sameRepo} onClick={createTask}>Create task</Button>
          </div>
        )}
        </div>
        {node && v && <NodePanel key={node.key} node={node} view={v} orgId={orgId} findings={nodeFindings} onClose={() => { setSelected(null); setPicked([]); }} onError={setError} />}
        {building && v && !node && <BuildThis view={v} orgId={orgId} onClose={() => setBuilding(false)} />}
        {showFindings && !node && (
          <aside className="w-96 shrink-0 border-l border-border overflow-y-auto p-4 space-y-2">
            <p className="text-[11px] text-muted-foreground">These are pattern checks. A clean result means Guard found nothing, not that the system is secure.</p>
            {allFindings.map((f) => <FindingCard key={f.id} f={f} />)}
          </aside>
        )}
      </div>
      </>)}
      {tourOpen && <MapTour orgId={orgId} onClose={() => setTourOpen(false)} />}

      {snapshot && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6" onClick={() => setSnapshot(null)}>
          <div className="flex max-h-[85vh] w-full max-w-5xl flex-col rounded-xl border border-border bg-background shadow-2xl" onClick={(e) => e.stopPropagation()}>
            <header className="flex items-center gap-2 border-b border-border px-4 py-3">
              <span className="text-sm font-medium text-foreground">Map snapshot</span>
              <span className="text-[11px] text-muted-foreground">{snapshot.nodes} parts · {snapshot.edges} links</span>
              <button onClick={() => setSnapshot(null)} className="ml-auto p-1 text-muted-foreground hover:text-foreground" aria-label="Close snapshot">×</button>
            </header>
            <div className="flex-1 overflow-auto bg-white p-6">
              <StaticDiagram svg={snapshot.svg} alt="Map snapshot" />
            </div>
            <p className="border-t border-border px-4 py-2 text-[11px] text-muted-foreground">
              A copy of the generated Map, not the live picture. The Map itself only changes when the code does.
            </p>
          </div>
        </div>
      )}
    </div>
  );
}
