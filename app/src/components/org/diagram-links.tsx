// Reverse `diagram_links`: diagrams whose shapes link to this record.
// The caller owns the DocumentViewer, so this file never imports documents.tsx
// (that would be a cycle: documents.tsx renders this card too).

import { useOrgData } from '../../hooks/use-org-data';
import { diagramLinks } from '../../lib/org-api';
import { Card, ErrorNote } from './ui';

/** Compact list of diagrams that reference a task/project/goal/agent/document. */
export function LinkedDiagrams({
  orgId,
  entityType,
  entityId,
  onOpen,
  title = 'Shown in diagrams',
  bare = false,
  showEmpty = false,
}: {
  orgId: string;
  entityType: string;
  entityId: string;
  onOpen: (documentId: string) => void;
  title?: string;
  bare?: boolean;
  showEmpty?: boolean;
}) {
  const links = useOrgData(() => diagramLinks(orgId, entityType, entityId), [orgId, entityType, entityId]);
  const list = links.data ?? [];
  if (!showEmpty && list.length === 0) return null;
  const body = (
    <>
      <ErrorNote message={links.error} />
      {list.length === 0 ? (
        <p className="text-[12px] text-muted-foreground">No diagrams show this yet.</p>
      ) : (
        <ul className="space-y-1 text-[12px]">
          {list.map((d) => (
            <li key={d.documentId}>
              <button onClick={() => onOpen(d.documentId)} className="text-accent hover:underline">
                {d.title || d.key}
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
  return bare ? <>{body}</> : <Card title={title}>{body}</Card>;
}
