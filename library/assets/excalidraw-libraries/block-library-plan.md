# Kite System-Design Block Library — Plan (~121 blocks)

Planning only — nothing in this doc is built yet. Goal: decide the full set
before drawing anything, so we don't end up with a lopsided library (40 AWS
icons and no Postgres) or duplicate work against what's already sitting in
`library/assets/excalidraw-libraries/` (Anna Pastushko's MIT `architecture-
diagram-components` + Kite's own `kite-user-laptop.excalidrawlib`).

Related: `plan/phase-10-ecosystem.md` §10.3 already named a *small* first-party
set (service box, actor, DB cylinder, cache, queue, LB, gateway, CDN, cloud,
controller, boundary swimlane — ~12 items). This plan supersedes that list
with the full ~100, organized so the Phase 10.3 set is simply "Category A,
build first."

---

## Reference adopted (2026-10-10)

User pointed at `systemdesignhandbook.com`'s "system design master template" —
a comprehensive, well-organized reference diagram (DNS → gateway → LB → app
servers → shard manager/shards → persistent DB layer (SQL/NoSQL) → replicas →
distributed cache → pub/sub → workers → a long tail of supporting services:
compliance, config, WebRTC, payments, recommendations, search, media upload,
sharded counters, data processing, ML/AI, auth). Two things adopted from it:

1. **Vocabulary** — it names several real, common components this plan's
   original category list missed entirely: DNS, Rate Limiter, Shard Manager
   + Shards, Persistent DB layer (as its own labeled container, distinct from
   a single DB cylinder), Replicas, Pub/Sub, Backup & Recovery, Worker pool,
   Distributed ID Generator, Cluster Manager, Auto Scale, Monitoring,
   Compliance/Config services, Authn & Authz service. Folded into the
   category list below (mostly category A and I, a few new slots).
2. **3-tier color convention** — the reference color-codes by role: *Core
   components*, *Building blocks*, *Supporting components*. Cleaner than this
   plan's original per-category-stroke-color idea (open question #2) and
   scales better across 100 items than 10 distinct hues would. **Adopting
   this instead**: stroke color now means tier (core/building-block/
   supporting), not category.

**Revised (2026-10-10, same day)** — user pushed back with a second reference
(a sketchy/hand-drawn Excalidraw icon set: hachure-filled hexagon, ringed
3-disk cylinder, layered diamonds, browser+globe, document stack) and the
original master-template image again, asking for "proper blocks" like
those — richer, colored, hachure-filled glyphs, not flat black-outline
shapes, *and* compound "cluster" components (a labeled dashed container
holding several small icons + connector arrows, e.g. "Shards" = box with 3
chained DB cylinders). This does NOT contradict principle #1 (still
hand-drawn/`roughness`, still no traced logos) — it corrects an
under-building of it: hachure fill + color + structural detail (ring lines
on cylinders, etc.) *is* native Excalidraw sketchy style, more so than my
flat black-stroke-only first pass.

**Resolves open question #2** (stroke-color-by-category): adopting the
reference's 3-tier convention instead — color now encodes *role tier*, not
category:
- **Core** — purple, stroke `#6741d9` / fill `#e5dbff`
- **Building block** — blue, stroke `#1971c2` / fill `#d0ebff`
- **Supporting** — green, stroke `#2f9e44` / fill `#d3f9d8`

All fillable shapes (rectangle/ellipse/diamond/polygon-line) now get
`fillStyle: hachure` + the tier `bg` color; thin line-art accents (e.g.
DNS's meridian ellipse) stay unfilled on purpose — filling them would muddy
the glyph. Cylinders (Database, Cache) gained a horizontal ring line across
the body for the "ringed disk stack" look. Text labels now use the tier
stroke color instead of flat `#1e1e1e`. All 15 original blocks re-skinned
in place (script: re-colored existing elements, did not rebuild geometry).

**New pattern — compound/cluster blocks**: a dashed, unfilled container
rectangle + a small top-left title + 2-3 small sub-icons + short
double-headed connector arrows, all one `groupIds` unit. First one built:
**Shards** (container + 3 mini DB cylinders chained by arrows, core/purple).
Same pattern queued for: Persistent Database Layer, Replicas, Distributed
Cache — each mirrors a specific cluster from the reference image.

---

## Design principles (apply to all 100, decide once, not per-block)

1. **Hand-drawn, not logo-accurate.** Excalidraw's whole visual language is
   sketchy/hand-drawn (`roughness: 1-2`). AWS/GCP/Azure's actual icon sets are
   trademarked, pixel-precise, and visually foreign to that language. Every
   block here is a **generic shape + text label** (box/cylinder/hexagon/cloud
   + a name like "DynamoDB" or "Redis"), the same convention the
   Kubernetes CRD/controller reference sketch uses — never a traced/copied
   logo. This sidesteps any trademark question entirely and keeps the whole
   library visually consistent with itself and with user-drawn content.
2. **Shape-by-role, not shape-by-brand.** The underlying Excalidraw shape
   communicates the *category*: cylinder = datastore, hexagon = message
   broker/queue, cloud = managed/external service, rounded rectangle =
   compute/service, diamond = decision/gateway. The label text is what
   distinguishes "Postgres" from "MySQL" — both are the same cylinder shape.
   This means most of the 100 "blocks" are really **~12 shape templates ×
   many label presets**, not 100 hand-drawn-from-scratch artworks — the
   actual drawing effort is far smaller than 100 suggests.
3. **Two tiers of "block":**
   - **Decorative node** — a plain tagged shape + label (e.g. "Redis",
     "S3"), visually part of the diagram, *not* wired to `customData.kiteApiNode`.
     This is what most of the 100 are — scenery for the system-design picture.
   - **Live node** — the existing `endpoint`/`service` block types from
     `plan/phase-04-canvas.md` (runnable, linked to a real request/collection).
     A decorative node can be *promoted* to a live node later (user re-tags
     it), but these 100 ship as decorative by default — they're vocabulary
     for drawing the picture, not 100 new runnable node types to build Rust
     support for.
4. **Color convention**: stroke color encodes category (consistent across
   every block in that category), fill stays `transparent` or a very light
   tint — matches the existing `kite-user-laptop` block's palette choices
   and keeps diagrams readable when dozens of blocks share a canvas.

---

## Shape template catalog (2026-10-10 planning pass)

Every block below is specified as **tier + template + detail**, not drawn
from scratch — this is design principle #2 taken all the way: the actual
geometry work is ~17 reusable templates, label/color/badge presets do the
rest. Grown from "~12" to 17 once the compound and accent-badge patterns
were added this session.

| Template | Shape | Typical role |
|---|---|---|
| T1 | Rounded rectangle | generic compute/service |
| T2 | Dashed rectangle (often large) | external/non-owned/boundary container |
| T3 | Cylinder (2 ellipses + 2 side lines, optional ring) | datastore |
| T4 | Hexagon (7-pt line polygon) | message broker / queue / pub-sub |
| T5 | Diamond | routing/decision |
| T6 | Ellipse | edge/small node |
| T7 | Cloud (9-pt irregular polygon) | managed/external, or "unstructured pool" |
| T8 | Rectangle + self-loop arrow | controller/reconciler |
| T9 | Circle + meridian ellipse + equator line | DNS / network identity (globe) |
| T10 | Funnel (6-pt line polygon) | throttling/filtering |
| T11 | Dashed container + 2-3 mini icons + connector arrows, one group | sharded/replicated/clustered resource groups |
| T12 | Shield (5-pt polygon) | security/identity |
| T13 | 2-3 offset rounded rects + ruled lines | logs/audit/backup |
| T14 | Rect + top chrome strip + 3 dots | client/web browser |
| T15 | 3 offset stacked diamonds | distributed/replicated cache |
| T16 | Rect frame + inset smaller patterned rect | worker/server pool, bare-metal |
| T17 | T1 + one small corner glyph (gear/key/clock/bell/card/…) | the long tail of named supporting services — a recognizable badge, not a new silhouette |

**Color = role tier**, already resolved above (core `#6741d9`/`#e5dbff`,
block `#1971c2`/`#d0ebff`, support `#2f9e44`/`#d3f9d8`). Two exceptions,
both deliberate:
- **Category F (AWS)** keeps a dedicated brand-orange override
  (`#e8590c`/`#ffe8cc`) regardless of role tier — brand identity, not role,
  is the point of that category.
- **Category J (diagramming aids)** stays neutral gray (`#495057`/`#f1f3f5`)
  — these aren't system components, coloring them by tier would be
  misleading.

**Known cross-references / likely duplicates found while planning** (flagged,
not silently built twice):
- G.78 (third-party external service) ≈ A.2 (External Service) — same shape,
  same tier. Not rebuilding; G.78 is just a usage note.
- H.83 (Rate limiter) = A.14, already built. Cross-ref only.
- K.15 (Elastic Search, named) ≈ B.19 (Elasticsearch/OpenSearch, generic) —
  same template. Building once, under B.19.
- K.20 (Authn & Authz Service) ≈ H.80 (Auth/identity provider) — same
  template. Building once, under H.80.
- D.38 (Kubernetes CRD box) = A.10 (Controller/Reconciler), already built.

---

## Category breakdown

| # | Category | Count | Tier | Shape convention |
|---|----------|-------|------|-------------------|
| A | Core system-design primitives | 17 | mixed | mixed (see list) |
| B | Databases & storage | 12 | mostly core | T3 cylinder |
| C | Messaging & streaming | 8 | block | T4 hexagon |
| D | Compute & containers | 10 | block | T1 rectangle |
| E | Networking & delivery | 10 | mixed | T1/T2/T6 mixed |
| F | AWS services (named) | 20 | **AWS-orange override** | T1 + cross-ref shapes |
| G | Client / actor / human | 6 (5 real + 1 dup) | support | mixed |
| H | Security & identity | 6 (5 real + 1 cross-ref) | core | T12 shield + T17 badges |
| I | Observability & ops | 8 | block/support | T1 + T13 + badges |
| J | Diagramming primitives | 8 | **neutral gray** | annotation shapes |
| K | Reference-driven compound & named (NEW) | 20 (18 real + 2 dup) | mixed | T11 compound + T17 badges |

**Grew from the original 100 to ~121 distinct builds** once both reference
images' full vocabulary was folded in honestly rather than trimmed to fit a
round number — flagging this rather than silently padding or cutting.
16 built so far (A: 15, K: 1 — `Shards`).

---

## A. Core system-design primitives (12) — build first, from phase-10.3

Progress: 1-10 built in `kite-system-design-kit.excalidrawlib` (2026-10-10).

1. [x] Service box (generic microservice/app)
2. [x] External actor (non-human system, e.g. third-party API) — same box, dashed stroke
3. [x] Database cylinder (unlabeled generic — the "fill in your own label" base) — true cylinder construction: top ellipse + bottom ellipse + 2 side lines
4. [x] Cache — same cylinder, smaller, pale-yellow fill tint
5. [x] Message queue / broker (generic, unlabeled) — stretched hexagon via line polygon
6. [x] Load balancer — diamond (routing/decision shape)
7. [x] API gateway — same box as Service, but thicker stroke (gateway/boundary emphasis)
8. [x] CDN — small ellipse (edge node), distinct from the full cloud shape below
9. [x] External / managed-service cloud — proper scalloped cloud outline (9-point irregular polygon, generated not hand-picked, for a believable blob)
10. [x] Controller / reconciler box — rectangle + a small self-loop arrow above it (the K8s CRD reconcile-cycle motif from the original reference image)
11. [x] Boundary / trust-zone swimlane (large dashed container, not a node) — neutral gray, 360x220, label "Trust Zone"
12. [x] Generic "box" (unlabeled rounded rectangle — catch-all building block) — neutral gray, no baked-in label

New from the systemdesignhandbook reference (2026-10-10), filed under A since
they're core/ubiquitous rather than category-specific — built next, 5/5:

13. [x] DNS — circle + horizontal "equator" line + vertical meridian ellipse (simplified globe glyph)
14. [x] Rate Limiter — funnel shape (line polygon, wide top tapering to a spout)
15. [x] Pub/Sub — same hexagon as Queue (same category: messaging pattern), relabeled
16. [x] Worker — generic compute box, narrower than Service to read as "pool member"
17. [x] Distributed ID Generator — wide rounded rectangle, same family as Service/Gateway

## B. Databases & storage (12) — all T3 cylinder unless noted — **12/12 built**

13. [x] PostgreSQL — core, T3 plain
14. [x] MySQL — core, T3 plain
15. [x] MongoDB — core, T3 plain
16. [x] Redis — **block** (not core — it's infra/cache, not system-of-record), T3 + ring
17. [x] Cassandra — core, T3 plain
18. [x] DynamoDB — core, T3 plain *(cross-ref F.56 for the AWS-orange variant)*
19. [x] Elasticsearch / OpenSearch — block, T3 + small magnifier-glass accent
20. [x] S3 / object storage (generic) — block, T3 but squat/wide proportions ("bucket," not "DB")
21. [x] Data warehouse — core, T3 tall proportions
22. [x] Data lake — support, **T7 cloud** (deliberate shape break from T3 — an unstructured pool, not a structured store)
23. [x] SQLite / embedded DB — block, T3 mini proportions
24. [x] Vector database — core, T3 + small embedding-dot-cluster accent

## C. Messaging & streaming (8) — all T4 hexagon, tier=block unless noted — **8/8 built**

25. [x] Kafka (topic) — block, T4 plain
26. [x] RabbitMQ — block, T4 plain
27. [x] SQS (generic queue) — block, T4 plain *(cross-ref F.58)*
28. [x] SNS (generic pub/sub topic) — block, T4 plain *(cross-ref F.59)*
29. [x] Kinesis / stream — block, T4 elongated proportions
30. [x] EventBridge / event bus — block, T4 + small radiating-lines accent (fan-out)
31. [x] NATS — block, T4 plain
32. [x] Dead-letter queue (DLQ) — support, T4 **dashed stroke** (signals exception path)

## D. Compute & containers (10) — all T1 rectangle, tier=block unless noted

**9/9 real builds done.**

33. [x] VM / EC2-style instance — block, T1 plain
34. [x] Container (single) — block, T1 smaller/thinner proportions
35. [x] Docker (labeled container variant) — block, T1 + small horizontal wave-squiggle accent (not the whale logo — trademark-safe)
36. [x] Kubernetes pod — block, T1 mini
37. [x] Kubernetes cluster (boundary container) — block, **T2** large dashed, unfilled, label "Kubernetes Cluster"
38. ~~Kubernetes CRD box~~ — **= A.10 Controller/Reconciler, already built, cross-ref only, not rebuilt**
39. [x] Serverless function (Lambda-style) — block, T1 + small lightning-bolt accent
40. [x] Auto-scaling group — block, **T11 compound** (dashed container + 3 mini T1 worker boxes + up-arrow accent)
41. [x] Bare-metal / on-prem server — block, T1 (plain box variant, kept simple rather than full T16 rack — K8 Application Servers already owns the rack silhouette)
42. [x] Edge function / edge compute — support, T1 small

## E. Networking & delivery (10) — mixed tiers

**8/8 real builds done.**

43. ~~DNS~~ — **= A.13, already built, cross-ref only**
44. ~~VPC~~ — **= F.63, already built, cross-ref only**
45. [x] Public subnet — block, T2 nested dashed container, unfilled
46. [x] Private subnet — core, T2 nested dashed container, unfilled, heavier stroke (restricted connotation)
47. [x] Firewall — core, T1, thick stroke (wall emphasis)
48. [x] VPN / tunnel endpoint — core, T6 ellipse + dashed line through center (tunnel bore)
49. [x] Reverse proxy — block, T1 (gateway family, plain)
50. [x] Service mesh (sidecar motif) — block, T1 + 6-dot grid accent
51. [x] WebSocket gateway — block, T1 + double-headed arrow accent
52. [x] GraphQL gateway — block, T1 + `{ }` braces accent

## F. AWS services, named (20)

*(Dedicated AWS-orange override `#e8590c`/`#ffe8cc`, NOT the 3-tier system —
brand identity is the point here, see shape-template-catalog note above.
Generic shape + label, never the official AWS icon artwork — design
principle #1.)*

**20/20 built.** Named `"<Service> (AWS)"` where a generic version already
exists elsewhere (DynamoDB, SQS, SNS, Kinesis, API Gateway) — same literal
name across tiers would be indistinguishable in the library picker.

53. [x] EC2 — T1
54. [x] S3 — T3 squat *(cross-ref B.20)*
55. [x] RDS — T3
56. [x] DynamoDB (AWS) — T3 *(cross-ref B.18)*
57. [x] Lambda — T1 + lightning-bolt accent *(cross-ref D.39 shape)*
58. [x] SQS (AWS) — T4 *(cross-ref C.27)*
59. [x] SNS (AWS) — T4 *(cross-ref C.28)*
60. [x] CloudFront — T6 *(cross-ref A.8 CDN)*
61. [x] Route 53 — T9 globe *(cross-ref A.13 DNS)*
62. [x] ELB / ALB — T5 diamond *(cross-ref A.6 LB)*
63. [x] VPC — T2 large dashed container *(cross-ref E.44, built once here first)*
64. [x] IAM — T1 + small shield accent
65. [x] CloudWatch — T1 + 3-bar chart accent
66. [x] API Gateway (AWS) — T1 thick stroke *(cross-ref A.7)*
67. [x] ECS — T1 + 2x2 container-grid accent
68. [x] EKS — T1 + ringed 2x2 container-grid accent (ring distinguishes from ECS)
69. [x] Redshift — T3 tall *(cross-ref B.21 warehouse)*
70. [x] Kinesis (AWS) — T4 elongated *(cross-ref C.29)*
71. [x] Step Functions — T1 + branching-arrows accent
72. [x] SES — T1 + envelope accent (rect + triangle flap)

## G. Client / actor / human (6)

**3/6 new builds done** (73-74 are intentionally not rebuilt — see note).

73. [x] Single user — **not rebuilt**, reuse existing "User" from Anna Pastushko's library as-is
74. [x] Multiple users / crowd — **not rebuilt**, reuse existing "Users" as-is
75. [x] Mobile client — support, new mini template (tall thin rounded rect + small circle "home button")
76. [x] Browser / web client — support, **T14** browser window + mini T9 globe inside the content area
77. [x] Admin / operator — support, built as a standalone **"Admin Badge"** (small diamond-gear + label) meant to be dropped alongside the reused "User" icon at use time, not pre-baked into one item (avoids modifying someone else's library asset)
78. ~~Third-party external service (person-facing)~~ — **≈ A.2 External Service, same shape/tier, not rebuilt**

## H. Security & identity (6)

**5/5 real builds done.**

79. [x] WAF (web application firewall) — core, **T12** shield, standalone (60x66) + label below
80. [x] Auth / identity provider (OAuth/OIDC box) — core, T1 + key accent *(= K.20 Authn & Authz, building once here)*
81. [x] Secrets manager — core, T1 + padlock accent (loop ellipse + filled body)
82. [x] Certificate / TLS — core, standalone lock glyph (loop ellipse + body rect, no box)
83. ~~Rate limiter~~ — **= A.14, already built, cross-ref only**
84. [x] Audit log — core, **T13** document stack (2 offset rects + 4 ruled lines) + checkmark accent (distinguishes from I.85 Logs, which stays plain)

## I. Observability & ops (8)

**8/8 built.**

85. [x] Logs — block, **T13** document stack, plain (no accent — see H.84 for the checkmarked audit variant)
86. [x] Metrics / monitoring dashboard — block, T1 + 3-bar chart accent
87. [x] Alerting — block, T1 + bell accent (line-polygon bell + clapper dot)
88. [x] Distributed tracing — block, T1 + connected-dots accent (3 dots + lines, trace-span look)
89. [x] CI/CD pipeline — block, "pipeline strip" (3 labeled boxes: Build/Test/Deploy, chained by one-directional arrows)
90. [x] Config management / feature flags — support, T1 + toggle-switch accent
91. [x] Health check — block, T6 mini ellipse + checkmark accent
92. [x] Backup / snapshot — support, T13 document stack + small disk/clock accent *(this absorbs the reference's "Backup and Recovery" — one block, not two)*

## J. Diagramming primitives — not nodes, drawing aids (8)

*(These never get `kiteApiNode` tagging — pure annotation/composition
tools. Neutral gray `#495057`/`#f1f3f5`, not tiered — see catalog note.)*

**8/8 built.**

93. [x] Group/cluster container — bare T2 dashed box, no icons inside (the undressed T11 container)
94. [x] Numbered step marker — mini T6 circle + number text "1"
95. [x] Legend box — small rect with 3 color swatches + "Core / Building block / Supporting" labels — documents the tier system on-canvas
96. [x] Callout / note — small rect with one corner folded (sticky-note silhouette)
97. [x] Version/tag label chip — small fully-rounded pill, "v1.2.0"
98. [x] "TODO" / unresolved marker — small dashed rect, deliberately off-palette red `#e03131` stroke, text "TODO"
99. [x] Region/AZ label — large dashed rect, label placeholder "Region / AZ"
100. [x] Arrow-verb reference card — rect listing the 9 Phase 4.2 verbs (watches/creates/calls/records/reads/writes/publishes/subscribes/forwards) as static text lines

## K. Reference-driven compound & named components (NEW, 2026-10-10)

Everything the two reference images surfaced that didn't fit A-J cleanly:
the compound "cluster" pattern (T11) for grouped/sharded/replicated
resources, and the long tail of specifically-named supporting services as
**T17 accent-badge rectangles** (a plain T1 box + one small recognizable
corner glyph — not a new silhouette each time, keeps the actual art budget
sane across 18 distinct names).

**Compound clusters (T11: dashed container + mini icons + connector arrows, core/purple, matching `Shards`):**

K1. [x] Shards — container + 3 mini DB cylinders chained by double-headed arrows — **built**
K2. [x] Persistent Database Layer — container + mini hex-shard (T4) + mini SQL cylinder (T3) + mini NoSQL cylinder (T3), the latter two labeled — **built**
K3. [x] Replicas — same layout as K2 (reference draws it identically — a replica *is* a copy of the persistent layer) — **built**
K4. [x] Distributed Cache — container + mini T15 stacked-diamonds + mini T3 ring-cylinder + small chip/circuit accent square — **built**

**Named long-tail services (T17 badge, tier per the reference's legend) — all 13 built:**

K5. [x] Shard Manager — core, badge: fan-out routing-arrows (3 short lines + center dot)
K6. [x] Cluster Manager — block, badge: node-graph (3 dots + 2 connecting lines)
K7. [x] Auto Scale — block, badge: vertical double-headed arrow
K8. [x] Application Servers — core, **T16** framed rack (100x76 frame + hachure inset, label below)
K9. [x] Task Scheduler — support, badge: clock (circle + 2 hands)
K10. [x] Compliance Service — support, badge: shield (line-polygon) + check mark
K11. [x] Configuration Service — support, badge: small rotated diamond (abstracted gear)
K12. [x] WebRTC Service — support, badge: small triangle (camera/play lens)
K13. [x] Payment System — support, badge: card (rect + horizontal stripe)
K14. [x] Recommendation System — support, badge: 5-point star (solid-fill line polygon)
K15. ~~Elastic Search~~ — **≈ B.19, same template, building once there**
K16. [x] Media / File Upload System — support, badge: up-arrow + tray line
K17. [x] Sharded Counters — support, badge: literal "001" mini text (not a shape)
K18. [x] Data Processing System — support, badge: mini funnel (small line-polygon)
K19. [x] ML / AI Engine — support, badge: ring + filled center dot (neural node)
K20. ~~Authn & Authz Service~~ — **= H.80, same template, building once there**

---

## Build order — ALL DONE (2026-10-10)

1. ~~A (17)~~ — **17/17 built.**
2. ~~K (20, minus 2 dup)~~ — **18/18 real builds done.**
3. ~~B + C (20)~~ — **20/20 built.**
4. ~~F (20)~~ — **20/20 built.**
5. ~~D + E (17, minus 2 cross-refs — VPC also folded into F.63 mid-build)~~ — **17/17 built.**
6. ~~G + H (8, minus 2 dup/cross-ref + 2 "reuse, don't rebuild")~~ — **8/8 built.**
7. ~~I + J (16)~~ — **16/16 built.**

**Every category is now built.** Nothing left on the original ~121-item plan.

## Open questions before building

1. **One big `.excalidrawlib` or split by category?** One file is simpler to
   load; split files let a user install just "AWS" without the rest. Leaning
   toward **one file** (`kite-system-design-kit.excalidrawlib`), matching how
   Anna Pastushko's own library ships as a single file — but flagging this as
   a real choice, not a default I've silently made.
2. ~~Stroke-color-by-category convention~~ **RESOLVED 2026-10-10.**
3. ~~Shape-template reuse~~ **Confirmed and expanded 2026-10-10** — now 17
   templates (T1-T17, catalog above) instead of the original ~12 estimate,
   after adding the compound (T11) and accent-badge (T17) patterns.
4. **T17 badge glyph set** — 18 named services in Category K alone need a
   small corner glyph each (gear, key, clock, bell, card, magnifier, …).
   Building these as a shared mini-glyph library (drawn once, reused as a
   small nested element) rather than redrawing each from scratch per badge —
   flagging as the next real design decision before K5-K19 get built.

**All 116 blocks built** (`kite-system-design-kit.excalidrawlib`, 478
elements, validated clean — no duplicate names, no id collisions, valid
JSON throughout). Breakdown: A (17), K (18 real builds, 2 dup), B (12),
C (8), F (20, AWS-orange override), D (9), E (8), G (5 real + 2 reused-not-
rebuilt), H (5 real + 1 cross-ref), I (8), J (8).

**Not yet done** (flagged, not silently skipped):
- No visual QA pass — every block was authored as hand-written/
  programmatically-generated JSON and validated structurally (valid JSON,
  unique ids, correct element counts), never actually rendered and looked
  at in Excalidraw. Worth opening the file in Kite's canvas and eyeballing
  the full sheet before calling this truly done — some label/accent
  positioning was computed by hand and could be off by a few px, especially
  the T17 badge glyphs and the T11 compound clusters' mini-icon spacing.
- The two reused-not-rebuilt Category G items (Single user, Multiple users)
  still live only in Anna Pastushko's separate library file, not copied
  into `kite-system-design-kit.excalidrawlib` — fine for drawing, but means
  installing *only* the Kite kit won't bring them along.
- Open question #1 (one file vs. split by category) was never actually
  revisited now that the file holds 116 items / 478 elements — worth a
  second look at that size.

---

# Reimagining pass — beyond the icon library (2026-10-10, continued)

User's ask: *"design all possible new component groups etc which make world
class system design kit; reimagine."* Taken literally and seriously — not
"add more AWS icons" (that's just breadth, see Layer 4 below), but what's
*structurally missing* for this to be a world-class kit, not a complete icon
set. Those are different things.

## The core insight

116 blocks is a complete **topology** vocabulary — boxes, cylinders, queues,
clouds, every major cloud service. That's necessary but not sufficient.
Every cloud vendor publishes an icon set; that's table stakes, not what
makes a kit "world class." What's missing is the stuff that makes a system
design diagram actually *useful for the reason it gets drawn*: reasoning
about capacity, trade-offs, failure modes, and known patterns — not just
"here are the boxes and arrows." A world-class kit needs three new layers
on top of the icon library, plus a lower-priority fourth (breadth):

1. **Starter templates** — whole reference architectures, not single blocks
2. **Annotation / reasoning chips** — capacity, trade-off, bottleneck markers
3. **Distributed-systems pattern compounds** — the reliability/scaling idioms experienced engineers actually draw
4. **Breadth expansion** — GCP/Azure, deeper verticals (mechanical, lowest priority — already deferred once)

Layers 2 and 3 are the actual "reimagine." Nothing in the current 116 lets
a user say *why* a design choice was made, what the numbers are, or which
known pattern they're applying — only *what* is connected to *what*. That's
the gap between "a box labeled Redis" and an actual system design artifact.

## Layer 1: Starter templates (NEW — biggest single differentiator)

Full pre-wired reference diagrams, dropped onto an empty canvas as **one
group**, then edited — not single components. These are literal answers to
classic system-design-interview prompts, built entirely from blocks that
already exist (zero new icon art — just compound wiring, same T11 technique
already proven on `Shards`):

1. **Three-Tier Web App** — the universal starting skeleton: Client → LB →
   App servers → DB + Cache sidecar. The "File → New" of system design.
2. **URL Shortener** — Client → API Gateway → Distributed ID Generator →
   DB, with Cache on the read path. The single most-asked interview question.
3. **Rate-Limited API** — Client → Rate Limiter → Gateway → Service, with a
   capacity chip (Layer 2) showing the limit.
4. **Chat / Messaging System** — Client ↔ WebSocket Gateway → Pub/Sub →
   Worker → DB, + a presence-service badge.
5. **News Feed / Timeline** — App servers → Worker (fan-out) → Cache
   (timeline) → DB — labeled to show the fan-out-on-write pattern.
6. **Video Streaming Pipeline** — Upload (Media/File Upload System) →
   Worker (transcode) → CDN → Client, + metadata DB.
7. **Ride-Sharing Dispatch** — Client → Shard Manager (as geo-index stand-in)
   → Matching Service → driver/rider DBs.
8. **E-commerce Checkout (Saga)** — Cart → Inventory → Payment System →
   Order DB, wired with the Layer-3 Saga compensating-arrow convention.
9. **Cache-Aside Pattern** — App → Cache → DB, with the cache-miss/fill path
   drawn as an explicit labeled loop (not just "cache exists near DB").
10. **Microservices Mesh Starter** — 4-5 services + API Gateway + Service
    Mesh sidecars, no DB — the "decompose this monolith" skeleton.

Cost is low (wiring, not art) relative to payoff (a user starts from an
actual answer instead of a blank canvas) — this is the highest-leverage
item on this whole reimagining pass.

## Layer 2: Annotation / reasoning chips (NEW shape templates T18-T21)

The single biggest conceptual gap. Nothing in the 116 lets a user annotate
*why* or *how much* — and back-of-envelope capacity reasoning is the actual
substance of a system design discussion, not the topology. New primitives,
small and cheap, reused everywhere:

- **T18 Capacity chip** — small dashed pill, e.g. `"10k QPS"`, `"p99: 50ms"`,
  `"500 TB"`, `"3x replication"` — drops near any arrow or node. Ship 4
  pre-filled examples (QPS / Latency / Storage / Throughput), generic text
  so the user edits the number.
- **T19 Trade-off chip** — `"CP"` / `"AP"` / `"Strong consistency"` /
  `"Eventual consistency"` pill. Deliberately **a 5th color** (amber,
  `#e8590c`-adjacent but distinct from AWS-orange — needs its own swatch),
  reserved for trade-off annotations so it never collides with the 3 role
  tiers or the AWS override.
- **T20 Bottleneck / SPOF marker** — small red warning triangle + "!",
  drops directly on top of an existing node to flag "known risk here."
  Genuinely novel for this space — most icon libraries have zero
  self-critique vocabulary. Natural future hook for Kite specifically:
  a live-wired node (`customData.kiteApiNode`) could eventually
  auto-populate this from real p99/error-rate telemetry — pure static
  vocabulary for now, but the marker existing sets up that path later.
- **T21 Scaling-direction chip** — `"scales horizontally →"` /
  `"vertical only ↑"`, attaches near compute nodes.

## Layer 3: Distributed-systems pattern compounds (NEW, T11-style)

The recurring reliability/consistency *patterns*, not raw topology — built
the same way `Shards`/`Distributed Cache` were (dashed container + real
block instances + real bound arrows), so again mostly wiring cost:

1. **Circuit Breaker** — service + breaker glyph (simple open/closed switch
   icon) + fallback path, labeled with the 3-state legend (closed/open/half-open).
2. **Retry + Backoff** — service + a looping arrow labeled `"retry
   (backoff)"` + a small `"max 3 attempts"` chip.
3. **Saga / Compensating Transaction** — chain of services, forward path in
   the normal tier-color arrow; a second **compensating** arrow style
   (new convention: dashed + reversed arrowhead + the T19 amber color)
   looping backward underneath.
4. **CQRS** — Write DB + Read-replica DB, async arrow between them labeled
   `"sync via CDC"`.
5. **Event Sourcing** — Event store (hex/cylinder hybrid) + projection
   service + a small snapshot marker (reuses Backup/Snapshot's disk glyph).
6. **Blue-Green Deployment** — two parallel environment containers (T2,
   labeled "Blue" / "Green") + a traffic-switch arrow + a chip showing
   which is currently live.
7. **Canary Release** — main service + a smaller canary-service variant +
   a percentage-split chip, e.g. `"95% / 5%"`.
8. **Multi-Region Active-Active** — two region boundary boxes (reuse J's
   Region/AZ label as the container), each holding a mini 3-tier stack,
   + a cross-region replication arrow.
9. **Sharded Write Path** — the write-side companion to `Shards` (which is
   read-oriented): Shard Manager → a small consistent-hash-ring glyph (new,
   simple: a circle with tick marks) → shard.

## Layer 4: Breadth (lower priority, mechanical, already deferred once)

Only worth doing once Layers 1-3 exist — this is volume, not insight:

- **GCP equivalents** — GKE, Cloud Functions, BigQuery, Cloud Pub/Sub,
  Firestore, Spanner, Cloud Storage — same T1/T3/T4 templates + a new
  GCP-blue brand override, identical pattern to Category F.
- **Azure equivalents** — AKS, Azure Functions, Cosmos DB, Service Bus,
  Blob Storage — same pattern, Azure-blue override.
- **Deeper verticals**, only if asked: ML/data pipeline specifics (feature
  store, model registry, training pipeline — partially covered already by
  K's ML/AI Engine badge), notification hub (push/SMS/email as one
  compound), geospatial (geo-index, map tile server).

## New shape-template additions this pass would need

| Template | Shape | Role |
|---|---|---|
| T18 | Dashed pill, monospace-ish text | Capacity/metric chip |
| T19 | Pill, dedicated amber color | Trade-off/consistency chip |
| T20 | Small red triangle + "!" | Bottleneck/SPOF marker |
| T21 | Small chip + arrow glyph | Scaling-direction annotation |
| T22 | Arrow convention (dashed, reversed head, amber) | Compensating/saga transaction, not a new shape |
| T23 | Small circle + tick marks | Consistent-hash ring (Sharded Write Path) |

Grows the catalog from 17 to 23 templates — still cheap, since most of
Layers 2-3's cost is wiring/labeling existing T1-T17 shapes, not drawing
new silhouettes.

## Why this is "world class" vs. just more icons

Any cloud vendor ships an icon set. What's rare is a kit that encodes *how*
experienced engineers actually reason through a system design — starting
skeletons instead of a blank canvas, capacity numbers instead of bare
boxes, named reliability patterns instead of ad-hoc arrows, explicit
trade-off and risk markers instead of silence. That's also the part most
synergistic with Kite's actual bet (nodes double as live API requests): a
capacity or SPOF chip sitting next to a live-wired node is a natural future
hook for real telemetry, in a way "one more AWS icon" never will be.

## Suggested build order if you want me to start

1. **Layer 2 chips (T18-T21, ~4-6 items)** — cheapest, highest conceptual
   payoff, unlocks everything else being annotatable.
2. **4 starter templates** (Three-Tier, URL Shortener, Rate-Limited API,
   Chat System) — pure wiring of blocks that already exist.
3. **4 pattern compounds** (Circuit Breaker, CQRS, Canary, Multi-Region) —
   a couple of new small glyphs + wiring.
4. Remaining templates (6 more) and compounds (5 more).
5. Layer 4 breadth (GCP/Azure) — only if wanted; everything above matters more.

Nothing built yet on this pass — flagging the whole thing for reaction
before touching the library file again, since it's a genuinely different
kind of addition (compounds/annotations, not just more named icons) and
the build order above assumes you want to start at the top.

---

## Reimagining pass — BUILT (2026-10-10, same day, "complete all")

All three layers built in one pass. `kite-system-design-kit.excalidrawlib`
went from 116 → **146 items / 862 elements**, validated clean at every step
(valid JSON, no duplicate names, no element-id collisions, every element
has its required base keys). Layer 4 (GCP/Azure breadth) intentionally
**not** built — it was flagged lowest-priority/optional in the plan above
and "complete all" was read as "complete the reimagining" (Layers 1-3),
not as quietly reopening the explicitly-deferred breadth question.

**Layer 2 — chips (11 built):** 4 capacity chips (QPS/Latency/Storage/
Throughput, dashed neutral-gray pills), 4 trade-off chips (CP/AP/Strong
Consistency/Eventual Consistency, new dedicated amber `#f08c00`/`#fff3bf` —
distinct from AWS-orange so it never collides with Category F), 2
scaling-direction chips, 1 SPOF/Bottleneck marker (red triangle + "!").

**Layer 1 — starter templates (10 built):** Three-Tier Web App, URL
Shortener, Rate-Limited API, Chat/Messaging System, News Feed/Timeline,
Video Streaming Pipeline, Ride-Sharing Dispatch, E-commerce Checkout
(Saga), Cache-Aside Pattern, Microservices Mesh Starter. Each is a dashed
"Template: X"-labeled container holding real instances of already-built
blocks (rect/cylinder/hex/diamond/funnel per shape-by-role), wired with
real bound-style arrows carrying verb labels. Built via a shared
`place_node`/`arrow_conn` toolkit (new, `compound_toolkit.py`-equivalent)
so every template reuses the same node/arrow construction instead of
hand-authoring each shape — this is the toolkit the plan called out as
making template cost "mostly wiring, not art."

**Layer 3 — pattern compounds (9 built):** Circuit Breaker (+ 3-state
legend), Retry + Backoff (self-loop + attempts chip), Saga / Compensating
Transaction (generic 3-service version, distinct from the Checkout
template's saga instance), CQRS, Event Sourcing (+ snapshot marker), Blue-
Green Deployment, Canary Release (traffic-split diamond), Multi-Region
Active-Active (two region containers + cross-region replication arrow),
Sharded Write Path (new consistent-hash-ring glyph: circle + 6 tick marks —
the write-side companion to `Shards`, which is read-oriented).

**New conventions established this pass:**
- **Amber `#f08c00`/`#fff3bf`** is now reserved for trade-off/compensating
  semantics (T19 chips, Saga's compensating arrows) — a 5th color, never
  reused for a tier or for AWS-orange.
- **Compensating-arrow convention**: dashed + amber + reversed direction,
  used identically in the Saga pattern and the Checkout template — this is
  the "T22" the original plan called out, confirmed as an arrow-styling
  convention rather than a new shape.
- Template/pattern containers are always **unfilled** dashed boxes (same
  rule as A.11 Boundary and the K.1-4 clusters) — a container signals
  "grouping," never "component," so it never competes visually with the
  real nodes inside it.

**Not yet done** (same caveat as the first 116, now doubled down on):
- **Still zero visual QA.** This pass has more layout risk than the first
  116 — arrow endpoints were computed from each node's `left`/`right`/
  `top`/`bottom` anchor points programmatically, which is more reliable
  than hand-picked coordinates, but multi-node compounds (Multi-Region at
  26 elements, Chat System at 27) have the most surface area for a label
  or arrow to visually overlap something. This is the first thing to open
  in Kite's actual canvas before calling any of this done.
- Container sizes were estimated per template, not measured against actual
  rendered content — some (e.g. Circuit Breaker's legend text at y=220 in
  a 250-tall container) are close to their own edges.
- GCP/Azure (Layer 4) remains unbuilt by design — only revisit if asked.
