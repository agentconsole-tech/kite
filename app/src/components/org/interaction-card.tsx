// An agent's question form or confirmation, as the Board answers it
// (Inbox → Questions and the task panel). Validation and the result text
// come from Rust (org-core interactions); this only collects the input.
// Drafts survive switching items, dismiss/reopen and reloads (per request
// id in local storage).

import { useState } from 'react';
import { useDraft } from '../../lib/drafts';
import { Check, EyeOff, RotateCcw, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { orgErrorMessage, resolveInteraction, setInteractionDismissed } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Answer, Confirmation, Interaction, InteractionResponse, Question } from '../../types/org';
import { ago, Button, ErrorNote, inputFull } from './ui';

type Draft = { answers: Record<string, Answer>; selected: string[] | null; reason: string };
const EMPTY: Draft = { answers: {}, selected: null, reason: '' };

const OUTCOME: Record<string, string> = {
  answered: 'Answered',
  accepted: 'Accepted',
  rejected: 'Declined',
  superseded_by_comment: 'Answered in the thread',
  superseded_by_newer_request: 'Replaced',
  task_closed: 'Closed',
};

const DELIVERY: Record<string, string> = {
  pending: 'waiting for the agent’s next run',
  claimed: 'being sent to the agent',
  delivered: 'the agent has it',
  dropped: 'not sent (task closed)',
};

function QuestionField({
  q,
  value,
  onChange,
  disabled,
  hidePrompt,
}: {
  q: Question;
  value: Answer | undefined;
  onChange: (a: Answer) => void;
  disabled: boolean;
  /** The card title already shows it (single untitled question). */
  hidePrompt: boolean;
}) {
  const a: Answer = value ?? { questionId: q.id, optionIds: [] };
  const toggle = (id: string) =>
    onChange({
      ...a,
      optionIds: q.mode === 'single' ? [id] : a.optionIds.includes(id) ? a.optionIds.filter((x) => x !== id) : [...a.optionIds, id],
      // A single choice is one option or a written answer, not both.
      text: q.mode === 'single' ? undefined : a.text,
    });
  return (
    <fieldset className="space-y-1.5" disabled={disabled}>
      {!hidePrompt && (
        <legend className="text-[13px] font-medium text-foreground">
          {q.prompt}
          {!q.required && <span className="ml-1.5 text-[11px] font-normal text-muted-foreground">optional</span>}
        </legend>
      )}
      {q.helpText && <p className="text-[11px] text-muted-foreground">{q.helpText}</p>}
      {q.mode !== 'text' && (
        <div className="space-y-1">
          {q.options.map((o) => (
            <label key={o.id} className="flex items-start gap-2 text-[12px] text-foreground cursor-pointer">
              <input
                type={q.mode === 'single' ? 'radio' : 'checkbox'}
                name={`q-${q.id}`}
                className="mt-0.5"
                checked={a.optionIds.includes(o.id)}
                onChange={() => toggle(o.id)}
              />
              <span>
                {o.label}
                {o.description && <span className="block text-[11px] text-muted-foreground">{o.description}</span>}
              </span>
            </label>
          ))}
        </div>
      )}
      {(q.mode === 'text' || q.allowCustom) && (
        <textarea
          className={cn(inputFull, q.mode === 'text' ? 'min-h-[64px]' : 'min-h-[36px]')}
          value={a.text ?? ''}
          maxLength={q.maxLength}
          placeholder={q.mode === 'text' ? 'Your answer' : 'Or write your own'}
          onChange={(e) => onChange({ ...a, text: e.target.value, optionIds: q.mode === 'single' && e.target.value ? [] : a.optionIds })}
        />
      )}
    </fieldset>
  );
}

function ConfirmationBody({ c, selected, onToggle, disabled }: { c: Confirmation; selected: string[]; onToggle: (id: string) => void; disabled: boolean }) {
  return (
    <div className="space-y-2">
      {c.details && <pre className="text-[12px] bg-background border border-border rounded-lg p-3 whitespace-pre-wrap max-h-72 overflow-auto font-sans">{c.details}</pre>}
      {c.options && c.options.length > 0 && (
        <fieldset className="space-y-1" disabled={disabled}>
          {c.options.map((o) => (
            <label key={o.id} className="flex items-start gap-2 text-[12px] text-foreground cursor-pointer">
              <input type="checkbox" className="mt-0.5" checked={selected.includes(o.id)} onChange={() => onToggle(o.id)} />
              <span>
                {o.label}
                {o.description && <span className="block text-[11px] text-muted-foreground">{o.description}</span>}
              </span>
            </label>
          ))}
        </fieldset>
      )}
    </div>
  );
}

/** Full form (Inbox detail, task panel). `onChanged` reloads the caller's lists. */
export function InteractionCard({ i, onChanged, compact }: { i: Interaction; onChanged: () => void; compact?: boolean }) {
  const [draft, update, clearDraft] = useDraft<Draft>(`interaction.${i.id}`, EMPTY);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const open = i.status === 'pending';
  const req = i.request;
  const confirmation = req.kind === 'ask_user_questions' ? null : req;
  const selected = draft.selected ?? confirmation?.defaultSelected ?? [];

  const act = async (fn: () => Promise<unknown>, settles: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      // Dismissing keeps the draft for when it's reopened.
      if (settles) clearDraft();
      onChanged();
    } catch (e) {
      setError(orgErrorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  const send = (response: InteractionResponse) => act(() => resolveInteraction(i.id, response), true);
  const dismiss = (dismissed: boolean) => act(() => setInteractionDismissed(i.id, dismissed), false);

  const disabled = busy || !i.actionable;
  const asker = i.createdByName ?? 'The Board';

  return (
    <div className={cn('rounded-xl border bg-surface space-y-3', compact ? 'p-3' : 'p-4', open ? 'border-accent/40' : 'border-border')}>
      <div className="space-y-0.5">
        <p className="text-[11px] text-muted-foreground">
          {asker} asked {ago(i.createdAt)}
          {i.dismissedAt && open && ' · dismissed'}
          {!open && ` · ${OUTCOME[i.outcome ?? i.status] ?? i.status}${i.resolvedAt ? ` ${ago(i.resolvedAt)}` : ''}`}
        </p>
        <h3 className="text-[14px] font-semibold text-foreground">{req.kind === 'ask_user_questions' ? req.title || (req.questions.length === 1 ? req.questions[0].prompt : 'Questions') : req.prompt}</h3>
      </div>

      {open ? (
        <>
          {req.kind === 'ask_user_questions' ? (
            <div className="space-y-4">
              {req.questions.map((q) => (
                <QuestionField
                  key={q.id}
                  q={q}
                  hidePrompt={!req.title && req.questions.length === 1}
                  disabled={disabled}
                  value={draft.answers[q.id]}
                  onChange={(a) => update((d) => ({ ...d, answers: { ...d.answers, [q.id]: a } }))}
                />
              ))}
            </div>
          ) : (
            <ConfirmationBody
              c={confirmation!}
              selected={selected}
              disabled={disabled}
              onToggle={(id) => update((d) => ({ ...d, selected: selected.includes(id) ? selected.filter((x) => x !== id) : [...selected, id] }))}
            />
          )}
          {confirmation && (
            <input
              className={inputFull}
              disabled={disabled}
              value={draft.reason}
              onChange={(e) => update((d) => ({ ...d, reason: e.target.value }))}
              placeholder={confirmation.rejectRequiresReason ? 'Why you’re declining (required to decline)' : 'Reason, if you decline (optional)'}
            />
          )}
          {!i.actionable && i.notActionableReason && <p className="text-[11px] text-muted-foreground">{i.notActionableReason}</p>}
          <ErrorNote message={error} />
          <div className="flex flex-wrap items-center gap-2">
            {req.kind === 'ask_user_questions' ? (
              <Button kind="primary" disabled={disabled} onClick={() => send({ action: 'answer', answers: Object.values(draft.answers) })}>
                <Check size={13} /> {req.submitLabel || 'Send answer'}
              </Button>
            ) : (
              <>
                {confirmation!.secret && (
                  <Button kind="secondary" onClick={() => useOrgUiStore.getState().setSection('secrets')}>
                    Open Secrets ({confirmation!.secret})
                  </Button>
                )}
                {confirmation!.connection && (
                  <Button kind="secondary" onClick={() => useOrgUiStore.getState().setSection('connectors')}>
                    Open Connectors ({confirmation!.connection})
                  </Button>
                )}
                <Button kind="primary" disabled={disabled} onClick={() => send({ action: 'accept', selected: req.kind === 'request_checkbox_confirmation' ? selected : [] })}>
                  <Check size={13} /> {confirmation!.acceptLabel || 'Accept'}
                </Button>
                <Button kind="danger" disabled={disabled} onClick={() => send({ action: 'reject', reason: draft.reason.trim() || undefined })}>
                  <X size={13} /> {confirmation!.rejectLabel || 'Decline'}
                </Button>
              </>
            )}
            {i.dismissedAt ? (
              <Button kind="ghost" disabled={busy} onClick={() => dismiss(false)} title="Back to the Inbox">
                <RotateCcw size={13} /> Reopen
              </Button>
            ) : (
              <Button kind="ghost" disabled={busy} onClick={() => dismiss(true)} title="Hide from the Inbox. It isn’t answered; the agent keeps waiting.">
                <EyeOff size={13} /> Dismiss
              </Button>
            )}
            {i.continuation !== 'none' && <span className="text-[11px] text-muted-foreground">{asker} is waiting for this.</span>}
          </div>
        </>
      ) : (
        <div className="space-y-1">
          {i.summary && <pre className="text-[12px] text-foreground whitespace-pre-wrap font-sans">{i.summary}</pre>}
          {i.delivery && <p className="text-[11px] text-muted-foreground">Answer: {DELIVERY[i.delivery]}</p>}
        </div>
      )}
    </div>
  );
}
