import { useMemo, useState } from 'react';
import { X, Search } from 'lucide-react';
import licenseEntries from '../../data/third-party-licenses.json';

interface LicenseEntry {
  name: string;
  version: string;
  license: string;
  ecosystem: 'npm' | 'cargo' | 'asset';
  note?: string;
}

interface Props {
  onClose: () => void;
}

const ECOSYSTEM_LABEL: Record<LicenseEntry['ecosystem'], string> = {
  npm: 'JS',
  cargo: 'Rust',
  asset: 'Asset',
};

/**
 * Kite is closed-source — this isn't an obligation to open our own code, just
 * the (permissive-license-required) copyright/notice list for what we bundle.
 * Generated from `pnpm --filter app licenses list --prod` + `cargo metadata`;
 * full license text per entry lives in app/THIRD_PARTY_NOTICES.md.
 */
export function LicensesModal({ onClose }: Props) {
  const [query, setQuery] = useState('');
  const entries = licenseEntries as LicenseEntry[];

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((e) => e.name.toLowerCase().includes(q) || e.license.toLowerCase().includes(q));
  }, [entries, query]);

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div className="w-[560px] h-[600px] max-h-[85vh] bg-background border border-border rounded-xl shadow-2xl flex flex-col overflow-hidden">
        <div className="flex items-center justify-between px-5 py-3 border-b border-border shrink-0">
          <div>
            <h2 className="text-sm font-semibold text-foreground">Third-Party Licenses</h2>
            <p className="text-[11px] text-muted-foreground/50 mt-0.5">{entries.length} packages — all permissively licensed</p>
          </div>
          <button onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground hover:text-foreground transition-colors">
            <X size={16} />
          </button>
        </div>

        <div className="px-5 pt-3 pb-2 shrink-0">
          <div className="flex items-center gap-2 px-2.5 py-1.5 rounded-lg bg-surface border border-border/50">
            <Search size={12} className="text-muted-foreground/40 shrink-0" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search packages or licenses…"
              autoFocus
              className="flex-1 bg-transparent text-[11px] text-foreground placeholder:text-muted-foreground/30 focus:!shadow-none"
            />
          </div>
        </div>

        <div className="flex-1 overflow-y-auto px-5 pb-5">
          <div className="space-y-0.5">
            {filtered.map((e, i) => (
              <div key={`${e.ecosystem}:${e.name}:${i}`} className="flex items-center gap-2 py-1.5 border-b border-border/20 text-[11px]">
                <span className="w-9 shrink-0 text-[10px] font-mono font-bold text-muted-foreground/40 uppercase">{ECOSYSTEM_LABEL[e.ecosystem]}</span>
                <span className="text-foreground truncate">{e.name}</span>
                {e.version !== '—' && <span className="text-muted-foreground/30 font-mono text-[11px] shrink-0">{e.version}</span>}
                <span className="ml-auto text-muted-foreground/50 font-mono text-[11px] shrink-0">{e.license}</span>
              </div>
            ))}
            {filtered.length === 0 && (
              <div className="py-8 text-center text-[11px] text-muted-foreground/40">No matches</div>
            )}
          </div>
        </div>

        <div className="px-5 py-2.5 border-t border-border shrink-0">
          <p className="text-[11px] text-muted-foreground/40 leading-relaxed">
            Kite is closed-source software. These open-source dependencies are used under their own
            permissive licenses (MIT, Apache-2.0, ISC, BSD, and similar) — this list satisfies their
            notice requirement and places no obligation on Kite's own source. Full text in{' '}
            <span className="font-mono">THIRD_PARTY_NOTICES.md</span>.
          </p>
        </div>
      </div>
    </div>
  );
}
