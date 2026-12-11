import { useState, useMemo, useEffect } from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { cn } from '../lib/cn';
import { User, Palette, Bot, Info, ExternalLink, Sun, Moon, Monitor, Database, Trash2, Stethoscope, FlaskConical, Terminal, Plug, FolderOpen } from 'lucide-react';
import { useAppStore, type ThemeMode } from '../stores/app-store';
import { LicensesModal } from '../components/settings/licenses-modal';
import { AgentsSettingsSection } from '../components/settings/agents-settings';
import { DiagnosticsSettingsSection } from '../components/settings/diagnostics-settings';
import { WorkspacesSettingsSection } from '../components/settings/workspaces-settings';
import { ExperimentalSettings } from '../components/org/labs';
import { CliAccess } from '../components/org/cli-access';
import { AssistantConnections } from '../components/org/assistants';
import { PluginsSettingsSection } from '../components/settings/plugins-settings';
import { ManagedAgentsSettingsSection } from '../components/settings/managed-agents-settings';
import { useOrgUiStore } from '../stores/org-ui-store';

type Section = 'appearance' | 'agents' | 'data' | 'workspaces' | 'diagnostics' | 'cli' | 'assistants' | 'plugins' | 'managed' | 'experimental' | 'about';

// The everyday sections; power features follow under Advanced.
const SECTIONS: { id: Section; label: string; icon: typeof User }[] = [
  { id: 'appearance', label: 'Appearance', icon: Palette },
  { id: 'agents', label: 'Agents', icon: Bot },
  { id: 'data', label: 'Data', icon: Database },
  { id: 'about', label: 'About', icon: Info },
];

const ADVANCED: { id: Section; label: string; icon: typeof User }[] = [
  { id: 'workspaces', label: 'Workspaces', icon: FolderOpen },
  { id: 'diagnostics', label: 'Diagnostics', icon: Stethoscope },
  { id: 'cli', label: 'CLI access', icon: Terminal },
  { id: 'assistants', label: 'Assistant connections', icon: Plug },
  { id: 'plugins', label: 'Plugins', icon: Plug },
  { id: 'managed', label: 'Managed agents', icon: Bot },
  { id: 'experimental', label: 'Experimental', icon: FlaskConical },
];

const THEMES: { id: ThemeMode; label: string; icon: typeof Sun; preview: { bg: string; surface: string } }[] = [
  { id: 'light', label: 'Light', icon: Sun, preview: { bg: '#ffffff', surface: '#eeeef0' } },
  { id: 'system', label: 'System', icon: Monitor, preview: { bg: 'linear-gradient(135deg, #ffffff 50%, #222222 50%)', surface: '#a1a1a1' } },
  { id: 'dark', label: 'Dark', icon: Moon, preview: { bg: '#222222', surface: '#333333' } },
];

function AppearanceSection() {
  const { themeMode, setThemeMode } = useAppStore();

  return (
    <div>
      <h2 className="text-[15px] font-semibold text-foreground mb-1">Appearance</h2>
      <p className="text-[12px] text-muted-foreground mb-6">Customize the look. System follows your OS setting.</p>
      <div className="flex gap-3" role="radiogroup" aria-label="Theme">
        {THEMES.map((t) => {
          const Icon = t.icon;
          const isActive = themeMode === t.id;
          return (
            <button
              key={t.id}
              type="button"
              role="radio"
              aria-checked={isActive}
              onClick={() => setThemeMode(t.id)}
              className={cn(
                'w-28 rounded-xl border-2 overflow-hidden transition-all',
                isActive ? 'border-accent shadow-md shadow-accent/10' : 'border-border hover:border-border-bright'
              )}
            >
              {/* Mini preview */}
              <div className="h-14 p-2 flex flex-col gap-1" style={{ background: t.preview.bg }}>
                <div className="h-1.5 w-10 rounded-full" style={{ backgroundColor: t.preview.surface }} />
                <div className="h-1.5 w-14 rounded-full" style={{ backgroundColor: t.preview.surface }} />
                <div className="h-1.5 w-8 rounded-full" style={{ backgroundColor: t.preview.surface }} />
              </div>
              <div className="flex items-center justify-center gap-1.5 py-2 bg-surface">
                <Icon size={12} className={isActive ? 'text-accent' : 'text-muted-foreground'} />
                <span className={cn('text-[11px] font-medium', isActive ? 'text-accent' : 'text-muted-foreground')}>
                  {t.label}
                </span>
              </div>
            </button>
          );
        })}
      </div>
    </div>
  );
}

function DataSection() {
  const [cleared, setCleared] = useState<string | null>(null);

  const storageUsed = useMemo(() => {
    let total = 0;
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (key) total += (localStorage.getItem(key)?.length ?? 0) * 2; // UTF-16
    }
    return (total / 1024).toFixed(0);
  }, [cleared]);

  const handleClearAll = () => {
    localStorage.clear();
    setCleared('all');
    setTimeout(() => window.location.reload(), 500);
  };

  return (
    <div>
      <h2 className="text-[15px] font-semibold text-foreground mb-1">Data</h2>
      <p className="text-[12px] text-muted-foreground mb-6 leading-relaxed">
        Manage local storage. Using ~{storageUsed} KB of ~5,000 KB.
      </p>

      <div className="space-y-4">
        <div className="flex items-center justify-between py-3 px-4 rounded-xl border border-error/20 bg-error/5">
          <div>
            <p className="text-[12px] text-foreground">Clear All Local Data</p>
            <p className="text-[11px] text-muted-foreground/60">Theme, drafts and screen layout saved in this window. Your companies and agents are kept.</p>
          </div>
          <button
            onClick={handleClearAll}
            className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-error/20 text-[11px] text-error hover:bg-error/10 transition-colors"
          >
            <Trash2 size={11} />
            {cleared === 'all' ? 'Clearing...' : 'Clear All'}
          </button>
        </div>
      </div>
    </div>
  );
}

export function SettingsView() {
  const [active, setActive] = useState<Section>('appearance');
  // A fix button elsewhere (e.g. under an error) can ask for a section.
  const wanted = useAppStore((s) => s.settingsSection);
  useEffect(() => {
    if (!wanted) return;
    if ([...SECTIONS, ...ADVANCED].some((s) => s.id === wanted)) setActive(wanted as Section);
    useAppStore.setState({ settingsSection: null });
  }, [wanted]);
  const [appVersion, setAppVersion] = useState('');
  const [showLicenses, setShowLicenses] = useState(false);
  const activeOrgId = useOrgUiStore((s) => s.activeOrgId);

  useEffect(() => {
    getVersion().then(setAppVersion);
  }, []);

  return (
    <div className="flex h-full">
      <div className="w-52 border-r border-border bg-muted/20 p-3 space-y-0.5 shrink-0">
        <p className="px-3 py-2 text-[11px] text-muted-foreground/40 uppercase tracking-[0.1em] font-medium">Settings</p>
        {SECTIONS.map(({ id, label, icon: Icon }) => (
          <button key={id} onClick={() => setActive(id)} className={cn(
            'w-full flex items-center gap-2.5 px-3 py-2 rounded-lg text-[12px] transition-all duration-200 relative',
            active === id ? 'bg-accent-subtle text-accent font-medium' : 'text-muted-foreground hover:text-foreground hover:bg-surface-hover'
          )}>
            {active === id && <div className="absolute left-0 top-1/2 -translate-y-1/2 w-[3px] h-3.5 rounded-r-full bg-accent" />}
            <Icon size={14} />
            {label}
          </button>
        ))}
        <p className="px-3 pt-4 pb-2 text-[11px] text-muted-foreground/40 uppercase tracking-[0.1em] font-medium">Advanced</p>
        {ADVANCED.map(({ id, label, icon: Icon }) => (
          <button key={id} onClick={() => setActive(id)} className={cn(
            'w-full flex items-center gap-2.5 px-3 py-2 rounded-lg text-[12px] transition-all duration-200 relative',
            active === id ? 'bg-accent-subtle text-accent font-medium' : 'text-muted-foreground hover:text-foreground hover:bg-surface-hover'
          )}>
            {active === id && <div className="absolute left-0 top-1/2 -translate-y-1/2 w-[3px] h-3.5 rounded-r-full bg-accent" />}
            <Icon size={14} />
            {label}
          </button>
        ))}
      </div>
      <div className="flex-1 p-8 overflow-y-auto max-w-xl">
        {active === 'appearance' && <AppearanceSection />}
        {active === 'agents' && <AgentsSettingsSection />}
        {active === 'data' && <DataSection />}
        {active === 'workspaces' && <WorkspacesSettingsSection />}
        {active === 'diagnostics' && <DiagnosticsSettingsSection />}
        {active === 'cli' && <CliAccess />}
        {active === 'assistants' && <AssistantConnections />}
        {active === 'plugins' && (activeOrgId ? <PluginsSettingsSection orgId={activeOrgId} /> : <p className="text-[12px] text-muted-foreground">Open a company first: plugin settings are per company.</p>)}
        {active === 'managed' && (activeOrgId ? <ManagedAgentsSettingsSection orgId={activeOrgId} /> : <p className="text-[12px] text-muted-foreground">Open a company first: managed-agent profiles are per company.</p>)}
        {active === 'experimental' && <ExperimentalSettings />}
        {active === 'about' && (
          <div>
            <h2 className="text-[15px] font-semibold text-foreground mb-1">About</h2>
            <div className="space-y-3 text-[12px] text-muted-foreground mt-4">
              <div className="flex justify-between py-2 border-b border-border/30"><span>Version</span><span className="font-mono text-foreground">{appVersion}</span></div>
              <div className="flex justify-between py-2 border-b border-border/30"><span>Runtime</span><span className="font-mono text-foreground">Tauri 2.x</span></div>
              <p className="text-muted-foreground/50 pt-2">Your AI team, on a leash.</p>
              <a href="https://kite.velm.in" className="flex items-center gap-1 text-accent text-[11px] hover:underline mt-2">kite.velm.in <ExternalLink size={10} /></a>
              <button
                onClick={() => setShowLicenses(true)}
                className="flex items-center gap-1 text-muted-foreground hover:text-foreground text-[11px] hover:underline mt-1 transition-colors"
              >
                Third-party licenses
              </button>
            </div>
          </div>
        )}
      </div>
      {showLicenses && <LicensesModal onClose={() => setShowLicenses(false)} />}
    </div>
  );
}
