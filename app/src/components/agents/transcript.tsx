import { memo, useEffect, useRef, useState } from 'react';
import { BookmarkPlus, Brain, Check, ChevronRight, ClipboardList, Copy, FileText, Lightbulb, Loader2, ShieldAlert, Square, TriangleAlert, Wrench } from 'lucide-react';
import { addMemory } from '../../lib/agent-api';
import { cn } from '../../lib/cn';
import type { Block, Turn } from '../../types/agent';
import { Markdown } from './markdown';

// ─── Formatting (display only — the numbers come from Rust) ──────────────────

function formatTokens(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : String(n);
}

function formatDuration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  return `${Math.floor(s / 60)}m ${s % 60}s`;
}

// ─── Blocks ──────────────────────────────────────────────────────────────────

function ToolCard({ block, live }: { block: Extract<Block, { kind: 'tool' }>; live: boolean }) {
  const [open, setOpen] = useState(false);
  const hasBody = Boolean(block.detail || block.output);
  return (
    <div className="text-xs">
      <button
        onClick={() => hasBody && setOpen((o) => !o)}
        className={cn('flex w-full items-center gap-2 rounded-md px-1.5 py-0.5 text-left', hasBody && 'hover:bg-surface-hover')}
      >
        {!block.done && live ? (
          <Loader2 size={12} className="shrink-0 animate-spin text-muted-foreground" />
        ) : block.isError ? (
          <TriangleAlert size={12} className="shrink-0 text-error" />
        ) : (
          <Wrench size={12} className="shrink-0 text-muted-foreground" />
        )}
        <span className={cn('min-w-0 flex-1 truncate', block.isError ? 'text-error' : 'text-foreground')}>{block.summary}</span>
        {hasBody && <ChevronRight size={12} className={cn('shrink-0 text-muted-foreground transition-transform', open && 'rotate-90')} />}
      </button>
      {open && (
        <div className="mb-1 ml-5 space-y-1.5 border-l border-border py-1 pl-3">
          {block.detail && <pre className="whitespace-pre-wrap break-all font-mono text-[11px] text-muted-foreground">{block.detail}</pre>}
          {block.output && (
            <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words rounded bg-background p-2 font-mono text-[11px] text-foreground">
              {block.output}
            </pre>
          )}
        </div>
      )}
    </div>
  );
}

function BlockView({ block, live }: { block: Block; live: boolean }) {
  switch (block.kind) {
    case 'text':
      return block.text ? <Markdown text={block.text} /> : null;
    case 'thinking':
      return (
        <div className="flex items-center gap-1.5 px-1.5 py-0.5 text-[11px] text-muted-foreground/70">
          <Brain size={12} />
          {block.estTokens > 0 ? `Thought · about ${formatTokens(block.estTokens)} tokens` : 'Thinking…'}
        </div>
      );
    case 'tool':
      return <ToolCard block={block} live={live} />;
  }
}

// ─── Memory (6.e) ────────────────────────────────────────────────────────────

/** "Used N memories" — click for what was recalled and why. */
function RecalledChip({ recalled }: { recalled: Turn['recalled'] }) {
  const [open, setOpen] = useState(false);
  if (recalled.length === 0) return null;
  return (
    <span className="relative">
      <button onClick={() => setOpen((o) => !o)} aria-expanded={open} className="flex items-center gap-1 rounded px-1 hover:bg-surface-hover hover:text-foreground">
        <Lightbulb size={11} /> {recalled.length} memor{recalled.length === 1 ? 'y' : 'ies'}
      </button>
      {open && (
        <span className="absolute bottom-full left-0 z-20 mb-1 block w-80 rounded-lg border border-border bg-surface p-2 shadow-xl">
          {recalled.map((r) => (
            <span key={r.id} className="block border-b border-border py-1.5 last:border-0">
              <span className="block text-[11px] text-foreground">{r.text}</span>
              <span className="block text-[11px] text-muted-foreground">{r.reason}</span>
            </span>
          ))}
        </span>
      )}
    </span>
  );
}

/** Save part of an answer as a memory, for this project or all projects. */
function RememberForm({ initial, projectId, onDone }: { initial: string; projectId: string; onDone: () => void }) {
  const [text, setText] = useState(initial);
  const [scope, setScope] = useState<'project' | 'all'>('project');
  const [error, setError] = useState<string | null>(null);
  return (
    <div className="mt-2 space-y-2 rounded-lg border border-border bg-surface p-2">
      <textarea
        autoFocus
        rows={3}
        aria-label="Memory"
        value={text}
        onChange={(e) => setText(e.target.value)}
        className="w-full resize-y rounded-md border border-border bg-background px-2 py-1 text-[12px] text-foreground outline-none"
      />
      {error && <p className="text-[11px] text-error">{error}</p>}
      <div className="flex items-center gap-2">
        <select aria-label="Remember for" value={scope} onChange={(e) => setScope(e.target.value as 'project' | 'all')} className="rounded-md border border-border bg-background px-2 py-1 text-[11px] text-foreground outline-none">
          <option value="project">This project</option>
          <option value="all">All projects</option>
        </select>
        <div className="flex-1" />
        <button onClick={onDone} className="text-[11px] text-muted-foreground hover:text-foreground">Cancel</button>
        <button
          onClick={() =>
            addMemory(scope === 'project' ? projectId : null, text)
              .then(onDone)
              .catch((e) => setError(e instanceof Error ? e.message : String(e)))
          }
          className="rounded-md bg-accent px-2.5 py-1 text-[11px] font-medium text-accent-foreground hover:opacity-90"
        >
          Remember
        </button>
      </div>
    </div>
  );
}

// ─── Plan (6.a) ──────────────────────────────────────────────────────────────

export interface PlanActions {
  onApprove: () => void;
  onRevise: () => void;
}

/** A plan proposed in plan mode; actionable only on the latest turn. */
function PlanCard({ plan, actions }: { plan: NonNullable<Turn['plan']>; actions: PlanActions | null }) {
  const [dismissed, setDismissed] = useState(false);
  return (
    <div className="rounded-xl border border-accent/40 bg-accent-subtle/40 p-3">
      <div className="mb-1 flex items-center gap-1.5 text-xs font-semibold text-foreground">
        <ClipboardList size={13} className="text-accent" /> Proposed plan
      </div>
      <div className="max-h-80 overflow-y-auto rounded-lg bg-background px-3 py-1">
        <Markdown text={plan.markdown} />
      </div>
      {actions && !dismissed && (
        <div className="mt-2 flex items-center gap-2">
          <button onClick={actions.onApprove} className="rounded-md bg-accent px-2.5 py-1 text-[11px] font-medium text-accent-foreground hover:opacity-90">
            Approve and build
          </button>
          <button onClick={actions.onRevise} className="rounded-md border border-border px-2.5 py-1 text-[11px] text-foreground hover:bg-surface-hover">
            Revise
          </button>
          <button onClick={() => setDismissed(true)} className="px-1 text-[11px] text-muted-foreground hover:text-foreground">
            Dismiss
          </button>
          <span className="ml-auto text-[11px] text-muted-foreground">Approving switches this chat to Accept edits.</span>
        </div>
      )}
    </div>
  );
}

// ─── Turn ────────────────────────────────────────────────────────────────────

function CopyButton({ text }: { text: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      title="Copy answer"
      aria-label="Copy answer"
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1200);
        });
      }}
      className="rounded p-0.5 hover:bg-surface-hover hover:text-foreground"
    >
      {copied ? <Check size={12} /> : <Copy size={12} />}
    </button>
  );
}

const TurnView = memo(function TurnView({ turn, planActions, projectId }: { turn: Turn; planActions: PlanActions | null; projectId: string }) {
  const live = turn.status === 'running';
  const [remembering, setRemembering] = useState(false);
  const answer = turn.blocks
    .filter((b): b is Extract<Block, { kind: 'text' }> => b.kind === 'text')
    .map((b) => b.text)
    .join('\n\n');

  return (
    // content-visibility lets the webview skip layout/paint for turns
    // scrolled out of view, so long chats stay smooth without a virtual
    // list (which fights streaming, variable-height content).
    <div className="space-y-1.5 [contain-intrinsic-size:auto_400px] [content-visibility:auto]">
      <div className="flex flex-col items-end gap-1">
        {turn.prompt && (
          <div className="max-w-[80%] whitespace-pre-wrap rounded-2xl bg-surface px-3.5 py-2 text-sm text-foreground">{turn.prompt}</div>
        )}
        {turn.attachments.length > 0 && (
          <div className="flex max-w-[80%] flex-wrap justify-end gap-1">
            {turn.attachments.map((p) => (
              <span key={p} title={p} className="flex max-w-56 items-center gap-1 rounded-md border border-border px-2 py-0.5 text-[11px] text-muted-foreground">
                <FileText size={11} className="shrink-0" />
                <span className="truncate">{p.split('/').pop()}</span>
              </span>
            ))}
          </div>
        )}
      </div>

      <div>
        {turn.blocks.map((b, i) => (
          <BlockView key={b.kind === 'tool' ? b.id : i} block={b} live={live} />
        ))}
        {live && turn.blocks.length === 0 && (
          <div className="flex items-center gap-2 py-1 text-xs text-muted-foreground">
            <Loader2 size={13} className="animate-spin" /> Working…
          </div>
        )}
      </div>

      {turn.plan && <PlanCard plan={turn.plan} actions={planActions} />}

      {turn.deniedTools.length > 0 && (
        <div className="flex items-start gap-2 rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground">
          <ShieldAlert size={13} className="mt-0.5 shrink-0 text-warning" />
          <span>
            Not allowed in this mode: {[...new Set(turn.deniedTools)].join(', ')}. Switch the mode below to let the agent
            do more.
          </span>
        </div>
      )}
      {turn.status === 'error' && turn.error && (
        <div className="whitespace-pre-wrap rounded-lg border border-error/40 bg-error/10 px-3 py-2 text-xs text-error">{turn.error}</div>
      )}
      {turn.status === 'interrupted' && (
        <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
          <Square size={10} /> {turn.error ?? 'Stopped'}
        </div>
      )}

      {!live && (
        <div className="flex items-center gap-2 text-[11px] text-muted-foreground/70">
          {turn.durationMs != null && <span>{formatDuration(turn.durationMs)}</span>}
          {turn.model && <span>· {turn.model}</span>}
          {turn.usage && (
            <span>
              · {formatTokens(turn.usage.inputTokens + turn.usage.cacheReadTokens + turn.usage.cacheWriteTokens)} in /{' '}
              {formatTokens(turn.usage.outputTokens)} out
            </span>
          )}
          {answer && <CopyButton text={answer} />}
          {answer && (
            <button
              title="Remember this"
              aria-label="Remember this"
              onClick={() => setRemembering(true)}
              className="rounded p-0.5 hover:bg-surface-hover hover:text-foreground"
            >
              <BookmarkPlus size={12} />
            </button>
          )}
          <RecalledChip recalled={turn.recalled} />
        </div>
      )}
      {remembering && (
        <RememberForm
          // First paragraph of the answer, trimmed — the user edits it down.
          initial={answer.split('\n\n')[0].slice(0, 280)}
          projectId={projectId}
          onDone={() => setRemembering(false)}
        />
      )}
    </div>
  );
});

// ─── Transcript ──────────────────────────────────────────────────────────────

/** Follows the bottom while streaming unless the user scrolled up. */
export function Transcript({ turns, planActions, projectId }: { turns: Turn[]; planActions?: PlanActions | null; projectId: string }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickToBottom = useRef(true);

  useEffect(() => {
    const el = scrollRef.current;
    if (el && stickToBottom.current) el.scrollTop = el.scrollHeight;
  }, [turns]);

  return (
    <div
      ref={scrollRef}
      onScroll={(e) => {
        const el = e.currentTarget;
        stickToBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
      }}
      className="flex-1 overflow-y-auto"
    >
      <div className="mx-auto max-w-4xl space-y-5 px-5 py-4">
        {turns.map((t, i) => (
          <TurnView key={t.id} turn={t} projectId={projectId} planActions={i === turns.length - 1 ? (planActions ?? null) : null} />
        ))}
      </div>
    </div>
  );
}
