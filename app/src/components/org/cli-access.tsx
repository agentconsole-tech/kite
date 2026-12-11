// Settings → CLI access: approve or deny a
// `kite login` by the code its terminal shows, and see or revoke CLI tokens.
// The CLI makes its own token and Kite keeps only its hash, so nothing here
// can show a token (`rust_org_cli_logins`, `rust_org_cli_decide`,
// `rust_org_cli_tokens`, `rust_org_cli_revoke`).

import { useEffect, useState } from 'react';
import { Check, Terminal, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { cliDecide, cliLogins, cliRevoke, cliTokens, orgErrorMessage } from '../../lib/org-api';
import { ago, Button, ErrorNote } from './ui';

/** The CLI access settings page. */
export function CliAccess() {
  const logins = useOrgData(() => cliLogins(), []);
  const tokens = useOrgData(() => cliTokens(), []);
  const [error, setError] = useState<string | null>(null);
  // A login waits on this page: check for new ones while it's open.
  useEffect(() => {
    const t = setInterval(logins.reload, 3000);
    return () => clearInterval(t);
  }, [logins.reload]);
  const act = (p: Promise<unknown>) =>
    p
      .then(() => {
        setError(null);
        logins.reload();
        tokens.reload();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  return (
    <div className="space-y-6">
      <div>
        <h2 className="text-[15px] font-semibold text-foreground mb-1">CLI access</h2>
        <p className="text-[12px] text-muted-foreground leading-relaxed">
          The <span className="font-mono">kite</span> command line works on your companies while Kite is open. Run <span className="font-mono">kite login</span> in a terminal, then approve the code it shows here. The app can also run it: <span className="font-mono">Kite --kite help</span>.
        </p>
      </div>
      <ErrorNote message={error ?? logins.error ?? tokens.error} />
      <section className="space-y-2">
        <h3 className="text-[13px] font-semibold text-foreground">Waiting for you</h3>
        {(logins.data ?? []).length === 0 ? (
          <p className="text-[12px] text-muted-foreground">No login waiting.</p>
        ) : (
          logins.data!.map((l) => (
            <div key={l.userCode} className="flex items-center gap-3 rounded-xl border border-border bg-surface/50 px-4 py-3">
              <Terminal size={14} className="text-muted-foreground" />
              <div className="flex-1">
                <p className="font-mono text-[15px] tracking-widest text-foreground">{l.userCode}</p>
                <p className="text-[11px] text-muted-foreground">
                  {l.clientName} · asked {ago(l.createdAt)} · only approve if your terminal shows this code
                </p>
                {l.kind === 'assistant' && (
                  <p className="text-[11px] text-warning">
                    An assistant asks to {l.scope === 'write' ? 'read and change' : 'read'} {l.orgName ?? 'a company'}, and nothing else.
                  </p>
                )}
              </div>
              <Button kind="primary" onClick={() => act(cliDecide(l.userCode, true))}>
                <Check size={12} /> Approve
              </Button>
              <Button kind="ghost" onClick={() => act(cliDecide(l.userCode, false))}>
                <X size={12} /> Deny
              </Button>
            </div>
          ))
        )}
      </section>
      <section className="space-y-2">
        <h3 className="text-[13px] font-semibold text-foreground">Signed-in CLIs</h3>
        {(tokens.data ?? []).length === 0 && <p className="text-[12px] text-muted-foreground">None yet.</p>}
        {(tokens.data ?? []).map((t) => (
          <div key={t.id} className="flex items-center gap-3 rounded-xl border border-border px-4 py-2.5 text-[12px]">
            <span className="flex-1 text-foreground">{t.name}</span>
            <span className="text-[11px] text-muted-foreground">{t.revokedAt ? `revoked ${ago(t.revokedAt)}` : t.lastUsedAt ? `used ${ago(t.lastUsedAt)}` : `added ${ago(t.createdAt)}`}</span>
            {!t.revokedAt && (
              <Button kind="ghost" onClick={() => act(cliRevoke(t.id))}>
                Revoke
              </Button>
            )}
          </div>
        ))}
      </section>
    </div>
  );
}
