// Org → Connectors → Gateways: profiles are
// named lists of app actions; a gateway shares one profile with an outside MCP
// client (e.g. Claude Desktop) through `kite gateway serve`. Add clients (copy
// the config), revoke them, turn a gateway off, and read its activity. Rust
// checks the action list, the Connectors settings and every call
// (`rust_org_save_tool_profile`, `rust_org_create_gateway`, `rust_org_gateway_client`, …).

import { useState } from 'react';
import { Copy, Plus, Trash2 } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  addGatewayClient,
  cliRevoke,
  createGateway,
  deleteGateway,
  deleteToolProfile,
  gatewayActivity,
  gatewayClients,
  listGateways,
  orgErrorMessage,
  saveToolProfile,
  setGatewayEnabled,
  toolProfiles,
} from '../../lib/org-api';
import type { AssistantConnected, ToolGateway } from '../../types/org';
import { ago, Button, Card, ErrorNote, inputFull } from './ui';

function GatewayDetail({ g, onChange }: { g: ToolGateway; onChange: () => void }) {
  const clients = useOrgData(() => gatewayClients(g.id), [g.id]);
  const activity = useOrgData(() => gatewayActivity(g.id), [g.id]);
  const [name, setName] = useState('Claude Desktop');
  const [made, setMade] = useState<AssistantConnected | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) =>
    p
      .then(() => {
        setError(null);
        clients.reload();
        activity.reload();
        onChange();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  return (
    <div className="space-y-3 text-[12px] pl-4 border-l border-border">
      <p className="text-muted-foreground">
        Profile {g.profileName}: <span className="font-mono">{g.actions.join(', ')}</span>
      </p>
      <div className="flex gap-2">
        <input className={cn(inputFull, 'flex-1')} value={name} onChange={(e) => setName(e.target.value)} aria-label="Client name" />
        <Button kind="secondary" disabled={!name.trim()} onClick={() => run(addGatewayClient(g.id, name).then(setMade))}>
          <Plus size={12} /> Add client
        </Button>
      </div>
      {made && (
        <div className="space-y-1">
          <p className="text-foreground">Paste into the client's MCP config, then restart it:</p>
          <pre className="rounded bg-muted/40 p-2 text-[11px] font-mono whitespace-pre-wrap">{made.config}</pre>
          <Button kind="ghost" onClick={() => navigator.clipboard.writeText(made.config)}>
            <Copy size={12} /> Copy
          </Button>
        </div>
      )}
      <ul className="space-y-1">
        {(clients.data ?? []).map((c) => (
          <li key={c.id} className="flex items-center gap-2">
            <span className="flex-1 text-foreground">{c.name}</span>
            <span className="text-[11px] text-muted-foreground">{c.revokedAt ? `revoked ${ago(c.revokedAt)}` : c.lastUsedAt ? `used ${ago(c.lastUsedAt)}` : 'not used yet'}</span>
            {!c.revokedAt && (
              <Button kind="ghost" onClick={() => run(cliRevoke(c.id))}>
                Revoke
              </Button>
            )}
          </li>
        ))}
      </ul>
      <p className="text-foreground">Activity</p>
      {(activity.data ?? []).length === 0 ? (
        <p className="text-muted-foreground">Nothing yet.</p>
      ) : (
        <ul className="space-y-0.5 max-h-48 overflow-y-auto">
          {activity.data!.map((a) => (
            <li key={a.id} className="text-[11px]">
              <span className={a.ok ? 'text-success' : 'text-error'}>{a.kind === 'discover' ? 'listed tools' : a.action}</span>
              <span className="text-muted-foreground">
                {' '}
                · {a.client ?? 'client'} · {a.durationMs} ms · {ago(a.createdAt)}
              </span>
              {a.error && <span className="text-error"> · {a.error}</span>}
            </li>
          ))}
        </ul>
      )}
      <ErrorNote message={error} />
    </div>
  );
}

/** Profiles and gateways for one company. */
export function GatewaysCard({ orgId }: { orgId: string }) {
  const profiles = useOrgData(() => toolProfiles(orgId), [orgId]);
  const gateways = useOrgData(() => listGateways(orgId), [orgId]);
  const [pName, setPName] = useState('');
  const [pActions, setPActions] = useState('');
  const [gName, setGName] = useState('');
  const [gProfile, setGProfile] = useState('');
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) =>
    p
      .then(() => {
        setError(null);
        profiles.reload();
        gateways.reload();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  const profileId = gProfile || profiles.data?.[0]?.id || '';
  return (
    <Card title="Gateways">
      <div className="space-y-4 text-[12px]">
        <p className="text-muted-foreground">Share chosen app actions with an outside MCP client (Claude Desktop, Cursor). A profile lists the actions; a gateway serves one profile. Action settings above still apply, and "Ask" actions can't run through a gateway.</p>
        <div className="space-y-2">
          <p className="text-foreground">Profiles</p>
          {(profiles.data ?? []).map((p) => (
            <div key={p.id} className="flex items-center gap-2">
              <span className="flex-1 text-foreground">
                {p.name} <span className="text-muted-foreground font-mono">· {p.actions.join(', ')}</span>
              </span>
              <button aria-label={`Delete ${p.name}`} className="p-1 text-muted-foreground hover:text-error" onClick={() => run(deleteToolProfile(p.id))}>
                <Trash2 size={12} />
              </button>
            </div>
          ))}
          <div className="flex gap-2">
            <input className={cn(inputFull, 'w-40')} placeholder="Profile name" value={pName} onChange={(e) => setPName(e.target.value)} />
            <input className={cn(inputFull, 'flex-1 font-mono')} placeholder="SLACK_SEND_MESSAGE, GITHUB_CREATE_ISSUE" value={pActions} onChange={(e) => setPActions(e.target.value)} />
            <Button kind="secondary" disabled={!pName.trim() || !pActions.trim()} onClick={() => run(saveToolProfile(orgId, null, pName, pActions.split(/[\s,]+/)).then(() => (setPName(''), setPActions(''))))}>
              <Plus size={12} /> Profile
            </Button>
          </div>
        </div>
        <div className="space-y-2">
          <p className="text-foreground">Gateways</p>
          {(gateways.data ?? []).map((g) => (
            <div key={g.id} className="space-y-2">
              <div className="flex items-center gap-2">
                <button className="flex-1 text-left text-foreground" onClick={() => setOpen(open === g.id ? null : g.id)} aria-expanded={open === g.id}>
                  {g.name} <span className="text-muted-foreground">· {g.profileName} · {g.clients} client{g.clients === 1 ? '' : 's'}</span>
                </button>
                <label className="flex items-center gap-1 text-muted-foreground">
                  <input type="checkbox" checked={g.enabled} onChange={(e) => run(setGatewayEnabled(g.id, e.target.checked))} /> on
                </label>
                <button aria-label={`Delete ${g.name}`} className="p-1 text-muted-foreground hover:text-error" onClick={() => confirm(`Delete ${g.name}? Its clients stop working.`) && run(deleteGateway(g.id))}>
                  <Trash2 size={12} />
                </button>
              </div>
              {open === g.id && <GatewayDetail g={g} onChange={gateways.reload} />}
            </div>
          ))}
          <div className="flex gap-2">
            <input className={cn(inputFull, 'w-40')} placeholder="Gateway name" value={gName} onChange={(e) => setGName(e.target.value)} />
            <select className={cn(inputFull, 'flex-1')} value={profileId} onChange={(e) => setGProfile(e.target.value)} aria-label="Profile">
              {(profiles.data ?? []).map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <Button kind="secondary" disabled={!gName.trim() || !profileId} onClick={() => run(createGateway(orgId, gName, profileId).then(() => setGName('')))}>
              <Plus size={12} /> Gateway
            </Button>
          </div>
        </div>
        <ErrorNote message={error ?? profiles.error ?? gateways.error} />
      </div>
    </Card>
  );
}
