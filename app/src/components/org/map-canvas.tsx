// The generated Map (Company → Map → Scan) drawn as SVG in the page. Rust owns
// every coordinate, relationship, caption, the picture's size and the kit
// icons (already SVG, `iconSvg`); this file only draws them with theme
// colours and wires clicks: a card opens its panel, shift-click picks a part
// for a flow. It replaced a read-only Excalidraw canvas on 2026-12-11.
// Pan and zoom come from PanZoom; the Map is theme-aware, so it isn't inverted.

import type { MouseEvent } from 'react';
import { cn } from '../../lib/cn';
import type { MapHealth, MapView } from '../../types/org';
import { PanZoom } from './pan-zoom';

interface Props {
  view: MapView;
  showOrg: boolean;
  showSystem: boolean;
  showFlows: boolean;
  selected: string | null;
  picked: string[];
  onNode: (key: string) => void;
  onTogglePick: (key: string) => void;
  onAgent: (id: string) => void;
}

/** A system part's border by health; these read on light and dark cards. */
const HEALTH_COLOR: Record<MapHealth, string> = {
  ok: '#2f9e44',
  amber: '#f08c00',
  red: '#e03131',
  unchecked: '#868e96',
};
const PROPOSED = '#2f9e44';
const OWNER = '#7c5cff';
/** Where a card's text starts: after Rust's icon inset (14) + icon (40) + a gap. */
const TEXT_X = 66;
const RADIUS = 12;
const FONT = 'Helvetica, Arial, sans-serif';

type Point = { x: number; y: number };

/** A straight connector between two cards. */
function Link({ from, to, color, width = 1, dashed = false, className }: { from: Point; to: Point; color?: string; width?: number; dashed?: boolean; className?: string }) {
  return (
    <line
      x1={from.x}
      y1={from.y}
      x2={to.x}
      y2={to.y}
      stroke={color}
      strokeWidth={width}
      strokeDasharray={dashed ? '6 5' : undefined}
      strokeLinecap="round"
      className={cn(!color && 'stroke-muted-foreground/50', className)}
    />
  );
}

/** A card: outline, Rust's icon, title and caption, with hover and selection rings. */
function Card({
  x,
  y,
  w,
  h,
  title,
  caption,
  iconSvg,
  stroke,
  dashed,
  highlighted,
  label,
  onClick,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  title: string;
  caption: string;
  iconSvg: string;
  stroke?: string;
  dashed?: boolean;
  highlighted: boolean;
  label: string;
  onClick: (e: MouseEvent) => void;
}) {
  const titleY = caption ? y + h / 2 - 4 : y + h / 2 + 5;
  return (
    <g role="button" aria-label={label} tabIndex={0} className="group cursor-pointer outline-none" onClick={onClick} onKeyDown={(e) => e.key === 'Enter' && onClick(e as unknown as MouseEvent)}>
      <rect
        x={x}
        y={y}
        width={w}
        height={h}
        rx={RADIUS}
        strokeWidth={stroke ? 1.5 : 1}
        strokeDasharray={dashed ? '6 5' : undefined}
        stroke={stroke}
        className={cn('fill-card', !stroke && 'stroke-border')}
      />
      {/* Kit icon from Rust: built from the embedded kit, never from agent text. */}
      <g dangerouslySetInnerHTML={{ __html: iconSvg }} />
      <text x={x + TEXT_X} y={titleY} fontFamily={FONT} fontSize={15} className="fill-foreground">
        {title}
      </text>
      {caption && (
        <text x={x + TEXT_X} y={y + h / 2 + 15} fontFamily={FONT} fontSize={12} className="fill-muted-foreground">
          {caption}
        </text>
      )}
      <rect
        x={x - 3}
        y={y - 3}
        width={w + 6}
        height={h + 6}
        rx={RADIUS + 3}
        fill="none"
        strokeWidth={2}
        className={cn(highlighted ? 'stroke-accent' : 'stroke-transparent group-hover:stroke-accent/50 group-focus:stroke-accent')}
      />
    </g>
  );
}

/** The Map as SVG inside a pan/zoom viewport. */
export function MapCanvas({ view, showOrg, showSystem, showFlows, selected, picked, onNode, onTogglePick, onAgent }: Props) {
  const W = view.cardW;
  const H = view.cardH;
  const nodeAt = (key: string) => view.nodes.find((n) => n.key === key);
  const right = (p: Point, dy = 0) => ({ x: p.x + W, y: p.y + H / 2 + dy });
  const left = (p: Point, dy = 0) => ({ x: p.x, y: p.y + H / 2 + dy });
  const ghostEnd = (repo: string, label: string): Point | null => {
    const l = label.toLowerCase();
    return view.nodes.find((n) => n.repoPath === repo && n.label.toLowerCase() === l) ?? view.ghosts.find((g) => g.repoPath === repo && g.label.toLowerCase() === l) ?? null;
  };

  return (
    <PanZoom width={view.width} height={view.height} invertInDark={false} resetKey={`${showOrg}:${showSystem}`}>
      <svg width={view.width} height={view.height} viewBox={`0 0 ${view.width} ${view.height}`} className="overflow-visible">
        {/* Connectors first, so cards sit on their ends. */}
        {showOrg &&
          view.agents.map((a) => {
            const m = a.managerId ? view.agents.find((x) => x.id === a.managerId) : undefined;
            return m ? <Link key={`m-${a.id}`} from={{ x: m.x + W / 2, y: m.y + H }} to={{ x: a.x + W / 2, y: a.y }} /> : null;
          })}
        {showSystem &&
          view.edges.map((e) => {
            const a = nodeAt(e.fromKey);
            const b = nodeAt(e.toKey);
            return a && b ? <Link key={`e-${e.fromKey}-${e.toKey}`} from={right(a)} to={left(b)} dashed={e.evidence === 'declared'} /> : null;
          })}
        {showSystem &&
          showFlows &&
          view.flows.map((f) => {
            const a = f.fromKey ? nodeAt(f.fromKey) : undefined;
            const b = f.toKey ? nodeAt(f.toKey) : undefined;
            if (!a || !b) return null;
            const color = f.status === 'failed' ? HEALTH_COLOR.red : f.status === 'passed' ? HEALTH_COLOR.ok : undefined;
            return <Link key={`f-${f.id}`} from={right(a, 5)} to={left(b, 5)} color={color} width={2} />;
          })}
        {showSystem &&
          view.ghostEdges.map((e) => {
            const a = ghostEnd(e.repoPath, e.from);
            const b = ghostEnd(e.repoPath, e.to);
            return a && b ? <Link key={`g-${e.repoPath}-${e.from}-${e.to}`} from={right(a)} to={left(b)} color={PROPOSED} dashed /> : null;
          })}
        {showOrg &&
          showSystem &&
          view.nodes.map((n) => {
            const owner = view.agents.find((a) => a.id === n.ownerAgentId);
            return owner ? <Link key={`o-${n.key}`} from={right(owner)} to={left(n)} color={OWNER} dashed /> : null;
          })}

        {showSystem &&
          view.repos
            .filter((r) => r.scannedAt)
            .map((r) => (
              <text key={`r-${r.path}`} x={0} y={r.y + 20} fontFamily={FONT} fontSize={12} className="fill-muted-foreground">
                {r.name}
              </text>
            ))}
        {showSystem &&
          view.ghosts.map((g) => (
            <g key={`gh-${g.key}`}>
              <rect x={g.x} y={g.y} width={W} height={H} rx={RADIUS} fill="none" stroke={PROPOSED} strokeDasharray="6 5" />
              <text x={g.x + W / 2} y={g.y + H / 2 - 3} textAnchor="middle" fontFamily={FONT} fontSize={13} fill={PROPOSED}>
                {g.label}
              </text>
              <text x={g.x + W / 2} y={g.y + H / 2 + 14} textAnchor="middle" fontFamily={FONT} fontSize={12} fill={PROPOSED}>
                Proposed · {g.kind}
              </text>
            </g>
          ))}
        {showOrg &&
          view.agents.map((a) => (
            <Card
              key={`a-${a.id}`}
              x={a.x}
              y={a.y}
              w={W}
              h={H}
              title={a.name}
              caption={a.status.replace('_', ' ')}
              iconSvg={a.iconSvg}
              highlighted={false}
              label={`Open ${a.name}`}
              onClick={() => onAgent(a.id)}
            />
          ))}
        {showSystem &&
          view.nodes.map((n) => (
            <Card
              key={`n-${n.key}`}
              x={n.x}
              y={n.y}
              w={W}
              h={H}
              title={n.label}
              caption={n.caption}
              iconSvg={n.iconSvg}
              stroke={HEALTH_COLOR[n.health] ?? HEALTH_COLOR.unchecked}
              dashed={n.health === 'unchecked'}
              highlighted={selected === n.key || picked.includes(n.key)}
              label={`${n.label}, open`}
              onClick={(e) => (e.shiftKey ? onTogglePick(n.key) : onNode(n.key))}
            />
          ))}
      </svg>
    </PanZoom>
  );
}
