// Settings → Managed agents: probe, create or adopt a locked-down Anthropic
// Managed Agent + Environment, and list the pinned company profiles. A probe
// is read-only and persists nothing. The API key is a company secret, never
// typed here.

import { useState } from 'react';
import { useOrgData } from '../../hooks/use-org-data';
import { listManagedAgentProfiles, listSecrets, orgErrorMessage, setupManagedAgent } from '../../lib/org-api';
import type { ManagedAgentProfile, ManagedAgentSetup } from '../../types/org';
import { Button, Card, Empty, ErrorNote, inputFull } from '../org/ui';
import { cn } from '../../lib/cn';

const MODEL = 'claude-sonnet-5';

function ProfileCard({ p }: { p: ManagedAgentProfile }) {
  return (
    <Card title={`${p.displayName} · ${p.profileKey}`}>
      <div className="space-y-1 text-[12px]">
        <p className="text-foreground">Agent <span className="font-mono">{p.anthropicAgentId}</span> · version <span className="font-mono">{p.agentVersion}</span></p>
        <p className="text-muted-foreground">Environment <span className="font-mono">{p.environmentId}</span> · {p.model}</p>
        <p className="text-muted-foreground">Session ceiling ${(p.maxSessionCost / 1_000_000).toFixed(2)} · {p.enabled ? 'enabled' : 'not enabled'} · retention {p.retentionAcknowledged ? 'acknowledged' : 'not acknowledged'}</p>
        <p className="text-[11px] text-muted-foreground">{p.qualifiedAt ? `Qualified ${p.qualifiedAt}` : 'Not qualified'}</p>
      </div>
    </Card>
  );
}

/** Settings → Managed agents. */
export function ManagedAgentsSettingsSection({ orgId }: { orgId: string }) {
  const profiles = useOrgData(() => listManagedAgentProfiles(orgId), [orgId]);
  const secrets = useOrgData(() => listSecrets(orgId), [orgId]);
  const [profileKey, setProfileKey] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [secret, setSecret] = useState('');
  const [ceiling, setCeiling] = useState('1.00');
  const [agentId, setAgentId] = useState('');
  const [agentVersion, setAgentVersion] = useState('');
  const [environmentId, setEnvironmentId] = useState('');
  const [retention, setRetention] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<ManagedAgentProfile | null>(null);
  const input = (isProbe: boolean): ManagedAgentSetup => ({
    orgId,
    profileKey: profileKey.trim(),
    displayName: displayName.trim(),
    apiKeySecret: secret,
    model: MODEL,
    maxSessionCost: Math.round(Number(ceiling) * 1_000_000),
    agentId: agentId.trim() || null,
    agentVersion: agentVersion.trim() || null,
    environmentId: environmentId.trim() || null,
    probe: isProbe,
    acknowledgeRetention: isProbe ? true : retention,
  });
  const run = async (isProbe: boolean) => {
    setBusy(true);
    setError(null);
    try {
      const out = await setupManagedAgent(input(isProbe));
      if (isProbe) setPreview(out);
      else {
        setPreview(null);
        setProfileKey('');
        setDisplayName('');
        setAgentId('');
        setAgentVersion('');
        setEnvironmentId('');
        setRetention(false);
        profiles.reload();
      }
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="space-y-4 max-w-3xl">
      <h2 className="text-[15px] font-semibold text-foreground">Managed agents</h2>
      <p className="text-[12px] text-muted-foreground">Anthropic Managed Agents is a stateful beta. A profile pins one locked-down Agent version and Environment. Probe is read-only; saving requires the retention acknowledgement and an API key stored as a company secret.</p>
      <ErrorNote message={error ?? profiles.error} />
      {(profiles.data ?? []).length === 0 ? <Empty>No managed-agent profiles yet.</Empty> : (profiles.data ?? []).map((p) => <ProfileCard key={p.id} p={p} />)}
      <Card title="Probe or add a profile">
        <div className="space-y-2 text-[12px]">
          <div className="grid grid-cols-2 gap-2">
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Profile key</span><input className={inputFull} value={profileKey} onChange={(e) => setProfileKey(e.target.value)} placeholder="claude-managed" /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Display name</span><input className={inputFull} value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder="Managed Claude" /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Company secret (ANTHROPIC_API_KEY)</span>
              <select className={inputFull} value={secret} onChange={(e) => setSecret(e.target.value)}>
                <option value="">Choose a secret</option>
                {(secrets.data ?? []).map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
              </select>
            </label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Session ceiling ($)</span><input className={inputFull} type="number" min={0.01} step={0.01} value={ceiling} onChange={(e) => setCeiling(e.target.value)} /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Adopt Agent id (optional)</span><input className={cn(inputFull, 'font-mono')} value={agentId} onChange={(e) => setAgentId(e.target.value)} /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Pin Agent version (optional)</span><input className={cn(inputFull, 'font-mono')} value={agentVersion} onChange={(e) => setAgentVersion(e.target.value)} /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Adopt Environment id (optional)</span><input className={cn(inputFull, 'font-mono')} value={environmentId} onChange={(e) => setEnvironmentId(e.target.value)} /></label>
            <label className="space-y-1"><span className="text-[11px] text-muted-foreground">Model</span><input className={cn(inputFull, 'font-mono')} value={MODEL} readOnly /></label>
          </div>
          <label className="flex items-center gap-2 text-foreground"><input type="checkbox" checked={retention} onChange={(e) => setRetention(e.target.checked)} /> I acknowledge the stateful beta retention</label>
          <div className="flex items-center gap-2">
            <Button kind="ghost" disabled={busy || !profileKey.trim() || !secret} onClick={() => run(true)}>Probe (read-only)</Button>
            <Button kind="primary" disabled={busy || !profileKey.trim() || !displayName.trim() || !secret || !retention} onClick={() => run(false)}>Save profile</Button>
          </div>
        </div>
      </Card>
      {preview && <Card title="Probe result"><p className="text-[12px] text-foreground">Agent <span className="font-mono">{preview.anthropicAgentId}</span> version <span className="font-mono">{preview.agentVersion}</span>, Environment <span className="font-mono">{preview.environmentId}</span>. Nothing was saved.</p></Card>}
    </div>
  );
}
