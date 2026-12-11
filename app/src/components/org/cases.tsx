// Work → Cases: the list with its filters, and one case's page (Work above Details, then
// relatives, documents, handoffs and history). Rust owns the rules and flattens fields into
// dotted rows; a handoff is sent with the version this page read, so a stale one is refused.

import { useState } from 'react';
import { ArrowLeft, Plus, X } from 'lucide-react';
import { useOrgData } from '../../hooks/use-org-data';
import { caseDetail, caseScene, caseTypes, createCase, handOffCase, ledger, linkCaseTask, listAgents, listCases, listProjects, listTasks, orgErrorMessage, unlinkCaseTask, updateCase } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { CaseDetail, CaseStatus, ScenePreview } from '../../types/org';
import { StaticDiagram } from './diagram';
import { describeEntry } from './describe';
import { ago, Button, Card, Empty, ErrorNote, inputCls, inputFull, TaskStatusPill } from './ui';
import { cn } from '../../lib/cn';

const STATUSES: CaseStatus[] = ['draft', 'active', 'waiting', 'done', 'cancelled'];
const words = (s: string) => s.replace(/_/g, ' ');
const cap = (s: string) => s[0].toUpperCase() + s.slice(1);

function NewCaseForm({ orgId, onDone }: { orgId: string; onDone: () => void }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [title, setTitle] = useState('');
  const [caseType, setCaseType] = useState('');
  const [fields, setFields] = useState('{}');
  const [agent, setAgent] = useState('');
  const [request, setRequest] = useState('');
  const [error, setError] = useState<string | null>(null);
  const save = () => {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(fields || '{}');
    } catch {
      setError("Fields aren't valid JSON");
      return;
    }
    createCase({ orgId, title, caseType, fields: parsed, kickoffAgentId: agent || undefined, kickoffRequest: agent ? request : undefined })
      .then(onDone)
      .catch((e) => setError(orgErrorMessage(e)));
  };
  return (
    <div className="space-y-2 border border-border rounded-md p-3 text-[12px]">
      <div className="flex gap-2">
        <input className={inputFull} value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Title, like Refund for Ada" aria-label="Case title" />
        <input className={cn(inputCls, 'w-48')} value={caseType} onChange={(e) => setCaseType(e.target.value)} placeholder="Type, like customer issue" aria-label="Case type" />
      </div>
      <textarea className={cn(inputFull, 'font-mono')} rows={3} value={fields} onChange={(e) => setFields(e.target.value)} aria-label="Fields as JSON" />
      <div className="flex gap-2">
        <select className={cn(inputCls, 'w-44')} value={agent} onChange={(e) => setAgent(e.target.value)} aria-label="First task goes to">
          <option value="">No task yet</option>
          {(agents.data ?? []).filter((a) => a.status !== 'terminated').map((a) => (
            <option key={a.id} value={a.id}>{a.name}</option>
          ))}
        </select>
        {agent && <input className={inputFull} value={request} onChange={(e) => setRequest(e.target.value)} placeholder="What should they do first?" aria-label="First task" />}
        <Button kind="primary" onClick={save} disabled={!title.trim() || !caseType.trim()}>Open case</Button>
        <Button kind="ghost" onClick={onDone}>Cancel</Button>
      </div>
      <ErrorNote message={error} />
    </div>
  );
}

function Handoff({ orgId, c, onError }: { orgId: string; c: CaseDetail; onError: (m: string | null) => void }) {
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const [to, setTo] = useState('');
  const [phase, setPhase] = useState('');
  const [note, setNote] = useState('');
  const send = () =>
    handOffCase(c.id, to, phase.trim() || null, note.trim() || null, c.handoffVersion)
      .then(() => {
        setTo('');
        setPhase('');
        setNote('');
        onError(null);
      })
      .catch((e) => onError(orgErrorMessage(e)));
  return (
    <div className="flex items-center gap-2">
      <select className={cn(inputCls, 'w-40')} value={to} onChange={(e) => setTo(e.target.value)} aria-label="Hand to">
        <option value="">Hand to…</option>
        {(agents.data ?? []).filter((a) => a.status !== 'terminated' && a.status !== 'pending_approval').map((a) => (
          <option key={a.id} value={a.id}>{a.name}</option>
        ))}
      </select>
      <input className={cn(inputCls, 'w-32')} value={phase} onChange={(e) => setPhase(e.target.value)} placeholder="Next phase" aria-label="Next phase" />
      <input className={inputFull} value={note} onChange={(e) => setNote(e.target.value)} placeholder="What they need to know" aria-label="Note" />
      <Button onClick={send} disabled={!to}>Hand off</Button>
    </div>
  );
}

function CasePage({ orgId, id }: { orgId: string; id: string }) {
  const { openCase, openTask } = useOrgUiStore();
  const detail = useOrgData(() => caseDetail(id), [id]);
  const agents = useOrgData(() => listAgents(orgId), [orgId]);
  const tasks = useOrgData(() => listTasks({ orgId, limit: 100 }), [orgId]);
  const history = useOrgData(() => ledger({ orgId, entityType: 'case', entityId: id, limit: 50 }), [orgId, id]);
  const [pick, setPick] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [journey, setJourney] = useState<ScenePreview | null>(null);
  const act = (p: Promise<unknown>) => p.then(() => setError(null)).catch((e) => setError(orgErrorMessage(e)));
  const c = detail.data;
  if (!c) return <div className="p-6"><ErrorNote message={detail.error} /></div>;
  const linked = new Set(c.tasks.map((t) => t.id));
  const closed = c.status === 'done' || c.status === 'cancelled';
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center gap-3 px-6 border-b border-border">
        <Button kind="ghost" className="px-2 py-1" onClick={() => openCase(null)} aria-label="Back to cases"><ArrowLeft size={13} /></Button>
        <span className="text-[12px] text-muted-foreground">{c.identifier}</span>
        <h1 className="text-[13px] font-semibold text-foreground truncate flex-1">{c.title}</h1>
        <Button
          kind="ghost"
          onClick={async () => {
            try {
              setJourney(await caseScene(orgId, id));
            } catch (e) {
              setError(orgErrorMessage(e));
            }
          }}
        >
          Journey
        </Button>
        <select className={cn(inputCls, 'w-28')} value={c.status} onChange={(e) => act(updateCase(id, { status: e.target.value as CaseStatus }))} aria-label="Status">
          {STATUSES.map((s) => (
            <option key={s} value={s}>{cap(s)}</option>
          ))}
        </select>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-4xl">
        <ErrorNote message={error} />
        <p className="text-[12px] text-muted-foreground">
          {cap(words(c.caseType))}{c.phase ? ` · phase ${c.phase}` : ''}{c.summary ? ` · ${c.summary}` : ''}
        </p>
        <Card title="Work">
          <div className="space-y-2 text-[12px]">
            {c.tasks.length === 0 && <Empty>No task yet. An open case doesn't make anyone work: link a task to start.</Empty>}
            {c.tasks.map((t) => (
              <div key={t.id} className="flex items-center gap-2">
                <TaskStatusPill status={t.status} />
                <button className="text-foreground hover:underline truncate" onClick={() => openTask(t.id)}>{t.identifier} {t.title}</button>
                {t.primary && <span className="text-[11px] text-muted-foreground">primary</span>}
                <span className="ml-auto text-muted-foreground">{t.assigneeName ?? 'Unassigned'}</span>
                {!t.primary && <Button kind="ghost" className="px-1.5 py-1" aria-label={`Remove ${t.identifier}`} onClick={() => act(unlinkCaseTask(id, t.id))}><X size={12} /></Button>}
              </div>
            ))}
            <div className="flex items-center gap-2 pt-1">
              <select className={inputFull} value={pick} onChange={(e) => setPick(e.target.value)} aria-label="Task to link">
                <option value="">Link a task…</option>
                {(tasks.data?.tasks ?? []).filter((t) => !linked.has(t.id)).map((t) => (
                  <option key={t.id} value={t.id}>{t.identifier} {t.title}</option>
                ))}
              </select>
              <Button disabled={!pick} onClick={() => { act(linkCaseTask(id, pick)); setPick(''); }}>Link</Button>
            </div>
            {!closed && c.workTaskId && <Handoff orgId={orgId} c={c} onError={setError} />}
          </div>
        </Card>
        <Card title="Details">
          {c.fieldRows.length === 0 ? (
            <Empty>No fields.</Empty>
          ) : (
            <dl className="grid grid-cols-[minmax(120px,max-content)_1fr] gap-x-4 gap-y-1 text-[12px]">
              {c.fieldRows.map((r) => (
                <div key={r.key} className="contents">
                  <dt className="font-mono text-muted-foreground">{r.key}</dt>
                  <dd className="text-foreground break-words">{r.value}</dd>
                </div>
              ))}
            </dl>
          )}
        </Card>
        {(c.parent || c.children.length > 0) && (
          <Card title="Related cases">
            <ul className="space-y-1 text-[12px]">
              {c.parent && (
                <li>Part of <button className="text-foreground hover:underline" onClick={() => openCase(c.parent!.id)}>{c.parent.identifier} {c.parent.title}</button></li>
              )}
              {c.children.map((k) => (
                <li key={k.id}><button className="text-foreground hover:underline" onClick={() => openCase(k.id)}>{k.identifier} {k.title}</button> <span className="text-muted-foreground">{k.status}</span></li>
              ))}
            </ul>
          </Card>
        )}
        {c.documents.length > 0 && (
          <Card title="Documents">
            <ul className="space-y-1 text-[12px]">
              {c.documents.map((d) => (
                <li key={d.documentId}>
                  <button className="text-foreground hover:underline" onClick={() => openTask(d.taskId)}>{d.title ?? d.key}</button>
                  <span className="text-muted-foreground"> on {d.taskIdentifier}, revision {d.revision}</span>
                </li>
              ))}
            </ul>
          </Card>
        )}
        {c.handoffs.length > 0 && (
          <Card title="Handoffs">
            <ul className="space-y-1 text-[12px]">
              {c.handoffs.map((h) => (
                <li key={h.id}>
                  <span className="text-foreground">{h.fromName ?? 'Nobody'} → {h.toName}</span>
                  <span className="text-muted-foreground">{h.phase ? ` for ${h.phase}` : ''}{h.note ? `: ${h.note}` : ''} · {ago(h.createdAt)}</span>
                </li>
              ))}
            </ul>
          </Card>
        )}
        <Card title="History">
          <ul className="space-y-1 text-[12px]">
            {(history.data?.rows ?? []).map((r) => (
              <li key={r.seq} className="flex gap-2">
                <span className="text-foreground flex-1">{describeEntry(r, agents.data)}</span>
                <span className="text-muted-foreground">{ago(r.createdAt)}</span>
              </li>
            ))}
          </ul>
        </Card>
      </div>

      {journey && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-6" onClick={() => setJourney(null)}>
          <div className="flex max-h-[85vh] w-full max-w-5xl flex-col rounded-xl border border-border bg-background shadow-2xl" onClick={(e) => e.stopPropagation()}>
            <header className="flex items-center gap-2 border-b border-border px-4 py-3">
              <span className="text-sm font-medium text-foreground">Journey · {c.identifier}</span>
              <span className="text-[11px] text-muted-foreground">{journey.nodes} nodes · {journey.edges} links</span>
              <button onClick={() => setJourney(null)} className="ml-auto p-1 text-muted-foreground hover:text-foreground" aria-label="Close journey">×</button>
            </header>
            <div className="flex-1 overflow-auto bg-white p-6">
              <StaticDiagram svg={journey.svg} alt="Case journey" />
            </div>
            {journey.outline && <p className="border-t border-border px-4 py-2 text-[11px] text-muted-foreground">{journey.outline}</p>}
          </div>
        </div>
      )}
    </div>
  );
}

/** Work → Cases: search and filter the list, open a new case, open one's page. */
export function CasesSection({ orgId }: { orgId: string }) {
  const { selectedCaseId, openCase } = useOrgUiStore();
  const [search, setSearch] = useState('');
  const [status, setStatus] = useState('');
  const [caseType, setCaseType] = useState('');
  const [project, setProject] = useState('');
  const [adding, setAdding] = useState(false);
  const rows = useOrgData(
    () => listCases({ orgId, search: search || undefined, statuses: status ? [status as CaseStatus] : undefined, caseType: caseType || undefined, projectId: project || undefined }),
    [orgId, search, status, caseType, project],
  );
  const types = useOrgData(() => caseTypes(orgId), [orgId]);
  const projects = useOrgData(() => listProjects(orgId), [orgId]);
  if (selectedCaseId) return <CasePage orgId={orgId} id={selectedCaseId} />;
  const list = rows.data ?? [];
  const filtered = Boolean(search || status || caseType || project);
  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground flex-1">Cases</h1>
        <Button kind="primary" onClick={() => setAdding(true)}><Plus size={13} /> New case</Button>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-5xl">
        {adding && <NewCaseForm orgId={orgId} onDone={() => { setAdding(false); rows.reload(); types.reload(); }} />}
        <div className="flex items-center gap-2">
          <input data-page-search className={inputFull} value={search} onChange={(e) => setSearch(e.target.value)} placeholder="Search cases" aria-label="Search cases" />
          <select className={cn(inputCls, 'w-32')} value={status} onChange={(e) => setStatus(e.target.value)} aria-label="Status">
            <option value="">Open</option>
            {STATUSES.map((s) => (
              <option key={s} value={s}>{cap(s)}</option>
            ))}
          </select>
          <select className={cn(inputCls, 'w-40')} value={caseType} onChange={(e) => setCaseType(e.target.value)} aria-label="Type">
            <option value="">Any type</option>
            {(types.data ?? []).map((t) => (
              <option key={t} value={t}>{cap(words(t))}</option>
            ))}
          </select>
          <select className={cn(inputCls, 'w-40')} value={project} onChange={(e) => setProject(e.target.value)} aria-label="Project">
            <option value="">Any project</option>
            {(projects.data ?? []).map((p) => (
              <option key={p.id} value={p.id}>{p.name}</option>
            ))}
          </select>
        </div>
        <ErrorNote message={rows.error} />
        {rows.data && list.length === 0 && <Empty>{filtered ? 'No case matches.' : 'No cases yet. A case tracks something that outlasts one task, like a customer issue or a contract.'}</Empty>}
        {list.map((c) => (
          <button key={c.id} onClick={() => openCase(c.id)} className="w-full flex items-center gap-3 py-2 border-b border-border/60 text-left text-[12px] hover:bg-muted/40">
            <span className="w-20 shrink-0 text-muted-foreground">{c.identifier}</span>
            <span className="flex-1 min-w-0 truncate text-[13px] text-foreground">{c.title}</span>
            <span className="w-32 truncate text-muted-foreground">{cap(words(c.caseType))}</span>
            <span className="w-20 text-muted-foreground">{cap(c.status)}</span>
            <span className="w-28 truncate text-muted-foreground">{c.ownerName ?? 'No owner'}</span>
            <span className="w-24 truncate text-muted-foreground">{c.phase ?? ''}</span>
            <span className="w-24 text-right whitespace-nowrap text-muted-foreground">{ago(c.updatedAt)}</span>
          </button>
        ))}
      </div>
    </div>
  );
}
