// Repo agents: craft an agent for one repository inside a project (Agents →
// New repo agent), and its Repository tab (repository, how stale its knowledge
// is, Re-study; the knowledge is edited in Agent → Memory). Everything is computed in Rust (`org_engine::repo_agents`); this
// file only renders and calls.

import { useEffect, useState } from 'react';
import { FolderGit2, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { createRepoAgent, listProjects, orgErrorMessage, projectRepos, repoAgent, studyRepo } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Agent } from '../../types/org';
import { harnessChoices, useHarnesses, useModels } from './agents';
import { AUTONOMY } from './first-run';
import { Button, Card, ErrorNote, HARNESS_LABEL, ago, inputFull } from './ui';

/** Agents → New repo agent: pick a project, one of its repositories, then name and set up the agent. */
export function NewRepoAgentForm({ orgId, agents, onClose }: { orgId: string; agents: Agent[]; onClose: () => void }) {
  const openAgent = useOrgUiStore((s) => s.openAgent);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const withFolder = (projects.data ?? []).filter((p) => p.repoPath && !p.archivedAt);
  const [projectId, setProjectId] = useState('');
  const repos = useOrgData(() => (projectId ? projectRepos(projectId) : Promise.resolve(null)), [projectId]);
  const [repo, setRepo] = useState('');
  const harnesses = useHarnesses();
  const [provider, setProvider] = useState('claude');
  const models = useModels(provider);
  const [name, setName] = useState('');
  const [model, setModel] = useState('');
  const [autonomy, setAutonomy] = useState(1);
  const [reportsTo, setReportsTo] = useState('');
  const [focus, setFocus] = useState('');
  const [instructions, setInstructions] = useState('');
  const [study, setStudy] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!projectId && withFolder.length) setProjectId(withFolder[0].id);
  }, [projectId, withFolder]);
  useEffect(() => setRepo(''), [projectId]);

  const free = (repos.data?.repos ?? []).filter((r) => !r.owner);
  const chosen = repos.data?.repos.find((r) => r.repo === repo);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!projectId || !repo) return;
    setBusy(true);
    setError(null);
    try {
      const made = await createRepoAgent({
        orgId,
        projectId,
        repo,
        name: name.trim(),
        provider,
        model: model || null,
        autonomy,
        reportsTo: reportsTo || null,
        focus: focus.trim() || null,
        instructions: instructions.trim() || null,
        study,
        start: study,
      });
      onClose();
      openAgent(made.agentId);
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form onSubmit={submit} className="rounded-xl border border-border bg-surface/50 p-4 space-y-3">
      <div className="flex items-center justify-between">
        <div>
          <p className="text-[13px] font-semibold text-foreground">New repo agent</p>
          <p className="text-[11px] text-muted-foreground">One agent for one repository: it works only there and keeps its own knowledge of it.</p>
        </div>
        <button type="button" aria-label="Close" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>

      {projects.data && withFolder.length === 0 ? (
        <p className="text-[12px] text-muted-foreground">No project has a folder yet. Give a project its folder (the one holding your repositories) in Projects first.</p>
      ) : (
        <>
          <div className="grid grid-cols-2 gap-3">
            <label className="space-y-1">
              <span className="text-[11px] text-muted-foreground">Project</span>
              <select className={inputFull} value={projectId} onChange={(e) => setProjectId(e.target.value)}>
                {withFolder.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </label>
            <div className="space-y-1">
              <span className="text-[11px] text-muted-foreground">Folder</span>
              <p className="text-[12px] text-foreground truncate py-1.5" title={repos.data?.folder ?? ''}>
                {repos.data?.folder ?? '…'}
              </p>
            </div>
          </div>

          <div className="space-y-1">
            <span className="text-[11px] text-muted-foreground">Repository</span>
            {repos.error && <ErrorNote message={repos.error} />}
            {repos.data?.note && <p className="text-[12px] text-muted-foreground">{repos.data.note}</p>}
            <div className="grid grid-cols-2 gap-2">
              {(repos.data?.repos ?? []).map((r) => (
                <button
                  type="button"
                  key={r.repo}
                  disabled={!!r.owner}
                  onClick={() => {
                    setRepo(r.repo);
                    if (!name.trim()) setName(r.label);
                  }}
                  className={
                    'flex items-center gap-2 rounded-lg border px-3 py-2 text-left ' +
                    (repo === r.repo ? 'border-accent bg-surface-active' : 'border-border hover:border-border-bright') +
                    (r.owner ? ' opacity-60 cursor-not-allowed' : '')
                  }
                >
                  <FolderGit2 size={15} className="text-muted-foreground shrink-0" />
                  <span className="min-w-0">
                    <span className="block text-[12px] font-medium text-foreground truncate">{r.label}</span>
                    <span className="block text-[11px] text-muted-foreground truncate">{r.owner ? `Owned by ${r.owner.name}` : r.repo === '.' ? 'The project folder' : r.repo}</span>
                  </span>
                </button>
              ))}
            </div>
            {repos.data && repos.data.repos.length > 0 && free.length === 0 && <p className="text-[11px] text-muted-foreground">Every repository here already has its agent.</p>}
          </div>

          {chosen && (
            <>
              <div className="grid grid-cols-3 gap-3">
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Name</span>
                  <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} required />
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Harness</span>
                  <select
                    className={inputFull}
                    value={provider}
                    onChange={(e) => {
                      setProvider(e.target.value);
                      setModel('');
                    }}
                  >
                    {harnessChoices(harnesses).map((h) => (
                      <option key={h.provider} value={h.provider}>
                        {h.name}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Model</span>
                  <select className={inputFull} value={model} onChange={(e) => setModel(e.target.value)}>
                    <option value="">{provider === 'opencode' ? 'Default: DeepSeek V4.1 Flash' : `${HARNESS_LABEL[provider] ?? provider} default`}</option>
                    {models.map((m) => (
                      <option key={m.id} value={m.id}>
                        {m.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Autonomy</span>
                  <select className={inputFull} value={autonomy} onChange={(e) => setAutonomy(Number(e.target.value))}>
                    {AUTONOMY.map((a) => (
                      <option key={a.value} value={a.value}>
                        {a.label}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Reports to</span>
                  <select className={inputFull} value={reportsTo} onChange={(e) => setReportsTo(e.target.value)}>
                    <option value="">Board</option>
                    {agents
                      .filter((a) => a.status !== 'terminated')
                      .map((a) => (
                        <option key={a.id} value={a.id}>
                          {a.name}
                        </option>
                      ))}
                  </select>
                </label>
                <label className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">Focus</span>
                  <input className={inputFull} value={focus} onChange={(e) => setFocus(e.target.value)} placeholder="Payments, refunds, Stripe webhooks" />
                </label>
              </div>
              <label className="block space-y-1">
                <span className="text-[11px] text-muted-foreground">Extra instructions (optional)</span>
                <textarea className={inputFull + ' min-h-[64px]'} value={instructions} onChange={(e) => setInstructions(e.target.value)} placeholder="House rules for this repository: style, tests to run, what never to touch…" />
              </label>
              <label className="flex items-center gap-2 text-[12px] text-foreground">
                <input type="checkbox" checked={study} onChange={(e) => setStudy(e.target.checked)} />
                Study the repository now (read-only) and write its first knowledge
              </label>
            </>
          )}
          <ErrorNote message={error} />
          <div className="flex items-center gap-3">
            <Button kind="primary" type="submit" disabled={busy || !chosen || !name.trim()}>
              {study ? 'Create and study' : 'Create repo agent'}
            </Button>
            <span className="text-[11px] text-muted-foreground">{study ? 'It starts at once on the study task.' : 'Starts paused. Resume it when you’re ready.'}</span>
          </div>
        </>
      )}
    </form>
  );
}

/** The agent's repo binding, or `null` for an ordinary agent (drives the Repository tab). */
export function useRepoAgent(agentId: string) {
  return useOrgData(() => repoAgent(agentId), [agentId]);
}

/** Agent → Repository: which repository it owns, how stale its repo knowledge is, Re-study; the knowledge itself is edited in Memory. */
export function RepoAgentPanel({ agentId }: { agentId: string }) {
  const openTask = useOrgUiStore((s) => s.openTask);
  const setAgentTab = useOrgUiStore((s) => s.setAgentTab);
  const view = useRepoAgent(agentId);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const v = view.data;
  if (!v) return <ErrorNote message={view.error} />;

  const restudy = async () => {
    setBusy(true);
    setError(null);
    try {
      openTask((await studyRepo(agentId)).id);
      view.reload();
    } catch (err) {
      setError(orgErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      <Card title="Repository">
        <div className="space-y-1 text-[12px]">
          <p className="text-foreground">
            <span className="font-medium">{v.label}</span> <span className="text-muted-foreground">in {v.projectName}</span>
          </p>
          <p className="text-muted-foreground break-all">{v.path ?? 'The project has no folder.'}</p>
          {!v.present && <p className="text-[12px] text-red-400">This folder is missing or isn’t a git repository any more; its tasks can’t get a worktree.</p>}
        </div>
      </Card>
      <Card
        title="Repo knowledge"
        action={
          <div className="flex items-center gap-1">
            <Button kind="ghost" className="px-2 py-1" onClick={() => setAgentTab('memory')}>
              Open in Memory
            </Button>
            <Button disabled={busy} onClick={restudy}>
              {v.knowledge.trim() ? 'Re-study' : 'Study now'}
            </Button>
          </div>
        }
      >
        <div className="space-y-2">
          <p className="text-[12px] text-muted-foreground">
            {v.knowledgeUpdatedAt
              ? `${v.knowledgeChars.toLocaleString()} / ${v.knowledgeLimit.toLocaleString()} characters, written ${ago(v.knowledgeUpdatedAt)} by ${v.knowledgeUpdatedBy ?? 'the agent'}${v.knowledgeCommit ? ` at ${v.knowledgeCommit.slice(0, 7)}` : ''}.`
              : 'Not written yet. The agent writes it as it learns, or give it a study task.'}
            {v.commitsSince ? ` ${v.commitsSince} commit${v.commitsSince === 1 ? '' : 's'} since.` : ''}
          </p>
          <p className="text-[11px] text-muted-foreground">It lives in the agent’s memory folder as repo-knowledge.md; read and edit it in Memory.</p>
          <ErrorNote message={error} />
        </div>
      </Card>
    </div>
  );
}
