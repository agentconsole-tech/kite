// The Office building: five rooms drawn in one SVG (Development Room,
// Meeting Room, Hallway, R&D Lab, Data Center, plus an elevator and the
// entrance), and a robot for every real Company agent. Rust says which room
// and slot each agent belongs in; when that changes, the robot walks there
// along geometry.ts's path (blue dot and a dashed trail while moving).
// Agents meeting show a speech bubble with what was said or handed over.

import { useEffect, useRef, useState } from 'react';
import type { OfficeAgent, OfficeRoomId, OfficeState } from '../../types/org';
import { ROOMS, slotPoint, SPEED, walk, type Pt } from './geometry';

/** Status dot colours, shared with the legend. */
export const STATE_COLOR: Record<OfficeState | 'moving', string> = {
  working: '#22c55e',
  moving: '#3b82f6',
  idle: '#9ca3af',
  busy: '#f59e0b',
  paused: '#6b7280',
};

const ROOM_TINT: Record<OfficeRoomId, string> = {
  development: '#3b82f6',
  meeting: '#22c55e',
  hallway: '#a8a29e',
  research: '#8b5cf6',
  data_center: '#64748b',
};

/** A small robot standing at the origin (its feet). */
function Robot({ state, moving, selected }: { state: OfficeState; moving: boolean; selected: boolean }) {
  const dot = STATE_COLOR[moving ? 'moving' : state];
  return (
    <g className={moving ? 'office-walk' : state === 'working' ? 'office-work' : 'office-idle'}>
      {selected && <ellipse cx={0} cy={1} rx={22} ry={5} fill="none" stroke="var(--color-accent)" strokeWidth={2} />}
      <ellipse cx={0} cy={1} rx={13} ry={3} fill="black" opacity={0.18} />
      <rect x={-8} y={-9} width={6} height={9} rx={2} fill="#e5e7eb" stroke="#374151" strokeWidth={1.2} />
      <rect x={2} y={-9} width={6} height={9} rx={2} fill="#e5e7eb" stroke="#374151" strokeWidth={1.2} />
      <rect x={-12} y={-27} width={24} height={19} rx={6} fill="#f9fafb" stroke="#374151" strokeWidth={1.4} />
      <rect x={-16} y={-49} width={32} height={24} rx={10} fill="#f9fafb" stroke="#374151" strokeWidth={1.4} />
      <rect x={-12} y={-44} width={24} height={12} rx={5} fill="#1f2937" />
      <circle cx={-5} cy={-38} r={2.2} fill="#67e8f9" />
      <circle cx={5} cy={-38} r={2.2} fill="#67e8f9" />
      <line x1={0} y1={-49} x2={0} y2={-55} stroke="#374151" strokeWidth={1.4} />
      <circle cx={0} cy={-62} r={4.5} fill={dot} stroke="white" strokeWidth={1.2} />
      {state === 'working' && !moving && <rect x={-14} y={-20} width={28} height={10} rx={2} fill="#94a3b8" stroke="#334155" strokeWidth={1} />}
      {state === 'busy' && !moving && (
        <text x={18} y={-40} fontSize={14} fontWeight={700} fill={STATE_COLOR.busy}>
          !
        </text>
      )}
    </g>
  );
}

/** One agent: walks to its slot whenever Rust moves it. */
function AgentSprite({ agent, selected, onSelect, onTrail }: {
  agent: OfficeAgent;
  selected: boolean;
  onSelect: () => void;
  onTrail: (id: string, points: Pt[] | null) => void;
}) {
  const target = slotPoint(agent.room, agent.slot);
  const [pos, setPos] = useState<Pt>(target);
  const [moving, setMoving] = useState(false);
  const room = useRef<OfficeRoomId>(agent.room);
  const posRef = useRef<Pt>(target);

  useEffect(() => {
    const from = posRef.current;
    if (from.x === target.x && from.y === target.y && room.current === agent.room) return;
    const path = walk(room.current, from, agent.room, target);
    room.current = agent.room;
    let i = 0;
    let last = performance.now();
    let frame = 0;
    setMoving(true);
    onTrail(agent.id, [from, ...path]);
    const step = (now: number) => {
      const dt = (now - last) / 1000;
      last = now;
      let budget = SPEED * dt;
      let p = posRef.current;
      while (budget > 0 && i < path.length) {
        const goal = path[i];
        const d = Math.hypot(goal.x - p.x, goal.y - p.y);
        if (d <= budget) {
          p = goal;
          budget -= d;
          i += 1;
        } else {
          p = { x: p.x + ((goal.x - p.x) / d) * budget, y: p.y + ((goal.y - p.y) / d) * budget };
          budget = 0;
        }
      }
      posRef.current = p;
      setPos(p);
      if (i < path.length) frame = requestAnimationFrame(step);
      else {
        setMoving(false);
        onTrail(agent.id, null);
      }
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
    // Re-run only when the destination changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent.room, agent.slot]);

  return (
    <g transform={`translate(${pos.x} ${pos.y})`} onClick={onSelect} style={{ cursor: 'pointer' }}>
      <title>{`${agent.name} · ${moving ? 'Moving' : agent.stateLabel}`}</title>
      <Robot state={agent.state} moving={moving} selected={selected} />
      <text y={16} textAnchor="middle" fontSize={11} fill="var(--color-foreground)" opacity={0.85}>
        {agent.name}
      </text>
      {agent.bubble && !moving && agent.slot % 2 === 0 && (
        <foreignObject x={-70} y={-128} width={150} height={58}>
          <div className="office-bubble">{agent.bubble}</div>
        </foreignObject>
      )}
    </g>
  );
}

function RoomSign({ id, label, count }: { id: OfficeRoomId; label: string; count: number }) {
  const r = ROOMS[id];
  const w = label.length * 7.4 + 40;
  return (
    <g transform={`translate(${r.x + 14} ${r.y + 12})`}>
      <rect width={w} height={24} rx={8} fill={ROOM_TINT[id]} opacity={0.18} stroke={ROOM_TINT[id]} strokeOpacity={0.6} />
      <text x={12} y={16.5} fontSize={12.5} fontWeight={600} fill="var(--color-foreground)">
        {label}
      </text>
      <text x={w - 12} y={16.5} fontSize={11} textAnchor="end" fill="var(--color-muted-foreground)">
        {count}
      </text>
    </g>
  );
}

/** Desks, a table, benches and racks, so each room reads as what it is. */
function Furniture() {
  const dev = ROOMS.development;
  const res = ROOMS.research;
  const dc = ROOMS.data_center;
  const mt = ROOMS.meeting;
  return (
    <g stroke="#475569" strokeWidth={1.2}>
      {dev.slots.map((x) => (
        <g key={`d${x}`}>
          <rect x={x - 26} y={dev.floor - 34} width={52} height={6} rx={2} fill="#cbd5e1" />
          <rect x={x - 12} y={dev.floor - 56} width={24} height={16} rx={2} fill="#1e293b" />
          <line x1={x} y1={dev.floor - 40} x2={x} y2={dev.floor - 34} />
        </g>
      ))}
      <g transform={`translate(${dev.x + dev.w - 70} ${dev.y + 14})`}>
        <rect width={52} height={34} rx={4} fill="var(--color-background)" />
        <text x={26} y={23} textAnchor="middle" fontSize={13} fontFamily="monospace" stroke="none" fill="var(--color-muted-foreground)">
          {'</>'}
        </text>
      </g>
      <ellipse cx={mt.door} cy={mt.floor - 26} rx={150} ry={12} fill="#d6a76c" opacity={0.85} />
      <g transform={`translate(${mt.x + mt.w - 92} ${mt.y + 14})`}>
        <rect width={76} height={48} rx={3} fill="var(--color-background)" />
        {[10, 26, 42].map((x, i) => (
          <rect key={x} x={x + 6} y={36 - (i + 1) * 9} width={10} height={(i + 1) * 9} fill="#60a5fa" stroke="none" />
        ))}
      </g>
      {res.slots.map((x) => (
        <g key={`r${x}`}>
          <rect x={x - 28} y={res.floor - 34} width={56} height={6} rx={2} fill="#ddd6fe" />
          <path d={`M ${x + 14} ${res.floor - 50} l -5 14 h 12 z`} fill="#a5f3fc" />
        </g>
      ))}
      <g transform={`translate(${res.x + res.w - 96} ${res.y + 14})`}>
        <rect width={80} height={46} rx={3} fill="var(--color-background)" />
        <path d="M 14 30 L 30 14 L 48 26 L 64 12" fill="none" />
        {[[14, 30], [30, 14], [48, 26], [64, 12]].map(([x, y]) => (
          <circle key={`${x}`} cx={x} cy={y} r={3} fill="#c4b5fd" />
        ))}
      </g>
      {[0, 1, 2, 3, 4, 5].map((i) => (
        <g key={`s${i}`} transform={`translate(${dc.x + 22 + i * 56} ${dc.y + 46})`}>
          <rect width={40} height={dc.h - 66} rx={3} fill="#334155" />
          {[0, 1, 2, 3, 4].map((j) => (
            <circle key={j} cx={10} cy={12 + j * 16} r={2.2} fill="#38bdf8" stroke="none" className={(i + j) % 3 === 0 ? 'office-led' : undefined} />
          ))}
        </g>
      ))}
      {[ROOMS.hallway.x + 18, ROOMS.hallway.x + ROOMS.hallway.w - 40].map((x) => (
        <g key={`p${x}`} transform={`translate(${x} ${ROOMS.hallway.floor - 30})`}>
          <rect x={0} y={14} width={20} height={16} rx={3} fill="#c2410c" opacity={0.8} />
          <path d="M 10 14 C 0 0, 2 -10, 10 -16 C 18 -10, 20 0, 10 14" fill="#4ade80" />
        </g>
      ))}
    </g>
  );
}

/** The building and everyone in it. `onSelect(null)` clears the selection. */
export function Building({ agents, rooms, selectedId, onSelect, title }: {
  agents: OfficeAgent[];
  rooms: { id: OfficeRoomId; label: string; count: number }[];
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  title: string;
}) {
  const [trails, setTrails] = useState<Record<string, Pt[]>>({});
  const onTrail = useRef((id: string, points: Pt[] | null) =>
    setTrails((t) => {
      const next = { ...t };
      if (points) next[id] = points;
      else delete next[id];
      return next;
    }),
  ).current;

  return (
    <svg viewBox="0 0 1000 700" className="w-full h-full select-none" preserveAspectRatio="xMidYMid meet" onClick={(e) => e.target === e.currentTarget && onSelect(null)}>
      <g transform="translate(500 30)">
        <rect x={-150} y={-20} width={300} height={40} rx={12} fill="var(--color-accent)" opacity={0.14} stroke="var(--color-accent)" strokeOpacity={0.5} />
        <text textAnchor="middle" y={6} fontSize={17} fontWeight={700} fill="var(--color-foreground)">
          {title}
        </text>
      </g>
      <rect x={24} y={64} width={952} height={592} rx={14} fill="var(--color-muted)" opacity={0.5} stroke="var(--color-border)" strokeWidth={3} />
      {(Object.keys(ROOMS) as OfficeRoomId[]).map((id) => {
        const r = ROOMS[id];
        return <rect key={id} x={r.x} y={r.y} width={r.w} height={r.h} rx={8} fill={ROOM_TINT[id]} fillOpacity={0.07} stroke="var(--color-border)" strokeWidth={2} />;
      })}
      {(['development', 'meeting', 'research', 'data_center'] as OfficeRoomId[]).map((id) => {
        const r = ROOMS[id];
        const top = id === 'development' || id === 'meeting';
        return <rect key={`door-${id}`} x={r.door - 22} y={top ? r.y + r.h - 3 : r.y - 4} width={44} height={8} rx={2} fill="var(--color-background)" stroke="var(--color-border)" />;
      })}
      <g>
        <rect x={880} y={80} width={80} height={560} rx={8} fill="var(--color-background)" stroke="var(--color-border)" strokeWidth={2} />
        <text x={920} y={102} textAnchor="middle" fontSize={12} fontWeight={600} fill="var(--color-foreground)">
          Elevator
        </text>
        <rect x={890} y={260} width={60} height={110} rx={4} fill="#93c5fd" fillOpacity={0.25} stroke="#60a5fa" className="office-elevator" />
        <text x={920} y={130} textAnchor="middle" fontSize={12} fill="var(--color-muted-foreground)">▲</text>
        <text x={920} y={630} textAnchor="middle" fontSize={12} fill="var(--color-muted-foreground)">▼</text>
      </g>
      <Furniture />
      {rooms.map((r) => (
        <RoomSign key={r.id} id={r.id} label={r.label} count={r.count} />
      ))}
      <g>
        <rect x={420} y={656} width={160} height={30} rx={6} fill="var(--color-background)" stroke="var(--color-border)" />
        <text x={500} y={676} textAnchor="middle" fontSize={12} fill="var(--color-muted-foreground)">
          Entrance
        </text>
      </g>
      {Object.entries(trails).map(([id, pts]) => (
        <polyline key={`t${id}`} points={pts.map((p) => `${p.x},${p.y - 4}`).join(' ')} fill="none" stroke={STATE_COLOR.moving} strokeWidth={2} strokeDasharray="7 6" opacity={0.7} />
      ))}
      {agents.map((a) => (
        <AgentSprite key={a.id} agent={a} selected={a.id === selectedId} onSelect={() => onSelect(a.id)} onTrail={onTrail} />
      ))}
    </svg>
  );
}
