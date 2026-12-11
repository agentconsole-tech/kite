// Agent-drawn diagrams on a task (format `excalidraw` documents) and transient
// previews (plan, case journey, Map snapshot). Rust checks, lays out and draws
// them (`org_core::diagram`, `org_core::svg`); this file only shows the SVG.
// The picture is an <img>, never live DOM, following the rule that
// agent-written content doesn't run in the page. Diagrams are read-only: the
// Canvas editor was removed on 2026-12-11, the Excalidraw fork after it.

import { useEffect, useState } from 'react';
import { Workflow } from 'lucide-react';
import { diagramScene, orgErrorMessage } from '../../lib/org-api';
import type { DiagramScene } from '../../types/org';
import { svgDataUrl } from './pan-zoom';
import { ErrorNote } from './ui';

/** A Rust-drawn SVG (a plan, case or Map preview) as an <img>. */
export function StaticDiagram({ svg, alt = 'Diagram' }: { svg: string; alt?: string }) {
  return <img src={svgDataUrl(svg)} alt={alt} className="max-w-full h-auto" />;
}

/** The diagram body of DocumentViewer: a read-only picture and its counts. */
export function DiagramView({ orgId, documentId, revision }: { orgId: string; documentId: string; revision: number }) {
  const [scene, setScene] = useState<DiagramScene | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    diagramScene(orgId, documentId)
      .then((s) => !cancelled && setScene(s))
      .catch((e) => !cancelled && setError(orgErrorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [orgId, documentId, revision]);

  return (
    <div className="flex-1 flex flex-col min-h-0">
      <ErrorNote message={error} />
      <div className="flex items-center gap-3 px-6 py-3 border-b border-border text-[12px] text-muted-foreground">
        <Workflow size={13} />
        {scene ? (
          <span>
            {scene.nodes} box{scene.nodes === 1 ? '' : 'es'} · {scene.edges} arrow{scene.edges === 1 ? '' : 's'} ·{' '}
            {scene.editedByBoard ? 'edited by you' : 'drawn by the agent with diagram_put'}
          </span>
        ) : (
          <span>Drawing…</span>
        )}
      </div>
      <div className="flex-1 overflow-auto p-6 bg-white flex items-start justify-center">
        {scene && <StaticDiagram svg={scene.svg} alt={scene.title} />}
      </div>
    </div>
  );
}
