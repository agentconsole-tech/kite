// Builds `../kite-cloud-icons.excalidrawlib`: Kite's system-design icon kit.
//
// Each item is a coloured, rounded icon tile with a white glyph and a label
// underneath, drawn only from native Excalidraw elements (rectangle, ellipse,
// line, arrow, text), grouped so it moves as one block. Glyphs are generic
// shapes (a bucket, a cylinder, a gear), never a vendor's logo: the label says
// "S3" or "Kafka", the shape says what role it plays. Colour = category.
//
// Run: `node library/assets/excalidraw-libraries/icons/build-icon-kit.mjs`
// It is deterministic (stable ids and seeds), so re-running only changes what
// you changed here. Add an icon by adding one row to ICONS.

import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const OUT = join(HERE, '..', 'kite-cloud-icons.excalidrawlib');

/** Tile size and the label under it. */
const TILE = 64;
const LABEL_SIZE = 14;
const LABEL_GAP = 8;
const LABEL_LINE = LABEL_SIZE * 1.25;
const GLYPH = '#ffffff';
const LABEL_COLOR = '#1e1e1e';
const FONT = 6; // Nunito: bundled with the fork, clean at small sizes.

/** Category → tile colour (stroke is a darker shade of the fill). */
const CATEGORIES = {
  compute: { name: 'Compute', fill: '#ed7100', stroke: '#b35400' },
  containers: { name: 'Containers', fill: '#f08c00', stroke: '#b86b00' },
  storage: { name: 'Storage', fill: '#3f8624', stroke: '#2b5e19' },
  database: { name: 'Database', fill: '#3b48cc', stroke: '#283394' },
  network: { name: 'Networking', fill: '#8c4fff', stroke: '#6532c9' },
  integration: { name: 'Messaging & integration', fill: '#e7157b', stroke: '#a80d58' },
  security: { name: 'Security & identity', fill: '#dd344c', stroke: '#a32236' },
  observability: { name: 'Observability', fill: '#0c8f7a', stroke: '#086657' },
  devops: { name: 'DevOps', fill: '#5a6b86', stroke: '#3e4a5e' },
  ai: { name: 'AI & ML', fill: '#c925d1', stroke: '#8f1995' },
  analytics: { name: 'Analytics & data', fill: '#1b87c9', stroke: '#125f8f' },
  media: { name: 'Media', fill: '#0b7285', stroke: '#07505d' },
  clients: { name: 'Clients & actors', fill: '#343a40', stroke: '#1e2226' },
  business: { name: 'Business services', fill: '#a61e4d', stroke: '#741536' },
};

// ---------------------------------------------------------------------------
// Element builders. Coordinates are tile-relative (0..64); `place` offsets them.

let seq = 0;
function hash(str) {
  let h = 2166136261;
  for (let i = 0; i < str.length; i++) h = Math.imul(h ^ str.charCodeAt(i), 16777619);
  return h >>> 0;
}

function base(kind, x, y, w, h, o = {}) {
  seq += 1;
  return {
    type: kind,
    id: '',
    x,
    y,
    width: w,
    height: h,
    angle: 0,
    strokeColor: o.stroke ?? GLYPH,
    backgroundColor: o.fill ?? 'transparent',
    fillStyle: 'solid',
    strokeWidth: o.sw ?? 2,
    strokeStyle: o.dash ? 'dashed' : 'solid',
    roughness: 0,
    opacity: 100,
    groupIds: [],
    frameId: null,
    roundness: o.round ?? null,
    seed: 0,
    version: 1,
    versionNonce: 0,
    isDeleted: false,
    boundElements: null,
    updated: 1763424000000,
    link: null,
    locked: false,
    index: null,
  };
}

const R = (x, y, w, h, o = {}) => base('rectangle', x, y, w, h, { round: o.r ? { type: 3 } : null, ...o });
const E = (x, y, w, h, o = {}) => base('ellipse', x, y, w, h, o);
/** A filled dot centred on (cx, cy). */
const D = (cx, cy, d = 5, o = {}) => E(cx - d / 2, cy - d / 2, d, d, { fill: o.fill ?? GLYPH, sw: 1, ...o });

function path(kind, pts, o = {}) {
  const [x0, y0] = pts[0];
  const rel = pts.map(([x, y]) => [x - x0, y - y0]);
  if (o.closed) rel.push([0, 0]);
  const xs = rel.map((p) => p[0]);
  const ys = rel.map((p) => p[1]);
  const el = base(kind, x0, y0, Math.max(...xs) - Math.min(...xs), Math.max(...ys) - Math.min(...ys), {
    round: o.curve ? { type: 2 } : null,
    ...o,
  });
  el.points = rel;
  el.lastCommittedPoint = null;
  el.startBinding = null;
  el.endBinding = null;
  el.startArrowhead = null;
  el.endArrowhead = kind === 'arrow' ? 'arrow' : null;
  if (kind === 'line') el.polygon = Boolean(o.closed);
  if (kind === 'arrow') el.elbowed = false;
  return el;
}
const L = (pts, o = {}) => path('line', pts, o);
const A = (pts, o = {}) => path('arrow', pts, { sw: 2, ...o });

function T(text, cx, cy, size, o = {}) {
  const lines = text.split('\n');
  const w = Math.max(...lines.map((l) => measure(l, size)));
  const h = lines.length * size * 1.25;
  const el = base('text', cx - w / 2, cy - h / 2, w, h, { stroke: o.color ?? GLYPH, sw: 1 });
  Object.assign(el, {
    text,
    originalText: text,
    fontSize: size,
    fontFamily: o.font ?? FONT,
    textAlign: 'center',
    verticalAlign: 'middle',
    containerId: null,
    autoResize: true,
    lineHeight: 1.25,
  });
  return el;
}

/** Rough Nunito advance widths, enough to centre a label. */
function measure(s, size) {
  let w = 0;
  for (const ch of s) {
    if ('il.,:;|!\'`'.includes(ch)) w += 0.28;
    else if ('fjrt()[]{}/ '.includes(ch)) w += 0.36;
    else if ('mwMW'.includes(ch)) w += 0.85;
    else if (ch >= 'A' && ch <= 'Z') w += 0.66;
    else if (ch >= '0' && ch <= '9') w += 0.56;
    else w += 0.53;
  }
  return Math.ceil(w * size);
}

// ---------------------------------------------------------------------------
// Glyphs: white line art inside the 64×64 tile (keep to ~12..52).

const cyl = (x, y, w, h, o = {}) => {
  const ry = w * 0.3;
  return [
    R(x, y + ry / 2, w, h - ry, { fill: o.fill ?? 'transparent', stroke: 'transparent', sw: 0 }),
    E(x, y + h - ry, w, ry),
    L([[x, y + ry / 2], [x, y + h - ry / 2]]),
    L([[x + w, y + ry / 2], [x + w, y + h - ry / 2]]),
    E(x, y, w, ry, { fill: o.top ?? 'transparent' }),
  ];
};

const person = (cx, top, s = 1) => [
  E(cx - 7 * s, top, 14 * s, 14 * s),
  L([[cx - 14 * s, top + 34 * s], [cx - 12 * s, top + 22 * s], [cx, top + 17 * s], [cx + 12 * s, top + 22 * s], [cx + 14 * s, top + 34 * s]], { curve: true }),
];

const G = {
  server: () => [0, 1, 2].flatMap((i) => [R(16, 15 + i * 12, 32, 9, { r: 1 }), D(42, 19.5 + i * 12, 3.5), L([[21, 19.5 + i * 12], [30, 19.5 + i * 12]], { sw: 1.5 })]),
  vm: () => [R(13, 16, 38, 26, { r: 1 }), L([[26, 48], [38, 48]]), L([[32, 42], [32, 48]]), R(22, 23, 20, 12, { dash: true, sw: 1.5 })],
  metal: () => [R(14, 18, 36, 28), ...[0, 1, 2, 3].map((i) => L([[20 + i * 8, 22], [20 + i * 8, 42]], { sw: 1.5 }))],
  cpu: () => [
    R(20, 20, 24, 24, { r: 1 }),
    R(27, 27, 10, 10, { fill: GLYPH }),
    ...[26, 32, 38].flatMap((p) => [L([[p, 14], [p, 20]]), L([[p, 44], [p, 50]]), L([[14, p], [20, p]]), L([[44, p], [50, p]])]),
  ],
  lambda: () => [T('λ', 32, 31, 36, { font: 2 })],
  func: () => [T('ƒ', 32, 31, 36, { font: 2 })],
  edge: () => [E(14, 14, 36, 36, { dash: true, sw: 1.5 }), L([[35, 15], [24, 34], [32, 34], [28, 50], [41, 29], [33, 29]], { closed: true, fill: GLYPH, sw: 1 })],
  scale: () => [
    R(26, 26, 12, 12, { fill: GLYPH }),
    A([[24, 24], [14, 14]]),
    A([[40, 24], [50, 14]]),
    A([[24, 40], [14, 50]]),
    A([[40, 40], [50, 50]]),
  ],
  batch: () => [R(14, 30, 16, 16), R(24, 22, 16, 16), R(34, 14, 16, 16)],
  cron: () => [...G.clock(), A([[46, 20], [50, 14]], { sw: 1.5 })],
  gpu: () => [R(12, 20, 40, 24, { r: 1 }), E(16, 25, 14, 14), E(33, 25, 14, 14), L([[18, 44], [18, 49]]), L([[24, 44], [24, 49]]), L([[30, 44], [30, 49]])],
  cube: () => [
    L([[32, 14], [48, 23], [48, 41], [32, 50], [16, 41], [16, 23]], { closed: true }),
    L([[16, 23], [32, 32], [48, 23]]),
    L([[32, 32], [32, 50]]),
  ],
  wheel: () => {
    const out = [E(15, 15, 34, 34), E(27, 27, 10, 10)];
    for (let i = 0; i < 7; i++) {
      const a = (i / 7) * Math.PI * 2 - Math.PI / 2;
      out.push(L([[32 + Math.cos(a) * 5, 32 + Math.sin(a) * 5], [32 + Math.cos(a) * 17, 32 + Math.sin(a) * 17]], { sw: 1.5 }));
    }
    return out;
  },
  pod: () => [...G.cube().map((e) => e), R(10, 10, 44, 44, { dash: true, sw: 1, r: 1 })],
  whale: () => [
    ...[0, 1, 2].map((i) => R(17 + i * 9, 22, 8, 7, { sw: 1.5 })),
    R(26, 14, 8, 7, { sw: 1.5 }),
    L([[12, 32], [52, 32], [48, 42], [38, 48], [22, 48], [14, 42]], { closed: true }),
  ],
  registry: () => [...[0, 1].flatMap((i) => [R(14 + i * 20, 16, 16, 14, { sw: 1.5 }), R(14 + i * 20, 34, 16, 14, { sw: 1.5 })])],
  bucket: () => [L([[17, 20], [47, 20], [42, 48], [22, 48]], { closed: true }), E(17, 15, 30, 10)],
  drive: () => [R(13, 21, 38, 22, { r: 1 }), L([[13, 34], [51, 34]]), D(44, 38.5, 3.5), D(38, 38.5, 3.5)],
  folder: () => [L([[13, 19], [26, 19], [30, 24], [51, 24], [51, 46], [13, 46]], { closed: true }), L([[13, 29], [51, 29]], { sw: 1.5 })],
  archive: () => [R(14, 17, 36, 9, { r: 1 }), R(17, 26, 30, 21), L([[28, 33], [36, 33]], { sw: 2.5 })],
  backup: () => [
    A([[18, 34], [19, 22], [30, 16], [43, 20]], { curve: true }),
    A([[46, 30], [45, 42], [34, 48], [21, 44]], { curve: true }),
    D(32, 32, 6),
  ],
  layers: () => [0, 1, 2].map((i) => L([[32, 13 + i * 9], [50, 22 + i * 9], [32, 31 + i * 9], [14, 22 + i * 9]], { closed: true, fill: i === 0 ? GLYPH : 'transparent' })),
  db: (tag) => [...cyl(18, 13, 28, 38), ...(tag ? [T(tag, 32, 36, tag.length > 2 ? 10 : 12, { font: 2 })] : [])],
  replicas: () => [...cyl(12, 13, 22, 30), ...cyl(30, 21, 22, 30)],
  bolt: () => [L([[36, 11], [21, 35], [31, 35], [27, 53], [43, 27], [33, 27]], { closed: true, fill: GLYPH, sw: 1 })],
  cachedb: () => [...cyl(15, 13, 24, 36), L([[44, 22], [36, 36], [42, 36], [39, 48], [49, 32], [43, 32]], { closed: true, fill: GLYPH, sw: 1 })],
  table: () => [R(14, 18, 36, 28), L([[14, 27], [50, 27]]), L([[14, 36.5], [50, 36.5]], { sw: 1.5 }), L([[28, 18], [28, 46]], { sw: 1.5 })],
  kv: () => [R(14, 18, 36, 28), L([[26, 18], [26, 46]]), ...[27, 36.5].map((y) => L([[14, y], [50, y]], { sw: 1.5 })), D(20, 22.5, 3), D(20, 31.5, 3), D(20, 41, 3)],
  graph: () => [
    L([[20, 20], [44, 26]]),
    L([[20, 20], [26, 44]]),
    L([[44, 26], [26, 44]]),
    L([[44, 26], [46, 46]]),
    D(20, 20, 8),
    D(44, 26, 8),
    D(26, 44, 8),
    D(46, 46, 6),
  ],
  series: () => [L([[14, 14], [14, 48], [50, 48]]), L([[18, 40], [26, 30], [33, 36], [41, 22], [48, 26]], { sw: 2.5 })],
  search: () => [E(14, 14, 24, 24, { sw: 2.5 }), L([[34, 34], [49, 49]], { sw: 4 })],
  vector: () =>
    [
      [18, 20],
      [30, 15],
      [44, 22],
      [24, 32],
      [38, 34],
      [16, 44],
      [30, 46],
      [46, 44],
    ].map(([x, y], i) => D(x, y, i % 3 === 0 ? 7 : 5)),
  warehouse: () => [L([[12, 28], [32, 15], [52, 28], [52, 49], [12, 49]], { closed: true }), ...[0, 1, 2].map((i) => R(17 + i * 11, 34, 8, 15, { sw: 1.5 }))],
  globe: () => [E(14, 14, 36, 36), E(24, 14, 16, 36, { sw: 1.5 }), L([[14, 32], [50, 32]], { sw: 1.5 })],
  shield: () => [L([[32, 12], [48, 18], [46, 36], [32, 51], [18, 36], [16, 18]], { closed: true }), L([[25, 31], [30, 37], [40, 25]], { sw: 2.5 })],
  ddos: () => [L([[36, 12], [52, 18], [50, 36], [36, 51], [22, 36], [20, 18]], { closed: true, fill: GLYPH }), ...[20, 32, 44].map((y) => A([[6, y], [17, y]], { sw: 1.5 }))],
  lock: (_, c) => [L([[24, 30], [24, 22], [27, 17], [37, 17], [40, 22], [40, 30]], { curve: true }), R(19, 29, 26, 20, { r: 1, fill: GLYPH }), D(32, 37, 5, { fill: c.fill, stroke: c.fill })],
  key: () => [E(12, 24, 16, 16, { sw: 2.5 }), L([[28, 32], [52, 32]], { sw: 2.5 }), L([[45, 32], [45, 39]], { sw: 2.5 }), L([[51, 32], [51, 38]], { sw: 2.5 })],
  vault: () => [R(13, 15, 38, 34, { r: 1 }), E(22, 22, 20, 20), L([[32, 22], [32, 42]], { sw: 1.5 }), L([[22, 32], [42, 32]], { sw: 1.5 }), L([[17, 49], [17, 52]]), L([[47, 49], [47, 52]])],
  cert: () => [R(12, 15, 40, 26, { r: 1 }), L([[17, 22], [36, 22]], { sw: 1.5 }), L([[17, 28], [30, 28]], { sw: 1.5 }), E(36, 32, 12, 12, { fill: GLYPH }), L([[39, 43], [37, 51]]), L([[45, 43], [47, 51]])],
  brick: () => [
    R(13, 17, 38, 30),
    L([[13, 27], [51, 27]], { sw: 1.5 }),
    L([[13, 37], [51, 37]], { sw: 1.5 }),
    ...[24, 40].map((x) => L([[x, 17], [x, 27]], { sw: 1.5 })),
    ...[32].map((x) => L([[x, 27], [x, 37]], { sw: 1.5 })),
    ...[24, 40].map((x) => L([[x, 37], [x, 47]], { sw: 1.5 })),
  ],
  user: () => person(32, 13),
  users: () => [...person(24, 16, 0.85), ...person(40, 16, 0.85)],
  admin: () => [...person(28, 13), L([[44, 34], [50, 36], [49, 44], [44, 49], [39, 44], [38, 36]], { closed: true, fill: GLYPH, sw: 1 })],
  idcard: () => [R(12, 17, 40, 30, { r: 1 }), E(17, 24, 11, 11), L([[16, 42], [29, 42]]), L([[33, 26], [46, 26]], { sw: 1.5 }), L([[33, 32], [46, 32]], { sw: 1.5 }), L([[33, 38], [42, 38]], { sw: 1.5 })],
  eye: () => [L([[11, 32], [22, 22], [42, 22], [53, 32], [42, 42], [22, 42]], { closed: true, curve: true }), E(26, 26, 12, 12, { fill: GLYPH })],
  cloud: () => [L([[19, 43], [13, 37], [16, 29], [24, 27], [28, 19], [37, 18], [44, 24], [51, 27], [53, 35], [47, 43]], { closed: true, curve: true })],
  router: () => [E(13, 13, 38, 38), A([[20, 27], [44, 27]]), A([[44, 37], [20, 37]])],
  lb: () => [D(24, 32, 8), L([[12, 32], [24, 32]], { sw: 2.5 }), A([[26, 30], [48, 17]]), A([[28, 32], [49, 32]]), A([[26, 34], [48, 47]])],
  gateway: () => [L([[17, 49], [17, 25], [32, 14], [47, 25], [47, 49]], { closed: true }), R(26, 33, 12, 16)],
  cdn: () => [E(24, 24, 16, 16), E(28, 24, 8, 16, { sw: 1 }), ...[[16, 16], [48, 16], [16, 48], [48, 48]].flatMap(([x, y]) => [L([[32 + (x - 32) * 0.35, 32 + (y - 32) * 0.35], [x - (x - 32) * 0.12, y - (y - 32) * 0.12]], { sw: 1.5 }), D(x, y, 7)])],
  tag: (text) => [R(10, 21, 44, 22, { r: 1 }), T(text, 32, 32, text.length > 3 ? 11 : 13, { font: 2 })],
  vpc: () => [R(9, 9, 46, 46, { dash: true, r: 1 }), ...G.cloud()],
  subnet: () => [R(11, 13, 42, 38, { dash: true }), R(18, 21, 12, 10, { fill: GLYPH }), R(34, 21, 12, 10), R(18, 35, 12, 10), R(34, 35, 12, 10, { fill: GLYPH })],
  nat: () => [R(12, 20, 16, 24, { r: 1 }), A([[29, 26], [50, 26]]), A([[50, 38], [29, 38]])],
  mesh: () => {
    const pts = [[18, 18], [46, 18], [46, 46], [18, 46], [32, 32]];
    return [L([[18, 18], [46, 46]], { sw: 1.5 }), L([[46, 18], [18, 46]], { sw: 1.5 }), L([[18, 18], [46, 18], [46, 46], [18, 46]], { closed: true, sw: 1.5 }), ...pts.map(([x, y]) => D(x, y, 8))];
  },
  socket: () => [A([[12, 26], [50, 26]]), A([[52, 38], [14, 38]]), D(12, 26, 4), D(52, 38, 4)],
  hexnode: () => [L([[32, 13], [48, 22], [48, 42], [32, 51], [16, 42], [16, 22]], { closed: true }), D(32, 13, 6), D(48, 42, 6), D(16, 42, 6), L([[32, 13], [48, 42], [16, 42]], { closed: true, sw: 1.5 })],
  braces: () => [T('{ }', 32, 31, 26, { font: 2 })],
  internet: () => [...G.globe(), D(46, 18, 7)],
  queue: () => [...[0, 1, 2, 3].map((i) => R(11 + i * 11, 22, 9, 20, { fill: i === 3 ? GLYPH : 'transparent', sw: 1.5 })), A([[12, 48], [52, 48]], { sw: 1.5 })],
  dlq: () => [...[0, 1, 2].map((i) => R(11 + i * 11, 22, 9, 20, { sw: 1.5 })), L([[44, 22], [52, 32], [44, 42]], { sw: 1 }), L([[46, 24], [54, 40]], { sw: 2.5 }), L([[54, 24], [46, 40]], { sw: 2.5 })],
  pubsub: () => [D(17, 32, 10), A([[23, 29], [48, 16]]), A([[24, 32], [50, 32]]), A([[23, 35], [48, 48]])],
  topic: () => [...G.pubsub()],
  stream: () => [22, 32, 42].map((y) => L([[12, y], [20, y - 5], [28, y], [36, y - 5], [44, y], [52, y - 5]], { curve: true, sw: 2.5 })),
  bus: () => [L([[10, 32], [54, 32]], { sw: 3.5 }), ...[18, 32, 46].flatMap((x, i) => [L([[x, 32], [x, i % 2 ? 46 : 18]], { sw: 1.5 }), D(x, i % 2 ? 46 : 18, 8)])],
  webhook: () => [E(22, 13, 12, 12), E(12, 37, 12, 12), E(40, 37, 12, 12), L([[26, 25], [19, 37]], { sw: 2.5 }), L([[24, 43], [40, 43]], { sw: 2.5 }), L([[34, 23], [44, 37]], { sw: 2.5 })],
  workflow: () => [R(12, 14, 14, 11, { r: 1 }), L([[32, 26], [41, 32], [32, 38], [23, 32]], { closed: true }), R(38, 40, 14, 11, { r: 1 }), A([[19, 25], [24, 30]], { sw: 1.5 }), A([[39, 35], [44, 40]], { sw: 1.5 })],
  clock: () => [E(14, 14, 36, 36), L([[32, 32], [32, 20]], { sw: 2.5 }), L([[32, 32], [41, 37]], { sw: 2.5 })],
  calendar: () => [R(13, 17, 38, 32, { r: 1 }), L([[13, 26], [51, 26]]), L([[22, 13], [22, 20]], { sw: 2.5 }), L([[42, 13], [42, 20]], { sw: 2.5 }), ...[0, 1, 2].flatMap((c) => [0, 1].map((r) => D(22 + c * 10, 33 + r * 9, 4)))],
  bell: () => [L([[20, 42], [22, 26], [27, 19], [37, 19], [42, 26], [44, 42], [48, 45], [16, 45]], { closed: true, curve: true }), E(28, 45, 8, 6, { fill: GLYPH }), L([[32, 14], [32, 19]])],
  mail: () => [R(12, 19, 40, 27, { r: 1 }), L([[12, 20], [32, 35], [52, 20]])],
  bars: () => [L([[12, 49], [52, 49]]), R(15, 34, 7, 14, { fill: GLYPH }), R(25, 24, 7, 24, { fill: GLYPH }), R(35, 29, 7, 19, { fill: GLYPH }), R(45, 16, 7, 32, { fill: GLYPH })],
  pulse: () => [L([[9, 34], [21, 34], [25, 22], [31, 46], [36, 27], [40, 34], [55, 34]], { sw: 2.5 })],
  logs: () => [R(15, 13, 34, 38, { r: 1 }), ...[[21, 22, 42], [21, 29, 36], [21, 36, 42], [21, 43, 32]].map(([x, y, x2]) => L([[x, y], [x2, y]], { sw: 1.5 }))],
  trace: () => [R(12, 15, 26, 6, { fill: GLYPH, sw: 1 }), R(18, 25, 18, 6, { fill: GLYPH, sw: 1 }), R(24, 35, 22, 6, { fill: GLYPH, sw: 1 }), R(30, 45, 22, 6, { fill: GLYPH, sw: 1 })],
  alert: () => [L([[32, 13], [51, 48], [13, 48]], { closed: true }), L([[32, 25], [32, 37]], { sw: 3 }), D(32, 42.5, 4)],
  dashboard: () => [R(12, 14, 40, 36, { r: 1 }), R(16, 18, 15, 12, { fill: GLYPH, sw: 1 }), R(34, 18, 14, 12, { sw: 1.5 }), L([[16, 44], [24, 37], [32, 41], [40, 34], [48, 38]], { sw: 1.5 })],
  heart: () => [...G.pulse(), E(12, 12, 40, 40, { sw: 1.5, dash: true })],
  bug: () => [E(22, 20, 20, 26), E(26, 13, 12, 10), L([[22, 28], [14, 24]]), L([[22, 36], [13, 36]]), L([[23, 43], [15, 48]]), L([[42, 28], [50, 24]]), L([[42, 36], [51, 36]]), L([[41, 43], [49, 48]]), L([[32, 22], [32, 46]], { sw: 1.5 })],
  gear: () => {
    const out = [E(20, 20, 24, 24, { sw: 2.5 }), E(27, 27, 10, 10)];
    for (let i = 0; i < 8; i++) {
      const a = (i / 8) * Math.PI * 2;
      out.push(L([[32 + Math.cos(a) * 12, 32 + Math.sin(a) * 12], [32 + Math.cos(a) * 18, 32 + Math.sin(a) * 18]], { sw: 4 }));
    }
    return out;
  },
  pipeline: () => [R(9, 26, 11, 12, { r: 1 }), R(27, 26, 11, 12, { r: 1, fill: GLYPH }), R(45, 26, 11, 12, { r: 1 }), A([[20, 32], [26, 32]], { sw: 1.5 }), A([[38, 32], [44, 32]], { sw: 1.5 })],
  branch: () => [D(22, 16, 8), D(22, 48, 8), D(42, 24, 8), L([[22, 20], [22, 44]], { sw: 2.5 }), L([[42, 28], [42, 34], [30, 40], [22, 42]], { curve: true, sw: 2.5 })],
  build: () => [L([[16, 46], [36, 26]], { sw: 4 }), L([[33, 17], [47, 31], [43, 35], [29, 21]], { closed: true, fill: GLYPH })],
  rocket: () => [L([[32, 11], [40, 22], [40, 40], [24, 40], [24, 22]], { closed: true }), E(28, 22, 8, 8), L([[24, 32], [17, 42], [24, 42]], { closed: true, fill: GLYPH }), L([[40, 32], [47, 42], [40, 42]], { closed: true, fill: GLYPH }), L([[29, 44], [32, 52], [35, 44]], { sw: 1.5 })],
  flag: () => [L([[20, 13], [20, 51]], { sw: 2.5 }), L([[20, 15], [47, 15], [41, 24], [47, 33], [20, 33]], { closed: true, fill: GLYPH })],
  sliders: () => [16, 32, 48].flatMap((y, i) => [L([[12, y], [52, y]], { sw: 1.5 }), D([22, 40, 30][i], y, 9)]),
  terminal: () => [R(11, 15, 42, 34, { r: 1 }), L([[18, 25], [25, 31], [18, 37]], { sw: 2.5 }), L([[29, 39], [41, 39]], { sw: 2.5 })],
  iac: () => [...G.doc().slice(0, 2), T('</>', 32, 37, 13, { font: 2 })],
  doc: () => [L([[19, 13], [37, 13], [45, 21], [45, 51], [19, 51]], { closed: true }), L([[37, 13], [37, 21], [45, 21]], { sw: 1.5 }), L([[24, 30], [40, 30]], { sw: 1.5 }), L([[24, 37], [40, 37]], { sw: 1.5 }), L([[24, 44], [35, 44]], { sw: 1.5 })],
  invoice: () => [...G.doc().slice(0, 2), T('$', 32, 37, 18, { font: 2 })],
  sparkle: () => [L([[29, 12], [33, 27], [48, 31], [33, 35], [29, 50], [25, 35], [10, 31], [25, 27]], { closed: true, fill: GLYPH, sw: 1 }), L([[45, 10], [47, 16], [53, 18], [47, 20], [45, 26], [43, 20], [37, 18], [43, 16]], { closed: true, fill: GLYPH, sw: 1 })],
  robot: () => [R(17, 22, 30, 24, { r: 1 }), D(26, 33, 6), D(38, 33, 6), L([[32, 22], [32, 15]]), D(32, 13, 6), L([[12, 30], [12, 38]], { sw: 3 }), L([[52, 30], [52, 38]], { sw: 3 }), L([[27, 41], [37, 41]], { sw: 1.5 })],
  neural: () => {
    const cols = [[20, 32], [16, 32, 48], [24, 40]];
    const xs = [14, 32, 50];
    const pts = cols.map((ys, c) => ys.map((y) => [xs[c], y]));
    const out = [];
    for (let c = 0; c < 2; c++) for (const a of pts[c]) for (const b of pts[c + 1]) out.push(L([a, b], { sw: 1 }));
    for (const col of pts) for (const [x, y] of col) out.push(D(x, y, 8));
    return out;
  },
  chat: () => [R(11, 14, 42, 28, { r: 1 }), L([[20, 42], [17, 51], [30, 42]], { sw: 2 }), D(22, 28, 4.5), D(32, 28, 4.5), D(42, 28, 4.5)],
  prompt: () => [R(11, 14, 42, 28, { r: 1 }), L([[20, 42], [17, 51], [30, 42]], { sw: 2 }), L([[18, 23], [23, 28], [18, 33]], { sw: 2 }), L([[27, 33], [36, 33]], { sw: 2 })],
  rag: () => [...G.doc().slice(0, 2), E(28, 30, 14, 14, { sw: 2 }), L([[40, 42], [47, 49]], { sw: 3 })],
  play: () => [L([[24, 15], [48, 32], [24, 49]], { closed: true, fill: GLYPH })],
  playcircle: () => [E(12, 12, 40, 40), L([[27, 22], [42, 32], [27, 42]], { closed: true, fill: GLYPH })],
  film: () => [R(11, 17, 42, 30, { r: 1 }), ...[0, 1, 2, 3, 4].flatMap((i) => [R(14 + i * 8, 19, 5, 4, { fill: GLYPH, sw: 1 }), R(14 + i * 8, 41, 5, 4, { fill: GLYPH, sw: 1 })]), L([[28, 27], [37, 32], [28, 37]], { closed: true, fill: GLYPH })],
  transcode: () => [R(10, 18, 18, 14, { r: 1 }), R(36, 32, 18, 14, { r: 1, fill: GLYPH }), A([[24, 36], [24, 42], [34, 42]], { sw: 1.5 }), A([[40, 28], [40, 22], [30, 22]], { sw: 1.5 })],
  image: () => [R(11, 15, 42, 34, { r: 1 }), L([[13, 47], [25, 31], [33, 40], [39, 34], [51, 47]], { closed: true, fill: GLYPH, sw: 1 }), D(41, 23, 7)],
  wave: () => [12, 18, 24, 30, 36, 42, 48, 54].map((x, i) => L([[x - 2, 32 - [6, 12, 18, 9, 15, 20, 10, 5][i]], [x - 2, 32 + [6, 12, 18, 9, 15, 20, 10, 5][i]]], { sw: 3 })),
  live: () => [D(32, 32, 10), ...[9, 15].flatMap((r) => [L([[32 - r * 0.8, 32 - r * 0.6], [32 - r, 32], [32 - r * 0.8, 32 + r * 0.6]], { curve: true }), L([[32 + r * 0.8, 32 - r * 0.6], [32 + r, 32], [32 + r * 0.8, 32 + r * 0.6]], { curve: true })])],
  phone: () => [R(22, 11, 20, 42, { r: 1 }), L([[29, 47], [35, 47]], { sw: 2.5 })],
  browser: () => [R(11, 15, 42, 34, { r: 1 }), L([[11, 23], [53, 23]]), D(16, 19, 3), D(21, 19, 3), D(26, 19, 3)],
  laptop: () => [R(15, 16, 34, 23, { r: 1 }), L([[9, 43], [55, 43], [51, 48], [13, 48]], { closed: true, fill: GLYPH })],
  iot: () => [R(20, 30, 24, 19, { r: 1 }), D(32, 39.5, 6), L([[32, 30], [32, 21]]), L([[25, 18], [32, 13], [39, 18]], { curve: true, sw: 1.5 }), L([[21, 23], [32, 16], [43, 23]], { curve: true, sw: 1.5 })],
  external: () => [R(13, 13, 38, 38, { dash: true, r: 1 }), A([[24, 40], [44, 20]], { sw: 2.5 }), L([[34, 20], [44, 20], [44, 30]], { sw: 2.5 })],
  cart: () => [L([[11, 17], [17, 17], [23, 38], [45, 38], [50, 23], [19, 23]], { sw: 2.5 }), D(26, 45, 7), D(43, 45, 7)],
  card: () => [R(11, 19, 42, 27, { r: 1 }), L([[11, 27], [53, 27]], { sw: 4 }), R(16, 34, 10, 7, { fill: GLYPH, sw: 1 })],
  dollar: () => [E(12, 12, 40, 40), T('$', 32, 32, 24, { font: 2 })],
  sms: () => [...G.phone(), L([[25, 18], [39, 18]], { sw: 1.5 }), L([[25, 23], [36, 23]], { sw: 1.5 })],
  crm: () => [...G.idcard()],
  funnel: () => [L([[12, 16], [52, 16], [36, 33], [36, 49], [28, 45], [28, 33]], { closed: true })],
  pie: () => [E(13, 13, 38, 38), L([[32, 32], [32, 13]]), L([[32, 32], [49, 40]]), L([[32, 32], [20, 47]])],
  rate: () => [E(12, 12, 40, 40, { sw: 2.5 }), L([[32, 35], [42, 23]], { sw: 3 }), D(32, 35, 6), L([[15, 32], [20, 32]]), L([[44, 32], [49, 32]]), L([[32, 15], [32, 20]]), L([[22, 44], [42, 44]], { sw: 1.5 })],
  mcp: () => [R(13, 13, 16, 16, { r: 1 }), R(35, 13, 16, 16, { r: 1, fill: GLYPH }), R(13, 35, 16, 16, { r: 1, fill: GLYPH }), R(35, 35, 16, 16, { r: 1 })],
  catalog: () => [R(14, 13, 8, 38, { sw: 1.5 }), R(24, 13, 8, 38, { sw: 1.5 }), L([[36, 15], [43, 13], [51, 49], [44, 51]], { closed: true, sw: 1.5 })],
  sync: () => [...G.backup().slice(0, 2)],
  idgen: () => [T('#', 32, 31, 30, { font: 2 }), E(10, 10, 44, 44, { sw: 1.5, dash: true })],
};

// ---------------------------------------------------------------------------
// The kit: [label, category, glyph, glyph argument?].

const ICONS = [
  // Compute
  ['Server', 'compute', 'server'],
  ['Virtual Machine', 'compute', 'vm'],
  ['EC2 Instance', 'compute', 'cpu'],
  ['Bare Metal', 'compute', 'metal'],
  ['GPU Instance', 'compute', 'gpu'],
  ['Lambda', 'compute', 'lambda'],
  ['Serverless Function', 'compute', 'func'],
  ['Edge Function', 'compute', 'edge'],
  ['Auto Scaling', 'compute', 'scale'],
  ['Batch Job', 'compute', 'batch'],
  ['Worker', 'compute', 'gear'],
  ['Cron Job', 'compute', 'cron'],
  // Containers
  ['Container', 'containers', 'cube'],
  ['Docker', 'containers', 'whale'],
  ['Kubernetes', 'containers', 'wheel'],
  ['Pod', 'containers', 'pod'],
  ['ECS / Fargate', 'containers', 'cube'],
  ['Container Registry', 'containers', 'registry'],
  // Storage
  ['Object Storage', 'storage', 'bucket'],
  ['S3 Bucket', 'storage', 'bucket'],
  ['Block Storage', 'storage', 'drive'],
  ['File System', 'storage', 'folder'],
  ['Archive / Glacier', 'storage', 'archive'],
  ['Backup', 'storage', 'backup'],
  ['Data Lake', 'storage', 'layers'],
  ['Blob Storage', 'storage', 'drive'],
  // Database
  ['SQL Database', 'database', 'db', 'SQL'],
  ['PostgreSQL', 'database', 'db', 'PG'],
  ['MySQL', 'database', 'db', 'My'],
  ['MongoDB', 'database', 'db', '{ }'],
  ['DynamoDB', 'database', 'kv'],
  ['Cassandra', 'database', 'db', 'C*'],
  ['Redis', 'database', 'cachedb'],
  ['Memcached', 'database', 'bolt'],
  ['Cache', 'database', 'bolt'],
  ['Read Replicas', 'database', 'replicas'],
  ['Key-Value Store', 'database', 'kv'],
  ['Graph Database', 'database', 'graph'],
  ['Time-Series DB', 'database', 'series'],
  ['Vector Database', 'database', 'vector'],
  ['Elasticsearch', 'database', 'search'],
  ['Data Warehouse', 'database', 'warehouse'],
  ['SQLite', 'database', 'db', 'lite'],
  ['Table', 'database', 'table'],
  // Networking
  ['Load Balancer', 'network', 'lb'],
  ['API Gateway', 'network', 'gateway'],
  ['CDN', 'network', 'cdn'],
  ['CloudFront', 'network', 'cdn'],
  ['DNS', 'network', 'tag', 'DNS'],
  ['Route 53', 'network', 'globe'],
  ['Internet', 'network', 'internet'],
  ['VPC', 'network', 'vpc'],
  ['Subnet', 'network', 'subnet'],
  ['NAT Gateway', 'network', 'nat'],
  ['Router', 'network', 'router'],
  ['VPN', 'network', 'tag', 'VPN'],
  ['Reverse Proxy', 'network', 'router'],
  ['Service Mesh', 'network', 'mesh'],
  ['WebSocket', 'network', 'socket'],
  ['GraphQL API', 'network', 'hexnode'],
  ['REST API', 'network', 'braces'],
  ['gRPC', 'network', 'tag', 'gRPC'],
  // Messaging & integration
  ['Message Queue', 'integration', 'queue'],
  ['SQS', 'integration', 'queue'],
  ['Dead-Letter Queue', 'integration', 'dlq'],
  ['Kafka', 'integration', 'stream'],
  ['RabbitMQ', 'integration', 'queue'],
  ['Pub/Sub', 'integration', 'pubsub'],
  ['SNS Topic', 'integration', 'topic'],
  ['Event Bus', 'integration', 'bus'],
  ['EventBridge', 'integration', 'bus'],
  ['Kinesis Stream', 'integration', 'stream'],
  ['Webhook', 'integration', 'webhook'],
  ['Workflow', 'integration', 'workflow'],
  ['Step Functions', 'integration', 'workflow'],
  ['Scheduler', 'integration', 'calendar'],
  ['Notification', 'integration', 'bell'],
  ['Email (SES)', 'integration', 'mail'],
  // Security & identity
  ['IAM', 'security', 'idcard'],
  ['Auth / Identity', 'security', 'user'],
  ['SSO / OAuth', 'security', 'tag', 'SSO'],
  ['Secrets Manager', 'security', 'vault'],
  ['KMS / Keys', 'security', 'key'],
  ['Certificate', 'security', 'cert'],
  ['Encryption', 'security', 'lock'],
  ['Firewall', 'security', 'brick'],
  ['WAF', 'security', 'shield'],
  ['DDoS Protection', 'security', 'ddos'],
  ['Rate Limiter', 'security', 'rate'],
  ['Audit Log', 'security', 'logs'],
  // Observability
  ['Monitoring', 'observability', 'eye'],
  ['CloudWatch', 'observability', 'eye'],
  ['Metrics', 'observability', 'bars'],
  ['Logs', 'observability', 'logs'],
  ['Tracing', 'observability', 'trace'],
  ['Alerting', 'observability', 'alert'],
  ['Dashboard', 'observability', 'dashboard'],
  ['Health Check', 'observability', 'pulse'],
  ['Error Tracking', 'observability', 'bug'],
  // DevOps
  ['CI/CD Pipeline', 'devops', 'pipeline'],
  ['Git Repository', 'devops', 'branch'],
  ['Build', 'devops', 'build'],
  ['Deploy', 'devops', 'rocket'],
  ['Feature Flags', 'devops', 'flag'],
  ['Config Service', 'devops', 'sliders'],
  ['CLI / Terminal', 'devops', 'terminal'],
  ['Infrastructure as Code', 'devops', 'iac'],
  ['Artifact Registry', 'devops', 'registry'],
  // AI & ML
  ['LLM', 'ai', 'sparkle'],
  ['AI Agent', 'ai', 'robot'],
  ['ML Model', 'ai', 'neural'],
  ['Embeddings', 'ai', 'vector'],
  ['Training Job', 'ai', 'sync'],
  ['Inference Endpoint', 'ai', 'bolt'],
  ['RAG Pipeline', 'ai', 'rag'],
  ['Prompt', 'ai', 'prompt'],
  ['MCP Server', 'ai', 'mcp'],
  ['Chatbot', 'ai', 'chat'],
  // Analytics & data
  ['Analytics', 'analytics', 'bars'],
  ['ETL Pipeline', 'analytics', 'pipeline'],
  ['Data Processing', 'analytics', 'gear'],
  ['Stream Processing', 'analytics', 'stream'],
  ['BI Report', 'analytics', 'pie'],
  ['Data Catalog', 'analytics', 'catalog'],
  ['Search Index', 'analytics', 'search'],
  ['Filter', 'analytics', 'funnel'],
  ['ID Generator', 'analytics', 'idgen'],
  // Media
  ['MediaConvert', 'media', 'film'],
  ['Transcoder', 'media', 'transcode'],
  ['Video Streaming', 'media', 'playcircle'],
  ['Live Stream', 'media', 'live'],
  ['Video', 'media', 'play'],
  ['Image Processing', 'media', 'image'],
  ['Audio', 'media', 'wave'],
  // Clients & actors
  ['User', 'clients', 'user'],
  ['Users', 'clients', 'users'],
  ['Admin', 'clients', 'admin'],
  ['Web Browser', 'clients', 'browser'],
  ['Mobile App', 'clients', 'phone'],
  ['Desktop App', 'clients', 'laptop'],
  ['IoT Device', 'clients', 'iot'],
  ['External System', 'clients', 'external'],
  ['Third-party API', 'clients', 'cloud'],
  // Business services
  ['Payments', 'business', 'card'],
  ['Billing', 'business', 'invoice'],
  ['Pricing', 'business', 'dollar'],
  ['Shopping Cart', 'business', 'cart'],
  ['SMS', 'business', 'sms'],
  ['CRM', 'business', 'crm'],
  ['Email', 'business', 'mail'],
  ['Search', 'business', 'search'],
];

// ---------------------------------------------------------------------------

function slug(s) {
  return s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/(^-|-$)/g, '');
}

/** Split a label onto two lines when it is wider than ~1.6 tiles. */
function wrap(label) {
  if (measure(label, LABEL_SIZE) <= TILE * 1.6 || !label.includes(' ')) return label;
  const words = label.split(' ');
  let best = label;
  let bestW = Infinity;
  for (let i = 1; i < words.length; i++) {
    if (words[i] === '/') continue; // never start a line with "/"
    const a = words.slice(0, i).join(' ');
    const b = words.slice(i).join(' ');
    const w = Math.max(measure(a, LABEL_SIZE), measure(b, LABEL_SIZE));
    if (w < bestW) [best, bestW] = [`${a}\n${b}`, w];
  }
  return best;
}

function icon([label, cat, glyph, arg]) {
  const c = CATEGORIES[cat];
  if (!c) throw new Error(`unknown category ${cat} for ${label}`);
  if (!G[glyph]) throw new Error(`unknown glyph ${glyph} for ${label}`);
  const id = slug(label);
  const tile = R(0, 0, TILE, TILE, { r: 1, fill: c.fill, stroke: c.stroke, sw: 1 });
  tile.customData = { kiteIcon: id, kiteCategory: cat };
  const text = wrap(label);
  const lines = text.split('\n').length;
  const lbl = T(text, TILE / 2, TILE + LABEL_GAP + (lines * LABEL_LINE) / 2, LABEL_SIZE, { color: LABEL_COLOR });
  const elements = [tile, ...G[glyph](arg, c), lbl];
  const group = `kite-icon-${id}`;
  elements.forEach((el, i) => {
    el.id = `${group}-${i}`;
    el.seed = hash(`${group}-${i}`) % 2 ** 31;
    el.versionNonce = hash(`${group}-${i}-n`) % 2 ** 31;
    el.groupIds = [group];
    for (const k of ['x', 'y', 'width', 'height']) el[k] = Math.round(el[k] * 100) / 100;
    if (el.points) el.points = el.points.map(([x, y]) => [Math.round(x * 100) / 100, Math.round(y * 100) / 100]);
  });
  return { id: group, status: 'published', name: label, created: 1763424000000, elements };
}

const ids = new Set();
const items = ICONS.map((row) => {
  const it = icon(row);
  if (ids.has(it.id)) throw new Error(`duplicate icon ${it.name}`);
  ids.add(it.id);
  return it;
});

writeFileSync(OUT, `${JSON.stringify({ type: 'excalidrawlib', version: 2, source: 'https://kite.local/icons', libraryItems: items }, null, 1)}\n`);
const perCat = Object.keys(CATEGORIES).map((k) => `${CATEGORIES[k].name} ${ICONS.filter((r) => r[1] === k).length}`);
console.log(`wrote ${items.length} icons → ${OUT}\n${perCat.join(' · ')}`);
