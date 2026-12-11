// Task documents, attachments and work products (documents-artifacts). The
// task panel shows them as three short lists; a document opens in a viewer
// where you select text to comment (threads follow the text across edits:
// Rust re-anchors them on every save), edit with stale-edit protection, and
// restore revisions. Offsets sent to Rust are code points (Array.from), the
// same unit Rust's anchors use. Agent-drawn diagrams (format `excalidraw`)
// open in DiagramView instead: no text edit or comments, revisions still work.

import { useEffect, useMemo, useRef, useState } from 'react';
import { Download, Eye, FileText, GitBranch, GitMerge, Link2, MessageSquare, Paperclip, Pencil, Plus, RotateCcw, Workflow, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import {
  addWorkProduct,
  attachFile,
  attachmentPreview,
  uploadDocument,
  documentBlocks,
  createAnnotation,
  documentRevisions,
  getDocument,
  listAnnotations,
  listAgents,
  listAttachments,
  listDocuments,
  listWorkProducts,
  orgErrorMessage,
  putDocument,
  replyAnnotation,
  restoreDocumentRevision,
  saveAttachment,
  setAnnotationResolved,
} from '../../lib/org-api';
import { RichBlocks } from './rich';
import { DiagramView } from './diagram';
import { LinkedDiagrams } from './diagram-links';
import type { Agent, AnnotationThread, Attachment, AttachmentPreview, Document, WorkProductKind } from '../../types/org';
import { actorName, ago, Button, Card, ErrorNote, inputFull, NotFound } from './ui';

function useAct() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      return true;
    } catch (e) {
      setError(orgErrorMessage(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, act };
}

const ANCHOR_NOTE: Record<string, string> = {
  stale: 'The text changed; this may point at a reworded passage.',
  orphaned: 'The quoted text is no longer in the document.',
};

/** The body with open threads highlighted; reports selections as code-point offsets. */
function AnnotatedBody({ doc, threads, active, onSelect, onPick }: {
  doc: Document;
  threads: AnnotationThread[];
  active: string | null;
  onSelect: (range: { from: number; to: number; quote: string } | null) => void;
  onPick: (id: string) => void;
}) {
  const ref = useRef<HTMLPreElement>(null);
  const chars = useMemo(() => Array.from(doc.body), [doc.body]);
  // Segments split at every highlight boundary.
  const segments = useMemo(() => {
    const shown = threads.filter((t) => t.status === 'open' && t.anchorState !== 'orphaned');
    const cuts = new Set<number>([0, chars.length]);
    shown.forEach((t) => {
      cuts.add(Math.min(t.anchor.sourceStart, chars.length));
      cuts.add(Math.min(t.anchor.sourceEnd, chars.length));
    });
    const points = [...cuts].sort((a, b) => a - b);
    return points.slice(0, -1).map((start, i) => {
      const end = points[i + 1];
      const over = shown.filter((t) => t.anchor.sourceStart <= start && t.anchor.sourceEnd >= end && t.anchor.sourceEnd > t.anchor.sourceStart);
      return { text: chars.slice(start, end).join(''), threads: over };
    });
  }, [chars, threads]);

  const onMouseUp = () => {
    const sel = window.getSelection();
    const pre = ref.current;
    if (!sel || !pre || sel.isCollapsed || !pre.contains(sel.anchorNode) || !pre.contains(sel.focusNode)) return onSelect(null);
    const range = sel.getRangeAt(0);
    const before = document.createRange();
    before.setStart(pre, 0);
    before.setEnd(range.startContainer, range.startOffset);
    // UTF-16 lengths → code points (what Rust counts).
    const u16Start = before.toString().length;
    const u16End = u16Start + range.toString().length;
    const from = Array.from(doc.body.slice(0, u16Start)).length;
    const to = Array.from(doc.body.slice(0, u16End)).length;
    onSelect(to > from ? { from, to, quote: range.toString() } : null);
  };

  return (
    <pre ref={ref} onMouseUp={onMouseUp} className="text-[13px] leading-relaxed text-foreground whitespace-pre-wrap break-words font-sans select-text">
      {segments.map((s, i) =>
        s.threads.length ? (
          <mark
            key={i}
            onClick={() => onPick(s.threads[0].id)}
            className={cn('cursor-pointer rounded-sm text-foreground', s.threads.some((t) => t.id === active) ? 'bg-accent/40' : s.threads.some((t) => t.anchorState === 'stale') ? 'bg-warning/25' : 'bg-accent/20')}
          >
            {s.text}
          </mark>
        ) : (
          <span key={i}>{s.text}</span>
        ),
      )}
    </pre>
  );
}

function ThreadCard({ t, active, onPick, agents }: { t: AnnotationThread; active: boolean; onPick: () => void; agents: Agent[] | null }) {
  const [reply, setReply] = useState('');
  const { busy, error, act } = useAct();
  return (
    <div onClick={onPick} className={cn('rounded-lg border p-3 space-y-2 text-[12px]', active ? 'border-accent/60' : 'border-border', t.status === 'resolved' && 'opacity-70')}>
      <blockquote className="border-l-2 border-accent/50 pl-2 text-muted-foreground italic line-clamp-3">{t.anchor.selectedText}</blockquote>
      {t.status === 'open' && ANCHOR_NOTE[t.anchorState] && <p className="text-[11px] text-warning">{ANCHOR_NOTE[t.anchorState]}</p>}
      {t.comments.map((c) => (
        <div key={c.id}>
          <p className="text-[11px] text-muted-foreground">
            <span className="text-foreground font-medium">{actorName(c.author, agents)}</span> · {ago(c.createdAt)}
          </p>
          <p className="text-foreground whitespace-pre-wrap">{c.body}</p>
        </div>
      ))}
      <ErrorNote message={error} />
      <div className="flex gap-1.5">
        <input className={inputFull} value={reply} onChange={(e) => setReply(e.target.value)} placeholder={t.status === 'open' ? 'Reply' : 'Reply to reopen'} />
        <Button disabled={busy || !reply.trim()} onClick={async () => (await act(() => replyAnnotation(t.id, reply))) && setReply('')}>
          Send
        </Button>
        <Button kind="ghost" disabled={busy} onClick={() => act(() => setAnnotationResolved(t.id, t.status === 'open'))}>
          {t.status === 'open' ? 'Resolve' : 'Reopen'}
        </Button>
      </div>
    </div>
  );
}

/** A document: read and comment, edit (refused if someone saved meanwhile), revisions. */
export function DocumentViewer({ documentId, onClose }: { documentId: string; onClose: () => void }) {
  const doc = useOrgData(() => getDocument(documentId), [documentId]);
  const threads = useOrgData(() => listAnnotations(documentId), [documentId]);
  const revisions = useOrgData(() => documentRevisions(documentId), [documentId, doc.data?.revision]);
  const orgId = doc.data?.orgId;
  const agents = useOrgData(() => (orgId ? listAgents(orgId) : Promise.resolve([] as Agent[])), [orgId]);
  const [mode, setMode] = useState<'view' | 'read' | 'edit' | 'history'>('view');
  const blocks = useOrgData(() => documentBlocks(documentId), [documentId, doc.data?.revision]);
  const [selection, setSelection] = useState<{ from: number; to: number; quote: string } | null>(null);
  const [comment, setComment] = useState('');
  const [active, setActive] = useState<string | null>(null);
  const [linkedDoc, setLinkedDoc] = useState<string | null>(null);
  const [draft, setDraft] = useState<{ body: string; base: number } | null>(null);
  const { busy, error, act } = useAct();
  const d = doc.data;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  if (!d)
    return doc.error ? (
      <div className="fixed inset-0 z-50 bg-black/40 flex items-center justify-center p-6" onClick={onClose}>
        <div className="bg-background border border-border rounded-xl" onClick={(e) => e.stopPropagation()}>
          <NotFound what="document" error={doc.error} loading={false} onBack={onClose} />
        </div>
      </div>
    ) : null;
  const isDiagram = d.format === 'excalidraw';
  const startEdit = () => {
    setDraft({ body: d.body, base: d.revision });
    setMode('edit');
  };

  return (
    <div className="fixed inset-0 z-50 bg-black/40 flex items-center justify-center p-6" onClick={onClose}>
      <div className="bg-background border border-border rounded-xl w-full max-w-6xl h-full flex flex-col" onClick={(e) => e.stopPropagation()}>
        <header className="flex items-center gap-3 px-5 py-3 border-b border-border">
          {isDiagram ? <Workflow size={15} className="text-muted-foreground" /> : <FileText size={15} className="text-muted-foreground" />}
          <div className="flex-1 min-w-0">
            <h2 className="text-[14px] font-semibold text-foreground truncate">{d.title ?? d.key}</h2>
            <p className="text-[11px] text-muted-foreground">
              <span className="font-mono">{d.key}</span> · revision {d.revision} · {actorName(d.updatedBy, agents.data)} {ago(d.updatedAt)}
            </p>
          </div>
          {(isDiagram ? (['view', 'history'] as const) : (['view', 'read', 'history'] as const)).map((m) => (
            <Button key={m} kind={mode === m ? 'secondary' : 'ghost'} onClick={() => setMode(m)}>
              {m === 'view' ? (isDiagram ? 'Diagram' : 'Formatted') : m === 'read' ? 'Source & comments' : 'Revisions'}
            </Button>
          ))}
          {!isDiagram && (
            <Button kind={mode === 'edit' ? 'secondary' : 'ghost'} onClick={startEdit}>
              <Pencil size={12} /> Edit
            </Button>
          )}
          <button aria-label="Close" onClick={onClose} className="p-1 rounded hover:bg-surface-hover text-muted-foreground">
            <X size={15} />
          </button>
        </header>
        <ErrorNote message={error ?? doc.error} />
        {mode === 'read' && (
          <div className="flex flex-1 min-h-0">
            <div className="flex-1 overflow-y-auto px-6 py-5 space-y-3">
              <AnnotatedBody doc={d} threads={threads.data ?? []} active={active} onSelect={setSelection} onPick={setActive} />
            </div>
            <aside className="w-96 border-l border-border overflow-y-auto p-4 space-y-3">
              {selection ? (
                <div className="rounded-lg border border-accent/50 p-3 space-y-2">
                  <blockquote className="border-l-2 border-accent/50 pl-2 text-[12px] text-muted-foreground italic line-clamp-3">{selection.quote}</blockquote>
                  <textarea className={cn(inputFull, 'min-h-[64px]')} value={comment} onChange={(e) => setComment(e.target.value)} placeholder="Comment on this passage" autoFocus />
                  <div className="flex gap-2">
                    <Button
                      kind="primary"
                      disabled={busy || !comment.trim()}
                      onClick={async () => {
                        if (await act(() => createAnnotation(d.id, d.revision, selection.from, selection.to, comment))) {
                          setComment('');
                          setSelection(null);
                          window.getSelection()?.removeAllRanges();
                        }
                      }}
                    >
                      <MessageSquare size={12} /> Comment
                    </Button>
                    <Button kind="ghost" onClick={() => setSelection(null)}>
                      Cancel
                    </Button>
                  </div>
                </div>
              ) : (
                <p className="text-[11px] text-muted-foreground">Select text to comment on it. Comments follow the text when the document changes.</p>
              )}
              {(threads.data ?? []).map((t) => (
                <ThreadCard key={t.id} t={t} active={active === t.id} onPick={() => setActive(t.id)} agents={agents.data} />
              ))}
            </aside>
          </div>
        )}
        {mode === 'view' && isDiagram && <DiagramView orgId={d.orgId} documentId={d.id} revision={d.revision} />}
        {mode === 'view' && !isDiagram && (
          <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4">
            <RichBlocks blocks={blocks.data ?? []} />
            <LinkedDiagrams orgId={d.orgId} entityType="document" entityId={d.id} onOpen={setLinkedDoc} />
          </div>
        )}
        {mode === 'edit' && draft && (
          <div className="flex-1 flex flex-col p-5 gap-3 min-h-0">
            <textarea className={cn(inputFull, 'flex-1 font-mono text-[12px]')} value={draft.body} onChange={(e) => setDraft({ ...draft, body: e.target.value })} />
            <div className="flex items-center gap-2">
              <Button
                kind="primary"
                disabled={busy}
                onClick={async () => (await act(() => putDocument(d.taskId, { key: d.key, title: d.title, body: draft.body, baseRevision: draft.base }))) && setMode('read')}
              >
                Save revision {d.revision + 1}
              </Button>
              <Button kind="ghost" onClick={() => setMode('read')}>
                Cancel
              </Button>
              {d.revision !== draft.base && <span className="text-[11px] text-warning">Someone saved revision {d.revision} while you edited; saving will be refused. Copy your text, reload, and merge.</span>}
            </div>
          </div>
        )}
        {mode === 'history' && (
          <div className="flex-1 overflow-y-auto p-5 space-y-2">
            {(revisions.data ?? []).map((r) => (
              <details key={r.id} className="rounded-lg border border-border px-3 py-2 text-[12px]">
                <summary className="flex items-center gap-3 cursor-pointer">
                  <span className="font-mono text-muted-foreground">#{r.revision}</span>
                  <span className="flex-1 text-foreground truncate">{r.summary ?? (r.restoredFrom ? `Restored revision ${r.restoredFrom}` : 'Saved')}</span>
                  <span className="text-muted-foreground">
                    {actorName(r.actor, agents.data)} · {ago(r.createdAt)}
                  </span>
                  {r.revision !== d.revision && (
                    <Button kind="ghost" disabled={busy} onClick={() => act(() => restoreDocumentRevision(d.id, r.revision))}>
                      <RotateCcw size={12} /> Restore
                    </Button>
                  )}
                </summary>
                {!isDiagram && <pre className="mt-2 whitespace-pre-wrap text-foreground font-sans max-h-72 overflow-auto">{r.body}</pre>}
              </details>
            ))}
          </div>
        )}
      </div>
      {linkedDoc && <DocumentViewer documentId={linkedDoc} onClose={() => setLinkedDoc(null)} />}
    </div>
  );
}

/** A small thumbnail for an image attachment, loaded only when scrolled into view. */
function AttachmentThumb({ id, orgId }: { id: string; orgId: string }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const seen = new IntersectionObserver(([e]) => {
      if (!e.isIntersecting) return;
      seen.disconnect();
      attachmentPreview(orgId, id).then(
        (p) => {
          if (p.kind === 'image') setSrc(p.dataUrl);
        },
        () => {},
      );
    });
    seen.observe(el);
    return () => seen.disconnect();
  }, [id, orgId]);
  return (
    <span ref={ref} className="flex h-8 w-8 shrink-0 items-center justify-center overflow-hidden rounded border border-border bg-surface">
      {src ? <img src={src} alt="" className="h-full w-full object-cover" /> : <Paperclip size={13} className="text-muted-foreground" />}
    </span>
  );
}

/** An attachment shown by what it is. Also used by the Artifacts gallery. */
export function PreviewPane({ id, orgId }: { id: string; orgId: string }) {
  const [p, setP] = useState<AttachmentPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    attachmentPreview(orgId, id).then(setP, (e) => setError(orgErrorMessage(e)));
  }, [id, orgId]);
  if (error) return <ErrorNote message={error} />;
  if (!p) return null;
  if (p.kind === 'image') return <img src={p.dataUrl} alt="" className="max-h-80 rounded border border-border" />;
  if (p.kind === 'pdf') return <iframe src={p.dataUrl} title="PDF" className="w-full h-[70vh] rounded border border-border" />;
  if (p.kind === 'video') return <video src={p.dataUrl} controls className="max-h-96 rounded border border-border" />;
  if (p.kind === 'rich') return <RichBlocks blocks={p.blocks} />;
  if (p.kind === 'none') return <p className="text-[11px] text-muted-foreground">{p.reason}</p>;
  return (
    <pre className="text-[11px] font-mono bg-surface border border-border rounded p-2 max-h-72 overflow-auto whitespace-pre-wrap">
      {p.text}
      {p.truncated && '\n… (first 256 KB)'}
    </pre>
  );
}

const PRODUCT_ICON: Record<WorkProductKind, typeof GitBranch> = { branch: GitBranch, merge: GitMerge, link: Link2 };

/** Documents, attachments and work products of one task (task panel). */
export function TaskMaterials({ taskId }: { taskId: string }) {
  const docs = useOrgData(() => listDocuments(taskId), [taskId]);
  const files = useOrgData(() => listAttachments(taskId), [taskId]);
  const products = useOrgData(() => listWorkProducts(taskId), [taskId]);
  const [open, setOpen] = useState<string | null>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [newKey, setNewKey] = useState('');
  const [link, setLink] = useState({ title: '', url: '' });
  const { busy, error, act } = useAct();

  const attach = async () => {
    const { open: pick } = await import('@tauri-apps/plugin-dialog');
    const p = await pick({ multiple: false, title: 'Attach a file' });
    if (typeof p === 'string') await act(() => attachFile(taskId, p));
  };
  const upload = async () => {
    const { open: pick } = await import('@tauri-apps/plugin-dialog');
    const p = await pick({ multiple: false, title: 'Upload a Markdown document', filters: [{ name: 'Markdown', extensions: ['md', 'markdown'] }] });
    if (typeof p === 'string') await act(() => uploadDocument(taskId, p));
  };
  const download = async (file: Attachment) => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const dest = await save({ defaultPath: file.fileName });
    if (dest) await act(() => saveAttachment(file.orgId, file.id, dest));
  };

  return (
    <Card title="Documents & files">
      <div className="space-y-3 text-[12px]">
        <ErrorNote message={error} />
        <ul className="space-y-1">
          {(docs.data ?? []).map((d) => (
            <li key={d.id}>
              <button className="flex items-center gap-2 w-full text-left hover:underline" onClick={() => setOpen(d.id)}>
                {d.format === 'excalidraw' ? <Workflow size={13} className="text-muted-foreground" /> : <FileText size={13} className="text-muted-foreground" />}
                <span className="text-foreground">{d.title ?? d.key}</span>
                <span className="text-muted-foreground">rev {d.revision}</span>
                {d.openThreads > 0 && (
                  <span className="ml-auto flex items-center gap-1 text-accent">
                    <MessageSquare size={11} /> {d.openThreads}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ul>
        <form
          className="flex gap-1.5"
          onSubmit={async (e) => {
            e.preventDefault();
            if (await act(() => putDocument(taskId, { key: newKey.trim(), body: '' }))) setNewKey('');
          }}
        >
          <input className={inputFull} value={newKey} onChange={(e) => setNewKey(e.target.value)} placeholder="New document key (e.g. spec)" />
          <Button type="submit" disabled={busy || !newKey.trim()}>
            <Plus size={12} /> Add
          </Button>
        </form>

        <ul className="space-y-1">
          {(files.data ?? []).map((f) => (
            <li key={f.id} className="space-y-1">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setPreview(preview === f.id ? null : f.id)}
                  className="flex min-w-0 flex-1 items-center gap-2 text-left hover:text-accent"
                  title="Preview"
                >
                  {f.contentType.startsWith('image/') ? <AttachmentThumb id={f.id} orgId={f.orgId} /> : <Paperclip size={13} className="shrink-0 text-muted-foreground" />}
                  <span className="text-foreground truncate flex-1">{f.fileName}</span>
                  <span className="text-muted-foreground whitespace-nowrap">{Math.max(1, Math.ceil(f.byteSize / 1024))} KB</span>
                </button>
                <button aria-label="Preview" onClick={() => setPreview(preview === f.id ? null : f.id)} className={cn('p-1 rounded hover:bg-surface-hover', preview === f.id && 'text-accent')}>
                  <Eye size={12} />
                </button>
                <button aria-label="Save as" onClick={() => download(f)} className="p-1 rounded hover:bg-surface-hover">
                  <Download size={12} />
                </button>
              </div>
              {preview === f.id && <PreviewPane id={f.id} orgId={f.orgId} />}
            </li>
          ))}
        </ul>
        <Button disabled={busy} onClick={attach}>
          <Paperclip size={12} /> Attach file
        </Button>
        <Button kind="ghost" disabled={busy} onClick={upload}>
          <FileText size={12} /> Upload document
        </Button>
        <p className="text-[11px] text-muted-foreground">Paste a screenshot anywhere in this task (⌘V) and it attaches here.</p>

        {(products.data ?? []).length > 0 && (
          <ul className="space-y-1 pt-1 border-t border-border/60">
            {products.data!.map((w) => {
              const Icon = PRODUCT_ICON[w.kind];
              return (
                <li key={w.id} className="flex items-center gap-2">
                  <Icon size={13} className="text-muted-foreground" />
                  {w.url ? (
                    <a href={w.url} target="_blank" rel="noreferrer" className="text-accent hover:underline truncate">
                      {w.title}
                    </a>
                  ) : (
                    <span className="text-foreground truncate">{w.title}</span>
                  )}
                  {w.summary && <span className="text-muted-foreground truncate">{w.summary}</span>}
                </li>
              );
            })}
          </ul>
        )}
        <form
          className="flex gap-1.5"
          onSubmit={async (e) => {
            e.preventDefault();
            if (await act(() => addWorkProduct(taskId, link.title, link.url))) setLink({ title: '', url: '' });
          }}
        >
          <input className={inputFull} value={link.title} onChange={(e) => setLink({ ...link, title: e.target.value })} placeholder="Link title (PR, deploy…)" />
          <input className={inputFull} value={link.url} onChange={(e) => setLink({ ...link, url: e.target.value })} placeholder="https://…" />
          <Button type="submit" disabled={busy || !link.title.trim() || !link.url.trim()}>
            <Link2 size={12} />
          </Button>
        </form>
      </div>
      {open && <DocumentViewer documentId={open} onClose={() => setOpen(null)} />}
    </Card>
  );
}
