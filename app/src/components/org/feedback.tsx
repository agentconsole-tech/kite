// Feedback on agent output (feedback votes, feedback export):
// thumbs on an agent's comment in the task panel, and Audit → Feedback with
// totals, filters, a redacted trace per vote and a local export. Rust keeps the
// votes, redacts every text and writes the export folder (`rust_org_vote_feedback`,
// `rust_org_feedback_report`, `rust_org_feedback_trace`, `rust_org_export_feedback`).

import { useState } from 'react';
import { FolderDown, ThumbsDown, ThumbsUp } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { exportFeedback, feedbackReport, feedbackTrace, orgErrorMessage, voteFeedback } from '../../lib/org-api';
import type { FeedbackExport, FeedbackFilter, FeedbackTrace, FeedbackVoteValue } from '../../types/org';
import { ago, Button, Empty, ErrorNote } from './ui';

/** Up/down buttons for one agent comment; a down vote asks for an optional reason. */
export function FeedbackButtons({ commentId, current, onChanged }: { commentId: string; current: FeedbackVoteValue | null; onChanged: () => void }) {
  const [error, setError] = useState<string | null>(null);
  const vote = async (v: FeedbackVoteValue) => {
    setError(null);
    try {
      if (current === v) await voteFeedback(commentId, null, null);
      else await voteFeedback(commentId, v, v === 'down' ? window.prompt('What was wrong? (optional)') : null);
      onChanged();
    } catch (e) {
      setError(orgErrorMessage(e));
    }
  };
  return (
    <span className="inline-flex items-center gap-1">
      <button aria-label="Good output" aria-pressed={current === 'up'} title="Good" onClick={() => vote('up')} className={cn('p-0.5 rounded hover:bg-surface-hover', current === 'up' ? 'text-success' : 'text-muted-foreground/60')}>
        <ThumbsUp size={11} />
      </button>
      <button aria-label="Bad output" aria-pressed={current === 'down'} title="Not good" onClick={() => vote('down')} className={cn('p-0.5 rounded hover:bg-surface-hover', current === 'down' ? 'text-error' : 'text-muted-foreground/60')}>
        <ThumbsDown size={11} />
      </button>
      {error && <span className="text-[11px] text-error">{error}</span>}
    </span>
  );
}

/** Audit → Feedback: totals, vote filter, rows with traces, export. */
export function FeedbackTab({ orgId }: { orgId: string }) {
  const [vote, setVote] = useState<FeedbackVoteValue | ''>('');
  const filter: FeedbackFilter = { vote: vote || null };
  const report = useOrgData(() => feedbackReport(orgId, filter), [orgId, vote]);
  const [trace, setTrace] = useState<FeedbackTrace | null>(null);
  const [done, setDone] = useState<FeedbackExport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = (p: Promise<unknown>) => p.catch((e) => setError(orgErrorMessage(e)));
  const exportNow = async () => {
    setError(null);
    const { open } = await import('@tauri-apps/plugin-dialog');
    const dir = await open({ directory: true, title: 'Where should the feedback export go?' });
    if (typeof dir === 'string') run(exportFeedback(orgId, filter, dir).then(setDone));
  };
  const r = report.data;
  return (
    <div className="space-y-3 text-[12px]">
      <div className="flex items-center gap-2">
        {(['', 'up', 'down'] as const).map((v) => (
          <button key={v || 'all'} onClick={() => setVote(v)} className={cn('px-3 py-1 rounded-lg', vote === v ? 'bg-surface-active text-foreground' : 'text-muted-foreground hover:text-foreground')}>
            {v === '' ? 'All' : v === 'up' ? 'Good' : 'Not good'}
          </button>
        ))}
        {r && (
          <span className="text-muted-foreground">
            {r.up} good · {r.down} not good{r.downByAgent.length > 0 && ` · most "not good": ${r.downByAgent.map(([n, c]) => `${n} (${c})`).join(', ')}`}
          </span>
        )}
        <Button className="ml-auto" kind="secondary" onClick={exportNow}>
          <FolderDown size={12} /> Export…
        </Button>
      </div>
      <p className="text-[11px] text-muted-foreground">Export writes a folder on this Mac (index, votes, traces) with tokens and keys removed. Nothing is uploaded.</p>
      {done && (
        <p className="text-success">
          Exported {done.votes} votes to {done.folder}
          {done.redactions > 0 && ` (${done.redactions} secrets removed)`}
        </p>
      )}
      <ErrorNote message={error ?? report.error} />
      {r && r.rows.length === 0 && <Empty>No feedback yet. Use the thumbs on an agent's comment in a task.</Empty>}
      <ul className="space-y-2">
        {r?.rows.map((row) => (
          <li key={row.id} className="rounded-lg border border-border p-3 space-y-1">
            <p className="text-[11px]">
              <span className={row.vote === 'up' ? 'text-success' : 'text-error'}>{row.vote === 'up' ? 'Good' : 'Not good'}</span>
              <span className="text-muted-foreground">
                {' '}
                · {row.agentName} · {row.taskIdentifier} {row.taskTitle} · {ago(row.updatedAt)}
              </span>
            </p>
            <p className="text-foreground line-clamp-2">{row.excerpt}</p>
            {row.reason && <p className="text-muted-foreground">“{row.reason}”</p>}
            <button className="text-[11px] text-accent hover:underline" onClick={() => run(feedbackTrace(row.id).then(setTrace))}>
              Trace
            </button>
            {trace?.vote.id === row.id && (
              <div className="mt-1 rounded bg-muted/30 p-2 space-y-1 text-[11px]">
                <p className="text-muted-foreground">
                  {trace.agentProvider}
                  {trace.agentModel && ` · ${trace.agentModel}`}
                  {trace.run && ` · run ${trace.run.status}, ${trace.run.inputTokens + trace.run.outputTokens} tokens`}
                  {trace.redactions > 0 && ` · ${trace.redactions} removed`}
                </p>
                {trace.context.map((c, i) => (
                  <p key={i} className="text-muted-foreground whitespace-pre-wrap">
                    {c.author}: {c.body}
                  </p>
                ))}
                <p className="text-foreground whitespace-pre-wrap">
                  {trace.target.author}: {trace.target.body}
                </p>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
