// The Ask bar (⌘L, any screen) is Brain: the app's one assistant, with its
// thread, mic, daily brief, company cockpit and settings. To talk to a company
// agent, use its chat (Work → Chats); to give one work, make a task.

import { useEffect, useState } from 'react';
import { Brain } from 'lucide-react';
import { BrainPanel } from '../brain/BrainPanel';
import { useAppStore } from '../../stores/app-store';
import { useOrgUiStore } from '../../stores/org-ui-store';

/**
 * The ⌘L overlay, mounted once in App. Brain mounts on first open and then
 * stays mounted while hidden, so a reply keeps streaming after Escape.
 */
export function AskBar() {
  const askOpen = useOrgUiStore((s) => s.askOpen);
  const closeAsk = useOrgUiStore((s) => s.closeAsk);
  const [mounted, setMounted] = useState(false);
  useEffect(() => {
    if (askOpen) setMounted(true);
  }, [askOpen]);
  if (!mounted) return null;

  return (
    <div hidden={!askOpen}>
      <div className="fixed inset-0 z-[100] bg-black/30" onClick={closeAsk} />
      <div
        role="dialog"
        aria-label="Brain"
        className="fixed top-[8vh] left-1/2 -translate-x-1/2 z-[101] w-[760px] max-w-[calc(100vw-32px)] h-[min(680px,84vh)] rounded-2xl border border-border shadow-2xl overflow-hidden"
      >
        <BrainPanel open={askOpen} onClose={closeAsk} />
      </div>
    </div>
  );
}

/**
 * The floating Brain button (bottom right, above the status bar): opens the
 * Ask bar. Hidden while the bar is open and wherever it would sit on another
 * control: Work → Chats and an
 * open task or document (their composers live in that corner).
 */
export function BrainFab() {
  const askOpen = useOrgUiStore((s) => s.askOpen);
  const openAsk = useOrgUiStore((s) => s.openAsk);
  const section = useOrgUiStore((s) => s.section);
  const taskOpen = useOrgUiStore((s) => s.section === 'task' && !!s.pageTaskId);
  const docOpen = useOrgUiStore((s) => !!s.openDocumentId);
  const activeMode = useAppStore((s) => s.activeMode);
  const covers = (activeMode === 'org' && (section === 'chats' || taskOpen)) || docOpen;
  if (askOpen || covers) return null;

  return (
    <button
      onClick={openAsk}
      title="Brain  ⌘L"
      aria-label="Open Brain"
      className="group fixed bottom-[42px] right-5 z-[90] flex items-center gap-2 h-11 pl-3 pr-3 rounded-full bg-accent text-accent-foreground shadow-lg shadow-black/20 ring-1 ring-black/5 transition-all duration-200 hover:pr-4 hover:shadow-xl hover:-translate-y-0.5 active:translate-y-0"
    >
      <Brain size={18} strokeWidth={2} />
      <span className="max-w-0 overflow-hidden whitespace-nowrap text-[12px] font-medium opacity-0 transition-all duration-200 group-hover:max-w-[90px] group-hover:opacity-100">
        Brain <kbd className="ml-1 font-mono text-[11px] opacity-75">⌘L</kbd>
      </span>
    </button>
  );
}
