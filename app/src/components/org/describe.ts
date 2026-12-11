// Plain-language sentences for Ledger entries. The action keys
// (`task.created`, …) are for CSV and filters; people read these.

import type { Agent, LedgerRow } from '../../types/org';
import { actorName, formatMoney } from './ui';

const s = (v: unknown) => (typeof v === 'string' ? v : '');

/** One Ledger entry as a plain sentence. */
export function describeEntry(row: LedgerRow, agents: Agent[] | null): string {
  const who = actorName(row.actor, agents);
  const d = row.details ?? {};
  const target = row.agentId ? agents?.find((a) => a.id === row.agentId)?.name ?? 'an agent' : '';
  switch (row.action) {
    case 'org.created':
      return `${who} created the company`;
    case 'agent.created':
      return `${who} hired ${s(d.name) || target}`;
    case 'agent.paused':
      return `${target} was paused${s(d.reason) ? ` — ${s(d.reason)}` : ''}`;
    case 'agent.resumed':
      return `${target} was resumed`;
    case 'agent.terminated':
      return `${who} terminated ${s(d.name) || target}`;
    case 'agent.updated':
      return `${who} changed ${target}'s ${((d.changedKeys as string[]) ?? []).join(', ') || 'settings'}`;
    case 'agent.config_restored':
      return `${who} restored an earlier setup of ${target}`;
    case 'agent.hire_approved':
      return `${who} approved hiring ${target}`;
    case 'agent.hire_rejected':
      return `${who} declined hiring ${target}`;
    case 'task.created':
      return `${who} created ${s(d.identifier)} ${s(d.title)}`;
    case 'task.status_changed':
      return `${who} moved a task from ${s(d.from).replace('_', ' ')} to ${s(d.to).replace('_', ' ')}`;
    case 'task.commented':
      return `${who} commented on a task`;
    case 'task.checked_out':
      return `${who} started a task`;
    case 'task.released':
      return `${who} released a task`;
    case 'task.updated':
      return `${who} updated a task`;
    case 'task.blocker_added':
      return `${who} marked a task as waiting on ${s(d.blockedBy)}`;
    case 'run.queued':
      return `A run was queued for ${target}`;
    case 'run.started':
      return `${target} started working`;
    case 'run.finished':
      return `${target}'s run ${s(d.status) === 'succeeded' ? 'finished' : s(d.status).replace('_', ' ')}${s(d.error) ? `: ${s(d.error)}` : ''}`;
    case 'run.interrupted':
      return `${target}'s run was cut off when Kite closed`;
    case 'run.blocked_by_budget':
      return `${target} wasn't started: budget limit`;
    case 'cost.recorded':
      return `${target} spent ${formatMoney(d.cost as number)}${s(d.model) ? ` on ${s(d.model)}` : ''}`;
    case 'budget.set':
      return `${who} set a ${s(d.scope)} budget of ${formatMoney(d.amount as number)}`;
    case 'budget.incident_opened':
      return `${s(d.name)} ${s(d.threshold) === 'hard_stop' ? 'hit its budget limit' : 'passed its budget warning'} (${formatMoney(d.observed as number)} of ${formatMoney(d.limit as number)})`;
    case 'budget.incident_resolved':
      return `${who} resolved a budget incident`;
    case 'approval.requested':
      return `${who} asked for approval (${s(d.type).replace(/_/g, ' ')})`;
    case 'approval.decided':
      return `${who} ${s(d.status) === 'approved' ? 'approved' : 'declined'} a request`;
    case 'approval.cancelled':
      return `A request was withdrawn${s(d.reason) ? ` — ${s(d.reason)}` : ''}`;
    case 'commentary.submitted':
      return `${who} filed a ${s(d.kind) || 'note'} about its tools or setup`;
    case 'recovery.scheduled':
      return `${target} will retry after a failed run (attempt ${String(d.attempt ?? '')})`;
    case 'recovery.escalated':
      return `A failed run of ${target} needs your attention`;
    case 'recovery.recovered':
      return `${target} recovered after ${String(d.attempts ?? '')} attempt(s)`;
    case 'recovery.retried':
      return `${who} retried ${target}'s failed work`;
    case 'recovery.resolved':
      return `${who} closed a recovery for ${target}`;
    case 'routine.created':
      return `${who} created the routine “${s(d.title)}”`;
    case 'routine.updated':
      return `${who} edited a routine (revision ${String(d.revision ?? '')})`;
    case 'routine.restored':
      return `${who} restored revision ${String(d.from ?? '')} of a routine`;
    case 'routine.activated':
      return `${who} resumed a routine`;
    case 'routine.paused':
      return `${who} paused a routine`;
    case 'routine.archived':
      return `${who} archived a routine`;
    case 'routine.trigger_added':
      return `${who} scheduled a routine: ${s(d.schedule)}`;
    case 'routine.trigger_updated':
      return `${who} ${d.enabled === false ? 'turned off' : 'changed'} a routine schedule (${s(d.schedule)})`;
    case 'routine.trigger_removed':
      return `${who} removed a routine schedule`;
    case 'routine.fired': {
      const how = s(d.source) === 'schedule' ? 'on schedule' : 'with Run now';
      const outcome: Record<string, string> = { task_created: 'created a task', coalesced: 'linked to the open task', skipped: 'was skipped', failed: 'failed' };
      return `A routine ran ${how} and ${outcome[s(d.status)] ?? s(d.status)}${s(d.reason) && s(d.status) !== 'task_created' ? ` — ${s(d.reason)}` : ''}`;
    }
    case 'interaction.created':
      return `${who} asked the Board ${s(d.kind) === 'ask_user_questions' ? 'a question' : 'for a confirmation'}`;
    case 'interaction.resolved':
      return `${who} ${s(d.status) === 'answered' ? 'answered' : s(d.status) === 'accepted' ? 'accepted' : 'declined'} a request`;
    case 'interaction.delivered':
      return `An answer reached the waiting agent`;
    case 'message.queued':
      return `${who} queued a follow-up for the working agent`;
    case 'message.delivered':
      return `A queued follow-up reached the agent`;
    case 'document.created':
      return `${who} created the document “${s(d.key)}”`;
    case 'document.saved':
      return `${who} saved “${s(d.key)}” (revision ${String(d.revision ?? '')})`;
    case 'document.restored':
      return `${who} restored revision ${String(d.from ?? '')} of “${s(d.key)}”`;
    case 'annotation.created':
      return `${who} commented on “${s(d.key)}”`;
    case 'annotation.replied':
      return `${who} replied to a document comment`;
    case 'annotation.resolved':
      return `${who} resolved a document comment`;
    case 'annotation.reopened':
      return `${who} reopened a document comment`;
    case 'attachment.added':
      return `${who} attached ${s(d.fileName)}`;
    case 'work_product.recorded':
      return `${s(d.kind) === 'merge' ? 'The merge' : s(d.kind) === 'branch' ? 'The branch' : `${who}'s link`} “${s(d.title)}” was recorded`;
    case 'conversation.reset':
      return `${who} started a new session with ${target}`;
    case 'conversation.handed_off':
      return `${who} handed off ${s(d.identifier)} from a conversation`;
    case 'plan.edited':
      return `${who} edited a plan`;
    case 'brief.sent':
      return `The morning brief went out: ${s(d.headline)}`;
    case 'agent.autonomy_suggestion_dismissed':
      return `${who} declined more autonomy for ${target}`;
    case 'guard.scanned':
      return `Guard checked ${s(d.repo)}: ${s(d.newRed)} new serious, ${s(d.resolved)} fixed`;
    case 'guard.new_red':
      return `Guard found ${s(d.count)} serious ${d.count === 1 ? 'problem' : 'problems'} in ${s(d.repo)}`;
    case 'guard.resolved':
      return 'A Guard finding is gone';
    case 'guard.reopened':
      return 'A Guard finding is back';
    case 'guard.dismissed':
      return `${who} accepted a Guard finding: ${s(d.note)}`;
    case 'map.drifted':
      return `${s(d.repo)} changed since the last review`;
    case 'map.reviewed':
      return `${who} reviewed the changes in ${s(d.repo)}`;
    case 'map.proposed':
      return `${who} proposed a change to the Map`;
    case 'map.scanned':
      return `${who} scanned ${s(d.repo)}: ${s(d.nodes)} parts`;
    case 'map.owner_set':
      return d.agentId ? `${who} made ${target} an owner on the Map` : `${who} removed an owner on the Map`;
    case 'skill.imported':
      return `${who} imported the skill ${s(d.name)}`;
    case 'skill.removed':
      return `${who} removed the skill ${s(d.name)}`;
    case 'agent.skill_policy_set':
      return `${who} changed which skills ${target} may use`;
    case 'secret.created':
      return `${who} added the secret ${s(d.name)}`;
    case 'secret.updated':
      return `${who} edited the secret ${s(d.name)}`;
    case 'secret.rotated':
      return `${who} rotated a secret to version ${s(d.version)}`;
    case 'secret.deleted':
      return `${who} deleted the secret ${s(d.name)}`;
    case 'secret.delivered':
      return `${target} received ${s(d.name)} as ${s(d.envKey)}`;
    case 'secret.bound':
      return `${who} set ${s(d.envKey)} from a secret`;
    case 'secret.unbound':
      return `${who} removed ${s(d.envKey)}`;
    case 'secret.definition_created':
      return `${who} asked for a personal credential, ${s(d.name)}`;
    case 'secret.definition_deleted':
      return `${who} deleted the personal credential ${s(d.name)}`;
    case 'secret.user_value_set':
      return `${who} set their ${s(d.name)}`;
    case 'secret.user_value_cleared':
      return `${who} cleared a personal credential`;
    case 'agent.key_created':
      return `${who} created the API key ${s(d.name)} for ${target}`;
    case 'agent.key_revoked':
      return `${who} revoked the API key ${s(d.name)} for ${target}`;
    case 'case.created':
      return `${who} opened ${s(d.identifier)} ${s(d.title)}`;
    case 'case.updated':
      return d.from !== d.to ? `${who} moved the case from ${s(d.from)} to ${s(d.to)}` : `${who} changed the case${((d.fields as string[]) ?? []).length ? `: ${(d.fields as string[]).join(', ')}` : ''}`;
    case 'case.parent_set':
      return d.parentId ? `${who} put the case under another case` : `${who} took the case out from under its parent`;
    case 'case.task_linked':
      return `${who} linked ${s(d.identifier)}`;
    case 'case.task_unlinked':
      return `${who} removed ${s(d.identifier)}`;
    case 'case.handoff_requested':
      return `${who} asked to hand the case off`;
    case 'case.handed_off':
      return `${who} handed the case to ${s(d.to)}${s(d.phase) ? ` for ${s(d.phase)}` : ''}`;
    case 'status_card.created':
      return `${who} added the status card ${s(d.title)}`;
    case 'status_card.updated':
      return `${who} changed the status card ${s(d.title)}`;
    case 'status_card.archived':
      return `${who} archived a status card`;
    case 'status_card.restored':
      return `${who} restored a status card`;
    case 'status_card.refreshing':
      return `${who} asked ${target} to refresh a status card`;
    case 'status_card.refreshed':
      return `${target} refreshed a status card`;
    case 'status_card.failed':
      return `A status card's refresh by ${target} failed`;
    case 'connector.connected':
      return `${who} connected Composio`;
    case 'connector.removed':
      return `${who} disconnected Composio`;
    case 'connector.failed':
      return `Composio stopped answering`;
    case 'connector.granted':
      return `${who} gave ${target} access to ${s(d.toolkit)}`;
    case 'connector.revoked':
      return `${who} took ${target}'s access to ${s(d.toolkit)}`;
    case 'connector.policy_set':
      return `${who} set ${s(d.action)} to ${s(d.policy) || 'unreviewed'}`;
    case 'connector.action':
      return `${who}: ${s(d.action)} ${s(d.outcome)}`;
    case 'template.install_started':
      return `${who} started installing the ${s(d.template)} template`;
    case 'template.installed':
      return `${who} installed the ${s(d.template)} template`;
    case 'flow.created':
      return `${who} added the flow ${s(d.name)}`;
    case 'flow.updated':
      return `${who} changed the flow ${s(d.name)}`;
    case 'flow.deleted':
      return `${who} deleted the flow ${s(d.name)}`;
    case 'flow.failed':
      return `The flow ${s(d.name)} started failing`;
    case 'flow.degraded':
      return `${s(d.name)} reports a problem`;
    case 'flow.recovered':
      return `The flow ${s(d.name)} is passing again`;
    case 'policy.rule_added':
      return `${who} always allowed ${target} to run ${s(d.pattern) || s(d.tool)}`;
    case 'policy.rule_removed':
      return `${who} removed an always-allow rule for ${target}`;
    case 'tool.called': {
      const args = (d.details ?? {}) as Record<string, unknown>;
      const subject = s(args.query) || s(args.symbol) || s(args.repo) || s(args.path);
      return `${target || who} called ${row.entityId}${subject ? ` for ${subject}` : ''}${s(d.outcome) === 'error' ? ' — failed' : ''}`;
    }
    default:
      return `${who}: ${row.action.replace(/[._]/g, ' ')}`;
  }
}
