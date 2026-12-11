// Draws rich output that Rust has already parsed: Markdown, tables, charts and diagrams.
// Agents write this content, and this page can call Kite's commands, so nothing they write may
// run here. Mermaid draws with its strict security level and no HTML labels, and the result is shown as
// an <img>, where a browser runs no scripts at all. Mermaid is loaded only when a diagram appears.

import { useEffect, useId, useState } from 'react';
import { Markdown } from '../agents/markdown';
import type { RichBlock, RichChart, RichTable } from '../../types/org';
import { cn } from '../../lib/cn';

// Categorical order and dark-surface values from the validated reference palette: fixed order, never cycled.
const SERIES = ['#3987e5', '#d95926', '#199e70', '#c98500', '#d55181', '#008300', '#9085e9', '#e66767'];
const W = 720;
const H = 260;
const PAD = { left: 56, right: 12, top: 12, bottom: 36 };
const PLOT_W = W - PAD.left - PAD.right;
const PLOT_H = H - PAD.top - PAD.bottom;
const y = (h: number) => PAD.top + (1 - h) * PLOT_H;
const fmt = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 2 });

function TableView({ table }: { table: RichTable }) {
  return (
    <div className="overflow-auto max-h-96 rounded-md border border-border">
      <table className="w-full text-[12px]">
        <thead className="sticky top-0 bg-surface">
          <tr>
            {table.headers.map((h, i) => (
              <th key={i} className={cn('px-3 py-1.5 font-medium text-muted-foreground whitespace-nowrap border-b border-border', table.numeric[i] ? 'text-right' : 'text-left')}>{h}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {table.rows.map((r, i) => (
            <tr key={i} className="border-b border-border/40 last:border-0">
              {r.map((c, j) => (
                <td key={j} className={cn('px-3 py-1 text-foreground', table.numeric[j] && 'text-right tabular-nums')}>{c}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {table.truncated && <p className="px-3 py-1.5 text-[11px] text-muted-foreground">Only part of this table is shown.</p>}
    </div>
  );
}

function ChartView({ chart }: { chart: RichChart }) {
  const [hover, setHover] = useState<number | null>(null);
  const [asTable, setAsTable] = useState(false);
  const n = chart.labels.length;
  const band = PLOT_W / n;
  const cx = (i: number) => PAD.left + band * (i + 0.5);
  const every = Math.max(1, Math.ceil(n / 10));
  const count = chart.series.length;
  const barW = Math.max(1, (band * 0.8 - 2 * (count - 1)) / count);
  const table: RichTable = { headers: ['', ...chart.series.map((s) => s.name)], rows: chart.labels.map((l, i) => [l, ...chart.series.map((s) => (s.values[i] == null ? '' : fmt(s.values[i]!)))]), numeric: [false, ...chart.series.map(() => true)], truncated: false };
  const linePath = (heights: (number | null)[]) => {
    let d = '';
    let pen = false;
    heights.forEach((h, i) => {
      if (h == null) {
        pen = false;
      } else {
        d += `${pen ? 'L' : 'M'}${cx(i)},${y(h)} `;
        pen = true;
      }
    });
    return d;
  };
  return (
    <figure className="space-y-2 rounded-md border border-border p-3">
      <figcaption className="flex items-center gap-3">
        <span className="text-[13px] font-medium text-foreground flex-1">{chart.title}</span>
        <button className="text-[11px] text-muted-foreground hover:text-foreground" onClick={() => setAsTable(!asTable)}>{asTable ? 'Show chart' : 'Show table'}</button>
      </figcaption>
      {asTable ? (
        <TableView table={table} />
      ) : (
        <div className="relative">
          <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label={chart.title ?? 'Chart'} onMouseLeave={() => setHover(null)}>
            {chart.ticks.map(([v, h]) => (
              <g key={v}>
                <line x1={PAD.left} x2={W - PAD.right} y1={y(h)} y2={y(h)} className="stroke-border" strokeWidth={h === chart.baseline ? 1 : 0.5} />
                <text x={PAD.left - 8} y={y(h) + 3} textAnchor="end" className="fill-muted-foreground text-[11px]">{fmt(v)}</text>
              </g>
            ))}
            {chart.labels.map((l, i) => i % every === 0 && (
              <text key={i} x={cx(i)} y={H - PAD.bottom + 16} textAnchor="middle" className="fill-muted-foreground text-[11px]">{l.length > 14 ? `${l.slice(0, 13)}…` : l}</text>
            ))}
            {hover != null && <line x1={cx(hover)} x2={cx(hover)} y1={PAD.top} y2={PAD.top + PLOT_H} className="stroke-muted-foreground" strokeWidth={0.5} />}
            {chart.series.map((s, si) =>
              chart.kind === 'bar' ? (
                s.heights.map((h, i) => {
                  if (h == null) return null;
                  const top = Math.min(y(h), y(chart.baseline));
                  const x = cx(i) - (barW * count + 2 * (count - 1)) / 2 + si * (barW + 2);
                  return <rect key={`${si}:${i}`} x={x} y={top} width={barW} height={Math.max(Math.abs(y(h) - y(chart.baseline)), 1)} rx={Math.min(2, barW / 2)} fill={SERIES[si]} opacity={hover == null || hover === i ? 1 : 0.5} />;
                })
              ) : (
                <g key={si}>
                  <path d={linePath(s.heights)} fill="none" stroke={SERIES[si]} strokeWidth={2} strokeLinejoin="round" />
                  {s.heights.map((h, i) => h != null && (hover === i || n <= 24) && <circle key={i} cx={cx(i)} cy={y(h)} r={hover === i ? 4 : 2.5} fill={SERIES[si]} />)}
                </g>
              ),
            )}
            {chart.labels.map((_, i) => (
              <rect key={i} x={PAD.left + band * i} y={PAD.top} width={band} height={PLOT_H} fill="transparent" onMouseEnter={() => setHover(i)} />
            ))}
          </svg>
          {hover != null && (
            <div className="absolute top-1 pointer-events-none rounded-md border border-border bg-surface px-2.5 py-1.5 text-[11px] shadow-md" style={cx(hover) > W / 2 ? { right: `${((W - cx(hover)) / W) * 100 + 2}%` } : { left: `${(cx(hover) / W) * 100 + 2}%` }}>
              <p className="text-muted-foreground mb-0.5">{chart.labels[hover]}</p>
              {chart.series.map((s, si) => (
                <p key={si} className="flex items-center gap-1.5 text-foreground">
                  <span className="w-2 h-2 rounded-sm" style={{ background: SERIES[si] }} />
                  <span className="flex-1 pr-3">{s.name}</span>
                  <span className="tabular-nums">{s.values[hover] == null ? 'No value' : fmt(s.values[hover]!)}</span>
                </p>
              ))}
            </div>
          )}
        </div>
      )}
      {count > 1 && !asTable && (
        <ul className="flex flex-wrap gap-3 text-[11px] text-muted-foreground">
          {chart.series.map((s, si) => (
            <li key={si} className="flex items-center gap-1.5"><span className="w-2.5 h-2.5 rounded-sm" style={{ background: SERIES[si] }} />{s.name}</li>
          ))}
        </ul>
      )}
    </figure>
  );
}

function DiagramView({ source }: { source: string }) {
  const id = useId().replace(/[^a-zA-Z0-9]/g, '');
  const [src, setSrc] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    import('mermaid')
      .then(async ({ default: mermaid }) => {
        mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: 'dark', htmlLabels: false, flowchart: { htmlLabels: false } });
        const { svg } = await mermaid.render(`mmd${id}`, source);
        if (live) setSrc(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`);
      })
      .catch((e) => {
        document.getElementById(`dmmd${id}`)?.remove();
        if (live) setError(String(e?.message ?? e).split('\n')[0]);
      });
    return () => {
      live = false;
    };
  }, [id, source]);
  if (error) return <BrokenView reason={`This diagram couldn't be drawn: ${error}`} source={source} />;
  if (!src) return <p className="text-[11px] text-muted-foreground">Drawing…</p>;
  return <img src={src} alt="Diagram" className="max-w-full max-h-96 rounded-md border border-border p-3" />;
}

function BrokenView({ reason, source }: { reason: string; source: string }) {
  return (
    <div className="rounded-md border border-border p-3 space-y-1.5">
      <p className="text-[12px] text-error">{reason}</p>
      <pre className="text-[11px] font-mono text-muted-foreground max-h-48 overflow-auto whitespace-pre-wrap">{source}</pre>
    </div>
  );
}

/** Rust's parsed blocks, drawn in order. */
export function RichBlocks({ blocks }: { blocks: RichBlock[] }) {
  return (
    <div className="space-y-4">
      {blocks.map((b, i) => {
        switch (b.kind) {
          case 'markdown':
            return <Markdown key={i} text={b.text} />;
          case 'table':
            return <TableView key={i} table={b.table} />;
          case 'chart':
            return <ChartView key={i} chart={b.chart} />;
          case 'diagram':
            return <DiagramView key={i} source={b.source} />;
          case 'broken':
            return <BrokenView key={i} reason={b.reason} source={b.source} />;
        }
      })}
    </div>
  );
}
