// Agents → Teams (discovery, preview, install, configuration):
// browse Kite's built-in teams, inspect each agent, choose who the team
// reports to and each agent's model, read the preview, install, then check
// every new agent's setup. Rust builds the catalog, the plan and the checks
// (`rust_org_team_catalog`, `rust_org_preview_team`, `rust_org_install_team`,
// `rust_org_team_setup`); this is the form.

import { useEffect, useState } from 'react';
import { CheckCircle2, ChevronDown, ChevronRight, Users, X, XCircle } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { installTeam, listAgents, orgErrorMessage, previewTeam, teamCatalog, teamDetail, teamSetup } from '../../lib/org-api';
import type { AgentReadiness, TeamDetail, TeamInstall, TeamOptions, TeamPreview } from '../../types/org';
import { Button, ErrorNote, inputFull } from './ui';

const ACTION_CLS: Record<string, string> = { create: 'text-success', rename: 'text-warning', skip: 'text-muted-foreground' };

function Setup({ checks }: { checks: AgentReadiness[] }) {
  return (
    <ul className="space-y-2">
      {checks.map((c) => (
        <li key={c.agentId} className="text-[12px]">
          <p className={cn('flex items-center gap-1.5', c.check.ok ? 'text-success' : 'text-warning')}>
            {c.check.ok ? <CheckCircle2 size={12} /> : <XCircle size={12} />} {c.name}
          </p>
          <ul className="pl-5 space-y-0.5">
            {c.check.steps.map((s) => (
              <li key={s.label} className="text-[11px] text-muted-foreground">
                <span className={s.ok ? 'text-success' : 'text-error'}>{s.ok ? '✓' : '✗'}</span> {s.label}: {s.detail}
              </li>
            ))}
          </ul>
        </li>
      ))}
    </ul>
  );
}

function Install({ orgId, slug, onClose }: { orgId: string; slug: string; onClose: () => void }) {
  const [detail, setDetail] = useState<TeamDetail | null>(null);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [reportsTo, setReportsTo] = useState('');
  const [models, setModels] = useState<Record<string, string>>({});
  const [openAgent, setOpenAgent] = useState<string | null>(null);
  const [preview, setPreview] = useState<TeamPreview | null>(null);
  const [done, setDone] = useState<TeamInstall | null>(null);
  const [checks, setChecks] = useState<AgentReadiness[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    teamDetail(slug).then(setDetail).catch((e) => setError(orgErrorMessage(e)));
  }, [slug]);
  const options: TeamOptions = {
    reportsTo: reportsTo || null,
    agents: Object.fromEntries(Object.entries(models).map(([k, m]) => [k, { model: m }])),
  };
  const key = JSON.stringify(options);
  useEffect(() => {
    if (done) return;
    previewTeam(orgId, slug, options)
      .then((p) => {
        setPreview(p);
        setError(null);
      })
      .catch((e) => setError(orgErrorMessage(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [orgId, slug, key, done]);

  const install = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await installTeam(orgId, slug, options);
      setDone(r);
      setChecks(await teamSetup(r.agentIds));
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const recheck = () => done && teamSetup(done.agentIds).then(setChecks).catch((e) => setError(orgErrorMessage(e)));
  const live = (agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval');

  if (!detail) return <ErrorNote message={error} />;
  return (
    <div className="space-y-3 text-[12px]">
      {!done && (
        <>
          <ul className="space-y-1">
            {detail.members.map((m) => (
              <li key={m.key} className="rounded-lg border border-border">
                <div className="flex items-center gap-2 px-3 py-2">
                  <button onClick={() => setOpenAgent(openAgent === m.key ? null : m.key)} aria-label={`${openAgent === m.key ? 'Hide' : 'Show'} ${m.name}`} className="text-muted-foreground">
                    {openAgent === m.key ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                  </button>
                  <span className="flex-1 min-w-0">
                    <span className="text-foreground">{m.name}</span>
                    <span className="text-muted-foreground">
                      {' '}
                      · {m.role} · {m.reportsTo ? `reports to ${m.reportsTo}` : 'leads the team'}
                    </span>
                  </span>
                  <input className={cn(inputFull, 'w-40 py-1')} placeholder={`model (${m.provider} default)`} value={models[m.key] ?? ''} onChange={(e) => setModels((x) => ({ ...x, [m.key]: e.target.value }))} aria-label={`Model for ${m.name}`} />
                </div>
                {openAgent === m.key && (
                  <div className="px-9 pb-2 space-y-1 text-muted-foreground">
                    {m.capabilities && <p>{m.capabilities}</p>}
                    <pre className="whitespace-pre-wrap rounded bg-muted/40 p-2 text-[11px] text-foreground">{m.instructions}</pre>
                  </div>
                )}
              </li>
            ))}
          </ul>
          <label className="flex items-center gap-2">
            <span className="text-muted-foreground">{detail.members[0]?.name ?? 'The manager'} reports to</span>
            <select className={cn(inputFull, 'w-56 py-1')} value={reportsTo} onChange={(e) => setReportsTo(e.target.value)} aria-label="Reports to">
              <option value="">the Board</option>
              {live.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </select>
          </label>
          {preview && (
            <div className="space-y-1">
              <p className="text-foreground">Installing creates:</p>
              <ul className="rounded-lg border border-border divide-y divide-border">
                {preview.plan.items.map((i) => (
                  <li key={`${i.kind}:${i.key}`} className="flex items-center gap-2 px-3 py-1.5">
                    <span className="w-14 text-muted-foreground">{i.kind}</span>
                    <span className="flex-1 truncate text-foreground">
                      {i.name}
                      {i.note && <span className="text-muted-foreground"> · {i.note}</span>}
                    </span>
                    <span className={cn('text-[11px]', ACTION_CLS[i.action])}>{i.action === 'rename' ? `as ${i.to}` : 'new'}</span>
                  </li>
                ))}
              </ul>
              {preview.plan.notes.map((n) => (
                <p key={n} className="text-[11px] text-muted-foreground">
                  {n}
                </p>
              ))}
            </div>
          )}
        </>
      )}
      {done && (
        <div className="space-y-2">
          <p className="text-success">Installed {done.agentIds.length} agents, paused. Check each can run, then resume them on the Agents page.</p>
          {done.report.notes.map((n) => (
            <p key={n} className="text-[11px] text-muted-foreground">
              {n}
            </p>
          ))}
          {checks && <Setup checks={checks} />}
          <Button kind="secondary" onClick={recheck}>
            Check again
          </Button>
        </div>
      )}
      <ErrorNote message={error} />
      <div className="flex gap-2">
        {!done && (
          <Button kind="primary" disabled={busy || !preview} onClick={install}>
            Install team
          </Button>
        )}
        <Button kind="ghost" onClick={onClose}>
          {done ? 'Done' : 'Cancel'}
        </Button>
      </div>
    </div>
  );
}

/** The team catalog, with preview, install and setup checks. */
export function TeamsPanel({ orgId, onClose }: { orgId: string; onClose: () => void }) {
  const teams = useOrgData(() => teamCatalog(), []);
  const [open, setOpen] = useState<string | null>(null);
  return (
    <section aria-label="Teams" className="rounded-xl border border-border bg-surface/50 p-4 space-y-3">
      <div className="flex items-center justify-between">
        <p className="text-[13px] font-semibold text-foreground">Teams</p>
        <button aria-label="Close teams" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>
      <p className="text-[12px] text-muted-foreground">A team adds several agents at once, with their project and weekly routine. They start paused with schedules off, and nothing is granted.</p>
      <ErrorNote message={teams.error} />
      {(teams.data ?? []).map((t) => (
        <article key={t.slug} className="rounded-lg border border-border p-3 space-y-2">
          <div className="flex items-start gap-3">
            <Users size={14} className="mt-0.5 text-muted-foreground shrink-0" />
            <div className="flex-1 min-w-0">
              <p className="text-[13px] font-medium text-foreground">
                {t.name} <span className="text-[11px] text-muted-foreground font-normal">· {t.category}</span>
              </p>
              <p className="text-[12px] text-muted-foreground">{t.description}</p>
              <p className="text-[11px] text-muted-foreground">
                {t.agents.join(', ')}
                {t.routines.length > 0 && ` · ${t.routines.join(', ')}`}
                {t.skills.length > 0 && ` · skills: ${t.skills.join(', ')}`}
              </p>
            </div>
            <Button aria-expanded={open === t.slug} onClick={() => setOpen(open === t.slug ? null : t.slug)}>
              {open === t.slug ? 'Close' : 'Preview'}
            </Button>
          </div>
          {open === t.slug && <Install orgId={orgId} slug={t.slug} onClose={() => setOpen(null)} />}
        </article>
      ))}
    </section>
  );
}
