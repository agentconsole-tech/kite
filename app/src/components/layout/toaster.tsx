import { useEffect } from 'react';
import { CheckCircle2, CircleAlert, Info, TriangleAlert, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useToastStore } from '../../stores/toast-store';
import { useAgentUiStore } from '../../stores/agent-ui-store';
import { useAppStore } from '../../stores/app-store';
import { useOrgUiStore } from '../../stores/org-ui-store';
import { isRunChat, onOrgNotification, orgNotificationsReady } from '../../lib/org-api';
import type { OrgNotification } from '../../types/org';
import { onProactive } from '../../lib/brain-api';
import { getAccount, getAgentSettings, getChat, onQuotaAlert, onTurn, windowLabel } from '../../lib/agent-api';

// System notifications (desktop app only), used when Kite isn't focused
// and Settings → Agents → Notifications is on (off by default). The morning
// brief is the exception: it has its own switch per company (Company settings
// → Morning brief), so it notifies whenever it's sent, asking macOS once.
type NotifyPlugin = typeof import('@tauri-apps/plugin-notification');
let plugin: NotifyPlugin | null = null;
import('@tauri-apps/plugin-notification')
  .then((m) => {
    plugin = m;
  })
  .catch(() => {});

async function systemNotify(title: string, body?: string, always = false) {
  if (document.hasFocus() || !plugin) return;
  if (!always) {
    const settings = await getAgentSettings().catch(() => null);
    if (!settings?.notifications) return;
  }
  let granted = await plugin.isPermissionGranted().catch(() => false);
  if (!granted) granted = (await plugin.requestPermission().catch(() => 'denied')) === 'granted';
  if (granted) plugin.sendNotification({ title, body });
}

// A desktop notification can't carry a click action, so clicking it only
// brings Kite forward. The brief remembers where it should open, and the next
// focus (within an hour) goes there.
const BRIEF_CLICK_WINDOW_MS = 60 * 60 * 1000;
let pendingBrief: { n: OrgNotification; until: number } | null = null;
if (typeof window !== 'undefined') {
  window.addEventListener('focus', () => {
    const p = pendingBrief;
    pendingBrief = null;
    if (p && Date.now() < p.until) openOrgNotification(p.n);
  });
}

const ICONS = { info: Info, success: CheckCircle2, warning: TriangleAlert, error: CircleAlert };
const ICON_COLOR = { info: 'text-info', success: 'text-success', warning: 'text-warning', error: 'text-error' };

/** Bottom-right toast stack, mounted once in App. */
export function Toaster() {
  const { toasts, dismiss } = useToastStore();
  return (
    <div className="pointer-events-none fixed bottom-10 right-4 z-50 flex w-80 flex-col gap-2">
      {toasts.map((t) => {
        const Icon = ICONS[t.kind];
        return (
          <div
            key={t.id}
            role="status"
            className="pointer-events-auto flex items-start gap-2.5 rounded-xl border border-border bg-surface px-3 py-2.5 shadow-xl animate-slide-in"
          >
            <Icon
              size={15}
              className={cn('mt-0.5 shrink-0', ICON_COLOR[t.kind])}
            />
            <div className="min-w-0 flex-1">
              <p className="text-xs font-medium text-foreground">{t.title}</p>
              {t.body && <p className="mt-0.5 truncate text-[11px] text-muted-foreground">{t.body}</p>}
              {t.action && (
                <button
                  onClick={() => {
                    t.action!.run();
                    dismiss(t.id);
                  }}
                  className="mt-1 text-[11px] font-medium text-accent hover:underline"
                >
                  {t.action.label}
                </button>
              )}
            </div>
            <button onClick={() => dismiss(t.id)} aria-label="Dismiss" className="text-muted-foreground hover:text-foreground">
              <X size={12} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

const ORG_TOAST_KIND = { mention: 'info', needs_you: 'warning', status: 'success', comment: 'info', brief: 'info' } as const;

/** Go to what an org notification is about, from anywhere in the app. */
function openOrgNotification(n: OrgNotification) {
  useAppStore.getState().setActiveMode('org');
  const ui = useOrgUiStore.getState();
  if (ui.activeOrgId !== n.orgId) ui.setActiveOrg(n.orgId);
  if (n.target.kind === 'task') ui.openTask(n.target.id);
  else if (n.target.kind === 'chat') ui.openChat(n.target.id);
  else if (n.target.kind === 'sprint') ui.openSprint(n.target.id);
  else if (n.target.kind === 'home') ui.setSection('dashboard');
  else ui.openInbox({ brief: n.kind === 'brief' });
}

/** Show one org notification. Rust decided it matters; the only rule here is
 *  what this window is showing: a task already on screen needs no toast. */
function showOrgNotification(n: OrgNotification) {
  const ui = useOrgUiStore.getState();
  // Toasts belong to the company in view. Another company's Ledger is not
  // context for this window; it will be there when the Board switches. The
  // brief is the exception: it's once a day per company, and opening it
  // switches to that company.
  if (ui.activeOrgId && n.orgId !== ui.activeOrgId && n.kind !== 'brief') return;
  const shown = n.target.kind === 'chat' ? ui.section === 'chats' && ui.selectedChatAgentId === n.target.id : ui.section === 'task' && ui.pageTaskId === n.taskId;
  const inView = document.hasFocus() && useAppStore.getState().activeMode === 'org' && shown;
  if (inView && n.kind !== 'needs_you') return;
  if (n.kind === 'brief' && !document.hasFocus()) pendingBrief = { n, until: Date.now() + BRIEF_CLICK_WINDOW_MS };
  void systemNotify(n.title, n.body, n.kind === 'brief');
  useToastStore.getState().show({
    kind: ORG_TOAST_KIND[n.kind],
    title: n.title,
    body: n.body,
    action: { label: n.target.kind === 'task' ? 'Open task' : n.target.kind === 'chat' ? 'Open chat' : n.target.kind === 'sprint' ? 'Open sprint' : n.target.kind === 'home' ? 'Open dashboard' : 'Open Inbox', run: () => openOrgNotification(n) },
  });
}

/**
 * Toast when an agent finishes or fails in a chat the user isn't looking
 * at (another tab, another page). Mounted once in App so it works from
 * anywhere. Stops by the user (interrupted) don't toast.
 */
export function useAgentTurnToasts() {
  useEffect(() => {
    const sub = onTurn((turn) => {
      if (turn.status !== 'done' && turn.status !== 'error') return;
      if (turn.chatId === useAgentUiStore.getState().viewChatId && document.hasFocus()) return;
      // An org run's chat is announced by its task (org:notification), not as a chat.
      void isRunChat(turn.chatId)
        .catch(() => false)
        .then((isRun) => (isRun ? null : getChat(turn.chatId)))
        .then((chat) => {
          if (!chat) return;
          void systemNotify(turn.status === 'done' ? 'Agent finished' : 'Agent hit an error', chat.title);
          useToastStore.getState().show({
            kind: turn.status === 'done' ? 'success' : 'error',
            title: turn.status === 'done' ? 'Agent finished' : 'Agent hit an error',
            body: chat.title,
            action: { label: 'Open chat', run: () => useAgentUiStore.getState().openChat(chat.id) },
          });
        })
        .catch(() => {});
    });
    // US-6: nudge once when an account crosses 80% of a quota window
    // (agent-runtime decides "crossed"; this only words it).
    const quotaSub = onQuotaAlert((q) => {
      void getAccount(q.accountId)
        .catch(() => null)
        .then((account) =>
          useToastStore.getState().show({
            kind: 'warning',
            title: `${Math.round(q.utilization * 100)}% of your ${windowLabel(q.window).toLowerCase()} limit used`,
            body: `${account ? `${account.label} · ` : ''}resets ${new Date(q.resetsAt * 1000).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' })}`,
          }),
        );
    });
    const orgSub = onOrgNotification(showOrgNotification);
    // Rust holds notifications until this listener exists (the first tick, with a
    // late morning brief or catch-up from while Kite was closed, beats the window).
    void orgSub
      .then(() => orgNotificationsReady())
      .then((held) => held.forEach(showOrgNotification))
      .catch(() => {});
    // Brain spoke first (a reminder came due, a goal went quiet). Already in
    // the thread; toast it unless the Ask bar (Brain) is on screen.
    const brainSub = onProactive((m) => {
      if (document.hasFocus() && useOrgUiStore.getState().askOpen) return;
      const title = m.kind === 'reminder' ? 'Brain: reminder' : 'Brain checked in';
      void systemNotify(title, m.text);
      useToastStore.getState().show({
        kind: 'info',
        title,
        body: m.text,
        action: { label: 'Open Brain', run: () => useOrgUiStore.getState().openAsk() },
      });
    });
    return () => {
      void brainSub.then((unlisten) => unlisten());
      void orgSub.then((unlisten) => unlisten());
      void sub.then((unlisten) => unlisten());
      void quotaSub.then((unlisten) => unlisten());
    };
  }, []);
}
