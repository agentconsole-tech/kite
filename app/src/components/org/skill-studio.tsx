// Org → Skills → My Skills: Skill Studio (authoring, versions,
// testing). Create a skill, edit a library skill's text files, save versions
// (Rust refuses a save from a stale version, so the draft here is kept), diff
// and restore versions, take an update from the source folder, and run a
// bounded test with one agent. Every check, diff and write is Rust's
// (`rust_org_open_skill`, `rust_org_save_skill`, … in org-api).

import { useEffect, useState } from 'react';
import { FilePlus, FlaskConical, History, Plus, RotateCcw, Save, Trash2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  acceptSkillUpdate,
  createSkill,
  diffSkillVersions,
  listAgents,
  openSkill,
  orgErrorMessage,
  restoreSkillVersion,
  saveSkill,
  skillSourceUpdate,
  skillTests,
  skillVersions,
  testSkill,
} from '../../lib/org-api';
import type { FileDiff, SkillDraft, SkillFile } from '../../types/org';
import { ago, Button, Card, ErrorNote, inputFull } from './ui';

/** A file-by-file diff, as Rust built it (only changed lines with context). */
export function DiffView({ diff }: { diff: FileDiff[] }) {
  if (diff.length === 0) return <p className="text-[12px] text-muted-foreground">No differences.</p>;
  return (
    <div className="space-y-3">
      {diff.map((f) => (
        <div key={f.path} className="rounded-lg border border-border overflow-hidden">
          <p className="px-3 py-1.5 text-[11px] bg-muted/40 font-mono text-foreground">
            {f.path} <span className="text-muted-foreground">· {f.change}</span> <span className="text-success">+{f.added}</span> <span className="text-error">−{f.removed}</span>
          </p>
          <pre className="max-h-72 overflow-auto text-[11px] leading-snug">
            {f.lines.map((l, i) =>
              l === null ? (
                <div key={i} className="px-3 text-muted-foreground">
                  …
                </div>
              ) : (
                <div key={i} className={cn('px-3 whitespace-pre-wrap', l.kind === 'added' && 'bg-success/10 text-success', l.kind === 'removed' && 'bg-error/10 text-error', l.kind === 'same' && 'text-muted-foreground')}>
                  {l.kind === 'added' ? '+ ' : l.kind === 'removed' ? '− ' : '  '}
                  {l.text}
                </div>
              ),
            )}
          </pre>
        </div>
      ))}
    </div>
  );
}

/** Form to create a skill; calls `onCreated` with the new skill's id. */
export function NewSkillForm({ orgId, onCreated, onCancel }: { orgId: string; onCreated: (skillId: string) => void; onCancel: () => void }) {
  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [instructions, setInstructions] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      const d = await createSkill(orgId, name.trim(), description.trim() || null, instructions);
      onCreated(d.skill.id);
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Card title="New skill">
      <div className="space-y-2 text-[12px]">
        <input className={inputFull} placeholder="Name, e.g. release-notes (lowercase, numbers, hyphens)" value={name} onChange={(e) => setName(e.target.value)} />
        <input className={inputFull} placeholder="When to use it, in one line" value={description} onChange={(e) => setDescription(e.target.value)} />
        <textarea className={cn(inputFull, 'font-mono')} rows={10} placeholder="Instructions the agent follows when it uses this skill" value={instructions} onChange={(e) => setInstructions(e.target.value)} />
        <ErrorNote message={error} />
        <div className="flex gap-2">
          <Button kind="primary" disabled={busy || !name.trim() || !instructions.trim()} onClick={create}>
            <Plus size={12} /> Create skill
          </Button>
          <Button kind="ghost" onClick={onCancel}>
            Cancel
          </Button>
        </div>
      </div>
    </Card>
  );
}

function TestPanel({ draft }: { draft: SkillDraft }) {
  const agents = useOrgData(() => listAgents(draft.skill.orgId), [draft.skill.orgId]);
  const tests = useOrgData(() => skillTests(draft.skill.id), [draft.skill.id]);
  const [agentId, setAgentId] = useState('');
  const [input, setInput] = useState('');
  const [error, setError] = useState<string | null>(null);
  const ready = (agents.data ?? []).filter((a) => a.status === 'idle' || a.status === 'running');
  const run = async () => {
    setError(null);
    try {
      await testSkill(draft.skill.id, agentId, input);
      tests.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <Card title="Test">
      <div className="space-y-2 text-[12px]">
        <p className="text-muted-foreground">One run of the saved version (v{draft.skill.currentVersion}) by the agent you pick. It can't start or change other work; its answer is kept here.</p>
        <select className={inputFull} value={agentId} onChange={(e) => setAgentId(e.target.value)} aria-label="Agent">
          <option value="">Which agent tries it?</option>
          {ready.map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
            </option>
          ))}
        </select>
        <textarea className={inputFull} rows={3} placeholder="What should the skill be used for in this test?" value={input} onChange={(e) => setInput(e.target.value)} />
        <ErrorNote message={error} />
        <Button kind="secondary" disabled={!agentId || !input.trim()} onClick={run}>
          <FlaskConical size={12} /> Run test
        </Button>
        <ul className="space-y-2 pt-1">
          {(tests.data ?? []).map((t) => (
            <li key={t.id} className="rounded-lg border border-border p-2 space-y-1">
              <p className="text-[11px]">
                <span className={cn(t.status === 'passed' ? 'text-success' : t.status === 'failed' ? 'text-error' : 'text-info')}>{t.status === 'running' ? 'running' : t.status}</span>
                <span className="text-muted-foreground">
                  {' '}
                  · v{t.version} · {agents.data?.find((a) => a.id === t.agentId)?.name ?? 'agent'} · {ago(t.createdAt)}
                </span>
              </p>
              <p className="text-muted-foreground line-clamp-2">{t.input}</p>
              {t.output && <pre className="max-h-48 overflow-auto rounded bg-muted/40 p-2 text-[11px] text-foreground whitespace-pre-wrap">{t.output}</pre>}
              {t.error && <p className="text-error">{t.error}</p>}
            </li>
          ))}
        </ul>
      </div>
    </Card>
  );
}

function VersionsPanel({ draft, onDraft }: { draft: SkillDraft; onDraft: (d: SkillDraft) => void }) {
  const versions = useOrgData(() => skillVersions(draft.skill.id), [draft.skill.id, draft.skill.currentVersion]);
  const [diff, setDiff] = useState<{ title: string; files: FileDiff[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const act = (p: Promise<unknown>) => p.catch((e) => setError(orgErrorMessage(e)));
  return (
    <Card title="Versions">
      <div className="space-y-2 text-[12px]">
        <ErrorNote message={error} />
        <ul className="space-y-1">
          {(versions.data ?? []).map((v) => (
            <li key={v.version} className="flex items-center gap-2">
              <span className={cn('w-8 font-mono', v.version === draft.skill.currentVersion ? 'text-accent' : 'text-muted-foreground')}>v{v.version}</span>
              <span className="flex-1 min-w-0 truncate text-foreground">{v.note ?? 'Saved'}</span>
              <span className="text-[11px] text-muted-foreground">{ago(v.createdAt)}</span>
              {v.version > 1 && (
                <button className="text-[11px] text-accent hover:underline" onClick={() => act(diffSkillVersions(draft.skill.id, v.version - 1, v.version).then((files) => setDiff({ title: `v${v.version - 1} → v${v.version}`, files })))}>
                  Changes
                </button>
              )}
              {v.version !== draft.skill.currentVersion && (
                <button title={`Restore v${v.version}`} aria-label={`Restore v${v.version}`} className="p-1 rounded hover:bg-surface-hover text-muted-foreground" onClick={() => act(restoreSkillVersion(draft.skill.id, v.version, draft.skill.currentVersion).then(onDraft))}>
                  <RotateCcw size={12} />
                </button>
              )}
            </li>
          ))}
        </ul>
        {diff && (
          <div className="space-y-2">
            <div className="flex items-center">
              <p className="flex-1 text-foreground">{diff.title}</p>
              <button aria-label="Close changes" onClick={() => setDiff(null)} className="p-1 text-muted-foreground">
                <X size={12} />
              </button>
            </div>
            <DiffView diff={diff.files} />
          </div>
        )}
      </div>
    </Card>
  );
}

/** Skill Studio for one library skill. */
export function SkillStudio({ skillId, onClose }: { skillId: string; onClose: () => void }) {
  const [draft, setDraft] = useState<SkillDraft | null>(null);
  const [files, setFiles] = useState<SkillFile[]>([]);
  const [current, setCurrent] = useState('SKILL.md');
  const [note, setNote] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [update, setUpdate] = useState<FileDiff[] | null>(null);

  const load = (d: SkillDraft) => {
    setDraft(d);
    setFiles(d.files);
    setNote('');
    setSaved(false);
    if (!d.files.some((f) => f.path === current)) setCurrent('SKILL.md');
  };
  useEffect(() => {
    openSkill(skillId).then(load).catch((e) => setError(orgErrorMessage(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [skillId]);

  if (!draft) return <ErrorNote message={error} />;
  const dirty = JSON.stringify(files) !== JSON.stringify(draft.files);
  const file = files.find((f) => f.path === current);
  const edit = (text: string) => setFiles((fs) => fs.map((f) => (f.path === current ? { ...f, text } : f)));
  const addFile = () => {
    const path = window.prompt('New file path inside the skill, e.g. reference/checklist.md');
    if (path && !files.some((f) => f.path === path)) {
      setFiles((fs) => [...fs, { path, text: '' }]);
      setCurrent(path);
    }
  };
  const removeFile = () => {
    if (current === 'SKILL.md') return;
    setFiles((fs) => fs.filter((f) => f.path !== current));
    setCurrent('SKILL.md');
  };
  const save = async () => {
    setError(null);
    try {
      load(await saveSkill(draft.skill.id, draft.skill.currentVersion, files, note.trim() || null));
      setSaved(true);
    } catch (e) {
      // The draft stays as typed; only the error is shown.
      setError(orgErrorMessage(e));
    }
  };
  const showUpdate = () => skillSourceUpdate(draft.skill.id).then((u) => setUpdate(u.diff)).catch((e) => setError(orgErrorMessage(e)));
  const takeUpdate = () =>
    acceptSkillUpdate(draft.skill.id, draft.skill.currentVersion)
      .then((d) => {
        load(d);
        setUpdate(null);
      })
      .catch((e) => setError(orgErrorMessage(e)));

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <h2 className="flex-1 font-mono text-[14px] text-foreground">
          {draft.skill.name} <span className="text-muted-foreground text-[12px]">v{draft.skill.currentVersion}</span>
        </h2>
        <span className="text-[11px] text-muted-foreground">{draft.source.kind === 'studio' ? 'Made in Studio' : draft.source.kind === 'missing' ? 'Source folder gone' : `From ${draft.source.path}`}</span>
        <button aria-label="Close Studio" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>
      {draft.source.changed && (
        <div className="rounded-lg border border-info/40 p-3 text-[12px] space-y-2">
          <div className="flex items-center gap-2">
            <p className="flex-1 text-foreground">The source folder has changed since this was taken from it.</p>
            {update ? (
              <Button kind="primary" disabled={dirty} onClick={takeUpdate} title={dirty ? 'Save or discard your edits first' : undefined}>
                Take the update
              </Button>
            ) : (
              <Button kind="secondary" onClick={showUpdate}>
                <History size={12} /> See changes
              </Button>
            )}
          </div>
          {update && <DiffView diff={update} />}
        </div>
      )}
      <div className="flex gap-4">
        <div className="w-48 shrink-0 space-y-1">
          {files.map((f) => (
            <button key={f.path} onClick={() => setCurrent(f.path)} className={cn('w-full text-left px-2 py-1 rounded font-mono text-[11px] truncate', f.path === current ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:bg-surface-hover')}>
              {f.path}
            </button>
          ))}
          {draft.otherFiles.map((p) => (
            <p key={p} title="Not a text file: kept as is, not versioned" className="px-2 font-mono text-[11px] text-muted-foreground/60 truncate">
              {p}
            </p>
          ))}
          <button onClick={addFile} className="flex items-center gap-1 px-2 py-1 text-[11px] text-accent">
            <FilePlus size={11} /> Add file
          </button>
        </div>
        <div className="flex-1 min-w-0 space-y-2">
          <div className="flex items-center gap-2">
            <span className="flex-1 font-mono text-[11px] text-muted-foreground">{current}</span>
            {current !== 'SKILL.md' && (
              <button onClick={removeFile} aria-label={`Remove ${current}`} className="p-1 text-muted-foreground hover:text-error">
                <Trash2 size={12} />
              </button>
            )}
          </div>
          <textarea className={cn(inputFull, 'font-mono text-[12px] min-h-[320px]')} value={file?.text ?? ''} onChange={(e) => edit(e.target.value)} spellCheck={false} aria-label={`Contents of ${current}`} />
          <div className="flex items-center gap-2">
            <input className={cn(inputFull, 'flex-1')} placeholder="What changed (optional)" value={note} onChange={(e) => setNote(e.target.value)} />
            <Button kind="primary" disabled={!dirty} onClick={save}>
              <Save size={12} /> Save v{draft.skill.currentVersion + 1}
            </Button>
            {dirty && (
              <Button kind="ghost" onClick={() => setFiles(draft.files)}>
                Discard
              </Button>
            )}
          </div>
          {saved && <p className="text-[11px] text-success">Saved. Agents get it from their next run.</p>}
          <ErrorNote message={error} />
        </div>
      </div>
      <div className="grid grid-cols-2 gap-4">
        <VersionsPanel draft={draft} onDraft={load} />
        <TestPanel draft={draft} />
      </div>
    </div>
  );
}
