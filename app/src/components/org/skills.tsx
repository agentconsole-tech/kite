// Company → Org → Skills: what agents can use and who may use each (Installed),
// other skills on this Mac and folder import (Discover), git repositories as
// sources (Sources: add, refresh, import what's inside), and the library's own
// skills in Skill Studio (My Skills: create, edit, versions, tests; read-only
// skills are forked). Also the Skills tab on an agent's page. Rust works out
// sources, access and what an import or save refuses.

import { useState } from 'react';
import { Boxes, ChevronDown, ChevronRight, FolderInput, GitBranch, GitFork, PenLine, Plus, RefreshCw, TriangleAlert, Trash2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { addSkillSource, forkSkill, importSkill, listSkillSources, refreshSkillSource, removeSkillSource, orgErrorMessage, removeSkill, setAgentSkillEnabled, setAgentSkillMode, skillCatalog } from '../../lib/org-api';
import { NewSkillForm, SkillStudio } from './skill-studio';
import type { Agent, CatalogAgent, CatalogSkill, SkillSource } from '../../types/org';
import { ago, Button, Empty, ErrorNote, inputCls } from './ui';

const SOURCE_LABEL: Record<SkillSource, string> = { library: 'Library', account: 'Claude Code account', repository: 'Repository' };

const LIMITS =
  "Turning a skill off stops the agent loading it as a skill. It doesn't hide the file: an agent that can read that folder could still open it.";

function SkillRow({ skill, agents, orgId, onError, onStudio }: { skill: CatalogSkill; agents: CatalogAgent[]; orgId: string; onError: (m: string | null) => void; onStudio: (skillId: string) => void }) {
  const [open, setOpen] = useState(false);
  const run = (p: Promise<unknown>) => p.then(() => onError(null)).catch((e) => onError(orgErrorMessage(e)));
  return (
    <div className="py-3 border-b border-border/60 text-[12px] space-y-2">
      <div className="flex items-center gap-3">
        <button onClick={() => setOpen((v) => !v)} aria-expanded={open} aria-label={`${open ? 'Hide' : 'Show'} ${skill.name}`} className="text-muted-foreground hover:text-foreground">
          {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        </button>
        <div className="flex-1 min-w-0">
          <p className="text-[13px] text-foreground font-mono truncate">{skill.name}</p>
          {skill.description && <p className="text-muted-foreground truncate">{skill.description}</p>}
        </div>
        {skill.hasScripts && (
          <span title="This skill includes files that can run. They go through the agent's policy gate like any command." className="flex items-center gap-1 text-warning whitespace-nowrap">
            <TriangleAlert size={12} /> Has scripts
          </span>
        )}
        <span className="text-[11px] text-muted-foreground whitespace-nowrap">{SOURCE_LABEL[skill.source]}</span>
        <span className="text-[11px] text-muted-foreground whitespace-nowrap">
          {skill.enabledFor.length} of {agents.length} agents
        </span>
        {skill.libraryId ? (
          <button aria-label={`Edit ${skill.name} in Studio`} title="Open in Skill Studio" onClick={() => onStudio(skill.libraryId!)} className="p-1 text-muted-foreground hover:text-foreground">
            <PenLine size={13} />
          </button>
        ) : (
          skill.path && (
            <button
              aria-label={`Fork ${skill.name}`}
              title="Read-only here: fork a copy into the library to edit it"
              onClick={() => {
                const name = window.prompt(`Name for your copy of ${skill.name}`, `${skill.name}-mine`);
                if (name) run(forkSkill(orgId, skill.path!, name).then((d) => onStudio(d.skill.id)));
              }}
              className="p-1 text-muted-foreground hover:text-foreground"
            >
              <GitFork size={13} />
            </button>
          )
        )}
        {skill.libraryId && (
          <button aria-label={`Remove ${skill.name}`} title="Remove from library" onClick={() => run(removeSkill(orgId, skill.libraryId!))} className="p-1 text-muted-foreground hover:text-error">
            <Trash2 size={13} />
          </button>
        )}
      </div>
      {open && (
        <div className="pl-7 space-y-2">
          <div className="flex flex-wrap gap-x-4 gap-y-1">
            {agents.map((a) => (
              <label key={a.id} className="flex items-center gap-1.5 text-foreground">
                <input type="checkbox" checked={skill.enabledFor.includes(a.id)} onChange={(e) => run(setAgentSkillEnabled(a.id, skill.name, e.target.checked))} /> {a.name}
              </label>
            ))}
          </div>
          {skill.path && <p className="font-mono text-[11px] text-muted-foreground truncate">{skill.path}</p>}
          <pre className="max-h-64 overflow-auto rounded-lg bg-muted/40 p-3 text-[11px] text-foreground whitespace-pre-wrap">{skill.body || 'No instructions.'}</pre>
        </div>
      )}
    </div>
  );
}

/** The Skills page for one org. */
export function SkillsSection({ orgId }: { orgId: string }) {
  const catalog = useOrgData(() => skillCatalog(orgId), [orgId]);
  const [tab, setTab] = useState<'installed' | 'discover' | 'sources' | 'mine'>('installed');
  const [error, setError] = useState<string | null>(null);
  const [studio, setStudio] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const openStudio = (id: string) => {
    setStudio(id);
    setCreating(false);
    setTab('mine');
  };
  const importFrom = (folder: string) =>
    importSkill(orgId, folder)
      .then(() => {
        setError(null);
        setTab('installed');
      })
      .catch((e) => setError(orgErrorMessage(e)));
  const pick = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const folder = await open({ directory: true, multiple: false, title: 'Folder holding a SKILL.md' });
    if (typeof folder === 'string') await importFrom(folder);
  };
  const data = catalog.data;
  const tabs = [
    { id: 'installed', label: `Installed${data ? ` (${data.installed.length})` : ''}` },
    { id: 'discover', label: `Discover${data ? ` (${data.discover.length})` : ''}` },
    { id: 'sources', label: 'Sources' },
    { id: 'mine', label: 'My Skills' },
  ] as const;

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Skills</h1>
      </header>
      <div className="flex items-center gap-1 px-6 py-2 border-b border-border">
        {tabs.map((t) => (
          <button key={t.id} onClick={() => setTab(t.id)} aria-pressed={tab === t.id} className={cn('px-2.5 py-1 rounded-md text-[12px]', tab === t.id ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:bg-surface-hover')}>
            {t.label}
          </button>
        ))}
        <span className="flex-1" />
        <Button onClick={() => pick().catch((e) => setError(String(e)))}>
          <FolderInput size={13} /> Import folder
        </Button>
      </div>
      <div className="flex-1 overflow-y-auto px-6 py-4 max-w-4xl space-y-3">
        <ErrorNote message={error ?? catalog.error} />
        {tab === 'installed' && data && (
          <>
            <p className="text-[12px] text-muted-foreground">Every agent can use every skill until you narrow it: open a skill to choose agents. Changes apply from each agent's next run. {LIMITS}</p>
            {data.installed.length === 0 ? <Empty>No skills yet. Import a folder, or look in Discover.</Empty> : data.installed.map((s) => <SkillRow key={s.name} skill={s} agents={data.agents} orgId={orgId} onError={setError} onStudio={openStudio} />)}
          </>
        )}
        {tab === 'discover' && data && (
          <>
            <p className="text-[12px] text-muted-foreground">Skills on this Mac your company doesn't use yet. Importing copies one into the company's library; the original isn't followed afterwards.</p>
            {data.discover.length === 0 ? (
              <Empty>Nothing else found on this Mac.</Empty>
            ) : (
              data.discover.map((d) => (
                <div key={`${d.name}:${d.folder}`} className="flex items-center gap-3 py-3 border-b border-border/60 text-[12px]">
                  <Boxes size={14} className="text-muted-foreground shrink-0" />
                  <div className="flex-1 min-w-0">
                    <p className="text-[13px] text-foreground font-mono truncate">{d.name}</p>
                    {d.description && <p className="text-muted-foreground truncate">{d.description}</p>}
                    <p className="text-[11px] text-muted-foreground truncate">{d.foundIn}</p>
                  </div>
                  <Button onClick={() => importFrom(d.folder)}>Import</Button>
                </div>
              ))
            )}
          </>
        )}
        {tab === 'sources' && <SkillSources orgId={orgId} onImport={importFrom} />}
        {tab === 'mine' && data && (
          <>
            {studio ? (
              <SkillStudio key={studio} skillId={studio} onClose={() => setStudio(null)} />
            ) : creating ? (
              <NewSkillForm orgId={orgId} onCreated={openStudio} onCancel={() => setCreating(false)} />
            ) : (
              <>
                <div className="flex items-center gap-2">
                  <p className="flex-1 text-[12px] text-muted-foreground">The company's own skills. Every save is a version you can compare and restore; a test runs the saved version with one agent. Repository and account skills are read-only: fork one from Installed to edit a copy.</p>
                  <Button kind="primary" onClick={() => setCreating(true)}>
                    <Plus size={12} /> New skill
                  </Button>
                </div>
                {data.installed.filter((s) => s.libraryId).length === 0 ? (
                  <Empty>No library skills yet. Create one, import a folder, or fork one from Installed.</Empty>
                ) : (
                  data.installed
                    .filter((s) => s.libraryId)
                    .map((s) => (
                      <button key={s.libraryId} onClick={() => openStudio(s.libraryId!)} className="w-full flex items-center gap-3 py-3 border-b border-border/60 text-left text-[12px] hover:bg-surface-hover px-2 rounded">
                        <PenLine size={13} className="text-muted-foreground" />
                        <span className="flex-1 min-w-0">
                          <span className="block font-mono text-[13px] text-foreground">{s.name}</span>
                          {s.description && <span className="block text-muted-foreground truncate">{s.description}</span>}
                        </span>
                      </button>
                    ))
                )}
              </>
            )}
          </>
        )}
      </div>
    </div>
  );
}

/** Sources: git repositories of skills. Add (clones), Refresh (fetches; changed imports offer an update in Studio), Import, Remove. */
function SkillSources({ orgId, onImport }: { orgId: string; onImport: (folder: string) => Promise<void> }) {
  const sources = useOrgData(() => listSkillSources(orgId), [orgId]);
  const [url, setUrl] = useState('');
  const [ref, setRef] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await fn();
      sources.reload();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className="space-y-3">
      <p className="text-[12px] text-muted-foreground">
        A git repository of skills. Kite keeps a shallow copy; importing a skill copies it into the library. Refresh pulls new commits: a changed skill you imported shows an update to review in My Skills. Git uses your own sign-in and never asks for a password here.
      </p>
      <div className="flex items-center gap-2">
        <input className={cn(inputCls, 'flex-1')} value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://github.com/owner/skills, git@…, or a folder" />
        <input className={cn(inputCls, 'w-32')} value={ref} onChange={(e) => setRef(e.target.value)} placeholder="Branch (optional)" />
        <Button kind="primary" disabled={!!busy || !url.trim()} onClick={async () => (await run('add', () => addSkillSource(orgId, url, ref))) && (setUrl(''), setRef(''))}>
          <Plus size={12} /> {busy === 'add' ? 'Cloning…' : 'Add source'}
        </Button>
      </div>
      <ErrorNote message={error ?? sources.error} />
      {(sources.data ?? []).length === 0 && <Empty>No sources yet.</Empty>}
      {(sources.data ?? []).map((s) => (
        <div key={s.id} className="rounded-lg border border-border px-3 py-2 space-y-2 text-[12px]">
          <div className="flex items-center gap-2">
            <GitBranch size={14} className="text-muted-foreground shrink-0" />
            <div className="flex-1 min-w-0">
              <p className="font-mono text-foreground truncate">{s.url}{s.gitRef ? ` @ ${s.gitRef}` : ''}</p>
              <p className="text-[11px] text-muted-foreground">
                {s.commitSha ? `at ${s.commitSha.slice(0, 8)}` : 'not fetched'}
                {s.lastCheckedAt && ` · checked ${ago(s.lastCheckedAt)}`}
              </p>
            </div>
            <Button kind="ghost" disabled={!!busy} onClick={() => run(s.id, () => refreshSkillSource(s.id))}>
              <RefreshCw size={12} className={busy === s.id ? 'animate-spin' : undefined} /> Refresh
            </Button>
            <button aria-label="Remove source" disabled={!!busy} onClick={() => confirm(`Remove ${s.url}? Skills you imported from it stay in the library.`) && run(s.id, () => removeSkillSource(s.id))} className="p-1 rounded hover:bg-surface-hover text-error">
              <Trash2 size={13} />
            </button>
          </div>
          {s.lastError && <p className="text-[11px] text-error">{s.lastError}</p>}
          {s.skills.length === 0 ? (
            <p className="text-[11px] text-muted-foreground">No SKILL.md found in this repository.</p>
          ) : (
            s.skills.map((k) => (
              <div key={k.folder} className="flex items-center gap-3 pl-6">
                <div className="flex-1 min-w-0">
                  <p className="font-mono text-foreground truncate">{k.name} <span className="text-muted-foreground">· {k.path}</span></p>
                  {k.description && <p className="text-muted-foreground truncate">{k.description}</p>}
                </div>
                {k.imported ? <span className="text-[11px] text-muted-foreground">In the library</span> : <Button onClick={() => onImport(k.folder).then(sources.reload)}>Import</Button>}
              </div>
            ))
          )}
        </div>
      ))}
    </div>
  );
}

/** The Skills tab on an agent's page: everything, or only what's selected. */
export function AgentSkills({ agent }: { agent: Agent }) {
  const catalog = useOrgData(() => skillCatalog(agent.orgId), [agent.orgId]);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) => p.then(() => setError(null)).catch((e) => setError(orgErrorMessage(e)));
  const me = catalog.data?.agents.find((a) => a.id === agent.id);
  const skills = catalog.data?.installed ?? [];
  return (
    <div className="space-y-3 text-[12px] max-w-3xl">
      <ErrorNote message={error ?? catalog.error} />
      {me && (
        <>
          <div className="flex rounded-lg border border-border overflow-hidden w-fit">
            {(['all', 'only'] as const).map((m) => (
              <button key={m} aria-pressed={me.policy.mode === m} onClick={() => run(setAgentSkillMode(agent.id, m))} className={cn('px-3 py-1 text-[12px]', me.policy.mode === m ? 'bg-accent-subtle text-accent' : 'text-muted-foreground hover:bg-surface-hover')}>
                {m === 'all' ? 'All skills' : 'Only selected'}
              </button>
            ))}
          </div>
          <p className="text-muted-foreground">
            {me.policy.mode === 'all' ? `${agent.name} can use every skill, including ones added later.` : `${agent.name} can use only the checked skills. Skills added later stay off until you check them.`} Changes apply from the next run. {LIMITS}
          </p>
          {skills.length === 0 ? (
            <Empty>No skills yet. Add them in Company → Skills.</Empty>
          ) : (
            skills.map((s) => (
              <label key={s.name} className="flex items-center gap-3 py-2 border-b border-border/60">
                <input type="checkbox" checked={s.enabledFor.includes(agent.id)} onChange={(e) => run(setAgentSkillEnabled(agent.id, s.name, e.target.checked))} />
                <span className="font-mono text-foreground">{s.name}</span>
                <span className="flex-1 text-muted-foreground truncate">{s.description}</span>
                <span className="text-[11px] text-muted-foreground whitespace-nowrap">{SOURCE_LABEL[s.source]}</span>
              </label>
            ))
          )}
        </>
      )}
    </div>
  );
}
