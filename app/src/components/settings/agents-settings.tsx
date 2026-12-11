import { useCallback, useEffect, useState } from 'react';
import { RuntimeSetupCard } from '../org/runtime';
import { LogIn, Pin, PinOff, Plus, RefreshCw, Trash2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import {
  accountLoginOpen,
  addAccount,
  deleteSkill,
  addMemory,
  deleteMemory,
  listMemories,
  updateMemory,
  listProjects,
  listSkills,
  saveSkill,
  getAgentSettings,
  listAccounts,
  refreshAccount,
  removeAccount,
  renameAccount,
  setAgentSettings,
  termClose,
} from '../../lib/agent-api';
import { TerminalPane } from '../agents/terminal-pane';
import type { Account, AgentProject, AgentSettings, Memory, Skill, SkillScope } from '../../types/agent';

// Launch at login uses the autostart plugin (desktop app only).
type Autostart = { isEnabled: () => Promise<boolean>; enable: () => Promise<void>; disable: () => Promise<void> };
const autostart: Promise<Autostart | null> = import('@tauri-apps/plugin-autostart').catch(() => null);

function Toggle({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className={cn('relative h-5 w-9 shrink-0 rounded-full transition-colors', checked ? 'bg-accent' : 'bg-surface-active')}
    >
      <span
        className={cn(
          'absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform',
          checked ? 'translate-x-[18px]' : 'translate-x-0.5',
        )}
      />
    </button>
  );
}

function Row({ title, description, children }: { title: string; description: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-6 border-b border-border py-3.5 last:border-b-0">
      <div>
        <p className="text-[12px] font-medium text-foreground">{title}</p>
        <p className="mt-0.5 text-[11px] text-muted-foreground">{description}</p>
      </div>
      {children}
    </div>
  );
}

/** Sign-in sheet: `claude auth login` for one account, in a real terminal. */
function LoginSheet({ account, onDone }: { account: Account; onDone: () => void }) {
  const termId = `login:${account.id}`;
  return (
    <div className="fixed inset-0 z-[110] flex items-center justify-center bg-black/50">
      <div className="flex h-[420px] w-[640px] flex-col overflow-hidden rounded-xl border border-border bg-surface shadow-2xl">
        <div className="flex items-center justify-between border-b border-border px-4 py-2.5">
          <div>
            <p className="text-xs font-semibold text-foreground">Sign in: {account.label}</p>
            <p className="text-[11px] text-muted-foreground">
              Follow Claude Code's steps below; your browser opens to finish. Kite never sees your password.
            </p>
          </div>
          <button
            aria-label="Close"
            onClick={() => {
              void termClose(termId).finally(onDone);
            }}
            className="text-muted-foreground hover:text-foreground"
          >
            <X size={14} />
          </button>
        </div>
        <div className="min-h-0 flex-1">
          <TerminalPane
            termId={termId}
            open={(cols, rows) => accountLoginOpen(account.id, cols, rows)}
            copyOnSelect
            onExit={() => setTimeout(onDone, 800)}
          />
        </div>
      </div>
    </div>
  );
}

/** Settings → Agents → Agent logins (PLAN 4.a, PRD AC-1–AC-5). */
function AgentLogins() {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [signingIn, setSigningIn] = useState<Account | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Inline name input: `null` hidden, '' for a new account, or an id being renamed.
  const [naming, setNaming] = useState<{ id: string | null; value: string } | null>(null);
  const fail = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  const submitName = () => {
    if (!naming || !naming.value.trim()) return setNaming(null);
    const label = naming.value.trim();
    const op = naming.id
      ? renameAccount(naming.id, label).then(() => undefined)
      : addAccount(label).then((a) => setSigningIn(a));
    setNaming(null);
    op.then(reload).catch(fail);
  };

  const reload = useCallback(() => listAccounts().then(setAccounts).catch(fail), []);
  useEffect(() => {
    // Refresh identities from the CLI each time the section opens.
    void listAccounts()
      .then((list) => Promise.all(list.map((a) => refreshAccount(a.id).catch(() => a))))
      .then(setAccounts)
      .catch(fail);
  }, []);

  const refresh = (id: string) => {
    setBusy(id);
    refreshAccount(id)
      .then(reload)
      .catch(fail)
      .finally(() => setBusy(null));
  };

  return (
    <div className="mt-8">
      <div className="mb-2 flex items-center justify-between">
        <div>
          <h3 className="text-[13px] font-semibold text-foreground">Agent logins</h3>
          <p className="text-[11px] text-muted-foreground">
            Claude Code accounts agents can run as.
          </p>
        </div>
        <button
          onClick={() => setNaming({ id: null, value: '' })}
          className="flex items-center gap-1 rounded-md border border-border px-2 py-1 text-[11px] text-foreground hover:bg-surface-hover"
        >
          <Plus size={12} /> Add account
        </button>
      </div>
      {error && <p className="mb-2 text-[11px] text-error">{error}</p>}
      {naming && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            submitName();
          }}
          className="mb-2 flex items-center gap-2"
        >
          <input
            autoFocus
            value={naming.value}
            onChange={(e) => setNaming({ ...naming, value: e.target.value })}
            onKeyDown={(e) => e.key === 'Escape' && setNaming(null)}
            placeholder={naming.id ? 'New name' : 'Name for this account, e.g. Work'}
            aria-label="Account name"
            className="flex-1 rounded-md border border-border bg-background px-2 py-1 text-[12px] text-foreground outline-none focus:border-border-bright"
          />
          <button type="submit" className="rounded-md bg-accent px-2.5 py-1 text-[11px] font-medium text-accent-foreground hover:opacity-90">
            {naming.id ? 'Rename' : 'Add and sign in'}
          </button>
          <button type="button" onClick={() => setNaming(null)} className="text-[11px] text-muted-foreground hover:text-foreground">
            Cancel
          </button>
        </form>
      )}
      <div className="rounded-xl border border-border bg-surface px-4">
        {accounts.map((a) => (
          <div key={a.id} className="flex items-center gap-3 border-b border-border py-3 last:border-b-0">
            <div className="min-w-0 flex-1">
              <p className="flex items-center gap-1.5 text-[12px] font-medium text-foreground">
                <button title="Rename" onClick={() => setNaming({ id: a.id, value: a.label })} className="hover:underline">
                  {a.label}
                </button>
                {a.isDefault && <span className="text-[11px] font-normal text-muted-foreground">your Claude Code login</span>}
                {a.plan && (
                  <span className="rounded bg-background px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                    {a.plan}
                  </span>
                )}
              </p>
              <p className="truncate text-[11px] text-muted-foreground">
                {a.loggedIn ? (a.email ?? 'Signed in') : 'Not signed in'}
              </p>
            </div>
            {!a.loggedIn && !a.isDefault && (
              <button
                onClick={() => setSigningIn(a)}
                className="flex items-center gap-1 rounded-md bg-accent px-2 py-1 text-[11px] font-medium text-accent-foreground hover:opacity-90"
              >
                <LogIn size={11} /> Sign in
              </button>
            )}
            <button title="Check again" aria-label={`Refresh ${a.label}`} onClick={() => refresh(a.id)} className="rounded p-1 text-muted-foreground hover:bg-surface-hover hover:text-foreground">
              <RefreshCw size={12} className={cn(busy === a.id && 'animate-spin')} />
            </button>
            {!a.isDefault && (
              <button
                title="Remove"
                aria-label={`Remove ${a.label}`}
                onClick={() => {
                  if (confirm(`Remove "${a.label}"? Kite signs Claude Code out of it and deletes its folder. Its chats switch to your default login.`)) {
                    removeAccount(a.id).then(reload).catch(fail);
                  }
                }}
                className="rounded p-1 text-muted-foreground hover:bg-surface-hover hover:text-error"
              >
                <Trash2 size={12} />
              </button>
            )}
          </div>
        ))}
      </div>
      {signingIn && (
        <LoginSheet
          account={signingIn}
          onDone={() => {
            const id = signingIn.id;
            setSigningIn(null);
            refresh(id);
          }}
        />
      )}
    </div>
  );
}

/**
 * Settings → Agents → Memory (PLAN 6.e): what agents are told to remember.
 * Pinned memories are always given to the agent; others only when the
 * prompt matches. Each answer shows which were used and why.
 */
function MemoryManager() {
  const [memories, setMemories] = useState<Memory[]>([]);
  const [projects, setProjects] = useState<AgentProject[]>([]);
  const [query, setQuery] = useState('');
  const [draft, setDraft] = useState('');
  const [editing, setEditing] = useState<{ id: string; text: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fail = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  const reload = useCallback(() => listMemories(query.trim() || null).then(setMemories).catch(fail), [query]);
  useEffect(() => {
    const t = setTimeout(reload, 150);
    return () => clearTimeout(t);
  }, [reload]);
  useEffect(() => {
    listProjects().then(setProjects).catch(fail);
  }, []);
  const scopeName = (m: Memory) => (m.projectId ? (projects.find((p) => p.id === m.projectId)?.name ?? 'Removed project') : 'All projects');

  return (
    <div className="mt-8">
      <h3 className="text-[13px] font-semibold text-foreground">Memory</h3>
      <p className="mb-2 text-[11px] text-muted-foreground">
        Things agents should know. Pinned ones are always included; others when your message matches. Use the bookmark under an answer to add more.
      </p>
      {error && <p className="mb-2 text-[11px] text-error">{error}</p>}
      <div className="mb-2 flex gap-2">
        <input
          aria-label="Search memories"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search"
          className="w-48 rounded-md border border-border bg-surface px-2 py-1 text-[12px] text-foreground outline-none"
        />
        <form
          className="flex flex-1 gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (!draft.trim()) return;
            addMemory(null, draft)
              .then(() => {
                setDraft('');
                return reload();
              })
              .catch(fail);
          }}
        >
          <input
            aria-label="New memory"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Remember for all projects, e.g. We use pnpm, never npm"
            className="flex-1 rounded-md border border-border bg-surface px-2 py-1 text-[12px] text-foreground outline-none"
          />
          <button type="submit" className="rounded-md border border-border px-2 py-1 text-[11px] text-foreground hover:bg-surface-hover">Add</button>
        </form>
      </div>
      <div className="rounded-xl border border-border bg-surface px-4">
        {memories.length === 0 ? (
          <p className="py-3 text-[11px] text-muted-foreground">{query ? 'No matches.' : 'Nothing remembered yet.'}</p>
        ) : (
          memories.map((m) => (
            <div key={m.id} className="flex items-start gap-3 border-b border-border py-2.5 last:border-b-0">
              <div className="min-w-0 flex-1">
                {editing?.id === m.id ? (
                  <textarea
                    autoFocus
                    aria-label="Edit memory"
                    rows={2}
                    value={editing.text}
                    onChange={(e) => setEditing({ id: m.id, text: e.target.value })}
                    onBlur={() => {
                      if (editing.text !== m.text) updateMemory(m.id, editing.text, m.pinned).then(reload).catch(fail);
                      setEditing(null);
                    }}
                    className="w-full resize-y rounded-md border border-border bg-background px-2 py-1 text-[12px] text-foreground outline-none"
                  />
                ) : (
                  <button onClick={() => setEditing({ id: m.id, text: m.text })} className="block w-full text-left text-[12px] text-foreground" title="Click to edit">
                    {m.text}
                  </button>
                )}
                <p className="mt-0.5 text-[11px] text-muted-foreground">
                  {scopeName(m)} · used {m.useCount} time{m.useCount === 1 ? '' : 's'}
                </p>
              </div>
              <button
                aria-label={m.pinned ? 'Unpin' : 'Pin'}
                title={m.pinned ? 'Pinned: always included' : 'Pin: always include'}
                onClick={() => updateMemory(m.id, m.text, !m.pinned).then(reload).catch(fail)}
                className={m.pinned ? 'rounded p-1 text-accent' : 'rounded p-1 text-muted-foreground hover:text-foreground'}
              >
                {m.pinned ? <Pin size={12} /> : <PinOff size={12} />}
              </button>
              <button
                aria-label="Delete memory"
                onClick={() => deleteMemory(m.id).then(reload).catch(fail)}
                className="rounded p-1 text-muted-foreground hover:text-error"
              >
                <Trash2 size={12} />
              </button>
            </div>
          ))
        )}
      </div>
    </div>
  );
}

/**
 * Settings → Agents → Skills (PLAN 6.f). Skills are Claude Code's own
 * SKILL.md files: global ones apply everywhere, project ones live in the
 * repo's `.claude/skills` (so they travel with it). Agents use them when
 * relevant, or you run one with `/name` in the composer.
 */
function SkillsManager() {
  const [projects, setProjects] = useState<AgentProject[]>([]);
  const [projectId, setProjectId] = useState<string>('');
  const [skills, setSkills] = useState<Skill[]>([]);
  const [editing, setEditing] = useState<{ original: Skill | null; scope: SkillScope; name: string; description: string; body: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fail = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  useEffect(() => {
    listProjects()
      .then((ps) => {
        setProjects(ps);
        setProjectId((cur) => cur || ps[0]?.id || '');
      })
      .catch(fail);
  }, []);
  const reload = useCallback(() => {
    if (projectId) listSkills(projectId).then((all) => setSkills(all.filter((s) => s.scope !== 'builtin'))).catch(fail);
  }, [projectId]);
  useEffect(reload, [reload]);

  const project = projects.find((p) => p.id === projectId);
  const save = () => {
    if (!editing) return;
    saveSkill(editing.scope, projectId, editing.name.trim(), editing.description, editing.body)
      .then(() => {
        setEditing(null);
        setError(null);
        reload();
      })
      .catch(fail);
  };

  return (
    <div className="mt-8">
      <div className="mb-2 flex items-center justify-between gap-3">
        <div>
          <h3 className="text-[13px] font-semibold text-foreground">Skills</h3>
          <p className="text-[11px] text-muted-foreground">Reusable instructions agents follow.</p>
        </div>
        <div className="flex items-center gap-2">
          <select
            aria-label="Project"
            value={projectId}
            onChange={(e) => setProjectId(e.target.value)}
            className="rounded-md border border-border bg-surface px-2 py-1 text-[11px] text-foreground focus:outline-none"
          >
            {projects.map((p) => (
              <option key={p.id} value={p.id}>{p.name}</option>
            ))}
          </select>
          <button
            onClick={() => setEditing({ original: null, scope: project?.path ? 'project' : 'global', name: '', description: '', body: '' })}
            className="flex items-center gap-1 rounded-md border border-border px-2 py-1 text-[11px] text-foreground hover:bg-surface-hover"
          >
            <Plus size={12} /> New skill
          </button>
        </div>
      </div>
      {error && <p className="mb-2 text-[11px] text-error">{error}</p>}

      {editing && (
        <div className="mb-3 space-y-2 rounded-xl border border-border bg-surface p-3">
          <div className="flex gap-2">
            <input
              aria-label="Skill name"
              autoFocus
              disabled={!!editing.original}
              value={editing.name}
              onChange={(e) => setEditing({ ...editing, name: e.target.value })}
              placeholder="release-notes"
              className="w-48 rounded-md border border-border bg-background px-2 py-1 font-mono text-[12px] text-foreground outline-none disabled:opacity-60"
            />
            <select
              aria-label="Where to save"
              disabled={!!editing.original}
              value={editing.scope}
              onChange={(e) => setEditing({ ...editing, scope: e.target.value as SkillScope })}
              className="rounded-md border border-border bg-background px-2 py-1 text-[11px] text-foreground outline-none disabled:opacity-60"
            >
              <option value="global">Global (all projects)</option>
              {project?.path && <option value="project">This project ({project.name})</option>}
            </select>
          </div>
          <input
            aria-label="Description"
            value={editing.description}
            onChange={(e) => setEditing({ ...editing, description: e.target.value })}
            placeholder="When should the agent use this? e.g. Write release notes from git history"
            className="w-full rounded-md border border-border bg-background px-2 py-1 text-[12px] text-foreground outline-none"
          />
          <textarea
            aria-label="Instructions"
            rows={6}
            value={editing.body}
            onChange={(e) => setEditing({ ...editing, body: e.target.value })}
            placeholder="Step-by-step instructions, in markdown"
            className="w-full resize-y rounded-md border border-border bg-background px-2 py-1 font-mono text-[12px] text-foreground outline-none"
          />
          <div className="flex justify-end gap-2">
            <button onClick={() => setEditing(null)} className="px-2 text-[11px] text-muted-foreground hover:text-foreground">Cancel</button>
            <button onClick={save} className="rounded-md bg-accent px-2.5 py-1 text-[11px] font-medium text-accent-foreground hover:opacity-90">Save skill</button>
          </div>
        </div>
      )}

      <div className="rounded-xl border border-border bg-surface px-4">
        {skills.length === 0 ? (
          <p className="py-3 text-[11px] text-muted-foreground">No skills yet for this project.</p>
        ) : (
          skills.map((s) => (
            <div key={`${s.scope}:${s.name}`} className="flex items-center gap-3 border-b border-border py-2.5 last:border-b-0">
              <div className="min-w-0 flex-1">
                <p className="flex items-center gap-2 text-[12px] text-foreground">
                  <span className="font-mono">/{s.name}</span>
                  <span className="text-[10px] uppercase tracking-wide text-muted-foreground">{s.scope}</span>
                </p>
                <p className="truncate text-[11px] text-muted-foreground" title={s.path ?? undefined}>{s.description}</p>
              </div>
              <button
                onClick={() => setEditing({ original: s, scope: s.scope, name: s.name, description: s.description ?? '', body: s.body })}
                className="text-[11px] text-muted-foreground hover:text-foreground"
              >
                Edit
              </button>
              <button
                aria-label={`Delete ${s.name}`}
                onClick={() => confirm(`Delete the skill /${s.name}?`) && deleteSkill(s.scope, projectId, s.name).then(reload).catch(fail)}
                className="rounded p-1 text-muted-foreground hover:bg-surface-hover hover:text-error"
              >
                <Trash2 size={12} />
              </button>
            </div>
          ))
        )}
      </div>
    </div>
  );
}

/**
 * Settings → Agents. Changes apply right away (no Save button, PRD
 * principle 5): each toggle writes through to agent-store, and the
 * runtime/terminal read the stored value when they next need it.
 */
export function AgentsSettingsSection() {
  const [settings, setSettings] = useState<AgentSettings | null>(null);
  const [launchAtLogin, setLaunchAtLogin] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fail = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  useEffect(() => {
    getAgentSettings().then(setSettings).catch(fail);
    void autostart.then((a) => a?.isEnabled().then(setLaunchAtLogin).catch(fail));
  }, []);

  const update = (patch: Partial<AgentSettings>) => {
    if (!settings) return;
    const next = { ...settings, ...patch };
    setSettings(next);
    setAgentSettings(next).then(setSettings).catch(fail);
  };

  return (
    <div>
      <h2 className="mb-1 text-[15px] font-semibold text-foreground">Agents</h2>
      <p className="mb-4 text-[12px] text-muted-foreground">How coding agents behave on the Agents page.</p>
      <div className="mb-6">
        <RuntimeSetupCard />
      </div>
      {error && <p className="mb-3 text-[11px] text-error">{error}</p>}

      {settings && (
        <div className="rounded-xl border border-border bg-surface px-4">
          <Row
            title="Send right away"
            description="Sending while an agent works stops it and runs your new message next, instead of queueing it."
          >
            <Toggle label="Send right away" checked={settings.sendRightAway} onChange={(v) => update({ sendRightAway: v })} />
          </Row>
          <Row title="Copy on select" description="Selecting text in the terminal copies it to the clipboard.">
            <Toggle label="Copy on select" checked={settings.copyOnSelect} onChange={(v) => update({ copyOnSelect: v })} />
          </Row>
          <Row title="Start agents early" description="Keeps the open chat's next agent process ready so replies start about half a second sooner. Uses a little memory.">
            <Toggle label="Start agents early" checked={settings.warmStart} onChange={(v) => update({ warmStart: v })} />
          </Row>
          <Row title="Keep Mac awake while agents work" description="Stops your Mac from sleeping while an agent is working.">
            <Toggle label="Keep Mac awake" checked={settings.keepAwake} onChange={(v) => update({ keepAwake: v })} />
          </Row>
          <Row title="Notifications" description="Tell you when an agent finishes while Kite is in the background.">
            <Toggle
              label="Notifications"
              checked={settings.notifications}
              onChange={(v) => {
                if (!v) return update({ notifications: false });
                // Ask macOS first; only turn on if allowed.
                void import('@tauri-apps/plugin-notification')
                  .then(async (m) => (await m.isPermissionGranted()) || (await m.requestPermission()) === 'granted')
                  .then((ok) => (ok ? update({ notifications: true }) : fail('Notifications are blocked in System Settings → Notifications → Kite')))
                  .catch(fail);
              }}
            />
          </Row>
          {launchAtLogin !== null && (
            <Row title="Open Kite at login" description="Start Kite when you log in to your Mac.">
              <Toggle
                label="Open Kite at login"
                checked={launchAtLogin}
                onChange={(v) => {
                  setLaunchAtLogin(v);
                  void autostart
                    .then((a) => (v ? a?.enable() : a?.disable()))
                    .then(() => autostart.then((a) => a?.isEnabled().then(setLaunchAtLogin)))
                    .catch(fail);
                }}
              />
            </Row>
          )}
        </div>
      )}
      <AgentLogins />
      <SkillsManager />
      <MemoryManager />
    </div>
  );
}
