import { useEffect, useRef, useState } from 'react';
import { RotateCw, Search, X } from 'lucide-react';
import { Terminal } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { SearchAddon } from '@xterm/addon-search';
import '@xterm/xterm/css/xterm.css';
import { onTermExit, onTermOutput, termResize, termWrite, type OpenedTerminal } from '../../lib/agent-api';

// Links clicked in the terminal open in the system browser.
let openUrl: ((url: string) => Promise<void>) | null = null;
import('@tauri-apps/plugin-opener')
  .then((mod) => {
    openUrl = mod.openUrl;
  })
  .catch(() => {});

/** xterm colors from Kite's theme variables, so light/dark match the app. */
function themeFromCss() {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  return {
    background: v('--hd-background', '#222222'),
    foreground: v('--hd-foreground', '#ededed'),
    cursor: v('--hd-accent', '#f6793a'),
    selectionBackground: v('--hd-surface-active', '#333333'),
  };
}

/**
 * The chat's shell (PLAN 2.f). The shell lives in Rust (agent-terminal) and
 * keeps running when this unmounts — switching tabs or hiding the pane
 * reattaches and replays scrollback. Selecting text copies it (Settings →
 * Agents). ⌘F searches the scrollback.
 */
export function TerminalPane({
  termId,
  open,
  copyOnSelect,
  onExit,
}: {
  /** Terminal id in agent-terminal (a chat id, or `login:<accountId>`). */
  termId: string;
  /** Starts or reattaches the shell at the given size. */
  open: (cols: number, rows: number) => Promise<OpenedTerminal>;
  copyOnSelect: boolean;
  /** Called when the shell exits (e.g. a finished login). */
  onExit?: (code: number | null) => void;
}) {
  const openRef = useRef(open);
  openRef.current = open;
  const onExitRef = useRef(onExit);
  onExitRef.current = onExit;
  const hostRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<SearchAddon | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const copyRef = useRef(copyOnSelect);
  copyRef.current = copyOnSelect;
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState('');
  const [exited, setExited] = useState<number | null | undefined>(undefined);
  const [generation, setGeneration] = useState(0); // bump to restart

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    setExited(undefined);

    const term = new Terminal({
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
      fontSize: 12,
      cursorBlink: true,
      scrollback: 5000,
      theme: themeFromCss(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    const search = new SearchAddon();
    term.loadAddon(search);
    searchRef.current = search;
    termRef.current = term;
    // ⌘F opens the find bar instead of reaching the shell.
    term.attachCustomKeyEventHandler((e) => {
      if (e.type === 'keydown' && e.metaKey && e.key === 'f') {
        setSearching(true);
        return false;
      }
      return true;
    });
    term.loadAddon(new WebLinksAddon((_e, uri) => void openUrl?.(uri)));
    term.open(host);
    fit.fit();

    let disposed = false;
    const unlisten: Promise<() => void>[] = [];

    const start = async () => {
      // Listen before attaching so the shell's first prompt isn't missed.
      unlisten.push(onTermOutput((id, data) => id === termId && term.write(data)));
      unlisten.push(
        onTermExit((id, code) => {
          if (id !== termId) return;
          setExited(code);
          onExitRef.current?.(code);
        }),
      );
      try {
        const opened = await openRef.current(term.cols, term.rows);
        if (disposed) return;
        if (opened.scrollback) term.write(opened.scrollback);
        term.focus();
      } catch (e) {
        term.write(`\r\n\x1b[31m${e instanceof Error ? e.message : String(e)}\x1b[0m\r\n`);
      }
    };
    void start();

    const input = term.onData((d) => void termWrite(termId, d).catch(() => {}));
    const selection = term.onSelectionChange(() => {
      if (copyRef.current && term.hasSelection()) void navigator.clipboard.writeText(term.getSelection()).catch(() => {});
    });

    // Refit on pane resize; tell the PTY the new size.
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (disposed || host.clientWidth === 0) return;
        fit.fit();
        void termResize(termId, term.cols, term.rows).catch(() => {});
      });
    });
    observer.observe(host);

    return () => {
      disposed = true;
      cancelAnimationFrame(frame);
      observer.disconnect();
      input.dispose();
      selection.dispose();
      unlisten.forEach((p) => void p.then((u) => u()));
      searchRef.current = null;
      termRef.current = null;
      term.dispose();
    };
  }, [termId, generation]);

  return (
    <div className="relative h-full min-h-0 bg-background">
      <div ref={hostRef} className="h-full w-full px-2 py-1" />
      {searching && (
        <div className="absolute right-3 top-2 flex items-center gap-1.5 rounded-md border border-border bg-surface px-2 py-1 shadow-lg">
          <Search size={11} className="text-muted-foreground" />
          <input
            autoFocus
            value={query}
            placeholder="Find"
            onChange={(e) => {
              setQuery(e.target.value);
              searchRef.current?.findNext(e.target.value, { incremental: true });
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                if (e.shiftKey) searchRef.current?.findPrevious(query);
                else searchRef.current?.findNext(query);
              } else if (e.key === 'Escape') {
                setSearching(false);
                searchRef.current?.clearDecorations();
                termRef.current?.focus();
              }
            }}
            className="w-40 bg-transparent text-xs text-foreground outline-none placeholder:text-muted-foreground/50"
          />
          <button
            aria-label="Close search"
            onClick={() => {
              setSearching(false);
              searchRef.current?.clearDecorations();
              termRef.current?.focus();
            }}
            className="text-muted-foreground hover:text-foreground"
          >
            <X size={11} />
          </button>
        </div>
      )}
      {exited !== undefined && (
        <div className="absolute inset-x-0 bottom-0 flex items-center justify-between gap-3 border-t border-border bg-surface px-3 py-1.5 text-xs text-muted-foreground">
          <span>Shell exited{exited !== null ? ` (code ${exited})` : ''}.</span>
          <button
            onClick={() => setGeneration((g) => g + 1)}
            className="flex items-center gap-1 rounded border border-border px-2 py-0.5 text-foreground hover:bg-surface-hover"
          >
            <RotateCw size={11} /> Restart
          </button>
        </div>
      )}
    </div>
  );
}
