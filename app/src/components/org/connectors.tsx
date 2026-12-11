// Org → Connectors: connect Composio with a key, connect apps through its sign-in links,
// choose which agents use each app, set actions to off, ask or allowed, test one, read the
// activity. Rust decides what an agent may run; an app showing here grants nothing by itself.
// After Sign in, the page asks Rust to check that one app every 5 seconds until it's connected.
// Gateways (gateways.tsx) share chosen actions with outside MCP clients.

import { GatewaysCard } from './gateways';
import { useEffect, useState } from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Plug, Plus, RefreshCw } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { checkApp, connectComposio, connectorsView, disconnectComposio, grantApp, ledger, listAgents, orgErrorMessage, setActionPolicy, setUpApp, testAppAction } from '../../lib/org-api';
import type { ActionPolicy, Agent, AppConnection, AppRow } from '../../types/org';
import { describeEntry } from './describe';
import { ago, Button, Card, Empty, ErrorNote, inputCls, inputFull } from './ui';
import { cn } from '../../lib/cn';

const STARTERS = ['github', 'gmail', 'slack', 'stripe', 'notion', 'linear'];
/** What the catalog offers, and what this build cannot do yet. */
const CATALOG: { id: string; name: string; blurb: string }[] = [
  { id: 'github', name: 'GitHub', blurb: 'Repositories, issues and pull requests' },
  { id: 'gmail', name: 'Gmail', blurb: 'Read and send email' },
  { id: 'slack', name: 'Slack', blurb: 'Channels, messages and threads' },
  { id: 'stripe', name: 'Stripe', blurb: 'Payments, invoices and subscriptions' },
  { id: 'notion', name: 'Notion', blurb: 'Pages and databases' },
  { id: 'linear', name: 'Linear', blurb: 'Issues and projects' },
];
/** How often to look for a finished sign-in, and when to give up. */
const SIGN_IN_POLL_MS = 5_000;
const SIGN_IN_POLL_LIMIT = 120;
const SIGN_IN_POLL_FAILURES = 3;
const POLICY_LABEL: Record<ActionPolicy, string> = { off: 'Off', ask: 'Ask me', allow: 'Allowed' };

function ConnectForm({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = () => {
    setBusy(true);
    connectComposio(orgId, key.trim())
      .then(() => {
        setKey('');
        onDone();
      })
      .catch((e) => setError(orgErrorMessage(e)))
      .finally(() => setBusy(false));
  };
  return (
    <Card title="Connect Composio">
      <div className="space-y-3 text-[12px]">
        <p className="text-muted-foreground">
          Composio signs in to your apps and holds those sign-ins, so what agents send and receive through an app passes through Composio. Kite keeps only this key, in your Keychain, and no agent ever sees it.
        </p>
        <div className="flex items-center gap-2">
          <input type="password" autoComplete="off" className={inputFull} value={key} onChange={(e) => setKey(e.target.value)} placeholder="Composio Connect key (starts with ck_)" aria-label="Composio API key" />
          <Button kind="primary" onClick={save} disabled={!key.trim() || busy}>{busy ? 'Checking…' : 'Connect'}</Button>
        </div>
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}

function AppCard({ orgId, connection, app, agents, onError, onChanged }: { orgId: string; connection: AppConnection; app: AppRow; agents: Agent[]; onError: (m: string | null) => void; onChanged: () => void }) {
  const [waiting, setWaiting] = useState(false);
  const [gaveUp, setGaveUp] = useState(false);
  const act = (p: Promise<unknown>) => p.then(() => { onError(null); onChanged(); }).catch((e) => onError(orgErrorMessage(e)));
  const connected = app.active;
  useEffect(() => {
    if (!waiting) return;
    if (connected) {
      setWaiting(false);
      return;
    }
    let tries = 0;
    let failures = 0;
    let busy = false;
    const stop = () => {
      setWaiting(false);
      setGaveUp(true);
    };
    const timer = setInterval(() => {
      if (busy) return;
      if (++tries > SIGN_IN_POLL_LIMIT) return stop();
      busy = true;
      checkApp(orgId, app.toolkit)
        .then(() => {
          failures = 0;
          onChanged();
        })
        .catch((e) => {
          if (++failures >= SIGN_IN_POLL_FAILURES) {
            onError(orgErrorMessage(e));
            stop();
          }
        })
        .finally(() => {
          busy = false;
        });
    }, SIGN_IN_POLL_MS);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [waiting, connected, orgId, app.toolkit]);
  const signIn = () =>
    setUpApp(orgId, app.toolkit)
      .then((r) => {
        onError(null);
        onChanged();
        if (r.status === 'signIn') {
          setGaveUp(false);
          setWaiting(true);
          return openUrl(r.url);
        }
      })
      .catch((e) => onError(orgErrorMessage(e)));
  const state = waiting ? 'Waiting for you to finish signing in…' : gaveUp ? 'Stopped checking. Press Check again once you have signed in.' : app.checkFailed ? `Couldn't check, as of ${ago(app.checkedAt)}` : app.active ? `Connected · checked ${ago(app.checkedAt)}` : 'Not signed in';
  return (
    <div className="border border-border rounded-md p-3 space-y-2 text-[12px]">
      <div className="flex items-center gap-2">
        <p className="text-[13px] font-medium text-foreground flex-1 capitalize">{app.toolkit.replace(/_/g, ' ')}</p>
        <span className={cn('text-[11px]', app.checkFailed ? 'text-red-500' : 'text-muted-foreground')}>{state}</span>
        {!app.active && !waiting && <Button kind="ghost" className="px-2 py-1" onClick={signIn}>Sign in</Button>}
        <Button kind="ghost" className="px-2 py-1" aria-label={`Check ${app.toolkit} again`} onClick={() => act(checkApp(orgId, app.toolkit))}><RefreshCw size={12} /></Button>
      </div>
      {app.accounts.length > 0 && <p className="text-[11px] text-muted-foreground">{app.accounts.map((a) => `${a.alias ?? a.id} (${a.status.toLowerCase()})`).join(', ')}</p>}
      <div className="flex flex-wrap items-center gap-3">
        <span className="text-[11px] text-muted-foreground">May use it:</span>
        {agents.map((a) => (
          <label key={a.id} className="flex items-center gap-1.5 text-foreground">
            <input type="checkbox" checked={app.agentIds.includes(a.id)} onChange={(e) => act(grantApp(connection.id, a.id, app.toolkit, e.target.checked))} />
            {a.name}
          </label>
        ))}
        {agents.length === 0 && <span className="text-[11px] text-muted-foreground">No agents yet.</span>}
      </div>
    </div>
  );
}

function TestAction({ orgId, onError }: { orgId: string; onError: (m: string | null) => void }) {
  const [action, setAction] = useState('');
  const [args, setArgs] = useState('{}');
  const [result, setResult] = useState<string | null>(null);
  const run = () => {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(args || '{}');
    } catch {
      onError("Arguments aren't valid JSON");
      return;
    }
    testAppAction(orgId, action.trim(), parsed)
      .then((r) => {
        onError(null);
        setResult(JSON.stringify(r, null, 2));
      })
      .catch((e) => onError(orgErrorMessage(e)));
  };
  return (
    <Card title="Test an action">
      <div className="space-y-2 text-[12px]">
        <p className="text-muted-foreground">This really runs it, as you. Sending an email sends the email.</p>
        <input className={cn(inputFull, 'font-mono')} value={action} onChange={(e) => setAction(e.target.value)} placeholder="GMAIL_LIST_EMAILS" aria-label="Action to test" />
        <textarea className={cn(inputFull, 'font-mono')} rows={2} value={args} onChange={(e) => setArgs(e.target.value)} aria-label="Arguments as JSON" />
        <Button disabled={!action.trim()} onClick={run}>Run</Button>
        {result && <pre className="max-h-64 overflow-auto whitespace-pre-wrap text-[11px] text-muted-foreground">{result}</pre>}
      </div>
    </Card>
  );
}

/** Org → Connectors. */
export function ConnectorsSection({ orgId }: { orgId: string }) {
  const view = useOrgData(() => connectorsView(orgId), [orgId]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const connection = view.data?.connection ?? null;
  const connectionId = connection?.id;
  const activity = useOrgData(() => (connectionId ? ledger({ orgId, entityType: 'connection', entityId: connectionId, limit: 30 }) : Promise.resolve(null)), [orgId, connectionId]);
  const [app, setApp] = useState('');
  const [action, setAction] = useState('');
  const [error, setError] = useState<string | null>(null);
  const reload = () => view.reload();
  const act = (p: Promise<unknown>, then?: () => void) => p.then(() => { setError(null); then?.(); reload(); }).catch((e) => setError(orgErrorMessage(e)));
  const list = view.data?.apps ?? [];
  const usable = (agents.data ?? []).filter((a) => a.status !== 'terminated');
  const toAdd = STARTERS.filter((s) => !list.some((a) => a.toolkit === s));
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground flex-1">Connectors</h1>
        {connection && <Button kind="ghost" onClick={() => act(disconnectComposio(connection.id))}>Disconnect Composio</Button>}
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-4xl">
        <ErrorNote message={error ?? view.error} />
        {view.data && !connection && <ConnectForm orgId={orgId} onDone={reload} />}
        {connection && (
          <>
            {connection.status === 'failed' && <p className="text-[12px] text-red-500">Composio isn't working: {connection.lastError}. Agents can't use apps until it does.</p>}
            <Card title="Apps">
              <div className="space-y-3 text-[12px]">
                <p className="text-muted-foreground">No agent can use an app until you tick it here.</p>
                {list.map((a) => (
                  <AppCard key={a.toolkit} orgId={orgId} connection={connection} app={a} agents={usable} onError={setError} onChanged={reload} />
                ))}
                <div className="grid sm:grid-cols-2 gap-2">
                  {CATALOG.filter((c) => toAdd.includes(c.id)).map((c) => (
                    <div key={c.id} className="rounded-md border border-border p-2.5 space-y-1">
                      <div className="flex items-center gap-2">
                        <Plug size={12} className="text-muted-foreground" />
                        <p className="text-[12px] font-medium text-foreground flex-1">{c.name}</p>
                        <Button kind="ghost" className="px-2 py-1" onClick={() => act(checkApp(orgId, c.id))}>Add</Button>
                      </div>
                      <p className="text-[11px] text-muted-foreground">{c.blurb}</p>
                      <p className="text-[11px] text-muted-foreground">Method: Composio sign-in. API key and MCP URL aren't available in this build.</p>
                    </div>
                  ))}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <input className={cn(inputCls, 'w-44')} value={app} onChange={(e) => setApp(e.target.value)} placeholder="Another app" aria-label="Another app" />
                  <Button kind="ghost" className="px-2 py-1" disabled={!app.trim()} onClick={() => act(checkApp(orgId, app), () => setApp(''))}><Plus size={12} /> Add</Button>
                </div>
              </div>
            </Card>
            <Card title="Actions">
              <div className="space-y-2 text-[12px]">
                <p className="text-muted-foreground">An action you haven't set asks you first, at every autonomy. Allowed runs it; Off always wins.</p>
                {(view.data?.actions ?? []).length === 0 && <Empty>No actions set yet. "Always allow" in the Inbox applies to one agent; a setting here applies to all of them.</Empty>}
                {(view.data?.actions ?? []).map((a) => (
                  <div key={a.action} className="flex items-center gap-2">
                    <span className="font-mono text-foreground flex-1 truncate">{a.action}</span>
                    <select className={cn(inputCls, 'w-28')} value={a.policy} onChange={(e) => act(setActionPolicy(connection.id, a.action, e.target.value as ActionPolicy))} aria-label={`Policy for ${a.action}`}>
                      {(Object.keys(POLICY_LABEL) as ActionPolicy[]).map((p) => (
                        <option key={p} value={p}>{POLICY_LABEL[p]}</option>
                      ))}
                    </select>
                    <Button kind="ghost" className="px-2 py-1" onClick={() => act(setActionPolicy(connection.id, a.action, null))}>Reset</Button>
                  </div>
                ))}
                <div className="flex items-center gap-2">
                  <input className={cn(inputFull, 'font-mono')} value={action} onChange={(e) => setAction(e.target.value)} placeholder="GMAIL_SEND_EMAIL" aria-label="Action name" />
                  <Button disabled={!action.trim()} onClick={() => act(setActionPolicy(connection.id, action.trim(), 'ask'), () => setAction(''))}>Add</Button>
                </div>
              </div>
            </Card>
            <TestAction orgId={orgId} onError={setError} />
            <details className="group rounded-lg border border-border">
              <summary className="cursor-pointer select-none px-4 py-2.5 text-[12px] font-medium text-muted-foreground hover:text-foreground">Advanced: tool gateways for Claude Desktop, Cursor and other MCP clients</summary>
              <div className="p-3 pt-0">
                <GatewaysCard orgId={orgId} />
              </div>
            </details>
            <Card title="Activity">
              <ul className="space-y-1 text-[12px]">
                {(activity.data?.rows ?? []).map((r) => (
                  <li key={r.seq} className="flex gap-2">
                    <span className="text-foreground flex-1">{describeEntry(r, agents.data)}</span>
                    <span className="text-muted-foreground">{ago(r.createdAt)}</span>
                  </li>
                ))}
              </ul>
            </Card>
          </>
        )}
      </div>
    </div>
  );
}
