// First run (plan/v2 02-ux §2.4): find the agent CLI, pick a repo, watch the scan, hire a
// proposed team, set the first goal. Rust does each step and saves the position, so
// quitting resumes here; every step has Back and can be skipped.
// The first win (gap analysis 17): hiring with "Get a first win" ticked also starts one
// Shadow task, "Audit this repo for 3 quick wins"; the Goal step shows it live (Rust's
// `rust_org_first_win`), and leaving first run opens the Inbox when its result is in.

import { useEffect, useRef, useState } from 'react';
import { Building2, Check, Copy, FolderGit2, Loader2, Sparkles } from 'lucide-react';
import { cn } from '../../lib/cn';
import { listAccounts, listProviders, providerOptions, providerStatus } from '../../lib/agent-api';
import { useOrgData } from '../../hooks/use-org-data';
import { checkRepo, firstRunCreateOrg, firstRunHire, firstRunMove, firstRunProposal, firstRunSaveTeam, firstRunStart, firstWin, firstWinStart, listEnvironments, mapView, orgErrorMessage, scanMap } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Account, ModelOption, ProviderInfo, ProviderStatus } from '../../types/agent';
import type { AgentRole, FirstRunState, FirstRunStep, FirstWinView, MapView, ScanReport, StarterAgent } from '../../types/org';
import { Button, ErrorNote, formatMoney, inputCls, inputFull } from './ui';

/** Autonomy levels 0–3 with what each lets an agent do (policy gate in org-core). */
export const AUTONOMY: { value: number; label: string; hint: string }[] = [
  { value: 0, label: 'Shadow', hint: 'Reads and proposes; changes nothing' },
  { value: 1, label: 'Supervised', hint: 'Edits its own workspace; asks before commands and anything outbound' },
  { value: 2, label: 'Trusted', hint: 'Runs commands; asks before outbound actions' },
  { value: 3, label: 'Autonomous', hint: 'Acts freely within its budget' },
];

const STEPS: { step: FirstRunStep; label: string }[] = [
  { step: 'welcome', label: 'Welcome' },
  { step: 'repo', label: 'Repository' },
  { step: 'scan', label: 'Scan' },
  { step: 'staff', label: 'Team' },
  { step: 'goal', label: 'First goal' },
];

const ROLES: { value: AgentRole; label: string }[] = [
  { value: 'ceo', label: 'Chief of Staff' },
  { value: 'engineer', label: 'Engineer' },
  { value: 'security', label: 'Security' },
  { value: 'general', label: 'Integrations' },
  { value: 'cto', label: 'CTO' },
  { value: 'qa', label: 'QA' },
  { value: 'pm', label: 'Product' },
  { value: 'designer', label: 'Designer' },
];

const INSTALL = 'npm install -g @anthropic-ai/claude-code';
const RING = { unchecked: 'stroke-muted-foreground', ok: 'stroke-success', amber: 'stroke-warning', red: 'stroke-error' };
const PAD = 24;

/** The System layer, appearing part by part, with lines from the proposed team. */
function MiniMap({ view, team }: { view: MapView; team?: StarterAgent[] }) {
  if (view.nodes.length === 0) return null;
  const rowH = 90;
  const left = team ? -300 : 0;
  const xs = view.nodes.map((n) => n.x + view.cardW);
  const ys = [...view.nodes.map((n) => n.y + view.cardH), ...(team ?? []).map((_, i) => i * rowH + view.cardH)];
  const w = Math.max(...xs) - left + PAD * 2;
  const h = Math.max(...ys) + PAD * 2;
  return (
    <svg viewBox={`${left - PAD} ${-PAD} ${w} ${h}`} role="img" aria-label="Your system" className="w-full max-h-[420px]">
      {view.edges.map((e) => {
        const a = view.nodes.find((n) => n.key === e.fromKey);
        const b = view.nodes.find((n) => n.key === e.toKey);
        return a && b && <line key={`${e.fromKey}>${e.toKey}`} x1={a.x + view.cardW} y1={a.y + view.cardH / 2} x2={b.x} y2={b.y + view.cardH / 2} className="stroke-muted-foreground/60" />;
      })}
      {team?.flatMap((t, i) =>
        t.owns.map((id) => {
          const n = view.nodes.find((x) => x.id === id);
          return n && <line key={`${t.name}:${id}`} x1={left + view.cardW} y1={i * rowH + view.cardH / 2} x2={n.x} y2={n.y + view.cardH / 2} strokeDasharray="6 5" className="stroke-accent/60" />;
        }),
      )}
      {team?.map((t, i) => (
        <g key={t.title}>
          <rect x={left} y={i * rowH} width={view.cardW} height={view.cardH} rx={12} className="fill-surface stroke-border" />
          <text x={left + 16} y={i * rowH + 42} className="fill-foreground text-[13px] font-medium">{t.name}</text>
        </g>
      ))}
      {view.nodes.map((n, i) => (
        <g key={n.key} className="animate-slide-in" style={{ animationDelay: `${i * 120}ms`, animationFillMode: 'both' }}>
          <rect x={n.x} y={n.y} width={view.cardW} height={view.cardH} rx={12} className="fill-surface stroke-border" />
          <circle cx={n.x + 20} cy={n.y + 28} r={6} fill="none" strokeWidth={2} className={RING[n.health]} />
          <text x={n.x + 36} y={n.y + 32} className="fill-foreground text-[13px] font-medium">{n.label.length > 24 ? `${n.label.slice(0, 23)}…` : n.label}</text>
          <text x={n.x + 16} y={n.y + 54} className="fill-muted-foreground text-[11px]">{n.tech}{n.openFindings ? ` · ${n.openFindings} ${n.openFindings === 1 ? 'problem' : 'problems'}` : ''}</text>
        </g>
      ))}
    </svg>
  );
}

function Welcome({ next }: { next: () => void }) {
  const [status, setStatus] = useState<ProviderStatus | null>(null);
  const [copied, setCopied] = useState(false);
  const check = (refresh: boolean) => providerStatus(refresh).then(setStatus).catch(() => setStatus({ id: 'claude', installed: false, path: null, version: null, hint: null }));
  useEffect(() => {
    void check(false);
  }, []);
  return (
    <div className="space-y-4">
      <div className="w-10 h-10 rounded-xl bg-accent-subtle text-accent flex items-center justify-center"><Building2 size={20} /></div>
      <h1 className="text-[20px] font-semibold text-foreground">Kite runs your AI team on this Mac</h1>
      <p className="text-[13px] text-muted-foreground leading-relaxed">You're the Board: you set goals, approve anything risky and set budgets. Agents use your own Claude login, and each works in its own copy of your code.</p>
      {status?.installed ? (
        <p className="flex items-center gap-2 text-[13px] text-foreground"><Check size={14} className="text-success" /> Claude Code {status.version ?? ''} found</p>
      ) : status ? (
        <div className="rounded-lg border border-border p-3 space-y-2 text-[12px]">
          <p className="text-foreground">Agents need Claude Code, and it isn't installed yet. In a terminal, run:</p>
          <div className="flex items-center gap-2">
            <code className="flex-1 font-mono text-[11px] text-foreground">{INSTALL}</code>
            <Button onClick={() => navigator.clipboard.writeText(INSTALL).then(() => setCopied(true)).catch(() => {})}>{copied ? <Check size={12} /> : <Copy size={12} />} {copied ? 'Copied' : 'Copy'}</Button>
            <Button kind="ghost" onClick={() => void check(true)}>Check again</Button>
          </div>
        </div>
      ) : (
        <p className="flex items-center gap-2 text-[12px] text-muted-foreground"><Loader2 size={12} className="animate-spin" /> Looking for Claude Code…</p>
      )}
      <Button kind="primary" onClick={next}>Get started</Button>
    </div>
  );
}

function RepoStep({ state, onState, back }: { state: FirstRunState; onState: (s: Promise<FirstRunState>) => void; back: () => void }) {
  const [repo, setRepo] = useState<string | null>(state.repoPath);
  const [name, setName] = useState(state.repoPath?.split('/').filter(Boolean).pop() ?? '');
  const [error, setError] = useState<string | null>(null);
  const pick = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({ directory: true, multiple: false, title: 'Choose the repository your agents work on' });
    if (typeof picked !== 'string') return;
    try {
      await checkRepo(picked);
      setError(null);
      setRepo(picked);
      if (!name.trim()) setName(picked.split('/').filter(Boolean).pop() ?? '');
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <form onSubmit={(e) => { e.preventDefault(); onState(firstRunCreateOrg(name, repo)); }} className="space-y-4">
      <h1 className="text-[20px] font-semibold text-foreground">What are you building?</h1>
      <p className="text-[13px] text-muted-foreground">Pick its repository and Kite will map it. Agents edit separate copies, and you merge after review.</p>
      <div className="flex items-center gap-2">
        <Button type="button" onClick={() => pick().catch((e) => setError(String(e)))}><FolderGit2 size={13} /> {repo ? 'Change repository' : 'Choose repository'}</Button>
        {repo && <Button type="button" kind="ghost" onClick={() => setRepo(null)}>No repository yet</Button>}
        <span className="text-[11px] text-muted-foreground truncate" title={repo ?? undefined}>{repo ?? 'Optional: you can start with just a goal.'}</span>
      </div>
      <label className="block space-y-1">
        <span className="text-[12px] text-foreground">Company name</span>
        <input autoFocus className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="Northwind Labs" disabled={Boolean(state.orgId)} />
      </label>
      <ErrorNote message={error} />
      <div className="flex gap-2">
        <Button type="button" kind="ghost" onClick={back}>Back</Button>
        <Button kind="primary" type="submit" disabled={!name.trim()}>Continue</Button>
      </div>
    </form>
  );
}

function ScanStep({ orgId, next, back }: { orgId: string; next: () => void; back: () => void }) {
  const view = useOrgData(() => mapView(orgId), [orgId]);
  const [report, setReport] = useState<ScanReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    scanMap(orgId).then((r) => { setReport(r); view.reload(); }).catch((e) => setError(orgErrorMessage(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [orgId]);
  const parts = view.data?.nodes.length ?? 0;
  return (
    <div className="space-y-4">
      <h1 className="text-[20px] font-semibold text-foreground">{report ? 'Your system' : 'Reading your code…'}</h1>
      {!report && !error && <p className="flex items-center gap-2 text-[12px] text-muted-foreground"><Loader2 size={12} className="animate-spin" /> This stays on this Mac, in Kite's own folder, not your repository.</p>}
      {report && (
        <p className="text-[13px] text-muted-foreground">
          {parts ? `Found ${parts} ${parts === 1 ? 'part' : 'parts'}. ` : "Kite didn't recognize this stack yet, so the map is empty. You can still hire a team. "}
          {report.newRed ? `${report.newRed} serious ${report.newRed === 1 ? 'problem' : 'problems'}. ` : ''}{report.newAmber ? `${report.newAmber} worth a look.` : ''}
        </p>
      )}
      {report?.problems.map((p) => <p key={p} className="text-[12px] text-warning">{p}</p>)}
      <ErrorNote message={error} />
      {report && view.data && <MiniMap view={view.data} />}
      <div className="flex gap-2">
        <Button kind="ghost" onClick={back}>Back</Button>
        <Button kind="primary" onClick={next} disabled={!report && !error}>Continue</Button>
      </div>
    </div>
  );
}

/** Models one harness offers; the list is per provider, so each row owns one. */
function ModelSelect({ provider, value, onChange }: { provider: string; value: string | null; onChange: (m: string | null) => void }) {
  const [models, setModels] = useState<ModelOption[]>([]);
  useEffect(() => {
    providerOptions(provider).then((o) => setModels(o.models)).catch(() => setModels([]));
  }, [provider]);
  return (
    <select className={cn(inputCls, 'w-40')} value={value ?? ''} onChange={(e) => onChange(e.target.value || null)} aria-label="Model">
      <option value="">{provider} default</option>
      {models.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
    </select>
  );
}

function StaffStep({ state, orgId, onState, back, next, onWinError }: { state: FirstRunState; orgId: string; onState: (s: Promise<FirstRunState>) => void; back: () => void; next: () => void; onWinError: (e: string | null) => void }) {
  const proposal = useOrgData(() => firstRunProposal(orgId), [orgId]);
  const view = useOrgData(() => mapView(orgId), [orgId]);
  const accounts = useOrgData(() => listAccounts(), []);
  const envs = useOrgData(() => listEnvironments(orgId), [orgId]);
  const [harnesses, setHarnesses] = useState<ProviderInfo[]>([]);
  useEffect(() => {
    listProviders().then(setHarnesses).catch(() => setHarnesses([]));
  }, []);
  const [team, setTeam] = useState<StarterAgent[] | null>(null);
  const [off, setOff] = useState<string[]>([]);
  // The first win is proposed whenever there's code to read; it starts with the hire.
  const [win, setWin] = useState(true);
  useEffect(() => {
    if (!team && proposal.data) {
      const source = state.team.length ? state.team : proposal.data.agents;
      setTeam(source.map((a) => ({ ...a, provider: a.provider || 'claude' })));
    }
  }, [proposal.data, state.team, team]);
  const harnessOptions = harnesses.filter((h) => h.verified).map((h) => ({ id: h.id, name: h.name }));
  const chosen = (team ?? []).filter((a) => !off.includes(a.title));
  const change = (i: number, patch: Partial<StarterAgent>) => setTeam((t) => t?.map((a, n) => (n === i ? { ...a, ...patch } : a)) ?? null);
  // Back and Continue save the edited team first, so a reload resumes these
  // choices rather than the original proposal.
  const saveThen = async (go: () => void) => {
    if (team) {
      try {
        await firstRunSaveTeam(orgId, team);
      } catch {
        // A failed draft save must not trap the Board in this step.
      }
    }
    go();
  };
  return (
    <div className="space-y-4">
      <h1 className="text-[20px] font-semibold text-foreground">Staff this company</h1>
      <p className="text-[13px] text-muted-foreground">A team for what the scan found. Change anything. They all start paused, so nothing runs yet.</p>
      <ErrorNote message={proposal.error} />
      <div className="space-y-2">
        {team?.map((a, i) => (
          <div key={a.title} className="rounded-lg border border-border/60 p-2 space-y-2">
            <div className="flex items-center gap-2">
              <input type="checkbox" checked={!off.includes(a.title)} disabled={a.lead} onChange={(e) => setOff((o) => (e.target.checked ? o.filter((t) => t !== a.title) : [...o, a.title]))} aria-label={`Hire ${a.name}`} />
              <input className={cn(inputCls, 'flex-1')} value={a.name} onChange={(e) => change(i, { name: e.target.value })} aria-label="Name" />
              <select className={cn(inputCls, 'w-36')} value={a.role} onChange={(e) => change(i, { role: e.target.value as AgentRole })} aria-label={`${a.name}'s role`}>
                {ROLES.map((r) => <option key={r.value} value={r.value}>{r.label}</option>)}
              </select>
              <label className="flex items-center gap-1 text-[12px] text-muted-foreground">
                $<input type="number" min={1} className={cn(inputCls, 'w-16')} value={a.monthlyBudget / 1_000_000} onChange={(e) => change(i, { monthlyBudget: Math.max(0, Math.round(Number(e.target.value) * 1_000_000)) })} aria-label={`${a.name}'s monthly budget in dollars`} />
                /mo
              </label>
            </div>
            <div className="flex flex-wrap items-center gap-2 pl-6 text-[11px] text-muted-foreground">
              <select className={cn(inputCls, 'w-32')} value={a.provider} onChange={(e) => change(i, { provider: e.target.value, model: null, accountId: null })} aria-label={`${a.name}'s harness`}>
                {!harnessOptions.some((h) => h.id === a.provider) && <option value={a.provider}>{a.provider}</option>}
                {harnessOptions.map((h) => <option key={h.id} value={h.id}>{h.name}</option>)}
              </select>
              <ModelSelect provider={a.provider} value={a.model} onChange={(model) => change(i, { model })} />
              <select className={cn(inputCls, 'w-40')} value={a.accountId ?? ''} onChange={(e) => change(i, { accountId: e.target.value || null })} aria-label={`${a.name}'s account`}>
                <option value="">Default login</option>
                {(accounts.data ?? []).filter((x: Account) => x.provider === a.provider).map((x) => <option key={x.id} value={x.id}>{x.label}{x.loggedIn ? '' : ' (signed out)'}</option>)}
              </select>
              <select className={cn(inputCls, 'w-40')} value={a.environmentId ?? ''} onChange={(e) => change(i, { environmentId: e.target.value || null })} aria-label={`${a.name}'s environment`}>
                {(envs.data ?? []).map((v) => <option key={v.environment?.id ?? 'local'} value={v.environment?.id ?? ''}>{v.name}</option>)}
              </select>
            </div>
          </div>
        ))}
      </div>
      {view.data && team && <MiniMap view={view.data} team={chosen} />}
      {!state.hired && state.repoPath && (
        <label className="flex items-start gap-2 rounded-lg border border-accent/30 bg-accent/5 p-3 text-[12px]">
          <input type="checkbox" className="mt-0.5" checked={win} onChange={(e) => setWin(e.target.checked)} aria-label="Get a first win" />
          <span>
            <span className="font-medium text-foreground">Get a first win now</span>
            <span className="block text-muted-foreground">Your lead audits this repo for 3 quick wins in Shadow mode: it only reads, changes nothing, and is paused again when it's done. The result lands in your Inbox in a few minutes.</span>
          </span>
        </label>
      )}
      <div className="flex gap-2">
        <Button kind="ghost" onClick={() => void saveThen(back)}>Back</Button>
        {state.hired ? (
          <Button kind="primary" onClick={() => void saveThen(next)}>Continue</Button>
        ) : (
          <>
            <Button
              kind="primary"
              disabled={!team}
              onClick={() =>
                onState(
                  firstRunHire(orgId, chosen).then(async (hired) => {
                    // A first win that can't start leaves the hire in place; the Goal step offers it again with the reason.
                    if (win && state.repoPath) onWinError(await firstWinStart(orgId).then(() => null, (e) => orgErrorMessage(e)));
                    return hired;
                  }),
                )
              }
            >
              Hire {chosen.length} {chosen.length === 1 ? 'agent' : 'agents'}{win && state.repoPath ? ' and start' : ''}
            </Button>
            <Button kind="ghost" onClick={() => void saveThen(next)}>Skip</Button>
          </>
        )}
      </div>
    </div>
  );
}

/** Live "1m 20s" since a start time. */
function Since({ at }: { at: string }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const secs = Math.max(0, Math.floor((Date.now() - new Date(at).getTime()) / 1000));
  return <span className="tabular-nums">{secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${secs % 60}s`}</span>;
}

/** The first win on the Goal step: proposal, live run, or the result's preview. Words come from Rust. */
function FirstWinCard({ view, error, onStart }: { view: FirstWinView; error: string | null; onStart: () => void }) {
  if (view.phase === 'unavailable') return null;
  const ready = view.phase === 'ready';
  return (
    <section className={cn('rounded-xl border px-4 py-3 space-y-2', ready ? 'border-success/40 bg-success/5' : 'border-accent/30 bg-accent/5')} aria-label="First win" aria-live="polite">
      <div className="flex items-center gap-2">
        {view.phase === 'running' ? <Loader2 size={14} className="animate-spin text-accent" /> : ready ? <Check size={14} className="text-success" /> : <Sparkles size={14} className="text-accent" />}
        <p className="text-[11px] uppercase tracking-[0.08em] text-muted-foreground">First win</p>
        <p className="text-[13px] font-medium text-foreground">{view.title}</p>
        {view.phase === 'running' && view.startedAt && <span className="ml-auto text-[11px] text-muted-foreground"><Since at={view.startedAt} /></span>}
      </div>
      <p className="text-[12px] text-muted-foreground">{view.note}</p>
      {ready && view.preview && (
        <div className="max-h-48 overflow-y-auto whitespace-pre-wrap rounded-lg border border-border/60 bg-background/60 p-3 text-[12px] text-foreground">{view.preview}</div>
      )}
      <ErrorNote message={error} />
      {(view.phase === 'proposed' || view.phase === 'failed') && (
        <Button kind="primary" onClick={onStart}>{view.phase === 'failed' ? 'Try again' : 'Start first win'} · about {formatMoney(view.estimate)}</Button>
      )}
    </section>
  );
}

function GoalStep({ orgId, back, next, onStarted, winError }: { orgId: string; back: () => void; next: () => void; onStarted: (winReady: boolean) => void; winError: string | null }) {
  const win = useOrgData(() => firstWin(orgId), [orgId]);
  const [startError, setStartError] = useState<string | null>(null);
  const startWin = () => {
    setStartError(null);
    firstWinStart(orgId).then(win.reload).catch((e) => setStartError(orgErrorMessage(e)));
  };
  const winReady = win.data?.phase === 'ready';
  const proposal = useOrgData(() => firstRunProposal(orgId), [orgId]);
  const [goal, setGoal] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const text = goal ?? proposal.data?.goal ?? '';
  const start = (e: React.FormEvent) => {
    e.preventDefault();
    const starters = (proposal.data?.agents ?? []).filter((a) => a.startFirst).map((a) => a.name);
    firstRunStart(orgId, text, starters).then(() => onStarted(winReady)).catch((err) => setError(orgErrorMessage(err)));
  };
  return (
    <form onSubmit={start} className="space-y-4">
      {win.data && <FirstWinCard view={win.data} error={startError ?? winError} onStart={startWin} />}
      <h1 className="text-[20px] font-semibold text-foreground">What should your team do first?</h1>
      <p className="text-[13px] text-muted-foreground">Your Chief of Staff turns this into a plan and sends it to your Inbox. No other work starts until you approve it.</p>
      <input autoFocus className={inputFull} value={text} onChange={(e) => setGoal(e.target.value)} placeholder="Launch the paid plan" aria-label="First goal" />
      <ErrorNote message={error ?? proposal.error} />
      <p className="text-[11px] text-muted-foreground">Start resumes your Chief of Staff and Security. Everyone else stays paused until you resume them.</p>
      <div className="flex gap-2">
        <Button type="button" kind="ghost" onClick={back}>Back</Button>
        <Button kind="primary" type="submit" disabled={!text.trim()}>Start</Button>
        <Button
          type="button"
          kind="ghost"
          onClick={() => {
            next();
            if (winReady) onStarted(true);
          }}
        >
          Skip for now
        </Button>
      </div>
    </form>
  );
}

/** The first-run wizard, from the saved position. `state` is `null` only while Rust has none to give. */
export function FirstRun({ state, onChanged }: { state: FirstRunState | null; onChanged: () => void }) {
  const { setActiveOrg, setSection, openInbox } = useOrgUiStore();
  const [error, setError] = useState<string | null>(null);
  // Why the first win didn't start with the hire, shown on the Goal step's card.
  const [winError, setWinError] = useState<string | null>(null);
  const apply = (p: Promise<FirstRunState>) =>
    p
      .then((s) => {
        setError(null);
        if (s.orgId) setActiveOrg(s.orgId);
        onChanged();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  const back = () => void apply(firstRunMove(false));
  const next = () => void apply(firstRunMove(true));
  const step = state?.step ?? 'welcome';
  const orgId = state?.orgId ?? null;
  const at = STEPS.findIndex((s) => s.step === step);
  return (
    <div className="flex-1 overflow-y-auto">
      <div className="max-w-3xl mx-auto px-6 py-10 space-y-6">
        <ol className="flex items-center gap-3 text-[11px]" aria-label="Setup steps">
          {STEPS.filter((s) => s.step !== 'scan' || state?.repoPath || at < 2).map((s) => (
            <li key={s.step} aria-current={s.step === step ? 'step' : undefined} className={s.step === step ? 'text-foreground font-medium' : 'text-muted-foreground'}>{s.label}</li>
          ))}
        </ol>
        <ErrorNote message={error} />
        {step === 'welcome' && <Welcome next={next} />}
        {step === 'repo' && state && <RepoStep state={state} onState={(p) => void apply(p)} back={back} />}
        {step === 'scan' && orgId && <ScanStep orgId={orgId} next={next} back={back} />}
        {step === 'staff' && orgId && state && <StaffStep state={state} orgId={orgId} onState={(p) => void apply(p)} back={back} next={next} onWinError={setWinError} />}
        {step === 'goal' && orgId && (
          <GoalStep
            orgId={orgId}
            back={back}
            next={next}
            winError={winError}
            onStarted={(winReady) => {
              // The first win's result is waiting: leave first run on it, in the Inbox.
              if (winReady) openInbox({ tab: 'mine' });
              else setSection('dashboard');
              onChanged();
            }}
          />
        )}
      </div>
    </div>
  );
}
