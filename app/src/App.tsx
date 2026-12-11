// The app's root: theme, then the one main area with
// its global overlays (⌘K palette, ⌘L Ask bar, toasts). Global shortcuts that
// aren't a screen's own live here (⌘K, ⌘L, ⌘N); ⌘↵ belongs to the Inbox.

import { useEffect } from 'react';
import { AppShell } from './components/layout/app-shell';
import { useAppStore } from './stores/app-store';
import { WorkspaceView } from './views/workspace-view';

import { CommandPalette } from './components/command-palette/command-palette';
import { AskBar, BrainFab } from './components/org/ask-bar';
import { useOrgUiStore } from './stores/org-ui-store';
import { Toaster, useAgentTurnToasts } from './components/layout/toaster';
import { ChatViewer } from './components/agents/chat-viewer';
import './styles/globals.css';

function useKeyboardShortcuts() {
  const toggleCommandPalette = useAppStore((s) => s.toggleCommandPalette);

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      switch (e.key) {
        case 'k':
          e.preventDefault();
          toggleCommandPalette();
          break;
        case 'l':
          e.preventDefault();
          useOrgUiStore.getState().toggleAsk();
          break;
        case 'n':
          // ⌘N is New task everywhere (opens Company → Tasks with the composer focused).
          e.preventDefault();
          useOrgUiStore.getState().newTask();
          break;
      }
    };

    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [toggleCommandPalette]);
}

function MainApp() {
  useKeyboardShortcuts();
  useAgentTurnToasts();

  return (
    <>
      <AppShell>
        <WorkspaceView />
      </AppShell>
      <CommandPalette />
      <AskBar />
      <BrainFab />
      <Toaster />
      <ChatViewer />
    </>
  );
}

/** No account and no sign-in: Kite is a local app, so it opens straight in. */
function App() {
  const theme = useAppStore((s) => s.theme);
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
  }, [theme]);

  return <MainApp />;
}

export default App;
