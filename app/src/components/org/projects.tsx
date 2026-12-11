// Projects (Company → Work → Projects): create, list, and the secrets their runs get.

import { Fragment, useState } from 'react';
import { FolderGit2, Network, Plus, ShieldCheck, Code2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { checkRepo, createProject, deleteProject, listAgents, listProjects, orgErrorMessage, projectIntel, setProjectArchived, updateProject } from '../../lib/org-api';
import { openEditorProjectWindow } from '../../lib/editor-api';
import type { ProjectIntel, ProjectStatus } from '../../types/org';
import { SecretBindings } from './secrets';
import { LinkedDiagrams } from './diagram-links';
import { DocumentViewer } from './documents';
import { agentName, ago, Button, Empty, ErrorNote, inputFull } from './ui';

/** The org's projects. */
export function ProjectsSection({ orgId }: { orgId: string }) {
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const intel = useOrgData(() => projectIntel(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [name, setName] = useState('');
  const [repo, setRepo] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [secretsFor, setSecretsFor] = useState<string | null>(null);
  const [diagramsFor, setDiagramsFor] = useState<string | null>(null);
  const [diagramDoc, setDiagramDoc] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [draftName, setDraftName] = useState('');
  const [draftStatus, setDraftStatus] = useState<ProjectStatus>('backlog');
  const save = async (id: string) => {
    try {
      await updateProject(id, { name: draftName.trim(), status: draftStatus });
      setEditing(null);
      projects.reload();
      setError(null);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const archive = async (id: string, archived: boolean) => {
    try {
      await setProjectArchived(id, archived);
      projects.reload();
      setError(null);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const remove = async (id: string, name: string) => {
    if (!window.confirm(`Delete “${name}”?\n\nThis removes the project, its tasks and routines, and the code graph/Map for repositories no other project uses. This cannot be undone.`)) return;
    try {
      await deleteProject(orgId, id);
      projects.reload();
      intel.reload();
      setError(null);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };

  const pick = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const p = await open({ directory: true, multiple: false, title: 'Repository for this project' });
    if (typeof p !== 'string') return;
    try {
      await checkRepo(p);
      setError(null);
      setRepo(p);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      await createProject({ orgId, name: name.trim(), repoPath: repo ?? undefined });
      setName('');
      setRepo(null);
    } catch (err) {
      setError(orgErrorMessage(err));
    }
  };

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Projects</h1>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-4xl">
        <form onSubmit={add} className="flex items-center gap-2">
          <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="New project name" />
          <Button type="button" onClick={pick} title={repo ?? 'Uses the company repository if not set'}>
            <FolderGit2 size={13} /> {repo ? repo.split('/').pop() : 'Repository'}
          </Button>
          <Button kind="primary" type="submit" disabled={!name.trim()}>
            <Plus size={13} /> Add Project
          </Button>
        </form>
        <ErrorNote message={error ?? projects.error} />
        {(projects.data ?? []).length === 0 ? (
          <Empty>No projects yet. Projects group related tasks and can point at their own repository.</Empty>
        ) : (
          (() => {
            // Code intelligence is experimental/stale (default off). Only show the column
            // when it is enabled or already has indexed data, so it doesn't advertise itself.
            // Revisit at v+10: revive only as task-chat-native (B) if proven useful. (A+C)
            const showIntel = (projects.data ?? []).some((p) => {
              const i = (intel.data ?? []).find((x) => x.projectId === p.id);
              return !!i && (i.enabled || i.nodes > 0 || i.embedded > 0 || i.reposIndexed > 0);
            });
            const colSpan = showIntel ? 6 : 5;
            return (
              <table className="w-full text-[13px]">
                <thead>
                  <tr className="text-left text-[12px] text-muted-foreground border-b border-border">
                    <th className="py-2 font-normal">Project</th>
                    <th className="py-2 font-normal">Lead</th>
                    <th className="py-2 font-normal">Repository</th>
                    {showIntel && <th className="py-2 font-normal">Code intelligence <span className="normal-case tracking-normal text-[10px] text-muted-foreground/70">(experimental)</span></th>}
                    <th className="py-2 font-normal">Updated</th>
                    <th className="py-2 font-normal" />
                  </tr>
                </thead>
                <tbody>
                  {projects.data!.map((p) => (
                    <Fragment key={p.id}>
                      <tr className="border-b border-border/60">
                        <td className="py-2.5 text-foreground">
                          {editing === p.id ? (
                            <div className="flex items-center gap-2">
                              <input className={inputFull} value={draftName} onChange={(e) => setDraftName(e.target.value)} aria-label="Project name" />
                              <select className={inputFull} value={draftStatus} onChange={(e) => setDraftStatus(e.target.value as ProjectStatus)} aria-label="Project status">
                                {(['backlog', 'planned', 'in_progress', 'completed', 'cancelled'] as ProjectStatus[]).map((s) => <option key={s} value={s}>{s.replace('_', ' ')}</option>)}
                              </select>
                              <Button className="px-2 py-0.5" disabled={!draftName.trim()} onClick={() => save(p.id)}>Save</Button>
                              <Button kind="ghost" className="px-2 py-0.5" onClick={() => setEditing(null)}>Cancel</Button>
                            </div>
                          ) : (
                            <>
                              <p>{p.name}</p>
                              <p className="text-[11px] text-muted-foreground">{p.status.replace('_', ' ')}{p.archivedAt ? ' · archived' : ''}</p>
                            </>
                          )}
                        </td>
                        <td className="py-2.5 text-muted-foreground">{agentName(p.leadAgentId, agents.data, '—')}</td>
                        <td className="py-2.5 text-muted-foreground font-mono text-[11px] truncate max-w-xs">{p.repoPath ?? 'Company repository'}</td>
                        {showIntel ? <td className="py-2.5 pr-4"><Coverage intel={(intel.data ?? []).find((i) => i.projectId === p.id)} /></td> : null}
                        <td className="py-2.5 text-muted-foreground">{ago(p.updatedAt)}</td>
                        <td className="py-2.5 text-right whitespace-nowrap">
                          <Button
                            kind="ghost"
                            className="px-2 py-0.5"
                            title="Open this repository (or the company repository) in Kite Code"
                            onClick={() => {
                              setError(null);
                              openEditorProjectWindow(p.id).catch((e) => setError(orgErrorMessage(e)));
                            }}
                          >
                            <Code2 size={12} /> Open editor
                          </Button>
                          {editing !== p.id && (
                            <Button kind="ghost" className="px-2 py-0.5" onClick={() => { setEditing(p.id); setDraftName(p.name); setDraftStatus(p.status); }}>
                              Edit
                            </Button>
                          )}
                          <Button kind="ghost" className="px-2 py-0.5" onClick={() => archive(p.id, !p.archivedAt)}>
                            {p.archivedAt ? 'Restore' : 'Archive'}
                          </Button>
                          <Button kind="ghost" className="px-2 py-0.5" aria-expanded={diagramsFor === p.id} onClick={() => setDiagramsFor(diagramsFor === p.id ? null : p.id)}>
                            <Network size={12} /> Diagrams
                          </Button>
                          <Button kind="ghost" className="px-2 py-0.5" aria-expanded={secretsFor === p.id} onClick={() => setSecretsFor(secretsFor === p.id ? null : p.id)}>
                            <ShieldCheck size={12} /> Secrets
                          </Button>
                          <Button kind="ghost" className="px-2 py-0.5 text-error hover:text-error" onClick={() => remove(p.id, p.name)}>
                            Delete
                          </Button>
                        </td>
                      </tr>
                      {diagramsFor === p.id && (
                        <tr className="border-b border-border/60">
                          <td colSpan={colSpan} className="py-3">
                            <LinkedDiagrams orgId={orgId} entityType="project" entityId={p.id} onOpen={setDiagramDoc} bare showEmpty />
                          </td>
                        </tr>
                      )}
                      {secretsFor === p.id && (
                        <tr className="border-b border-border/60">
                          <td colSpan={colSpan} className="py-3">
                            <SecretBindings orgId={orgId} targetType="project" targetId={p.id} targetName={p.name} />
                          </td>
                        </tr>
                      )}
                    </Fragment>
                  ))}
                </tbody>
              </table>
            );
          })()
        )}
      </div>
      {diagramDoc && <DocumentViewer documentId={diagramDoc} onClose={() => setDiagramDoc(null)} />}
    </div>
  );
}

/** A compact three-track progress readout: map, parse, semantic. */
function Coverage({ intel }: { intel?: ProjectIntel }) {
  if (!intel) return <span className="text-muted-foreground">—</span>;
  if (!intel.enabled) {
    return (
      <span className="text-[11px] text-muted-foreground" title="The code graph is off for this company">
        Graph off
      </span>
    );
  }
  const title = [
    `${intel.reposMapped}/${intel.reposTotal} repositories mapped`,
    `${intel.filesParsed}/${intel.filesSeen} files parsed (${intel.filesSkipped} skipped, ${intel.errors} errors)`,
    `${intel.embedded}/${intel.embeddable} symbols embedded (local vectors; ONNX optional)`,
    `${intel.nodes.toLocaleString()} symbols · ${intel.edges.toLocaleString()} edges`,
    intel.truncated ? 'Scan hit a file limit' : '',
  ]
    .filter(Boolean)
    .join('\n');
  return (
    <div className="w-36" title={title}>
      <div className="flex items-center gap-2">
        <span className="text-[12px] tabular-nums text-foreground">{intel.overallPct}%</span>
        <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-muted/60">
          <div className="h-full rounded-full bg-foreground/70" style={{ width: `${intel.overallPct}%` }} />
        </div>
      </div>
      <p className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
        map {intel.mappedPct}% · parse {intel.parsedPct}% · sem {intel.semanticPct}%
      </p>
    </div>
  );
}
