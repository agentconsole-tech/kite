// Artifacts (Company → Work → Artifacts): every document, attached file and
// work product, one stack per task, filtered by media or text. Stacks, order
// and the detail lines come from Rust (`rust_org_artifacts`). Opening a document
// shows its viewer, a file shows its preview, and a work product opens its task.
// Images load their thumbnail only when scrolled into view.

import { useEffect, useRef, useState } from 'react';
import { BarChart3, FileText, Film, GitBranch, Image as ImageIcon, Network, Paperclip, Search, Table2, X } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { attachmentPreview, documentPreview, listArtifacts } from '../../lib/org-api';
import { useOrgUiStore } from '../../stores/org-ui-store';
import type { Artifact, ArtifactMedia } from '../../types/org';
import { DocumentViewer, PreviewPane } from './documents';
import { ago, Empty, ErrorNote, inputCls } from './ui';

const MEDIA_ICON: Record<ArtifactMedia, typeof FileText> = { image: ImageIcon, video: Film, pdf: FileText, document: FileText, table: Table2, chart: BarChart3, diagram: Network, text: FileText, file: Paperclip, link: GitBranch };
const FILTERS: { label: string; media: ArtifactMedia[] }[] = [
  { label: 'All', media: [] },
  { label: 'Images', media: ['image'] },
  { label: 'Videos', media: ['video'] },
  { label: 'Documents', media: ['document', 'pdf'] },
  { label: 'Diagrams', media: ['diagram'] },
  { label: 'Text & data', media: ['text', 'table', 'chart'] },
  { label: 'Files', media: ['file'] },
  { label: 'Work products', media: ['link'] },
];

function Thumb({ item, orgId }: { item: Artifact; orgId: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const seen = new IntersectionObserver(([e]) => {
      if (e.isIntersecting) {
        seen.disconnect();
        if (item.media === 'diagram') {
          documentPreview(orgId, item.id, 0).then((svg) => {
            if (svg) setSrc(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`);
          }, () => {});
        } else {
          attachmentPreview(orgId, item.id).then((p) => {
            if (p.kind === 'image') setSrc(p.dataUrl);
          }, () => {});
        }
      }
    });
    seen.observe(el);
    return () => seen.disconnect();
  }, [item.id, orgId]);
  return <div ref={ref} className="w-8 h-8 rounded border border-border shrink-0 overflow-hidden bg-surface">{src && <img src={src} alt="" className="w-full h-full object-cover" />}</div>;
}

/** Work → Artifacts for one org. */
export function ArtifactsSection({ orgId }: { orgId: string }) {
  const [filter, setFilter] = useState(0);
  const [file, setFile] = useState<Artifact | null>(null);
  const [text, setText] = useState('');
  const [search, setSearch] = useState('');
  const [doc, setDoc] = useState<string | null>(null);
  const openTask = useOrgUiStore((s) => s.openTask);
  // Search as you type, a beat after the last key.
  useEffect(() => {
    const t = setTimeout(() => setSearch(text), 200);
    return () => clearTimeout(t);
  }, [text]);
  const stacks = useOrgData(() => listArtifacts({ orgId, media: FILTERS[filter].media, search: search || null }), [orgId, filter, search]);

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="h-12 shrink-0 flex items-center gap-3 px-6 border-b border-border">
        <h1 className="text-[12px] font-semibold tracking-[0.12em] uppercase text-foreground flex-1">Artifacts</h1>
        <label className="relative">
          <Search size={12} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground" />
          <input data-page-search className={cn(inputCls, 'w-64 pl-7')} value={text} onChange={(e) => setText(e.target.value)} placeholder="Search titles, files, tasks" />
        </label>
        <div className="flex gap-1">
          {FILTERS.map((f, i) => (
            <button
              key={f.label}
              onClick={() => setFilter(i)}
              className={cn('px-2.5 py-1 rounded-md text-[11px]', filter === i ? 'bg-accent-subtle text-accent' : 'text-muted-foreground hover:bg-surface-hover')}
            >
              {f.label}
            </button>
          ))}
        </div>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4 max-w-5xl">
        <ErrorNote message={stacks.error} />
        {(stacks.data ?? []).length === 0 && <Empty>{search || filter ? 'Nothing matches.' : 'Documents, files and work products your agents produce show up here, grouped by task.'}</Empty>}
        {(stacks.data ?? []).map((s) => (
          <section key={s.taskId} className="rounded-xl border border-border">
            <button onClick={() => openTask(s.taskId)} className="w-full flex items-center gap-2 px-4 py-2.5 border-b border-border/60 text-left hover:bg-surface-hover">
              <span className="font-mono text-[11px] text-muted-foreground">{s.taskIdentifier}</span>
              <span className="text-[13px] text-foreground flex-1 truncate">{s.taskTitle}</span>
              <span className="text-[11px] text-muted-foreground">
                {s.items.length} item{s.items.length === 1 ? '' : 's'} · {ago(s.updatedAt)}
              </span>
            </button>
            <ul>
              {s.items.map((a) => {
                const Icon = MEDIA_ICON[a.media];
                return (
                  <li key={`${a.kind}:${a.id}`}>
                    <button
                      onClick={() => (a.kind === 'document' ? setDoc(a.id) : a.kind === 'attachment' ? setFile(a) : openTask(s.taskId))}
                      className="w-full flex items-center gap-3 px-4 py-2 text-left text-[12px] hover:bg-surface-hover"
                    >
                      {a.media === 'image' ? <Thumb item={a} orgId={orgId} /> : <Icon size={13} className="text-muted-foreground shrink-0" />}
                      <span className="text-foreground truncate">{a.title}</span>
                      <span className="text-muted-foreground truncate flex-1">{a.detail}</span>
                      <span className="text-muted-foreground whitespace-nowrap">{ago(a.updatedAt)}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </section>
        ))}
      </div>
      {doc && <DocumentViewer documentId={doc} onClose={() => setDoc(null)} />}
      {file && (
        <div className="fixed inset-0 z-50 bg-black/50 flex items-center justify-center p-8" onClick={() => setFile(null)}>
          <div className="bg-background border border-border rounded-xl w-full max-w-4xl max-h-full overflow-y-auto p-5 space-y-3" onClick={(e) => e.stopPropagation()}>
            <div className="flex items-center gap-2">
              <h2 className="text-[14px] font-semibold text-foreground truncate flex-1">{file.title}</h2>
              <button aria-label="Close" onClick={() => setFile(null)} className="p-1 rounded hover:bg-surface-hover text-muted-foreground"><X size={15} /></button>
            </div>
            <PreviewPane id={file.id} orgId={orgId} />
          </div>
        </div>
      )}
    </div>
  );
}
