// Office page: the active company's agents as robots in a building. Rust
// (`rust_org_office`) decides each agent's room, state and slot from live
// runs, waiting tasks and the last few minutes of agent-to-agent Ledger
// events; this page draws it, refreshes on `org:changed` (and every 15 s, so
// a finished meeting ends), and shows a legend and the selected agent.

import { useEffect, useState } from 'react';
import { Building2, ExternalLink, MapPin, MessageSquare, ScrollText, X } from 'lucide-react';
import { Building, STATE_COLOR } from '../components/office/building';
import { useOrgData } from '../hooks/use-org-data';
import { listOrgs, officeView } from '../lib/org-api';
import { useAgentUiStore } from '../stores/agent-ui-store';
import { useAppStore } from '../stores/app-store';
import { useOrgUiStore } from '../stores/org-ui-store';
import type { OfficeAgent } from '../types/org';
import '../styles/office.css';

const REFRESH_MS = 15_000;

const LEGEND: { key: keyof typeof STATE_COLOR; label: string }[] = [
  { key: 'working', label: 'Working' },
  { key: 'moving', label: 'Moving' },
  { key: 'busy', label: 'Waiting on you' },
  { key: 'idle', label: 'Idle' },
  { key: 'paused', label: 'Paused' },
];

function Details({ agent, onClose }: { agent: OfficeAgent; onClose: () => void }) {
  const openTask = (id: string) => {
    useAppStore.getState().setActiveMode('org');
    useOrgUiStore.getState().openTask(id);
  };
  return (
    <section className="rounded-xl border border-border bg-background p-4 space-y-3 text-[12px]">
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <p className="text-[14px] font-semibold text-foreground truncate">{agent.name}</p>
          <p className="text-muted-foreground truncate">{agent.title ?? agent.role}</p>
        </div>
        <button onClick={onClose} aria-label="Close details" className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
          <X size={14} />
        </button>
      </div>
      <span
        className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[11px] font-medium"
        style={{ background: `${STATE_COLOR[agent.state]}26`, color: STATE_COLOR[agent.state] }}
      >
        <span className="w-1.5 h-1.5 rounded-full" style={{ background: STATE_COLOR[agent.state] }} />
        {agent.stateLabel}
      </span>
      <div>
        <p className="text-muted-foreground">Current task</p>
        {agent.task ? (
          <button onClick={() => openTask(agent.task!.id)} className="text-left text-foreground hover:underline">
            <span className="font-mono text-muted-foreground">{agent.task.identifier}</span> {agent.task.title}
            <span className="text-muted-foreground"> · {agent.task.statusLabel}</span>
          </button>
        ) : (
          <p className="text-foreground">Nothing assigned</p>
        )}
      </div>
      <p className="flex items-center gap-1.5 text-foreground">
        <MapPin size={12} className="text-muted-foreground" /> {agent.roomLabel}
        {agent.withName && <span className="text-muted-foreground"> with {agent.withName}</span>}
      </p>
      {agent.bubble && (
        <p className="flex gap-1.5 text-foreground">
          <MessageSquare size={12} className="mt-0.5 shrink-0 text-muted-foreground" /> “{agent.bubble}”
        </p>
      )}
      <div className="flex gap-2 pt-1">
        {agent.task && (
          <button onClick={() => openTask(agent.task!.id)} className="flex-1 flex items-center justify-center gap-1.5 rounded-lg border border-border py-1.5 hover:bg-surface-hover">
            <ExternalLink size={12} /> Open task
          </button>
        )}
        <button
          disabled={!agent.chatId}
          onClick={() => agent.chatId && useAgentUiStore.getState().openChat(agent.chatId)}
          className="flex-1 flex items-center justify-center gap-1.5 rounded-lg border border-border py-1.5 hover:bg-surface-hover disabled:opacity-40"
        >
          <ScrollText size={12} /> View logs
        </button>
      </div>
    </section>
  );
}

/** The Office page (rail → Office). */
export function OfficeView() {
  const orgId = useOrgUiStore((s) => s.activeOrgId);
  const orgs = useOrgData(() => listOrgs(), []);
  const office = useOrgData(() => (orgId ? officeView(orgId) : Promise.resolve(null)), [orgId]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const reload = office.reload;

  useEffect(() => {
    if (!orgId) return;
    const id = setInterval(reload, REFRESH_MS);
    return () => clearInterval(id);
  }, [orgId, reload]);

  const orgName = orgs.data?.find((o) => o.id === orgId)?.name ?? 'Company';
  const agents = office.data?.agents ?? [];
  const selected = agents.find((a) => a.id === selectedId) ?? null;

  if (!orgId) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
        <Building2 size={28} className="text-muted-foreground/50" />
        <p className="text-sm text-foreground">No company open</p>
        <button onClick={() => useAppStore.getState().setActiveMode('org')} className="text-[12px] text-accent hover:underline">
          Open Company to pick or create one
        </button>
      </div>
    );
  }

  return (
    <div className="flex h-full">
      <aside className="w-72 shrink-0 border-r border-border p-4 space-y-4 overflow-y-auto">
        <div>
          <p className="flex items-center gap-2 text-[15px] font-semibold text-foreground">
            <Building2 size={16} /> Agent Office
          </p>
          <p className="mt-1 text-[12px] text-muted-foreground">
            {orgName}'s agents at work. They walk to meet when one hands work to another, comments on its task or passes a case.
          </p>
        </div>
        <section className="space-y-1.5 text-[12px]">
          {LEGEND.map((l) => (
            <p key={l.key} className="flex items-center gap-2 text-foreground">
              <span className="w-2.5 h-2.5 rounded-full" style={{ background: STATE_COLOR[l.key] }} />
              {l.label}
            </p>
          ))}
          <p className="flex items-center gap-2 text-muted-foreground">
            <svg width="22" height="6" aria-hidden>
              <line x1="0" y1="3" x2="22" y2="3" stroke={STATE_COLOR.moving} strokeWidth="2" strokeDasharray="5 4" />
            </svg>
            Walking to another room
          </p>
        </section>
        {office.error && <p className="text-[12px] text-error">{office.error}</p>}
        {selected ? (
          <Details agent={selected} onClose={() => setSelectedId(null)} />
        ) : (
          <p className="text-[12px] text-muted-foreground">{agents.length === 0 ? 'No agents hired yet. Hire one in Company → Agents.' : 'Click an agent to see what it’s doing.'}</p>
        )}
      </aside>
      <div className="relative min-w-0 flex-1 p-4">
        {office.data && (
          <Building agents={agents} rooms={office.data.rooms} selectedId={selectedId} onSelect={setSelectedId} title={`${orgName} Building`} />
        )}
      </div>
    </div>
  );
}
