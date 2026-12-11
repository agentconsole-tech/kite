// Org → Runtime (execution environments, agent observability,
// companies/prompt-injection-prevention, instance-operations/runtime-setup): where
// runs happen (this Mac, saved SSH targets: probe, assign), which accounts they
// use (account pools, account-pools.tsx), where their telemetry
// goes, how outside text is guarded, and which agent harnesses are installed.
// Rust checks every field, probes, enforces assignments and guards text; this is
// the form. Also exports `AgentEnvironment` (Agent → Runtime) and `RuntimeSetupCard`.

import { useState } from 'react';
import { AccountPoolsCard } from './account-pools';
import { CheckCircle2, FlaskConical, Plus, RefreshCw, Trash2, XCircle } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  assignEnvironment,
  assignedEnvironment,
  deleteEnvironment,
  getGuardSettings,
  getObservability,
  guardEvents,
  listEnvironments,
  listProjects,
  orgErrorMessage,
  probeEnvironment,
  runtimeSetup,
  saveEnvironment,
  setGuardSettings,
  getSandboxSettings,
  setSandboxSettings,
  setObservability,
  testGuard,
  testObservability,
} from '../../lib/org-api';
import type { GuardSettings, ObservabilitySettings, ProbeResult } from '../../types/org';
import { ago, Button, Card, ErrorNote, inputCls, inputFull } from './ui';

function Probe({ p }: { p: ProbeResult }) {
  return (
    <p className={cn('text-[11px]', p.reachable && p.problems.length === 0 ? 'text-success' : 'text-warning')}>
      {p.reachable ? [p.os, p.arch, p.git, p.agentCli && `Agent CLI ${p.agentCli}`, p.imageDigest && `Image ${p.imageDigest}`].filter(Boolean).join(' · ') : 'Not reachable'}
      {p.problems.length > 0 && ` · ${p.problems.join('; ')}`}
    </p>
  );
}

function EnvironmentsCard({ orgId }: { orgId: string }) {
  const envs = useOrgData(() => listEnvironments(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  const [name, setName] = useState('');
  const [kind, setKind] = useState<'ssh' | 'sandbox'>('ssh');
  const [host, setHost] = useState('');
  const [user, setUser] = useState('');
  const [image, setImage] = useState('');
  const [here, setHere] = useState<ProbeResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const run = async (key: string, p: Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await p;
      envs.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(null);
    }
  };
  const saved = (envs.data ?? []).filter((v) => v.environment);
  return (
    <Card title="Environments">
      <div className="p-4 space-y-3 text-[12px]">
        <p className="text-muted-foreground">Where agents run: this Mac, or an SSH target. For a run there, Kite copies the task's folder over (without .git), runs the target's own Claude Code with Kite's tools forwarded, then copies the changes back and commits them here. The target needs ssh keys (no password prompts), Claude Code signed in, rsync and Python 3: Test checks them. Library skills stay on this Mac. A sandbox image is configured and probed with Docker, but running agents inside it isn't built yet.</p>
        {(envs.data ?? []).map((v) => (
          <div key={v.environment?.id ?? 'local'} className="rounded-lg border border-border p-3 space-y-1">
            <div className="flex items-center gap-2">
              <span className="flex-1 text-foreground">
                {v.name}
                {v.environment && <span className="text-muted-foreground font-mono"> · {v.environment.kind === 'sandbox' ? (v.environment.target.image ?? 'image') : `${v.environment.target.user ? `${v.environment.target.user}@` : ''}${v.environment.target.host}`}</span>}
              </span>
              <Button kind="ghost" disabled={busy !== null} onClick={() => run(v.environment?.id ?? 'local', probeEnvironment(v.environment?.id ?? null).then((p) => !v.environment && setHere(p)))}>
                <RefreshCw size={12} /> Test
              </Button>
              {v.environment && (
                <button aria-label={`Delete ${v.name}`} className="p-1 text-muted-foreground hover:text-error" onClick={() => run('del', deleteEnvironment(v.environment!.id))}>
                  <Trash2 size={12} />
                </button>
              )}
            </div>
            <p className="text-[11px] text-muted-foreground">{v.capabilities.notes.join(' · ')}</p>
            {!v.environment && here && <Probe p={here} />}
            {v.environment?.lastProbe && (
              <>
                <Probe p={v.environment.lastProbe} />
                {v.environment.probedAt && <p className="text-[11px] text-muted-foreground">tested {ago(v.environment.probedAt)}</p>}
              </>
            )}
            {v.environment && v.environment.assigned.length > 0 && <p className="text-[11px] text-muted-foreground">Assigned: {v.environment.assigned.join(', ')}</p>}
          </div>
        ))}
        <div className="flex flex-wrap items-center gap-2">
          <select className={cn(inputCls, 'w-28')} value={kind} onChange={(e) => setKind(e.target.value as 'ssh' | 'sandbox')} aria-label="Environment kind">
            <option value="ssh">SSH target</option>
            <option value="sandbox">Sandbox image</option>
          </select>
          <input className={cn(inputFull, 'w-32')} placeholder="Name" value={name} onChange={(e) => setName(e.target.value)} />
          {kind === 'ssh' ? (
            <>
              <input className={cn(inputFull, 'w-24')} placeholder="user" value={user} onChange={(e) => setUser(e.target.value)} />
              <input className={cn(inputFull, 'flex-1')} placeholder="host, e.g. build.local" value={host} onChange={(e) => setHost(e.target.value)} />
            </>
          ) : (
            <input className={cn(inputFull, 'flex-1 font-mono')} placeholder="ghcr.io/org/image@sha256:…" value={image} onChange={(e) => setImage(e.target.value)} aria-label="Sandbox image" />
          )}
          <Button
            kind="secondary"
            disabled={!name.trim() || (kind === 'ssh' ? !host.trim() : !image.trim()) || busy !== null}
            onClick={() =>
              run(
                'add',
                saveEnvironment(orgId, null, name, kind, kind === 'ssh' ? { host, user: user || null } : { host: '', image: image.trim() }).then(() => (setName(''), setHost(''), setUser(''), setImage(''))),
              )
            }
          >
            <Plus size={12} /> {kind === 'ssh' ? 'SSH target' : 'Sandbox image'}
          </Button>
        </div>
        {saved.length > 0 && (projects.data ?? []).length > 0 && (
          <div className="space-y-1">
            <p className="text-foreground">Projects</p>
            {projects.data!.map((p) => (
              <ProjectEnvironment key={p.id} projectId={p.id} name={p.name} options={saved.map((v) => ({ id: v.environment!.id, name: v.name }))} onError={setError} />
            ))}
          </div>
        )}
        <ErrorNote message={error ?? envs.error} />
      </div>
    </Card>
  );
}

function ProjectEnvironment({ projectId, name, options, onError }: { projectId: string; name: string; options: { id: string; name: string }[]; onError: (m: string | null) => void }) {
  const cur = useOrgData(() => assignedEnvironment('project', projectId), [projectId]);
  return (
    <label className="flex items-center gap-2">
      <span className="flex-1 text-muted-foreground">{name}</span>
      <select className={cn(inputFull, 'w-48 py-1')} value={cur.data?.id ?? ''} onChange={(e) => assignEnvironment('project', projectId, e.target.value || null).then(cur.reload).catch((x) => onError(orgErrorMessage(x)))} aria-label={`Environment for ${name}`}>
        <option value="">This Mac</option>
        {options.map((o) => (
          <option key={o.id} value={o.id}>
            {o.name}
          </option>
        ))}
      </select>
    </label>
  );
}

/** Agent → Runtime: which environment this agent runs in. */
export function AgentEnvironment({ orgId, agentId }: { orgId: string; agentId: string }) {
  const envs = useOrgData(() => listEnvironments(orgId), [orgId]);
  const cur = useOrgData(() => assignedEnvironment('agent', agentId), [agentId]);
  const [error, setError] = useState<string | null>(null);
  const saved = (envs.data ?? []).filter((v) => v.environment);
  return (
    <div className="space-y-1 text-[12px]">
      <label className="flex items-center gap-2">
        <span className="text-foreground">Runs in</span>
        <select className={cn(inputFull, 'w-56 py-1')} value={cur.data?.id ?? ''} onChange={(e) => assignEnvironment('agent', agentId, e.target.value || null).then(cur.reload).catch((x) => setError(orgErrorMessage(x)))} aria-label="Environment">
          <option value="">This Mac</option>
          {saved.map((v) => (
            <option key={v.environment!.id} value={v.environment!.id}>
              {v.name}
            </option>
          ))}
        </select>
      </label>
      {cur.data && <p className="text-[11px] text-muted-foreground">Runs on {cur.data.name}: its folder is copied there for each run and the changes come back here.</p>}
      <ErrorNote message={error} />
    </div>
  );
}

function ObservabilityCard({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => getObservability(orgId), [orgId]);
  const [form, setForm] = useState<ObservabilitySettings | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const f = form ?? saved.data;
  if (!f) return null;
  const set = (patch: Partial<ObservabilitySettings>) => setForm({ ...f, ...patch });
  const act = (p: Promise<unknown>, ok?: string) =>
    p
      .then((r) => {
        setError(null);
        setNote(ok ?? (typeof r === 'number' ? `The collector answered ${r}` : 'Saved'));
        saved.reload();
        setForm(null);
      })
      .catch((e) => setError(orgErrorMessage(e)));
  return (
    <Card title="Observability">
      <div className="p-4 space-y-2 text-[12px]">
        <p className="text-muted-foreground">Send your agents' own telemetry (Claude Code's metrics and events) to an OpenTelemetry collector. Each run is tagged with the company, agent and task.</p>
        <label className="flex items-center gap-2 text-foreground">
          <input type="checkbox" checked={f.enabled} onChange={(e) => set({ enabled: e.target.checked })} /> Export telemetry
        </label>
        <input className={inputFull} placeholder="https://otlp.example.com" value={f.endpoint} onChange={(e) => set({ endpoint: e.target.value })} aria-label="Endpoint" />
        <div className="flex gap-2">
          <select className={cn(inputFull, 'w-40')} value={f.protocol} onChange={(e) => set({ protocol: e.target.value as ObservabilitySettings['protocol'] })} aria-label="Protocol">
            <option value="httpProtobuf">http/protobuf</option>
            <option value="httpJson">http/json</option>
            <option value="grpc">grpc</option>
          </select>
          <input className={cn(inputFull, 'flex-1')} placeholder="Headers secret (e.g. OTLP_HEADERS)" value={f.headersSecret ?? ''} onChange={(e) => set({ headersSecret: e.target.value || null })} aria-label="Headers secret" />
        </div>
        <label className="flex items-center gap-2 text-muted-foreground">
          <input type="checkbox" checked={f.includePrompts} onChange={(e) => set({ includePrompts: e.target.checked })} /> Include the text of prompts
        </label>
        <div className="flex gap-2">
          <Button kind="primary" disabled={!form} onClick={() => act(setObservability(orgId, f))}>
            Save
          </Button>
          <Button kind="ghost" disabled={!!form || !f.enabled} onClick={() => act(testObservability(orgId))}>
            <FlaskConical size={12} /> Send a test event
          </Button>
        </div>
        {note && <p className="text-[11px] text-success">{note}</p>}
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}

function GuardCard({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => getGuardSettings(orgId), [orgId]);
  const events = useOrgData(() => guardEvents(orgId), [orgId]);
  const [samples, setSamples] = useState<[string, string[], boolean][] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const s = saved.data;
  if (!s) return null;
  const save = (patch: Partial<GuardSettings>) =>
    setGuardSettings(orgId, { ...s, ...patch })
      .then(saved.reload)
      .catch((e) => setError(orgErrorMessage(e)));
  return (
    <Card title="Prompt-injection guard">
      <div className="p-4 space-y-2 text-[12px]">
        <p className="text-muted-foreground">Text from outside (connected-app results, chat-channel messages) is checked before an agent reads it. It's a tripwire for obvious attempts, not a guarantee: agent permissions are still the real limit.</p>
        <div className="flex gap-2">
          {(['off', 'warn', 'block'] as const).map((m) => (
            <button key={m} onClick={() => save({ mode: m })} className={cn('px-3 py-1 rounded-md border', s.mode === m ? 'border-accent text-accent' : 'border-border text-muted-foreground')}>
              {m === 'off' ? 'Off' : m === 'warn' ? 'Warn the agent' : 'Withhold it'}
            </button>
          ))}
        </div>
        <label className="flex items-center gap-2 text-muted-foreground">
          <input type="checkbox" checked={s.useClassifier} onChange={(e) => save({ useClassifier: e.target.checked })} /> Ask the decision model to confirm before acting (Company settings → AI services)
        </label>
        <Button kind="ghost" onClick={() => testGuard().then(setSamples).catch((e) => setError(orgErrorMessage(e)))}>
          <FlaskConical size={12} /> Test with samples
        </Button>
        {samples?.map(([label, found, expect]) => (
          <p key={label} className="flex items-center gap-1.5 text-[11px]">
            {!found.length === !expect ? <CheckCircle2 size={11} className="text-success" /> : <XCircle size={11} className="text-error" />}
            {label}: {found.length ? found.join(', ') : 'clean'}
          </p>
        ))}
        <p className="text-foreground pt-1">Recent detections</p>
        {(events.data ?? []).length === 0 ? (
          <p className="text-muted-foreground">None.</p>
        ) : (
          <ul className="space-y-0.5 max-h-40 overflow-y-auto">
            {events.data!.map((e) => (
              <li key={e.id} className="text-[11px]">
                <span className={e.action === 'blocked' ? 'text-error' : e.action === 'warned' ? 'text-warning' : 'text-muted-foreground'}>{e.action}</span>
                <span className="text-muted-foreground">
                  {' '}
                  · {e.source} · {e.findings.join(', ')} · {ago(e.createdAt)}
                </span>
              </li>
            ))}
          </ul>
        )}
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}

function SandboxCard({ orgId }: { orgId: string }) {
  const saved = useOrgData(() => getSandboxSettings(orgId), [orgId]);
  const [error, setError] = useState<string | null>(null);
  const s = saved.data;
  if (!s) return null;
  return (
    <Card title="OS sandbox">
      <div className="p-4 space-y-2 text-[12px]">
        <p className="text-muted-foreground">Runs each agent's shell commands inside Claude Code's sandbox: changes stay in the task's folder, and network access goes through the sandbox. Kite still checks every tool call. Applies to Claude Code agents from their next run; other harnesses ignore it.</p>
        <label className="flex items-center gap-2 text-foreground">
          <input
            type="checkbox"
            checked={s.enabled}
            onChange={(e) =>
              setSandboxSettings(orgId, { enabled: e.target.checked })
                .then(saved.reload)
                .catch((err) => setError(orgErrorMessage(err)))
            }
          />{' '}
          Sandbox agents' shell commands
        </label>
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}

/** Settings → Agents: each harness on this Mac, verified version, install and sign-in hints. */
export function RuntimeSetupCard() {
  const rows = useOrgData(() => runtimeSetup(), []);
  return (
    <div className="space-y-2">
      <h3 className="text-[13px] font-semibold text-foreground">Agent harnesses</h3>
      <ErrorNote message={rows.error} />
      {(rows.data ?? []).map((r) => (
        <div key={r.provider} className="rounded-xl border border-border bg-surface/50 px-4 py-3 text-[12px] space-y-1">
          <p className="flex items-center gap-2 text-foreground">
            {r.installed ? <CheckCircle2 size={13} className="text-success" /> : <XCircle size={13} className="text-muted-foreground" />}
            {r.name}
            {r.version && <span className="text-muted-foreground font-mono">{r.version}</span>}
            {r.verified === false && <span className="text-warning text-[11px]">older than {r.minVersion}, which Kite was checked with</span>}
            {!r.adapterVerified && <span className="text-muted-foreground text-[11px]">· Kite's adapter for it isn't verified yet</span>}
          </p>
          {!r.installed && r.install && (
            <p className="text-[11px] text-muted-foreground">
              Install: <span className="font-mono text-foreground">{r.install}</span>, then sign in: <span className="font-mono text-foreground">{r.signIn}</span>
            </p>
          )}
          {r.path && <p className="text-[11px] text-muted-foreground font-mono truncate">{r.path}</p>}
        </div>
      ))}
    </div>
  );
}

/** Org → Runtime page. */
export function RuntimeSection({ orgId }: { orgId: string }) {
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Runtime</h1>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-4 max-w-4xl space-y-4">
        <EnvironmentsCard orgId={orgId} />
        <AccountPoolsCard orgId={orgId} />
        <ObservabilityCard orgId={orgId} />
        <GuardCard orgId={orgId} />
        <SandboxCard orgId={orgId} />
        <RuntimeSetupCard />
      </div>
    </div>
  );
}
