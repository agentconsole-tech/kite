// Settings → Assistant connections: connect
// an outside assistant (Claude Desktop, Cursor, ChatGPT desktop…) to one
// company with read or read-and-write access, copy the MCP config it needs,
// and revoke it. Connecting here is the consent; Rust makes the token, keeps
// only its hash, saves it for `kite assistant serve`, and checks company and
// scope on every call (`rust_org_assistant_connect`, `rust_org_cli_revoke`).

import { useState } from 'react';
import { Copy, Plug } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { assistantConnections, cliRevoke, connectAssistant, listOrgs, orgErrorMessage } from '../../lib/org-api';
import type { AssistantConnected } from '../../types/org';
import { ago, Button, ErrorNote, inputFull } from './ui';

/** The Assistant connections settings page. */
export function AssistantConnections() {
  const orgs = useOrgData(() => listOrgs(), []);
  const conns = useOrgData(() => assistantConnections(), []);
  const [name, setName] = useState('Claude Desktop');
  const [orgId, setOrgId] = useState('');
  const [scope, setScope] = useState<'read' | 'write'>('read');
  const [made, setMade] = useState<AssistantConnected | null>(null);
  const [error, setError] = useState<string | null>(null);
  const org = orgId || orgs.data?.[0]?.id || '';
  const connect = async () => {
    setError(null);
    try {
      setMade(await connectAssistant(name, org, scope));
      conns.reload();
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-[15px] font-semibold text-foreground mb-1">Assistant connections</h2>
        <p className="text-[12px] text-muted-foreground leading-relaxed">Let an assistant on this Mac (Claude Desktop, Cursor, ChatGPT desktop) work with one company through Kite's tools. It only sees that company, read-only unless you allow changes, and only while Kite is open.</p>
      </div>
      <section className="rounded-xl border border-border bg-surface/50 p-4 space-y-2 text-[12px]">
        <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="Which assistant, e.g. Claude Desktop" aria-label="Assistant name" />
        <select className={inputFull} value={org} onChange={(e) => setOrgId(e.target.value)} aria-label="Company">
          {(orgs.data ?? []).map((o) => (
            <option key={o.id} value={o.id}>
              {o.name}
            </option>
          ))}
        </select>
        <div className="flex gap-2">
          {(['read', 'write'] as const).map((sc) => (
            <button key={sc} onClick={() => setScope(sc)} className={cn('px-3 py-1 rounded-md border', scope === sc ? 'border-accent text-accent' : 'border-border text-muted-foreground')}>
              {sc === 'read' ? 'Read only' : 'Read and change'}
            </button>
          ))}
        </div>
        <ErrorNote message={error} />
        <Button kind="primary" disabled={!name.trim() || !org} onClick={connect}>
          <Plug size={12} /> Connect
        </Button>
        {made && (
          <div className="space-y-1 pt-2">
            <p className="text-foreground">Add this to the assistant's MCP config (Claude Desktop: Settings → Developer → Edit Config), then restart it:</p>
            <pre className="rounded bg-muted/40 p-2 text-[11px] font-mono text-foreground whitespace-pre-wrap">{made.config}</pre>
            <Button kind="ghost" onClick={() => navigator.clipboard.writeText(made.config)}>
              <Copy size={12} /> Copy
            </Button>
            <p className="text-[11px] text-muted-foreground">No token is in this snippet: it's saved for this Mac's user in ~/.config/kite/cli.json (profile {made.profile}).</p>
          </div>
        )}
      </section>
      <section className="space-y-2">
        <h3 className="text-[13px] font-semibold text-foreground">Connected</h3>
        {(conns.data ?? []).length === 0 && <p className="text-[12px] text-muted-foreground">None yet.</p>}
        {(conns.data ?? []).map((c) => (
          <div key={c.id} className="flex items-center gap-3 rounded-xl border border-border px-4 py-2.5 text-[12px]">
            <span className="flex-1 text-foreground">
              {c.name} <span className="text-muted-foreground">· {c.orgName} · {c.scope === 'write' ? 'read and change' : 'read only'}</span>
            </span>
            <span className="text-[11px] text-muted-foreground">{c.revokedAt ? `revoked ${ago(c.revokedAt)}` : c.lastUsedAt ? `used ${ago(c.lastUsedAt)}` : `added ${ago(c.createdAt)}`}</span>
            {!c.revokedAt && (
              <Button kind="ghost" onClick={() => cliRevoke(c.id).then(conns.reload).catch((e) => setError(orgErrorMessage(e)))}>
                Revoke
              </Button>
            )}
          </div>
        ))}
      </section>
    </div>
  );
}
