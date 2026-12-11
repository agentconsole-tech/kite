// Company → Org → Secrets: company secrets and personal credentials; plus the
// panels an agent page and a project use to choose which secrets their runs get,
// and an agent's API keys. Values only ever travel from here to Rust: they're
// never read back, and every input clears once Rust accepts it.

import { useState } from 'react';
import { Check, Copy, KeyRound, Plus, RefreshCw, Trash2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  importVaultSecrets,
  testVaultSecret,
  agentApiKeys,
  bindSecret,
  clearUserSecret,
  createAgentApiKey,
  createSecret,
  createUserSecretDefinition,
  deleteSecret,
  deleteUserSecretDefinition,
  ledger,
  listAgents,
  listSecrets,
  listUserSecretDefinitions,
  orgErrorMessage,
  revokeAgentApiKey,
  rotateSecret,
  secretBindings,
  setUserSecret,
  unbindSecret,
} from '../../lib/org-api';
import type { Agent, BindingTarget, CreatedApiKey, Secret, SecretUse } from '../../types/org';
import { describeEntry } from './describe';
import { ago, Button, Card, Empty, ErrorNote, inputCls, inputFull } from './ui';

function UsedBy({ uses }: { uses: SecretUse[] }) {
  if (uses.length === 0) return <span className="text-muted-foreground">Not used yet</span>;
  return (
    <span className="text-muted-foreground">
      {uses.map((u) => (
        <span key={u.bindingId} className="mr-2">
          {u.targetName} <code className="font-mono text-[11px]">{u.envKey}</code>
        </span>
      ))}
    </span>
  );
}

/** A value input that hides what's typed and never fills in a saved value. */
function ValueInput({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return <input type="password" autoComplete="off" spellCheck={false} className={inputFull} value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} aria-label={placeholder} />;
}

function SecretHistory({ secret }: { secret: Secret }) {
  const page = useOrgData(() => ledger({ orgId: secret.orgId, entityType: 'secret', entityId: secret.id, limit: 10 }), [secret.id]);
  const agents = useOrgData(() => listAgents(secret.orgId), [secret.orgId]);
  const rows = page.data?.rows ?? [];
  return (
    <ul className="text-[11px] text-muted-foreground space-y-0.5">
      {rows.length === 0 && <li>No activity yet.</li>}
      {rows.map((r) => (
        <li key={r.seq} className="flex justify-between gap-3">
          <span className="truncate">{describeEntry(r, agents.data)}</span>
          <span className="whitespace-nowrap">{ago(r.createdAt)}</span>
        </li>
      ))}
    </ul>
  );
}

/** Read a vault-backed secret now: shows whether it worked and its length, never the value. */
function VaultTest({ secretId }: { secretId: string }) {
  const [result, setResult] = useState<string | null>(null);
  return (
    <p className="text-[11px]">
      <button className="text-accent hover:underline" onClick={() => testVaultSecret(secretId).then((c) => setResult(c.ok ? `Read ${c.length} characters` : c.error ?? 'Failed')).catch((e) => setResult(orgErrorMessage(e)))}>
        Test reading it
      </button>
      {result && <span className="text-muted-foreground"> · {result}</span>}
    </p>
  );
}

function SecretRow({ secret, onError }: { secret: Secret; onError: (m: string | null) => void }) {
  const [rotating, setRotating] = useState(false);
  const [value, setValue] = useState('');
  const [showHistory, setShowHistory] = useState(false);
  const rotate = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      await rotateSecret(secret.id, value);
      setValue('');
      setRotating(false);
      onError(null);
    } catch (err) {
      onError(orgErrorMessage(err));
    }
  };
  return (
    <div className="py-3 border-b border-border/60 space-y-2 text-[12px]">
      <div className="flex items-center gap-3">
        <KeyRound size={14} className="text-muted-foreground shrink-0" />
        <div className="flex-1 min-w-0">
          <p className="text-[13px] text-foreground truncate">{secret.name}</p>
          {secret.description && <p className="text-muted-foreground truncate">{secret.description}</p>}
          {secret.externalRef && <VaultTest secretId={secret.id} />}
          <p className="truncate"><UsedBy uses={secret.usedBy} /></p>
        </div>
        <span className="text-[11px] text-muted-foreground whitespace-nowrap">
          v{secret.latestVersion} · {secret.lastResolvedAt ? `used ${ago(secret.lastResolvedAt)}` : 'never used'}
        </span>
        <Button kind="ghost" className="px-2 py-0.5" aria-expanded={showHistory} onClick={() => setShowHistory((v) => !v)}>History</Button>
        <Button kind="ghost" className="px-2 py-0.5" onClick={() => setRotating((v) => !v)}>
          <RefreshCw size={12} /> Rotate
        </Button>
        <button aria-label={`Delete ${secret.name}`} title="Delete" onClick={() => deleteSecret(secret.orgId, secret.id).then(() => onError(null)).catch((e) => onError(orgErrorMessage(e)))} className="p-1 text-muted-foreground hover:text-error">
          <Trash2 size={13} />
        </button>
      </div>
      {rotating && (
        <form onSubmit={rotate} className="flex gap-2">
          <ValueInput value={value} onChange={setValue} placeholder="New value" />
          <Button kind="primary" type="submit" disabled={!value.trim()}>Save</Button>
        </form>
      )}
      {showHistory && <SecretHistory secret={secret} />}
    </div>
  );
}

/** Import secrets that live in 1Password, AWS, GCP or Vault: read with that vault's CLI when a run needs them. */
function VaultImport({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const [text, setText] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  return (
    <Card title="Import from a vault">
      <div className="space-y-2 text-[12px]">
        <p className="text-muted-foreground">
          One per line, <span className="font-mono">NAME=reference</span>: <span className="font-mono">op://vault/item/field</span>, <span className="font-mono">aws-sm://secret-id</span>, <span className="font-mono">gcp-sm://project/secret</span>, <span className="font-mono">vault://path#field</span>. Kite reads the value with that vault's CLI each time a run needs it and never stores it.
        </p>
        <textarea className={cn(inputCls, 'w-full font-mono')} rows={3} value={text} onChange={(e) => setText(e.target.value)} placeholder="STRIPE_KEY=op://Prod/Stripe/api key" aria-label="Vault references" />
        <ErrorNote message={error} />
        {done && <p className="text-[11px] text-success">{done}</p>}
        <Button
          kind="secondary"
          disabled={!text.trim()}
          onClick={() =>
            importVaultSecrets(orgId, text)
              .then((made) => {
                setError(null);
                setText('');
                setDone(`Imported ${made.length}. Use Test on each to check this Mac can read it.`);
                onDone();
              })
              .catch((e) => setError(orgErrorMessage(e)))
          }
        >
          <Plus size={13} /> Import
        </Button>
      </div>
    </Card>
  );
}

/** The Secrets page: company secrets and personal credentials for one org. */
export function SecretsSection({ orgId }: { orgId: string }) {
  const secrets = useOrgData(() => listSecrets(orgId), [orgId]);
  const defs = useOrgData(() => listUserSecretDefinitions(orgId), [orgId]);
  const [name, setName] = useState('');
  const [value, setValue] = useState('');
  const [defName, setDefName] = useState('');
  const [defGuide, setDefGuide] = useState('');
  const [mine, setMine] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>, then?: () => void) =>
    p
      .then(() => {
        setError(null);
        then?.();
      })
      .catch((e) => setError(orgErrorMessage(e)));

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground">Secrets</h1>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-5 max-w-4xl">
        <p className="text-[12px] text-muted-foreground">
          Values stay in your Keychain and can't be viewed again here. A run gets only what's bound to its agent or project, as environment variables. Kite removes them from what the run reports, but the agent can still read them, so give each agent only what it needs.
        </p>
        <ErrorNote message={error ?? secrets.error ?? defs.error} />
        <Card title="Company secrets">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              run(createSecret(orgId, name, value), () => {
                setName('');
                setValue('');
              });
            }}
            className="flex gap-2 pb-2"
          >
            <input className={cn(inputCls, 'w-56')} value={name} onChange={(e) => setName(e.target.value)} placeholder="Name, like Stripe test key" aria-label="Secret name" />
            <ValueInput value={value} onChange={setValue} placeholder="Value" />
            <Button kind="primary" type="submit" disabled={!name.trim() || !value.trim()}>
              <Plus size={13} /> Add
            </Button>
          </form>
          {(secrets.data ?? []).length === 0 ? <Empty>No company secrets yet.</Empty> : secrets.data!.map((s) => <SecretRow key={s.id} secret={s} onError={setError} />)}
        </Card>
        <VaultImport orgId={orgId} onDone={secrets.reload} />
        <Card title="Personal credentials">
          <p className="text-[12px] text-muted-foreground pb-2">Credentials each person supplies for themselves. A run uses the value of whoever created its task.</p>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              run(createUserSecretDefinition(orgId, defName, defGuide.trim() || undefined), () => {
                setDefName('');
                setDefGuide('');
              });
            }}
            className="flex gap-2 pb-2"
          >
            <input className={cn(inputCls, 'w-56')} value={defName} onChange={(e) => setDefName(e.target.value)} placeholder="Name, like GitHub token" aria-label="Credential name" />
            <input className={inputFull} value={defGuide} onChange={(e) => setDefGuide(e.target.value)} placeholder="How to get one (optional)" aria-label="Guidance" />
            <Button kind="primary" type="submit" disabled={!defName.trim()}>
              <Plus size={13} /> Add
            </Button>
          </form>
          {(defs.data ?? []).length === 0 ? (
            <Empty>No personal credentials yet.</Empty>
          ) : (
            defs.data!.map((d) => (
              <div key={d.id} className="py-3 border-b border-border/60 space-y-2 text-[12px]">
                <div className="flex items-center gap-3">
                  <div className="flex-1 min-w-0">
                    <p className="text-[13px] text-foreground truncate">{d.name}</p>
                    {d.usageGuidance && <p className="text-muted-foreground truncate">{d.usageGuidance}</p>}
                    <p className="truncate"><UsedBy uses={d.usedBy} /></p>
                  </div>
                  <span className={cn('text-[11px] whitespace-nowrap', d.mySecretId ? 'text-success' : 'text-warning')}>{d.mySecretId ? 'You have set this' : 'Not set'}</span>
                  {d.mySecretId && <Button kind="ghost" className="px-2 py-0.5" onClick={() => run(clearUserSecret(orgId, d.id))}>Clear</Button>}
                  <button aria-label={`Delete ${d.name}`} title="Delete" onClick={() => run(deleteUserSecretDefinition(orgId, d.id))} className="p-1 text-muted-foreground hover:text-error">
                    <Trash2 size={13} />
                  </button>
                </div>
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    run(setUserSecret(orgId, d.id, mine[d.id] ?? ''), () => setMine((m) => ({ ...m, [d.id]: '' })));
                  }}
                  className="flex gap-2"
                >
                  <ValueInput value={mine[d.id] ?? ''} onChange={(v) => setMine((m) => ({ ...m, [d.id]: v }))} placeholder={d.mySecretId ? 'Replace your value' : 'Your value'} />
                  <Button type="submit" disabled={!(mine[d.id] ?? '').trim()}>Save</Button>
                </form>
              </div>
            ))
          )}
        </Card>
      </div>
    </div>
  );
}

/** Which secrets one agent's or project's runs get, as environment variables. */
export function SecretBindings({ orgId, targetType, targetId, targetName }: { orgId: string; targetType: BindingTarget; targetId: string; targetName: string }) {
  const bindings = useOrgData(() => secretBindings(targetType, targetId), [targetType, targetId]);
  const secrets = useOrgData(() => listSecrets(orgId), [orgId]);
  const defs = useOrgData(() => listUserSecretDefinitions(orgId), [orgId]);
  const [envKey, setEnvKey] = useState('');
  const [source, setSource] = useState('');
  const [required, setRequired] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    const [kind, id] = source.split(':');
    try {
      await bindSecret({ orgId, targetType, targetId, envKey: envKey.trim(), secretId: kind === 's' ? id : null, definitionId: kind === 'd' ? id : null, required });
      setEnvKey('');
      setSource('');
      setError(null);
      bindings.reload();
    } catch (err) {
      setError(orgErrorMessage(err));
    }
  };
  return (
    <div className="space-y-3 text-[12px]">
      <p className="text-muted-foreground">
        {targetName}'s runs get these as environment variables.{targetType === 'project' ? " An agent's own binding wins over a project's for the same variable." : ''} A required value that's missing stops the run and asks you.
      </p>
      <ErrorNote message={error ?? bindings.error} />
      <form onSubmit={add} className="flex flex-wrap items-center gap-2">
        <input className={cn(inputCls, 'w-48 font-mono')} value={envKey} onChange={(e) => setEnvKey(e.target.value.toUpperCase())} placeholder="STRIPE_KEY" aria-label="Variable name" />
        <select className={cn(inputCls, 'w-56')} value={source} onChange={(e) => setSource(e.target.value)} aria-label="Secret">
          <option value="">Choose a secret…</option>
          {(secrets.data ?? []).map((s) => (
            <option key={s.id} value={`s:${s.id}`}>{s.name}</option>
          ))}
          {(defs.data ?? []).map((d) => (
            <option key={d.id} value={`d:${d.id}`}>{d.name} (personal)</option>
          ))}
        </select>
        <label className="flex items-center gap-1.5 text-muted-foreground">
          <input type="checkbox" checked={required} onChange={(e) => setRequired(e.target.checked)} /> Required
        </label>
        <Button kind="primary" type="submit" disabled={!envKey.trim() || !source}>
          <Plus size={13} /> Add
        </Button>
      </form>
      {(bindings.data ?? []).length === 0 ? (
        <Empty>Nothing bound. Create secrets in Company → Secrets, then choose them here.</Empty>
      ) : (
        bindings.data!.map((b) => (
          <div key={b.id} className="flex items-center gap-3 py-2 border-b border-border/60">
            <code className="font-mono text-[12px] text-foreground w-56 truncate">{b.envKey}</code>
            <span className="flex-1 text-muted-foreground truncate">{b.name}</span>
            {b.missing && <span className="text-warning">You haven't set this</span>}
            <span className="text-muted-foreground">{b.required ? 'Required' : 'Optional'}</span>
            <button
              aria-label={`Remove ${b.envKey}`}
              title="Remove"
              onClick={() =>
                unbindSecret(orgId, b.id)
                  .then(bindings.reload)
                  .catch((e) => setError(orgErrorMessage(e)))
              }
              className="p-1 text-muted-foreground hover:text-error"
            >
              <X size={13} />
            </button>
          </div>
        ))
      )}
    </div>
  );
}

/** An agent's named API keys: create (shown once), inspect, revoke. */
export function AgentApiKeys({ agent }: { agent: Agent }) {
  const keys = useOrgData(() => agentApiKeys(agent.id), [agent.id]);
  const [name, setName] = useState('');
  const [fresh, setFresh] = useState<CreatedApiKey | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const add = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      setFresh(await createAgentApiKey(agent.id, name));
      setCopied(false);
      setName('');
      setError(null);
      keys.reload();
    } catch (err) {
      setError(orgErrorMessage(err));
    }
  };
  return (
    <div className="space-y-3 text-[12px] max-w-3xl">
      <p className="text-muted-foreground">
        Lets a script on this Mac act as {agent.name} through Kite's local socket: read and comment on tasks, create subtasks, list the team. It can't approve anything or change a task's status.
      </p>
      <ErrorNote message={error ?? keys.error} />
      <form onSubmit={add} className="flex gap-2">
        <input className={inputFull} value={name} onChange={(e) => setName(e.target.value)} placeholder="Key name, like CI" aria-label="Key name" />
        <Button kind="primary" type="submit" disabled={!name.trim()}>
          <Plus size={13} /> Create key
        </Button>
      </form>
      {fresh && (
        <div className="rounded-lg border border-warning/40 bg-warning/5 p-3 space-y-2">
          <p className="text-foreground">Copy "{fresh.key.name}" now. You won't see it again.</p>
          <div className="flex items-center gap-2">
            <code className="flex-1 font-mono text-[11px] text-foreground break-all select-all">{fresh.token}</code>
            <Button onClick={() => navigator.clipboard.writeText(fresh.token).then(() => setCopied(true)).catch((e) => setError(String(e)))}>
              {copied ? <Check size={12} /> : <Copy size={12} />} {copied ? 'Copied' : 'Copy'}
            </Button>
            <Button kind="ghost" onClick={() => setFresh(null)}>Done</Button>
          </div>
        </div>
      )}
      {(keys.data ?? []).length === 0 ? (
        <Empty>No keys yet.</Empty>
      ) : (
        keys.data!.map((k) => (
          <div key={k.id} className={cn('flex items-center gap-3 py-2 border-b border-border/60', k.revokedAt && 'opacity-60')}>
            <KeyRound size={13} className="text-muted-foreground" />
            <span className="flex-1 text-foreground truncate">{k.name}</span>
            <span className="text-muted-foreground">Created {ago(k.createdAt)}</span>
            <span className="text-muted-foreground">{k.lastUsedAt ? `Used ${ago(k.lastUsedAt)}` : 'Never used'}</span>
            {k.revokedAt ? (
              <span className="text-muted-foreground">Revoked {ago(k.revokedAt)}</span>
            ) : (
              <Button kind="ghost" className="px-2 py-0.5" onClick={() => revokeAgentApiKey(k.id).then(keys.reload).catch((e) => setError(orgErrorMessage(e)))}>Revoke</Button>
            )}
          </div>
        ))
      )}
    </div>
  );
}
