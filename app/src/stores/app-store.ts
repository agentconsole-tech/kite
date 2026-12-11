import { create } from 'zustand';
import type { ActiveMode } from '../types/common';

export type Theme = 'dark' | 'light';
export type ThemeMode = Theme | 'system';

const THEME_KEY = 'kite_theme';
const DARK_QUERY = '(prefers-color-scheme: dark)';

function readThemeMode(): ThemeMode {
  try {
    const saved = localStorage.getItem(THEME_KEY);
    if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
  } catch {
    /* storage unavailable */
  }
  return 'system';
}

function resolveTheme(mode: ThemeMode): Theme {
  if (mode !== 'system') return mode;
  return window.matchMedia(DARK_QUERY).matches ? 'dark' : 'light';
}

interface AppState {
  activeMode: ActiveMode;
  commandPaletteOpen: boolean;
  /** What the user picked. */
  themeMode: ThemeMode;
  /** What is showing — themeMode with 'system' resolved. */
  theme: Theme;

  setActiveMode: (mode: ActiveMode) => void;
  toggleCommandPalette: () => void;
  setThemeMode: (mode: ThemeMode) => void;
  /** Open Settings; with `section` (e.g. "diagnostics", "agents") it lands on that section. */
  openSettings: (section?: string) => void;
  /** The section the next Settings render should show, set by `openSettings(section)`; cleared once read. */
  settingsSection: string | null;
}

export const useAppStore = create<AppState>((set) => ({
  activeMode: 'org',
  commandPaletteOpen: false,
  themeMode: readThemeMode(),
  theme: resolveTheme(readThemeMode()),

  setActiveMode: (mode) => set({ activeMode: mode }),
  toggleCommandPalette: () => set((s) => ({ commandPaletteOpen: !s.commandPaletteOpen })),
  setThemeMode: (mode) => {
    try {
      localStorage.setItem(THEME_KEY, mode);
    } catch {
      /* storage unavailable */
    }
    set({ themeMode: mode, theme: resolveTheme(mode) });
  },

  settingsSection: null,
  openSettings: (section) => set({ activeMode: 'settings', settingsSection: section ?? null }),
}));

// Set before first render so there's no flash of the wrong theme.
document.documentElement.setAttribute('data-theme', useAppStore.getState().theme);

// In 'system' mode, follow the OS appearance as it changes.
window.matchMedia(DARK_QUERY).addEventListener('change', () => {
  const { themeMode } = useAppStore.getState();
  if (themeMode === 'system') useAppStore.setState({ theme: resolveTheme('system') });
});
