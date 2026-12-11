# Floem → GPUI research dossier

Goal: finish all discovery **before** writing GPUI code, so the final phase is verification only, with no rework, missed UI, or surprise bugs.

Research date: 2026-11-20. Lapce `master` @ `9e8317c8`, Floem rev `31fa8f44`.

## Documents

| # | File | Question it answers |
|---|---|---|
| 1 | [stack-decision.md](stack-decision.md) | Which GPUI, which component kit, which features, and is it proven to build here? |
| 2 | [api-map.md](api-map.md) | For every Floem concept Lapce uses, what is the exact GPUI equivalent (verified in source)? |
| 3 | [gaps-and-risks.md](gaps-and-risks.md) | Where does GPUI behave differently or lack a feature, and what is the mitigation? |
| 4 | [spikes.md](spikes.md) | Which prototypes must pass before Phase 1 starts (the research gate)? |
| 5 | [parity-strategy.md](parity-strategy.md) | How do we prove nothing is missing, mechanically rather than by memory? |
| — | [inventory/](inventory/) | Generated checklists of the *entire* surface: commands, settings, keys, menus, views, reactive graph, Floem symbols |
| — | [gen_inventory.py](gen_inventory.py) | Regenerates `inventory/` from source (`python3 docs/gpui-research/gen_inventory.py`) |

## Surface size (from the generated inventory)

| Area | Count | File |
|---|---|---|
| Workbench / internal / window commands | 117 + internal + window | inventory/01 |
| Editor-core commands (Edit/Move/Scroll/Focus/Motion/MultiSel) | in inventory/01 | inventory/01 |
| Commands, kinds, focus targets, conditions (total) | **382** | inventory/01 |
| Settings keys | **86** | inventory/02 |
| Theme color keys | **163** | inventory/02 |
| Default keybindings | **270** | inventory/03 |
| Menu / menu items / context-menu triggers | **88** | inventory/04 |
| View functions + custom views | **104 + 6** | inventory/05 |
| Effects / memos / ext-actions / context sites | **248** | inventory/06 |
| Signal-bearing structs (→ entities) | **41** | inventory/06 |
| Distinct Floem symbols imported | **210** | inventory/07 |

Every row in `inventory/*.md` has a `[ ]` box. **Parity means every box is ticked**, and Phase 10 is just ticking the last ones and confirming them with tests.

## Decision log

| # | Decision | Why | Evidence |
|---|---|---|---|
| D1 | Use `gpui-pre =0.3.12` (crates.io snapshot of Zed GPUI), **not** `gpui 0.2.2` | 0.2.2 is far behind upstream; gpui-pre tracks Zed commits and is what the component ecosystem targets | stack-decision.md |
| D2 | Use `gpui-component =0.10.0` for chrome widgets (menus, tabs, dock, resizable, tree, list, select, dialog, notification, tooltip, switch, checkbox, settings, title_bar) | Saves ~25–30% of view work; Apache-2.0; pins `gpui-pre =0.3.12` | `Cargo.toml` of gpui-component |
| D3 | **Do not** use gpui-component's `Input`/editor for the main code editor | Lapce's editor behavior (vim, phantom text, Lapce keymaps, `lapce-core` buffer) must be preserved. Port Floem's editor engine instead | api-map.md §Editor |
| D4 | Keep Lapce's own keymap engine (`keypress/*`), not GPUI `KeyBinding` | `when` conditions, modal mode, and multi-chord semantics differ | gaps-and-risks.md G7 |
| D5 | macOS builds with `runtime_shaders` until full Xcode is installed | This machine has only Command Line Tools (no `metal` compiler) | stack-decision.md |
| D6 | Text layout goes through one `LapceTextLayout` shim that mimics the Floem `TextLayout` API subset the editor engine uses | Lets `visual_line.rs` (3.6k LOC, 107 layout calls, ~0 signals) port nearly unchanged | api-map.md §Text |
| D7 | Tabs: shape `\t` as a space and widen it to the next tab stop inside the text shim (cosmic-text's rule); no display offset map | GPUI has no tab stops; this keeps byte offsets identical | spikes/s02-editor (S2 ✅) |
| D8 | License firewall: never copy code from Zed `editor`/`terminal_view`/`workspace` (GPL-3) | Lapce is Apache-2.0 | — |
| D9 | Editor text shaping: one global shaper over the app's `TextSystem`, owning a recycled `WindowTextSystem`; headless tests use `AppleTextSystem` directly | Glyph FontIds are per-TextSystem; GPUI's frame cache can't be flushed from outside; MacPlatform needs the main thread | S2 findings F4, F5 |
| D10 | Visual regression captures use `Window::render_to_image()` (gpui `test-support`) | Real Metal frame, offscreen, no screen-recording permission | S2 finding F6 |
| D11 | Icons: one `lapce_icon(svg, Option<color>, size)` helper; tinted → `svg().data()`; full-color → exact-size raster via `img(ImageSource::Custom)` + content-hash cache | Matches Lapce semantics; crisp at all `ui.icon_size` values; no stale icons on theme change | spikes/s03-icons (S3 ✅) |
| D12 | All text enters through `EntityInputHandler` (never from key-down). Lapce `keypress.rs` change: on `KeymapMatch::None` for a plain character, return not-handled instead of `receive_char`. IME preedit stays phantom text. **`accepts_text_input = Insert \|\| focus.expect_char()`** (refined in S5: vim `f`/`t`/`r<char>` need text in Normal mode) | Double insertion and broken dead keys/IME otherwise; keeps Lapce's no-buffer-churn composition | spikes/s04-ime (S4) |
| D13 | Menus = GPUI actions: `RunLapceCommand { command, data }` (1:1 with `LapceCommand`) for app menu / native context menus / palette; `RunMenuClosure { id }` + closure registry for menu items carrying runtime data | Native menus can only dispatch actions; keeps Lapce's closure-based menus unchanged | spikes/s05-keymap (S5) |
| D14 | Keymap engine: port `lapce-app/src/keypress*` as-is (imports + ~55 marked lines); keep winit-shaped key enums; `ShiftMap` adapter for GPUI keystrokes | Differential test proves identical behavior on all 270 defaults | spikes/s05-keymap (S5) |
| D15 | State recipe: entity per `*Data`; methods end with `cx.notify()` (`update_notify` helper); panels/editors/popups embedded `.cached(style)`; every cross-entity read observed; async via `cx.spawn` + background executor + run-id; `ui.scale` via rem size + scaled px in custom elements; tests use natural frames only | Measured in S1 (E1–E5 + benches) | spikes/s01-state (S1) |
| D16 | `KeyPressFocus` stays `&self`; GPUI focus targets implement it through a `RefCell<(&mut State, &mut Context)>` adapter; composites (palette, rename) forward Edit/Move/MultiSelection to their input entity | No trait change; commands run synchronously so `CommandExecuted` stays exact | spikes/s06-input (S6) |
| D17 | Terminal: keep Lapce's data flow (PTY in proxy, bytes over RPC, UI-side alacritty parse); 8ms per-frame parse budget reset by paint; render rows shaped once with per-cell glyph placement | Measured in S7 (budget sweep 4–12ms) | spikes/s07-terminal (S7) |
| D18 | Config keeps Floem's color type (`peniko::Color`, UI-free) so ~2.5k lines of `config/*` port verbatim; convert to `gpui::Hsla` only at render (`ui::to_hsla`) | Verified identical to lapce-app by `lapce-gpui/tests/config_parity.rs` | Phase 2 |
| D19 | Adopt `gpui-component =0.10.0` (resolved cleanly in the workspace) for native context menus (`NativeMenu`) and later stock widgets; port Lapce's own primitives (clickable icons, tooltip, focus text, wave) by hand for pixel parity | Lapce's look is defined by its helpers in app.rs; native menus match `muda` | Phase 3 |
| D20 | Keys enter at the `WindowTab` root (`track_focus` + `on_key_down`, and `on_any_mouse_down` like Lapce's root PointerDown) and go through Lapce's engine to a `KeyPressFocus`; `owner_phase()` is an exhaustive match that classifies every `LapceWorkbenchCommand` as implemented or owned by a named plan sub-phase | Lapce routes by its `Focus` enum, not by the GPUI focus tree; the exhaustive match makes "missing command" a compile error and a test checks each phase exists in the plan | Phase 4 |
| D21 | **Editor model layer stays on Floem's UI-free reactive runtime (`floem_reactive`, only dep `smallvec`).** Floem's editor engine and Lapce's `Doc`/`EditorData` (~10k LOC of signals, effects, memos, `create_ext_action`) are ported with import-level edits. GPUI views read signals inside `reactive::ViewTracker::track`, which re-renders exactly the views whose signals changed; `create_ext_action`/`exec_after` keep Floem's API on GPUI's executor. D15 (entity per `*Data`) still applies to chrome, panels and popups that are not signal-heavy | Hand-converting implicit effects is where silent behavior loss would come from; the tracker removes the forgotten-`notify` class (G30) for these views | Spike S11 (`lapce-gpui/tests/reactive_bridge.rs`), Phase 5 |
| D22 | **`floem-gpui` crate = Floem's API on GPUI; `lapce-gpui` depends on it *as* `floem`.** It holds the editor engine at `views::editor`, the text shim, the reactive bridge (`reactive`, `ext_event`, `action`), `context::PaintCx`, `Clipboard`, `keyboard` and `pointer`, with Floem's module paths. Lapce's data-layer files are copied **unchanged**. `tests/verbatim.rs` guards the byte-identical ones; files that need edits carry `// GPUI:` markers. View-only Floem APIs (`View`, widgets, `style`, `taffy`) are not provided: views are GPUI | `doc.rs`'s import closure is 73 files / 43.5k LOC, because Lapce's data layer is one connected graph. Copying it with import-level rewrites would mean thousands of hand edits; with the shim, the first 6 files compiled byte-identical | Phase 5.10 |
