// Agents → Templates: Support, Growth and Ops. Preview what a template adds, edit it, install
// it, then follow the steps Rust says are left. Installing starts nothing and grants nothing.

import { useState } from 'react';
import { Check, Circle, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { installTemplate, listTemplates, orgErrorMessage } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { SetupStep, TemplateView } from '../../types/org';
import { Button, ErrorNote, inputFull } from './ui';

function SetupSteps({ template }: { template: TemplateView }) {
  const { setSection, openAgent } = useOrgUiStore();
  const install = template.install!;
  const go = (step: SetupStep) => (step.target === 'agent' ? openAgent(install.agentId) : setSection(step.target));
  return (
    <div className="space-y-2">
      <p className="text-[12px] font-medium text-foreground">{install.ready ? `${install.agentName} is set up` : `What's left for ${install.agentName}`}</p>
      <ul className="space-y-1">
        {install.steps.map((step) => (
          <li key={step.label} className="flex items-center gap-2 text-[12px]">
            {step.done ? <Check size={13} aria-hidden className="text-success shrink-0" /> : <Circle size={13} aria-hidden className="text-muted-foreground shrink-0" />}
            <span className={step.done ? 'text-muted-foreground' : 'text-foreground'}>
              {step.label}
              {step.done ? ' (done)' : ''}
              {step.required ? '' : ' (optional)'}
            </span>
            {!step.done && (
              <Button className="ml-auto py-0.5" onClick={() => go(step)}>
                Open
              </Button>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function Preview({ orgId, template, onClose }: { orgId: string; template: TemplateView; onClose: () => void }) {
  const [agentName, setAgentName] = useState(template.agentName);
  const [dollars, setDollars] = useState(template.monthlyBudget / 1_000_000);
  const [instructions, setInstructions] = useState(template.instructions);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const resuming = template.install?.finished === false;

  const install = async () => {
    setBusy(true);
    setError(null);
    try {
      await installTemplate(orgId, template.id, { agentName, instructions, monthlyBudget: Math.round(dollars * 1_000_000) });
      onClose();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-3 border-t border-border pt-3">
      <div className="grid grid-cols-2 gap-3">
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Agent name</span>
          <input className={inputFull} value={agentName} disabled={resuming} onChange={(e) => setAgentName(e.target.value)} />
        </label>
        <label className="space-y-1">
          <span className="text-[11px] text-muted-foreground">Monthly budget ($)</span>
          <input className={inputFull} type="number" min={1} value={dollars} onChange={(e) => setDollars(Number(e.target.value))} />
        </label>
      </div>
      <label className="block space-y-1">
        <span className="text-[11px] text-muted-foreground">{template.customerFacing ? 'Instructions and approved replies' : 'Instructions'}</span>
        <textarea className={`${inputFull} h-56 font-mono text-[12px] leading-relaxed`} value={instructions} disabled={resuming} onChange={(e) => setInstructions(e.target.value)} />
      </label>
      {template.customerFacing && <p className="text-[11px] text-muted-foreground">Check these replies before you install: they're what this agent will answer customers with. You'll also approve each email before it's sent.</p>}

      <div className="grid grid-cols-2 gap-4 text-[12px]">
        <div className="space-y-1">
          <p className="font-medium text-foreground">Apps it works with</p>
          {template.apps.map((a) => (
            <p key={a.toolkit} className="text-muted-foreground">
              {a.label}
              {a.required ? '' : ' (optional)'}: {a.why}
            </p>
          ))}
        </div>
        <div className="space-y-1">
          <p className="font-medium text-foreground">Repeat work</p>
          {template.routines.map((r) => (
            <p key={r.title} className="text-muted-foreground">
              {r.title}: {r.schedule}, once you turn it on
            </p>
          ))}
        </div>
      </div>

      {template.askActions.length > 0 && <p className="text-[12px] text-muted-foreground">Always asks you first: <span className="font-mono text-[11px]">{template.askActions.join(', ')}</span></p>}
      <p className="text-[12px] text-muted-foreground">Installing starts nothing and costs nothing. The agent starts paused, its schedule stays off, and you choose which apps it can use.</p>
      <ErrorNote message={error} />
      <Button kind="primary" disabled={busy} onClick={install}>
        {resuming ? 'Finish installing' : `Install ${template.name}`}
      </Button>
    </div>
  );
}

/** The template catalog: preview and install, then what's left to set up. */
export function TemplatesPanel({ orgId, onClose }: { orgId: string; onClose: () => void }) {
  const templates = useOrgData(() => listTemplates(orgId), [orgId]);
  const [open, setOpen] = useState<string | null>(null);

  return (
    <section aria-label="Templates" className="rounded-xl border border-border bg-surface/50 p-4 space-y-3">
      <div className="flex items-center justify-between">
        <p className="text-[13px] font-semibold text-foreground">Templates</p>
        <button aria-label="Close templates" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>
      <ErrorNote message={templates.error} />
      {(templates.data ?? []).map((t) => (
        <article key={t.id} className="rounded-lg border border-border p-3 space-y-3">
          <div className="flex items-start gap-3">
            <div className="min-w-0">
              <p className="text-[13px] font-medium text-foreground">{t.name}</p>
              <p className="text-[12px] text-muted-foreground">{t.summary}</p>
            </div>
            {(!t.install || !t.install.finished) && (
              <Button className="ml-auto" aria-expanded={open === t.id} onClick={() => setOpen(open === t.id ? null : t.id)}>
                {open === t.id ? 'Close' : t.install ? 'Finish' : 'Preview'}
              </Button>
            )}
          </div>
          {t.install?.finished && <SetupSteps template={t} />}
          {open === t.id && (!t.install || !t.install.finished) && <Preview orgId={orgId} template={t} onClose={() => setOpen(null)} />}
        </article>
      ))}
    </section>
  );
}
