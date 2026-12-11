// Settings → Plugins: install a local plugin folder, read its manifest,
// enable/disable/remove it, fill the settings it declares for this company,
// and open the pages it contributes. A plugin's code never runs in this page;
// pages are Markdown/text read from its folder.

import { useEffect, useState } from 'react';
import { FolderOpen, Plug, Trash2 } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { installPlugin, listPlugins, orgErrorMessage, pluginConfig, pluginPage, removePlugin, setPluginConfig, setPluginEnabled } from '../../lib/org-api';
import type { Plugin, PluginPageView, PluginSetting } from '../../types/org';
import { Button, Card, Empty, ErrorNote, inputFull } from '../org/ui';

function SettingField({ setting, value, onChange }: { setting: PluginSetting; value: unknown; onChange: (v: unknown) => void }) {
  if (setting.kind === 'boolean') {
    return (
      <label className="flex items-center gap-2 text-[12px] text-foreground">
        <input type="checkbox" checked={Boolean(value)} onChange={(e) => onChange(e.target.checked)} /> {setting.label}
      </label>
    );
  }
  return (
    <label className="block space-y-1">
      <span className="text-[11px] text-muted-foreground">{setting.label}{setting.required ? ' *' : ''}</span>
      <input
        className={inputFull}
        type={setting.kind === 'secret' ? 'password' : setting.kind === 'number' ? 'number' : 'text'}
        value={value == null ? '' : String(value)}
        onChange={(e) => onChange(setting.kind === 'number' ? (e.target.value === '' ? '' : Number(e.target.value)) : e.target.value)}
        autoComplete={setting.kind === 'secret' ? 'off' : undefined}
      />
      {setting.help && <span className="text-[11px] text-muted-foreground">{setting.help}</span>}
    </label>
  );
}

function PluginCard({ plugin, orgId, onChanged, onError }: { plugin: Plugin; orgId: string; onChanged: () => void; onError: (m: string | null) => void }) {
  const [config, setConfig] = useState<Record<string, unknown>>({});
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [page, setPage] = useState<PluginPageView | null>(null);
  useEffect(() => {
    pluginConfig(plugin.id, orgId).then((c) => { setConfig(c); setLoaded(true); }).catch(() => setLoaded(true));
  }, [plugin.id, orgId]);
  const save = async () => {
    setSaving(true);
    try {
      await setPluginConfig(plugin.id, orgId, config);
      onError(null);
    } catch (e) {
      onError(orgErrorMessage(e));
    } finally {
      setSaving(false);
    }
  };
  return (
    <Card title={`${plugin.name} · ${plugin.version}`}>
      <div className="space-y-3 text-[12px]">
        <div className="flex items-start gap-2">
          <Plug size={14} className="mt-0.5 text-muted-foreground" />
          <div className="flex-1 min-w-0">
            <p className="text-foreground">{plugin.description ?? 'No description.'}</p>
            <p className="text-[11px] font-mono text-muted-foreground truncate">{plugin.path}</p>
          </div>
          <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
            <input type="checkbox" checked={plugin.enabled} onChange={(e) => setPluginEnabled(plugin.id, e.target.checked).then(onChanged).catch((x) => onError(orgErrorMessage(x)))} /> Enabled
          </label>
          <button aria-label={`Remove ${plugin.name}`} className="p-1 rounded text-muted-foreground hover:text-error hover:bg-surface-hover" onClick={() => { if (confirm(`Remove ${plugin.name} and its settings?`)) removePlugin(plugin.id).then(onChanged).catch((e) => onError(orgErrorMessage(e))); }}>
            <Trash2 size={12} />
          </button>
        </div>

        {plugin.manifest.contributions.tools.length > 0 && (
          <div>
            <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Tools</p>
            <p className="text-[11px] text-muted-foreground">Declared contributions; this host lists them but does not execute plugin code yet.</p>
            <ul className="mt-1 space-y-0.5">
              {plugin.manifest.contributions.tools.map((t) => <li key={t.name} className="font-mono text-[11px] text-foreground">{t.name} <span className="font-sans text-muted-foreground">{t.description}</span></li>)}
            </ul>
          </div>
        )}

        {plugin.manifest.contributions.pages.length > 0 && (
          <div className="flex flex-wrap gap-2">
            {plugin.manifest.contributions.pages.map((p) => (
              <Button key={p.key} kind="ghost" onClick={() => pluginPage(plugin.id, p.key).then(setPage).catch((e) => onError(orgErrorMessage(e)))}>{p.title}</Button>
            ))}
          </div>
        )}

        {plugin.manifest.contributions.settings.length > 0 && (
          <div className="space-y-2 border-t border-border pt-2">
            <p className="text-[11px] font-semibold uppercase tracking-wider text-muted-foreground">Settings for this company</p>
            {!loaded ? <p className="text-[11px] text-muted-foreground">Loading…</p> : plugin.manifest.contributions.settings.map((s) => (
              <SettingField key={s.key} setting={s} value={config[s.key]} onChange={(v) => setConfig((c) => ({ ...c, [s.key]: v }))} />
            ))}
            <Button disabled={saving} onClick={save}>{saving ? 'Saving…' : 'Save settings'}</Button>
          </div>
        )}

        {page && (
          <div className="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-8" onClick={() => setPage(null)}>
            <div className="bg-background border border-border rounded-xl w-full max-w-2xl max-h-full overflow-y-auto p-5 space-y-3" onClick={(e) => e.stopPropagation()}>
              <div className="flex items-center gap-2">
                <h2 className="text-[14px] font-semibold text-foreground flex-1">{page.title}</h2>
                <Button kind="ghost" onClick={() => setPage(null)}>Close</Button>
              </div>
              <pre className="whitespace-pre-wrap break-words text-[12px] text-foreground">{page.text}</pre>
            </div>
          </div>
        )}
      </div>
    </Card>
  );
}

/** Settings → Plugins. */
export function PluginsSettingsSection({ orgId }: { orgId: string }) {
  const plugins = useOrgData(() => listPlugins(), []);
  const [error, setError] = useState<string | null>(null);
  const install = async () => {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const path = await open({ directory: true, multiple: false, title: 'Choose the plugin folder (with plugin.json)' });
    if (typeof path !== 'string') return;
    try {
      await installPlugin(path);
      plugins.reload();
      setError(null);
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <div className="space-y-4 max-w-3xl">
      <div className="flex items-center gap-2">
        <h2 className="text-[15px] font-semibold text-foreground flex-1">Plugins</h2>
        <Button onClick={install}><FolderOpen size={13} /> Install from folder</Button>
      </div>
      <p className="text-[12px] text-muted-foreground">A local plugin is a folder with <code>plugin.json</code>. Installation and enable/disable are instance-wide; settings are per company. Plugin pages are shown as text, and plugin code does not run in the app.</p>
      <ErrorNote message={error ?? plugins.error} />
      {(plugins.data ?? []).length === 0 ? (
        <Empty>No plugins installed. Install a local development folder to start.</Empty>
      ) : (
        (plugins.data ?? []).map((p) => <PluginCard key={p.id} plugin={p} orgId={orgId} onChanged={plugins.reload} onError={setError} />)
      )}
    </div>
  );
}
