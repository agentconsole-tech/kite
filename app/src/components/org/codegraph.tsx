// Code intelligence: one project at a time, with the proof that the graph,
// Map and semantic index are real. Everything here is read from Rust; the only
// writes are an explicit Scan and a confirmed Delete.

import { useEffect, useState } from 'react';
import { Boxes, Cpu, Database, GitBranch, MemoryStick, RefreshCw, Search, Trash2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { codegraphGraph, codegraphProgress, codegraphSearch, deleteProject, listProjects, orgErrorMessage, projectIntel, runtimeUsage, scanMap } from '../../lib/org-api';
import type { CodeGraphView, CodegraphHit, CodegraphProgress, Project, ProjectIntel, RuntimeUsage } from '../../types/org';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { Button, Empty, ErrorNote, inputFull } from './ui';

type CodeCache = {
  selected?: string | null;
  graph?: CodeGraphView | null;
  graphRepo?: string;
  graphMode?: 'files' | 'symbols';
  graphFocus?: string;
  progress?: CodegraphProgress | null;
  intel?: ProjectIntel[];
  projects?: Project[];
};

/** Survives leaving the Code page: show the last values instead of zeroes. */
const CACHE = new Map<string, CodeCache>();

function cacheFor(orgId: string): CodeCache {
  let cache = CACHE.get(orgId);
  if (!cache) {
    cache = {};
    CACHE.set(orgId, cache);
  }
  return cache;
}

function pctBar(value: number, tone: string) {
  return (
    <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-muted/60">
      <div className={`h-full rounded-full ${tone}`} style={{ width: `${Math.max(0, Math.min(100, value))}%` }} />
    </div>
  );
}

function Track({ label, value, detail, tone }: { label: string; value: number; detail: string; tone: string }) {
  return (
    <div>
      <div className="flex items-baseline justify-between gap-3">
        <span className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">{label}</span>
        <span className="text-[12px] tabular-nums text-foreground">{value}%</span>
      </div>
      <div className="mt-1 flex items-center gap-2">
        {pctBar(value, tone)}
        <span className="w-32 shrink-0 text-right text-[11px] text-muted-foreground">{detail}</span>
      </div>
    </div>
  );
}

function Stat({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="rounded-lg border border-border/70 bg-muted/20 px-3 py-2">
      <p className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">{label}</p>
      <p className="text-[18px] font-semibold tabular-nums text-foreground">{value}</p>
      {hint && <p className="text-[11px] text-muted-foreground truncate" title={hint}>{hint}</p>}
    </div>
  );
}

function formatMb(mb: number): string {
  return mb >= 1024 ? `${(mb / 1024).toFixed(1)} GB` : `${Math.round(mb)} MB`;
}

function fallbackIntel(project: { id: string; name: string; repoPath: string | null }): ProjectIntel {
  return {
    projectId: project.id,
    name: project.name,
    repoPath: project.repoPath,
    enabled: true,
    reposTotal: project.repoPath ? 1 : 0,
    reposIndexed: 0,
    reposMapped: 0,
    filesSeen: 0,
    filesParsed: 0,
    filesSkipped: 0,
    errors: 0,
    nodes: 0,
    edges: 0,
    embedded: 0,
    embeddable: 0,
    mappedPct: 0,
    parsedPct: 0,
    semanticPct: 0,
    overallPct: 0,
    truncated: false,
    scannedAt: null,
    repos: [],
  };
}

/** The dashboard's Code page: per-project coverage and a live semantic search.
 *  Experimental/stale (A+C): hidden from primary nav, default-off, no auto-build.
 *  Revisit at v+10 — revive only as a task-chat-native capability (B) if it proves useful. */
export function CodeIntelSection({ orgId }: { orgId: string }) {
  const cache = CACHE.get(orgId) ?? {};
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const intel = useOrgData(() => projectIntel(orgId), [orgId]);
  const setSection = useOrgUiStore((s) => s.setSection);
  const [selected, setSelected] = useState<string | null>(cache.selected ?? null);
  const [query, setQuery] = useState('');
  const [searchRepo, setSearchRepo] = useState('');
  const [hits, setHits] = useState<CodegraphHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [graph, setGraph] = useState<CodeGraphView | null>(cache.graph ?? null);
  const [graphRepo, setGraphRepo] = useState<string>(cache.graphRepo ?? '');
  const [graphMode, setGraphMode] = useState<'files' | 'symbols'>(cache.graphMode ?? 'files');
  const [graphFocus, setGraphFocus] = useState(cache.graphFocus ?? '');
  const [graphBusy, setGraphBusy] = useState(false);
  const [progress, setProgress] = useState<CodegraphProgress | null>(cache.progress ?? null);
  const [usage, setUsage] = useState<RuntimeUsage | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const projectList = projects.data ?? cache.projects ?? [];
  const rows =
    intel.data && intel.data.length > 0
      ? intel.data
      : cache.intel && cache.intel.length > 0
        ? cache.intel
        : projectList.map(fallbackIntel);
  // A stale selected id (deleted project, old cache) must not fall through to a
  // different project's coverage. Keep the selection aligned with the list.
  const selectedId = projectList.some((p) => p.id === selected)
    ? selected
    : projectList[0]?.id ?? null;
  const selectedProject = projectList.find((p) => p.id === selectedId);
  const current: ProjectIntel | undefined =
    rows.find((r) => r.projectId === selectedId) ??
    (selectedProject ? fallbackIntel(selectedProject) : rows[0]);
  const repos = current?.repos ?? [];
  const project = projectList.find((p) => p.id === current?.projectId);
  const scanning = busy || progress?.active === true;

  useEffect(() => {
    if (intel.data) cacheFor(orgId).intel = intel.data;
  }, [orgId, intel.data]);
  useEffect(() => {
    if (projects.data) {
      const cache = cacheFor(orgId);
      const ids = new Set(projects.data.map((p) => p.id));
      cache.projects = projects.data;
      if (cache.intel) cache.intel = cache.intel.filter((row) => ids.has(row.projectId));
      if (cache.selected && !ids.has(cache.selected)) cache.selected = null;
    }
  }, [orgId, projects.data]);
  useEffect(() => {
    cacheFor(orgId).selected = selected;
  }, [orgId, selected]);
  useEffect(() => {
    cacheFor(orgId).graph = graph;
  }, [orgId, graph]);
  useEffect(() => {
    cacheFor(orgId).graphRepo = graphRepo;
    cacheFor(orgId).graphMode = graphMode;
    cacheFor(orgId).graphFocus = graphFocus;
  }, [orgId, graphRepo, graphMode, graphFocus]);
  useEffect(() => {
    cacheFor(orgId).progress = progress;
  }, [orgId, progress]);

  const loadGraph = async (repo = graphRepo || repos[0]?.label, mode = graphMode, focus = graphFocus) => {
    if (!repo) return;
    setGraphBusy(true);
    setError(null);
    try {
      setGraph(await codegraphGraph(orgId, repo, mode, focus.trim() || undefined, 70));
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setGraphBusy(false);
    }
  };

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const next = await runtimeUsage();
        if (!cancelled) setUsage(next);
      } catch {
        // Resource sampling is optional; never break the page for it.
      }
    };
    void poll();
    const timer = setInterval(poll, 2000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      try {
        const next = await codegraphProgress(orgId);
        if (!cancelled) setProgress(next);
      } catch {
        // A missing/old command must not break the page.
      }
    };
    void poll();
    const timer = setInterval(poll, 1000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [orgId]);

  useEffect(() => {
    setGraph(null);
    setGraphRepo('');
    setGraphFocus('');
    setSearchRepo('');
    setHits(null);
    // Code intelligence is experimental/stale and default-off: don't auto-load/build
    // anything unless it's already enabled or has indexed data. (A+C decision, v+10.)
    const repo = repos[0]?.label;
    const shouldLoad = !!repo && !!current && (current.enabled || current.nodes > 0 || current.reposIndexed > 0);
    if (shouldLoad) {
      let cancelled = false;
      codegraphGraph(orgId, repo, 'files', undefined, 70)
        .then((g) => {
          if (!cancelled) {
            setGraph(g);
            setGraphMode('files');
          }
        })
        .catch(() => {});
      return () => {
        cancelled = true;
      };
    }
  }, [orgId, current?.projectId]);

  const run = async () => {
    if (!current || !query.trim()) return;
    setSearching(true);
    setError(null);
    try {
      setHits(await codegraphSearch(orgId, query.trim(), searchRepo || undefined, 20));
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setSearching(false);
    }
  };

  const scan = async () => {
    setBusy(true);
    setError(null);
    try {
      await scanMap(orgId);
      intel.reload();
      projects.reload();
      void loadGraph();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (!current || !project) return;
    const first = window.confirm(
      `Delete “${project.name}”?\n\nThis removes the project, its tasks and routines, and the code graph/Map for repositories no other project uses. This cannot be undone.`,
    );
    if (!first) return;
    setBusy(true);
    setError(null);
    try {
      await deleteProject(orgId, current.projectId);
      const cached = cacheFor(orgId);
      cached.intel = cached.intel?.filter((row) => row.projectId !== current.projectId);
      cached.selected = null;
      setSelected(null);
      setHits(null);
      setGraph(null);
      intel.reload();
      projects.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center justify-between px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Code intelligence</h1>
        <div className="flex items-center gap-2">
          <Button type="button" onClick={scan} disabled={scanning || !current}>
            <RefreshCw size={13} className={scanning ? 'animate-spin' : undefined} /> Scan now
          </Button>
          <Button type="button" onClick={() => setSection('map')} disabled={!current}>
            <GitBranch size={13} /> Open Map
          </Button>
        </div>
      </header>

      <div className="flex-1 overflow-y-auto px-6 py-5">
        <ErrorNote message={error ?? projects.error ?? intel.error} />
        {projectList.length === 0 ? (
          <Empty>No projects yet. Add a project with a repository, then scan it here.</Empty>
        ) : (
          <div className="space-y-5 max-w-6xl">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">Project</span>
              <select
                className={`${inputFull} max-w-sm`}
                value={selectedId ?? ''}
                onChange={(e) => {
                  setSelected(e.target.value);
                  setHits(null);
                }}
              >
                {projectList.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                    {p.archivedAt ? ' (archived)' : ''}
                  </option>
                ))}
              </select>
              {project?.repoPath && <span className="font-mono text-[11px] text-muted-foreground truncate max-w-xl">{project.repoPath}</span>}
            </div>

            <p className="text-[11px] text-muted-foreground">
              Agents reach this same index through the <span className="font-mono">codegraph_*</span> tools during a task. Their calls appear in <span className="text-foreground">Audit → Tool calls</span>.
            </p>

            {usage && (
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg border border-border/70 bg-muted/20 px-3 py-2 text-[11px] text-muted-foreground">
                <span className="flex items-center gap-1.5" title={`Process CPU summed across ${usage.cpuCores} logical cores; 100% = one core`}>
                  <Cpu size={12} /> CPU <span className="tabular-nums text-foreground">{usage.cpuPercent.toFixed(1)}%</span>
                  <span className="text-[11px]">/ {usage.cpuCores} cores</span>
                </span>
                <span className="flex items-center gap-1.5" title={`Virtual ${formatMb(usage.virtualMemoryMb)}`}>
                  <MemoryStick size={12} /> Memory <span className="tabular-nums text-foreground">{formatMb(usage.memoryMb)}</span>
                </span>
                <span>System free <span className="tabular-nums text-foreground">{usage.systemAvailableMb > 0 ? formatMb(usage.systemAvailableMb) : 'unavailable'}</span> / {formatMb(usage.systemTotalMb)}</span>
                <span className="ml-auto" title="The local embedder that fills cg_vectors">
                  {usage.embedder || 'off'}{usage.embedderDim ? ` · ${usage.embedderDim}d` : ''} · ONNX {usage.onnxActive ? 'active' : usage.onnxCompiled ? 'available' : 'optional'}
                </span>
              </div>
            )}

            {progress?.active && (
              <div className="rounded-xl border border-border px-4 py-3 space-y-1.5" role="status" aria-live="polite">
                <div className="flex items-baseline justify-between gap-3 text-[12px]">
                  <span className="font-medium capitalize text-foreground">
                    {progress.phase === 'indexing' ? 'Indexing code' : progress.phase === 'semantic' ? 'Building semantic index' : progress.phase === 'mapping' ? 'Drawing the Map' : 'Loading'}
                  </span>
                  <span className="tabular-nums text-foreground">{progress.percent}%</span>
                </div>
                <div className="h-2 overflow-hidden rounded-full bg-muted/60">
                  <div className="h-full rounded-full bg-accent transition-[width] duration-300" style={{ width: `${progress.percent}%` }} />
                </div>
                <p className="text-[11px] text-muted-foreground truncate" title={progress.detail}>{progress.detail || 'Starting…'}</p>
              </div>
            )}

            {intel.data === null && !intel.error && !cache.intel && (
              <p className="text-[12px] text-muted-foreground">Loading code intelligence…</p>
            )}

            {!current ? null : !current.enabled ? (
              <Empty>Code intelligence is off for this company. Enable a code-graph database in Settings.</Empty>
            ) : (
              <>
                <div className="rounded-xl border border-border p-4 space-y-4">
                  <div className="flex items-center justify-between gap-4">
                    <div className="flex items-baseline gap-3">
                      <span className="text-[28px] font-semibold tabular-nums text-foreground">{current.overallPct}%</span>
                      <span className="text-[12px] text-muted-foreground">overall coverage</span>
                    </div>
                    <span className="text-[11px] text-muted-foreground">
                      {current.scannedAt ? `last scan ${new Date(current.scannedAt).toLocaleString()}` : 'not scanned yet'}
                    </span>
                  </div>
                  <Track label="Mapped" value={current.mappedPct} detail={`${current.reposMapped}/${current.reposTotal} repos`} tone="bg-info" />
                  <Track label="Parsed" value={current.parsedPct} detail={`${current.filesParsed}/${current.filesSeen} files`} tone="bg-success" />
                  <Track label="Semantic" value={current.semanticPct} detail={`${current.embedded}/${current.embeddable} symbols`} tone="bg-accent" />
                </div>

                <div className="grid grid-cols-2 lg:grid-cols-4 gap-2">
                  <Stat label="Repositories" value={`${current.reposIndexed}/${current.reposTotal}`} hint={`${current.reposMapped} with a Map snapshot`} />
                  <Stat label="Files parsed" value={current.filesParsed.toLocaleString()} hint={`${current.filesSkipped} skipped · ${current.errors} errors`} />
                  <Stat label="Graph" value={`${current.nodes.toLocaleString()}`} hint={`${current.edges.toLocaleString()} edges`} />
                  <Stat label="Vectors" value={current.embedded.toLocaleString()} hint={`${current.embeddable.toLocaleString()} embeddable symbols`} />
                </div>

                {current.mappedPct === 100 && current.filesSeen === 0 && current.nodes === 0 && (
                  <div className="rounded-xl border border-border/70 bg-muted/20 px-4 py-3 text-[12px] text-muted-foreground">
                    Scan finished. This repository has no parser-supported source files, so there is nothing to build a code graph from — only documents/data were found. The Map still shows the repository as one service card.
                  </div>
                )}

                <div className="rounded-xl border border-border overflow-hidden">
                  <div className="flex items-center gap-2 px-4 py-2 border-b border-border bg-muted/20">
                    <Database size={13} className="text-muted-foreground" />
                    <span className="text-[12px] font-medium text-foreground">Repositories</span>
                    {current.truncated && <span className="ml-auto text-[11px] text-warning">scan hit a file limit</span>}
                  </div>
                  <table className="w-full text-[12px]">
                    <thead>
                      <tr className="text-left text-[11px] uppercase tracking-[0.06em] text-muted-foreground border-b border-border/60">
                        <th className="px-4 py-2 font-normal">Repository</th>
                        <th className="px-2 py-2 font-normal">Language</th>
                        <th className="px-2 py-2 font-normal text-right">Files</th>
                        <th className="px-2 py-2 font-normal text-right">Symbols</th>
                        <th className="px-2 py-2 font-normal text-right">Edges</th>
                        <th className="px-2 py-2 font-normal text-right">Vectors</th>
                        <th className="px-2 py-2 font-normal text-right">Map cards</th>
                        <th className="px-4 py-2 font-normal text-right">Scanned</th>
                      </tr>
                    </thead>
                    <tbody>
                      {repos.map((repo) => (
                        <tr key={repo.label} className="border-b border-border/50 last:border-0">
                          <td className="px-4 py-2">
                            <p className="font-mono text-foreground">{repo.label}</p>
                            <p className="text-[11px] text-muted-foreground truncate max-w-xs" title={repo.root}>{repo.root}</p>
                          </td>
                          <td className="px-2 py-2 text-muted-foreground">{repo.language ?? '—'}</td>
                          <td className="px-2 py-2 text-right tabular-nums text-muted-foreground">{repo.filesParsed}/{repo.filesSeen}</td>
                          <td className="px-2 py-2 text-right tabular-nums text-muted-foreground">{repo.nodes.toLocaleString()}</td>
                          <td className="px-2 py-2 text-right tabular-nums text-muted-foreground">{repo.edges.toLocaleString()}</td>
                          <td className="px-2 py-2 text-right tabular-nums text-muted-foreground">{repo.embedded}/{repo.embeddable}</td>
                          <td className="px-2 py-2 text-right tabular-nums text-muted-foreground">{repo.mapNodes} cards · {repo.mapRoutes} routes</td>
                          <td className="px-4 py-2 text-right text-[11px] text-muted-foreground">{repo.scannedAt ? new Date(repo.scannedAt).toLocaleString() : '—'}</td>
                        </tr>
                      ))}
                      {repos.length === 0 && (
                        <tr>
                          <td colSpan={8} className="px-4 py-4 text-[12px] text-muted-foreground">No repository indexed yet. Press Scan now.</td>
                        </tr>
                      )}
                    </tbody>
                  </table>
                </div>

                <div className="rounded-xl border border-border overflow-hidden">
                  <div className="flex flex-wrap items-center gap-2 px-4 py-2 border-b border-border bg-muted/20">
                    <GitBranch size={13} className="text-muted-foreground" />
                    <span className="text-[12px] font-medium text-foreground">Codebase graph</span>
                    <div className="ml-auto flex flex-wrap items-center gap-2">
                      <select
                        className={`${inputFull} h-7 w-40 text-[11px]`}
                        value={graphRepo || repos[0]?.label || ''}
                        onChange={(e) => {
                          setGraphRepo(e.target.value);
                          loadGraph(e.target.value);
                        }}
                      >
                        {repos.map((repo) => <option key={repo.label} value={repo.label}>{repo.label}</option>)}
                      </select>
                      <select
                        className={`${inputFull} h-7 w-28 text-[11px]`}
                        value={graphMode}
                        onChange={(e) => {
                          const mode = e.target.value as 'files' | 'symbols';
                          setGraphMode(mode);
                          loadGraph(undefined, mode);
                        }}
                      >
                        <option value="files">Files</option>
                        <option value="symbols">Symbols</option>
                      </select>
                      <input
                        className={`${inputFull} h-7 w-44 text-[11px]`}
                        value={graphFocus}
                        onChange={(e) => setGraphFocus(e.target.value)}
                        onKeyDown={(e) => e.key === 'Enter' && loadGraph()}
                        placeholder="Focus a file or symbol"
                      />
                      <Button type="button" onClick={() => loadGraph()} disabled={graphBusy || repos.length === 0}>
                        <RefreshCw size={12} className={graphBusy ? 'animate-spin' : undefined} /> Show
                      </Button>
                    </div>
                  </div>
                  {graph && graph.nodes.length > 0 ? (
                    <>
                      <div className="flex items-center gap-3 px-4 py-1.5 text-[11px] text-muted-foreground">
                        <span>{graph.nodes.length} nodes · {graph.edges.length} edges</span>
                        <span>{graph.mode === 'files' ? 'file imports' : 'calls / extends / implements'}</span>
                        {graph.truncated && <span className="text-warning">bounded view: narrow it with a focus</span>}
                        <span className="ml-auto font-mono">{graph.repo}</span>
                      </div>
                      <div className="max-h-[560px] overflow-auto bg-background/40">
                        <svg width={graph.width} height={graph.height} viewBox={`0 0 ${graph.width} ${graph.height}`} role="img" aria-label={`Codebase graph for ${graph.repo}`} className="block">
                          <defs>
                            <marker id="cg-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse">
                              <path d="M 0 0 L 10 5 L 0 10 z" className="fill-muted-foreground/60" />
                            </marker>
                          </defs>
                          {graph.edges.map((edge) => {
                            const from = graph.nodes.find((n) => n.id === edge.from);
                            const to = graph.nodes.find((n) => n.id === edge.to);
                            if (!from || !to) return null;
                            const x1 = from.x + 190;
                            const y1 = from.y + 22;
                            const x2 = to.x;
                            const y2 = to.y + 22;
                            const mid = (x1 + x2) / 2;
                            return (
                              <path
                                key={`${edge.from}:${edge.to}:${edge.kind}`}
                                d={`M${x1},${y1} C${mid},${y1} ${mid},${y2} ${x2},${y2}`}
                                fill="none"
                                className="stroke-border"
                                markerEnd="url(#cg-arrow)"
                              />
                            );
                          })}
                          {graph.nodes.map((node) => (
                            <g
                              key={node.id}
                              transform={`translate(${node.x},${node.y})`}
                              onClick={() => {
                                setGraphFocus(node.path);
                                loadGraph(undefined, graph.mode, node.path);
                              }}
                              className="cursor-pointer"
                            >
                              <title>{`${node.label}\n${node.kind} · ${node.path}:${node.line}`}</title>
                              <rect width={190} height={44} rx={8} className={node.focus ? 'fill-surface stroke-accent' : 'fill-surface stroke-border'} strokeWidth={node.focus ? 2 : 1} />
                              <text x={10} y={18} className="fill-foreground text-[11px]">{node.label.length > 26 ? `${node.label.slice(0, 25)}…` : node.label}</text>
                              <text x={10} y={33} className="fill-muted-foreground text-[10px]">{node.kind} · {node.path.length > 30 ? `…${node.path.slice(-29)}` : node.path}</text>
                            </g>
                          ))}
                        </svg>
                      </div>
                    </>
                  ) : (
                    <p className="px-4 py-4 text-[12px] text-muted-foreground">
                      {graphBusy ? 'Building the graph…' : repos.length === 0 ? 'Scan the project first.' : 'No edges found for this view. Try Symbols, or focus a symbol.'}
                    </p>
                  )}
                </div>

                <div className="rounded-xl border border-border p-4 space-y-3">
                  <div className="flex items-center gap-2">
                    <Search size={14} className="text-muted-foreground" />
                    <span className="text-[12px] font-medium text-foreground">Test semantic search</span>
                    <span className="text-[11px] text-muted-foreground">This is the same index agents see.</span>
                  </div>
                  <form
                    className="flex items-center gap-2"
                    onSubmit={(e) => {
                      e.preventDefault();
                      run();
                    }}
                  >
                    <select
                      className={`${inputFull} max-w-[220px]`}
                      value={searchRepo}
                      onChange={(e) => setSearchRepo(e.target.value)}
                      aria-label="Search repository"
                    >
                      <option value="">All repositories</option>
                      {repos.map((repo) => (
                        <option key={repo.label} value={repo.label}>{repo.label}</option>
                      ))}
                    </select>
                    <input
                      className={inputFull}
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      placeholder="Search symbols, for example: payment retry"
                    />
                    <Button kind="primary" type="submit" disabled={searching || !query.trim()}>
                      <Search size={13} /> {searching ? 'Searching…' : 'Search'}
                    </Button>
                  </form>
                  {hits && (
                    <div className="divide-y divide-border/50">
                      {hits.length === 0 && <p className="py-2 text-[12px] text-muted-foreground">No symbol matched. Try a name from this project.</p>}
                      {hits.map((hit) => (
                        <div key={hit.id} className="py-2">
                          <div className="flex items-baseline gap-2">
                            <span className="text-[12px] font-medium text-foreground">{hit.name}</span>
                            <span className="text-[11px] uppercase tracking-[0.06em] text-muted-foreground">{hit.kind}</span>
                            <span className="ml-auto font-mono text-[11px] text-muted-foreground">{hit.repo}</span>
                          </div>
                          <p className="font-mono text-[11px] text-muted-foreground truncate">
                            {hit.path}:{hit.line}{hit.signature ? ` · ${hit.signature}` : ''}
                          </p>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                <div className="flex items-center justify-between rounded-xl border border-error/30 bg-error/5 px-4 py-3">
                  <div className="flex items-center gap-2 text-[12px] text-muted-foreground">
                    <Boxes size={14} /> Delete this project and its project-only data.
                  </div>
                  <Button kind="ghost" onClick={remove} disabled={busy} className="text-error hover:text-error">
                    <Trash2 size={13} /> Delete project…
                  </Button>
                </div>
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
