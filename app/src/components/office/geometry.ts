// Drawing coordinates for the Office building, in one 1000 × 700 SVG
// viewBox. Which room an agent belongs in, its state and slot come from
// Rust (`rust_org_office`); this file only says where those rooms and slots
// are on screen, and how to walk between them (through each room's door
// and along the hallway), so movement looks like walking, not teleporting.

import type { OfficeRoomId } from '../../types/org';

/** A point in the viewBox; for an agent, where its feet are. */
export interface Pt {
  x: number;
  y: number;
}

/** A room's box, door and floor line. */
export interface RoomBox {
  x: number;
  y: number;
  w: number;
  h: number;
  /** Where agents stand (feet). */
  floor: number;
  /** Door x on the slab towards the hallway (the hallway's own is unused). */
  door: number;
  /** Slot x positions, in order. */
  slots: number[];
}

const row = (from: number, step: number, n: number) => Array.from({ length: n }, (_, i) => from + i * step);

/** Every room's geometry. */
export const ROOMS: Record<OfficeRoomId, RoomBox> = {
  development: { x: 40, y: 80, w: 430, h: 190, floor: 252, door: 255, slots: row(95, 66, 6) },
  meeting: { x: 490, y: 80, w: 370, h: 190, floor: 252, door: 675, slots: row(560, 48, 8) },
  hallway: { x: 40, y: 290, w: 820, h: 160, floor: 432, door: 0, slots: row(130, 72, 10) },
  research: { x: 40, y: 470, w: 430, h: 170, floor: 622, door: 255, slots: row(95, 66, 6) },
  data_center: { x: 490, y: 470, w: 370, h: 170, floor: 622, door: 675, slots: row(540, 52, 6) },
};

/** Where slot `slot` of `room` is. Extra agents beyond the slots stand a little behind. */
export function slotPoint(room: OfficeRoomId, slot: number): Pt {
  const r = ROOMS[room];
  const n = r.slots.length;
  const lap = Math.floor(slot / n);
  return { x: r.slots[slot % n] + lap * 14, y: r.floor - lap * 16 };
}

/** The walk from one place to another: out of the room's door, along the hallway, in through the next door. */
export function walk(fromRoom: OfficeRoomId, from: Pt, toRoom: OfficeRoomId, to: Pt): Pt[] {
  if (fromRoom === toRoom) return [to];
  const hall = ROOMS.hallway.floor;
  const path: Pt[] = [];
  if (fromRoom !== 'hallway') {
    const d = ROOMS[fromRoom].door;
    path.push({ x: d, y: from.y }, { x: d, y: hall });
  }
  if (toRoom !== 'hallway') {
    const d = ROOMS[toRoom].door;
    path.push({ x: d, y: hall }, { x: d, y: to.y });
  }
  path.push(to);
  return path;
}

/** Walking speed, viewBox units per second. */
export const SPEED = 150;
