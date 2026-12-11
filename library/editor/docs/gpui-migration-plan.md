# Lapce: Floem → GPUI Migration Plan

## 0. What we're working with

| Crate | LOC | Floem dependency | Action |
|---|---|---|---|
| `lapce-rpc` | ~3.8k | none | **Keep as is** |
| `lapce-proxy` | ~9.5k | `floem-editor-core` (rope_text helpers only) | **Keep**; re-point the import |
| `lapce-core` | ~5.4k | re-exports `floem_editor_core::*` (buffer, cursor, selection, commands, movement, register, mode) | **Keep**; vendor `floem-editor-core` in-tree |
| `lapce-app` | ~50k | everything: reactive signals, views, styling, the editor view, windows, menus, events | **Rewrite the UI layer and the state plumbing** |
| Floem `src/views/editor/*` (upstream) | ~11k | the editor *engine*: `Editor`, `Lines`/`visual_line`, `TextLayoutProvider`, `ScreenLines`, phantom text, movement, keypress | **Port it**: Lapce depends on it heavily |

Key Floem coupling inside `lapce-app` (measured):
- 430 `RwSignal`, 96 `ReadSignal`, 50 `Memo`, 69 `create_effect`, 131 `Scope`, 76 ext-event/channel-signals, 28 `use_context`
- view primitives: 140 `stack`, 116 `container`, 173 `label`/`text`, 51 `svg`, 38 `scroll`, 38 `dyn_stack`, 13 `virtual_stack`, 12 `drag_resize_window_area`
- 6 hand-written `impl View`: `EditorView`, `EditorGutterView`, `TerminalView`, `TextInput`, `FocusText`, `WaveBox`
- 15 `Menu::new` / 12 context menus, ~114 `on_event*` handlers, IME (~100 refs), rfd file dialogs, multi-window

### What will be rewritten and what survives

**Survives unchanged:** proxy, RPC, LSP/DAP/plugin (WASI) host, the syntax and tree-sitter layer in `lapce-core`, `floem-editor-core` (buffer/rope/selection/cursor/commands), keymap TOML parsing, `config` loading and merging, themes/icon-theme TOML, `db.rs` persistence, `alacritty_terminal` backend, `nucleo` fuzzy matching, `pulldown-cmark` parsing, updater, workspace/SSH/WSL remote logic.

**Gets re-plumbed (logic stays, state container changes):** every `*Data` struct, e.g. `WindowTabData`, `MainSplitData`, `EditorData`, `Doc`, `PaletteData`, `FileExplorerData`, `TerminalPanelData`, `PanelData`, `CompletionData`, `SourceControlData`, `GlobalSearchData`, `PluginData`, `SettingsData`, `KeymapData`, `DebugData`, `FindData`, `RenameData`, `CodeActionData`, `InlineCompletionData`. Signals become fields inside a GPUI `Entity<T>`; effects become `cx.observe` / `cx.subscribe`; mutation becomes `entity.update(cx, |this, cx| { ...; cx.notify() })`.

**Fully rewritten:** every `*_view.rs` and every `fn ...() -> impl View`, all styling (`.style(|s| ...)` becomes GPUI's Tailwind-like `div().flex().px_2()...`), the 6 custom `View`s (rewritten as `Element`s), menus, window chrome, drag-resize, tooltips, IME integration, and text shaping (cosmic-text `TextLayout` becomes GPUI `TextSystem` / `ShapedLine` / `WrappedLine`).

### Ground rules
1. **License:** Lapce is Apache-2.0. GPUI and `gpui-component` (longbridge) are Apache-2.0 and safe to use. **Zed's `editor`, `terminal_view`, `workspace` crates are GPL-3. Read them for ideas only; never copy code.**
2. Pin GPUI to an exact version or git rev and bump it deliberately, because its API changes between releases.
3. Run old and new side by side: create a new crate `lapce-gpui` (bin `lapce-gpui`) next to `lapce-app`. Delete `lapce-app` only when the parity checklist (Phase 10) is green.
4. Extract before you rewrite: move logic out of Floem-typed code into UI-agnostic modules first, so it moves over unchanged.

---

## Phase 0: Research gate (must finish before Phase 1)
All discovery lives in [`docs/gpui-research/`](gpui-research/README.md). Exit criteria:
- **0.1** Stack chosen and proven: `gpui-pre =0.3.12` + `gpui-component =0.10.0` (+ `runtime_shaders` on macOS without Xcode). ✅ `spikes/s00-hello`
- **0.2** Generated inventories of the full surface (382 commands/kinds, 86 settings, 163 theme keys, 270 keybindings, 88 menu rows, 110 views, 248 reactive sites, 210 Floem symbols). ✅ `docs/gpui-research/inventory/`
- **0.3** API map with every Floem concept resolved to a verified GPUI symbol. ✅ `api-map.md`
- **0.4** Gap list with mitigations (23 items, 8 high-severity). ✅ `gaps-and-risks.md`
- **0.5** Spikes S1–S10 pass (each one blocks a specific phase; see `spikes.md`). ◐ S0–S3, S5–S7 ✅; S4 and S7 manual checklists pending; S8, S9, S10 open (they block Phases 7, 9 and 6, not Phase 1)
- **0.6** Behavior specs written per area (`parity-strategy.md` Layer 2). Each one is written just before the phase that ports that area, but the area list is fixed now. ☐

## Phase 1: Foundation and de-Floeming the core ✅ (2026-11-20, branch `gpui/phase-1`)
**Goal:** non-UI crates build without Floem; a new GPUI crate opens a window.

- **1.1 Vendor editor-core ✅:** `floem/editor-core` (rev `31fa8f44`) copied to `lapce-editor-core/`, **MIT-licensed** (Floem's license; `LICENSE-MIT` kept next to the code; compatible with Lapce's Apache-2.0 and with private use). Package name stays `floem-editor-core`, and a root `[patch."https://github.com/lapce/floem"]` points Floem's own dependency at the vendored copy, so `lapce-core`, `lapce-proxy` and the old `lapce-app` share **one** copy of the types (`cargo tree -i floem-editor-core`). Source is byte-identical to upstream (`diff -r`); its own `rustfmt.toml` (rustfmt defaults) keeps it that way under Lapce's `cargo fmt --check`. Tests: editor-core 77, lapce-core 12, lapce-rpc 9 + 3, lapce-proxy 48, all passing; the old app builds.
- **1.2 Strip Floem types from core ✅:** audit found no Floem usage in `lapce-core`, `lapce-rpc` or `lapce-proxy` beyond editor-core; nothing to replace.
- **1.3 New crate skeleton ✅:** `lapce-gpui/` (bin `lapce-gpui`) with `gpui-pre =0.3.12` + `gpui-pre-platform` (`font-kit`; `wayland`+`x11` on Linux). Features: `vendored-fonts` (as lapce-app), `runtime-shaders` (default on; needed without full Xcode), `visual-tests` (offscreen capture via `LAPCE_GPUI_SNAPSHOT=out.png`, decision D10). `gpui-component` deferred to Phase 3, when its widgets are first used. Smoke test on GPUI's test platform (`lapce-gpui/tests/smoke.rs`).
- **1.4 Assets ✅ (simplified by spike S3):** no `AssetSource` needed: icons are SVG strings via `svg().data()` (D11); bundled DejaVu fonts registered with `cx.text_system().add_fonts()`.
- **1.5 CI ✅ (pending first push):** CI already builds, clippies and tests the **whole workspace** on Ubuntu, macOS and Windows, so `lapce-gpui` is covered with no workflow change. GPUI's Linux backend needs only libxkbcommon, libwayland and libxcb (+ Vulkan at runtime), which `make ubuntu-deps` already installs. `_typos.toml` excludes `lapce-editor-core/` (upstream text) and `spikes/`. Local run: fmt ✓, typos ✓, `fetch --locked` ✓, build ✓, tests ✓. The Ubuntu/Windows results arrive with the first push (spike S10 overlaps).

**Lesson (shared lockfile):** GPUI declares loose minimum versions but uses newer APIs, and Lapce's `Cargo.lock` pinned older patch releases. These needed precise, semver-compatible bumps: `image` 0.25.1→0.25.10 (+`rgb` 0.8.36→0.8.53, which pulls new AVIF/TIFF decoder deps), `lock_api` 0.4.9→0.4.14, `parking_lot` 0.12.3→0.12.5, `memoffset` 0.9.0→0.9.1, `borsh` 1.5.3→1.8.1, `proptest` 1.6→1.12 (dev), and transitively `rayon` 1.10→1.12. The old app builds and tests pass with them. Expect the same on every GPUI bump: `cargo update -p <crate> --precise <ver>`, guided by the spike lockfiles.

**Exit ✅:** `cargo run -p lapce-gpui` opens a window showing the Lapce logo via `svg()` (verified offscreen: `LAPCE_GPUI_SNAPSHOT=out.png cargo run -p lapce-gpui --features visual-tests`).

## Phase 2: State architecture (reactive → GPUI entities) ✅ (2026-11-21, branch `gpui/phase-1`)
**Goal:** a mechanical, repeatable recipe for converting `*Data` structs, proven on the app's spine.

- **2.1 Mapping table ✅:** see the table below and decision D15 (spike S1).
- **2.2 Granularity ✅:** one entity per logical owner; `.cached()` embedding; observe every cross-entity read (D15, G30).
- **2.3 Events between entities:** recipe only (`EventEmitter` + `cx.subscribe`); first real use comes with editors and panels.
- **2.4 Globals ✅ (config):** `AppState` is a GPUI `Global` holding the app-level `LapceConfig` (`LapceWorkspace::default()`, as lapce-app). Each workspace tab owns an `Entity<ConfigState>`, the 1:1 replacement for Lapce's `common.config` signal. `KeyPressData` (Phase 4) and `LapceDb` (Phase 6.8) join as they are ported; the clipboard is GPUI's.
- **2.5 Proxy bridge ✅:** `proxy.rs` copied; the only change is that `new_proxy` returns the notification `Receiver` instead of a Floem signal. A bridge thread forwards into an async channel drained by a `cx.spawn` loop on `WindowTab::handle_notification`. **Verified with the real in-process lapce-proxy:** `Connecting → Connected → HomeDir → DiffInfo` reach the entity (test, plus a live run on this repo showing the git branch and diffs).
- **2.6 Pilots ✅:** `LapceConfig` + hot reload (same watched paths as lapce-app: settings file, themes, keymaps, plugins; `AppState::reload_config` → each tab's `reload_config`); `AlertBox` (signals → fields, `show`/`hide` end with `cx.notify()`, observes `AppState` because it reads config); `WindowTab` holds workspace, config, proxy, proxy status (CommonData's first fields).

**Copied verbatim from lapce-app (only Floem imports changed, each marked `// GPUI:`):** `config.rs` + `config/*` (2.5k LOC), `proxy.rs` + `proxy/*`, `workspace.rs` (minus `WorkspaceInfo`, which moves with `db.rs` in 6.8). New small modules: `text.rs` (Floem's `FamilyOwned` parser, MIT), `editor_types.rs` (`RenderWhitespace`, same serde), `ui.rs` (`peniko::Color` → `gpui::Hsla`, decision D18), `snapshot.rs` (visual-tests capture).

**Verification:**
- `tests/config_parity.rs` loads the config through **lapce-app's original code and the copied code** and compares every settings section (as JSON), all resolved UI, syntax and base colors, and the theme lists, for defaults and for workspace overrides (light theme, font list, sizes, enums). Identical.
- `tests/phase2.rs`: the real proxy reaches `Connected` through the bridge; reload switches Lapce Dark → Light (`EDITOR_BACKGROUND` #282C34 → #FAFAFA); alert show/hide.
- fmt ✓, typos ✓, old app builds ✓, new code clippy-clean (the remaining warnings are in verbatim copies and match lapce-app).

**Parity notes found:** Lapce's config watcher does **not** watch a workspace's `.lapce/settings.toml` (only the global settings, themes, keymaps and plugins); kept as-is. Disabled volts come from `LapceDb` (not ported yet), so the port loads with none disabled for now (`TODO(gpui, Phase 6.8)`).

**Exit ✅:** `cargo run -p lapce-gpui -- <folder>` opens the folder, starts the proxy, and shows proxy status, git info and the notification stream in Lapce's theme colors. Editing the global `settings.toml` reloads the config live.

Original task list, kept for reference:
**Goal:** a mechanical, repeatable recipe for converting `*Data` structs. This is the hardest conceptual shift.

- **2.1 Mapping table (write it down, apply it everywhere):**
  | Floem | GPUI |
  |---|---|
  | `RwSignal<T>` field | plain `T` field in an `Entity<Struct>` |
  | `signal.set/update` | `entity.update(cx, \|s, cx\| { ...; cx.notify(); })` |
  | `signal.get()` inside a view | `entity.read(cx).field` in `render()` |
  | `create_memo` | computed in `render`, or a cached field invalidated on change |
  | `create_effect(\|_\| ...)` | `cx.observe(&entity, \|this, e, cx\| ...)` (store the `Subscription`) |
  | `Scope` / `scope.dispose()` | entity lifetime; dropped `Subscription`s |
  | `create_ext_action` / `create_signal_from_channel` | `cx.spawn(async move \|this, cx\| ...)` + `cx.background_executor().spawn` / `smol::channel` |
  | `use_context` / `provide_context` | `cx.global::<T>()` (`impl Global`) or passing `Entity` handles |
  | `im::Vector` / `im::HashMap` in signals | keep `im` (cheap clones remain useful) |
- **2.2 Granularity decision:** one entity per *logical owner*: `Workspace(WindowTab)`, `MainSplit`, each `EditorTab`, each `Editor`, each `Doc`, each panel, `Palette`, `Completion`, `Terminal` per tab. Fine-grained signals collapse into fields, and `cx.notify()` re-renders only that entity's view. **Measured in spike S1 (decision D15):** embed every panel/editor/popup with `.cached(style)` (uncached children re-render on every frame: 599 vs 3 renders while typing); give every cross-entity read in `render` a `cx.observe`/`observe_global` subscription, or cached views show stale data (G30); tests use natural frames only (`run_until_parked`), because forced redraws hide missing-notify bugs.
- **2.3 Events between entities:** `EventEmitter<T>` + `cx.subscribe` for things like `DocEvent::Changed`, `EditorEvent::CursorMoved`, `PaletteEvent::Dismissed`.
- **2.4 Globals:** `LapceConfig`, `KeyPressData` (keymaps), `LapceDb`, `ProxyRpcHandler`, theme, `Clipboard`, all as GPUI `Global`s with `cx.observe_global`.
- **2.5 Proxy bridge:** `proxy.rs` currently pushes `CoreNotification` into a Floem channel signal. Replace that with a `smol::channel` consumed by a `cx.spawn` loop on `WindowTab` that dispatches into entities.
- **2.6 Pilot conversion:** convert `CommonData`, `LapceConfig` reload (`config/watcher.rs`), and `AlertBoxData` end to end to prove the recipe.

**Exit:** the proxy starts, the workspace opens, notifications arrive in a `WindowTab` entity (logged), and config hot-reload fires `observe_global`.

## Phase 3: Design system, theming, primitive components ✅ (2026-11-21, branch `gpui/phase-1`)
**Goal:** a reusable widget kit so later phases don't redo styling.

- **3.1 Theme bridge ✅:** `theme::Theme(Arc<LapceConfig>)`, with `Theme::c(LapceColor::X)` returning the resolved Lapce theme color (identical to lapce-app, `tests/config_parity.rs`), converted at render (D18).
- **3.2 UI config / scale ✅:** `theme::sz(lapce_px)` expresses every Lapce size in rems, and each window root calls `apply_ui_scale` (`rem = 16px × ui.scale`). Tested: a Lapce size of 100 → 80/100/150px at scale 0.8/1.0/1.5. `ui_font()` maps `ui.font-family` (Floem's parser) to a GPUI font with fallbacks; generic `monospace` → Menlo/Consolas/DejaVu Sans Mono (G33).
- **3.3 Icons ✅:** `components::icon`: `lapce_icon(svg, Option<color>, size)` (tinted via `svg().data()`, full-color via exact-size raster, D11/S3) and `ui_icon(theme, LapceIcons::X, color)` reading the active icon theme (`config.ui_svg`).
- **3.4 Primitives ✅ (Lapce's own helpers):** `clickable_icon`, `not_clickable_icon` (app.rs: padding 4, radius 6, caret border when active, hover/pressed backgrounds, disabled colors, no click), `tooltip_label` (padding 10/5, radius 6, border, shadow, UI font), `focus_text` (bold + focus color on fuzzy-match byte indices, Lapce's `"..."` truncation), `wave_box`. The other widgets on the original list (checkbox, toggle, dropdown, tab header, split border, badge, progress) have no shared Lapce helper; they're built with the features that own them (6.3/6.4/6.7/9.3), using `gpui-component` where its look can be themed to match.
- **3.5 Lists ✅ (pattern):** `uniform_list` for fixed-height rows (S1: 100k rows at 60Hz); no wrapper needed.
- **3.6 Context menus ✅:** `menu.rs`: `RunLapceCommand { command, data }` + `RunMenuClosure { id }` with a one-shot closure registry (D13). `show_context_menu` uses `gpui-component`'s `NativeMenu` (OS-native on macOS and Windows like Lapce's `muda`, popup fallback elsewhere).
- **3.7 App menu ✅:** `app_menus()` mirrors `window_menu()` item for item (incl. macOS Hide/Hide Others/Show All); test: every menu command id parses as a real Lapce command (`LapceWorkbenchCommand`/`EditCommand`/`FocusCommand`). Commands are logged until Phase 4 routes them (Quit works).

**Exit ✅:** `cargo run -p lapce-gpui --example storybook` renders every primitive in Lapce Dark and Lapce Light (offscreen-verified at ui.scale 1.0 and 1.5). Tests `tests/phase3.rs`: scale, highlight rules, click vs. disabled, menu ids, closure one-shot, plus a regression test.

**Bug found by the storybook:** at `ui.scale 1.5` the column overflowed and `focus_text` (with `overflow_hidden`, so its flex min-size is 0) shrank to zero height, blanking the text. Fixed with `flex_shrink_0`; the regression test fails without the fix. **Lesson for every later phase:** any element with `overflow_hidden` inside a flex column must set `flex_shrink_0` (or an explicit height) unless shrinking is intended.

Original task list, kept for reference:
**Goal:** a reusable widget kit so later phases don't redo styling.

- **3.1 Theme bridge:** map `LapceColor::*` keys (`config/color.rs`, `color_theme.rs`) to `gpui::Hsla`. Expose `cx.theme().color(LapceColor::EDITOR_BACKGROUND)`. Rebuild on theme change.
- **3.2 UI config:** font family/size, `ui.scale` (`window.set_rem_size` / scale factor), header heights, icon size, all from `config/ui.rs`. **S1:** GPUI has no production zoom: `set_rem_size(16 × ui.scale)` scales rems only, so chrome uses rems and custom elements multiply px config by `ui.scale` (G16).
- **3.3 Icons:** port `config/icon.rs` + `icon_theme.rs` + `svg.rs` behind one `lapce_icon(svg, Option<color>, size)` helper (decision D11, proven in spike S3): tinted → `svg().data(bytes).text_color(c)`; full-color theme icons → exact-size raster `img(ImageSource::Custom)` with a content-hash cache. No `AssetSource` needed; runtime and edited theme files update without stale cache.
- **3.4 Primitives** (or wrap `gpui-component` equivalents): `clickable_icon`, `not_clickable_icon`, `tooltip_label` (GPUI `.tooltip()`), `checkbox`, toggle, `label`/`focus_text` (fuzzy-match highlighting via `StyledText::with_highlights`), `WaveBox` (custom paint), split border/resize handle, tab header, dropdown, badge, progress.
- **3.5 Lists:** `virtual_stack` becomes `uniform_list` (fixed row height) or `list` (variable). Covers palette, completion, file tree, search results, problems, references.
- **3.6 Context menus:** Floem `Menu` becomes a GPUI popup menu (`gpui-component` `PopupMenu` or custom `deferred(anchored(...))`). Port all 15 menus with their command bindings. **Decision D13 (spike S5):** every item dispatches `RunLapceCommand { command, data }`, or `RunMenuClosure { id }` for closures carrying runtime data.
- **3.7 Native app menu (macOS):** `cx.set_menus(...)` mapped from `window_menu()`.

**Exit:** a "kitchen sink" storybook window that renders every primitive in light and dark themes.

## Phase 4: Input, keymaps, commands, focus ✅ (2026-11-21, branch `gpui/phase-1`)
**Goal:** every keyboard shortcut and command dispatches as it does today.

- **4.1 Key translation ✅:** `keyboard.rs` (winit-shaped key types and the GPUI `Keystroke` adapter from S5) and `pointer.rs`. The layout `ShiftMap` (G27) is built on the main thread at startup (G29) and rebuilt from `cx.on_keyboard_layout_change` for every workspace tab.
- **4.2 Keymap engine ✅:** `keypress.rs` + `keypress/{condition,key,keymap,loader,press}.rs` copied from the S5 port (D14), including the D12 change (no `receive_char` from key-down; text comes through `EntityInputHandler`). User `keymaps.toml` overrides and hot reload (`reload_config` calls `update_keymaps`) work like Lapce.
- **4.3 `KeyPressFocus` ✅ (workbench):** the D16 adapter `WorkbenchFocus` (`RefCell<(&mut WindowTab, &mut Window, &mut Context)>`) with Lapce's workbench `check_condition` (panel / source-control / file-explorer focus) and `run_command`. Each other focus target (editor 5.11, palette 7.1, code action/rename 7.4, about 7.5, panels 8.x, terminal 9.2) implements the trait in its own phase. The routing table is in `WindowTab::key_down`.
- **4.4 Focus model ✅:** Lapce's `Focus` enum lives on `WindowTab` (reads for `when` conditions and routing). The root has a GPUI `FocusHandle` and is focused when the window opens. Views add their handles as they're ported.
- **4.5 Commands ✅:** `command.rs` is Lapce's file up to `InternalCommand` (`LapceCommand`, `CommandKind`, `LapceWorkbenchCommand`, the registry). `InternalCommand`/`WindowCommand` carry types from later phases (Doc, EditorLocation…) and are ported with them. `workbench.rs::run_workbench_command` replaces the Floem listener. `owner_phase()` is an **exhaustive** match: 19 commands implemented now (modal on/off, zoom in/out/reset with Lapce's 0.1 step and 0.1–4.0 clamp and persistence, the 7 open-directory commands, quit, close window, install/uninstall to PATH, git init, the two no-ops), and the other 96 tagged with their owning sub-phase. Unported commands log "pending: Phase X". Menu actions (`RunLapceCommand`) resolve through the same registry.
- **4.6 Mouse ✅:** like Lapce, every mouse-down at the window root goes through the keymap engine (`EventRef::Pointer`). Click counts come from GPUI's `MouseDownEvent::click_count`, used by the editor in 5.8. Note G34: Lapce can't actually parse mouse-button keymaps.
- **4.7 Clipboard ✅:** `clipboard::SystemClipboard` implements editor-core's `Clipboard` on GPUI's clipboard (used by `Action::do_edit` in 5.11/7.6).

**Exit ✅:** `tests/phase4.rs` (8 tests):
- **Every default keymap** (common + this OS, modal and non-modal) is turned into the keystroke GPUI-macOS delivers and sent through GPUI's real key dispatch into the engine. Results:
  - 323 fire their own command.
  - 4 are same-key overlaps that Lapce resolves the same way (e.g. `enter`: `global_search_refresh` vs `insert_new_line`).
  - 81 modal-only bindings are dropped in non-modal mode, as Lapce's loader does.
  - 3 name commands that don't exist upstream either (G34).
  - 0 unexplained.
- Keyboard → `zoom_in`, menu action → `zoom_out`/`zoom_reset`, with settings persisted to a sandboxed HOME.
- Modal commands write settings and the reload picks up `core.modal`.
- Alerts block workbench keys.
- Mouse-down routing is harmless.
- Mouse key parsing equals upstream.
- Every pending command's phase exists in this plan.
- Clipboard round-trip.

Lessons:
1. Tests that run settings-writing commands must sandbox HOME and run serially, because `update_file` is read-modify-write.
2. The config watcher is live in tests: deleting a fixture keymaps file correctly unloads its bindings. Clean up fixtures after the assertions.

Original task list, kept for reference:
**Goal:** every keyboard shortcut and command dispatches as it does today.

- **4.1 Key translation:** port `keypress/key.rs`, `press.rs` with winit-shaped key enums (`port/src/keyboard.rs` from spike S5) and the GPUI `Keystroke` adapter. **Includes the layout `ShiftMap` (G27)** so `shift+<symbol>` bindings work; build it on the main thread only (G29) and rebuild on `cx.on_keyboard_layout_change`. Windows/Linux tables in S10.
- **4.2 Keymap engine:** keep Lapce's own engine (`keypress.rs`, `keymap.rs`, `condition.rs`, `loader.rs`, multi-key chords, `when` conditions, vim modes). Wire it via `on_key_down` on the focused root instead of GPUI's `KeyBinding` system, because Lapce's `Condition` semantics and modal (vim) dispatch don't map 1:1 to GPUI actions. Optionally also register GPUI actions for menu items. **Required change (D12, spike S4):** on `KeymapMatch::None` in Insert mode, return not-handled instead of calling `receive_char`, so GPUI delivers text via `EntityInputHandler` (IME, dead keys, Option-characters, layouts). Focus targets report `accepts_text_input = Insert || expect_char()` (S5 refinement for vim `f`/`t`/`r`). The engine port itself is proven by spike S5 (D14: copy `keypress*` with ~55 marked edits).
- **4.3 `KeyPressFocus` trait:** implement it on the entities that receive keys today (Editor, Palette, TextInput, Terminal, FileExplorer rename, Settings, Keymap editor, etc.).
- **4.4 Focus model:** the `Focus` enum in `window_tab.rs` becomes GPUI `FocusHandle`s per focusable entity. Keep the enum for `when` conditions and sync it on `on_focus`/`on_blur`.
- **4.5 Commands:** `LapceCommand`, `LapceWorkbenchCommand`, `InternalCommand`, `CommandKind` stay. Replace the Floem listener (`listener.rs`) with an `EventEmitter` or direct `WindowTab::run_workbench_command(cx)`.
- **4.6 Mouse:** a unified `PointerInputEvent` adapter for click counts (double/triple click), middle-click, and secondary-click.
- **4.7 Clipboard:** `SystemClipboard` becomes `cx.write_to_clipboard` / `cx.read_from_clipboard`. Implement the `Clipboard` trait from editor-core.

**Exit:** a test harness entity logs resolved commands for every default keymap in `defaults/keymaps-*.toml`.

## Phase 5: The editor engine (biggest phase)
**Goal:** the code editor at full parity. Split it into an engine and an element.

**Progress (2026-11-21):**
- **5.1 ✅ Engine in-tree:** `lapce-gpui/src/editor_engine/` is Floem 31fa8f44 `views/editor/*`, with edits limited to imports and plumbing (marked `// GPUI:`):
  - Style props (`prop!`/`prop_extractor!`) became a plain `EditorStyle` with the same getters and defaults.
  - `view.rs` keeps the data types and `EditorView::paint_*`. Floem's `View` impls are replaced by the GPUI element (5.5).
  - Floem's `gutter.rs` view, its default key handler and its demo themes are not ported: Lapce has its own.
- **Reactive model layer (D21, spike S11):** `floem_reactive` + `reactive.rs` (view tracker, `create_ext_action`, `exec_after`).
- **5.2 ✅ Text shim:** `lapce-gpui/src/text/` comes from S2. The differential test vs cosmic-text (`tests/text_shim_diff.rs`) and the perf test moved in. The generic-family table is unified (`FamilyOwned::resolve`; `monospace` → Menlo, G33). `Attrs::color` accepts theme `peniko::Color` (D18).
- **5.3 ✅ `Lines` unchanged:** Floem's own 15 `visual_line` tests plus movement tests pass on the shim (33 unit tests).
- **Plumbing:**
  - **Paint API:** `editor_engine/paint.rs` is a GPUI `PaintCx` with Floem's API (`fill`/`stroke`/`draw_text`/`clip`/`save`/`restore`), so Floem's and Lapce's paint code is copied verbatim.
  - **Clipboard:** command-scoped (`clipboard::with_clipboard`): one read at command start, the write flushed at the end.
  - **Pointer events:** Floem-shaped pointer events (`pointer::PointerInputEvent::from_down`).
- **5.5 ✅ (engine level) GPUI editor element:** `lapce-gpui/src/editor_view.rs` hosts a Floem `Editor` and reproduces Floem's view stack:
  - **Layout:** content size, `viewport` and `parent_size`, published as signals.
  - **Paint:** Floem's own `paint_cursor` + `paint_text`, covering current line, selections, multi-cursor, blink, indent guides and whitespace.
  - **Scroll state:** the editor owns its scroll offset. Floem's `scroll_delta`/`scroll_to`/`ensure_visible` are the same effects, with clamping and the scroll-beyond-last-line margin.
  - **Mouse:** down/move/up, with drag-select continuing outside the view, and wheel.
  - **Keys:** through Lapce's keymaps (D12).
  - **IME:** an `EntityInputHandler` over the engine's preedit, with UTF-16 offsets on the rope and the preedit spliced in.
  - **Style:** `editor_style()` maps the same config keys as Lapce's `editor_style`.
  - **Demo:** `cargo run -p lapce-gpui --example editor -- <file>`.
  - **Tests:** `tests/phase5_editor.rs` (8, through GPUI dispatch): typing, editing keys, undo/redo, select-all, clipboard copy/cut/paste, IME preedit/commit with CJK, click and shift-click, wheel/clamp/cursor-follow, modal Normal/Insert, signal-driven repaint. Repeated 12× with no flakes.
  - **Bugs found and fixed:**
    1. Wheel ignored right after typing: GPUI's `is_hovered` is false after keyboard input; scroll uses `should_handle_scroll`. Regression-tested.
    2. A flaky IME crash: my `ensure_visible` effect tracked `cache_rev`, which Floem's doesn't. It ran mid-edit on a stale cursor, and whether it crashed depended on hash-ordered effect execution. **Lesson: copy reactive dependency lists exactly.**
  - **Lapce-specific painting** (diagnostic squiggles, document and find highlights, sticky headers, code lens, diff sections, bracket highlights) lives in Lapce's `editor/view.rs` and needs `Doc`/`EditorData`. It's ported with them.
- **5.10/5.11: the data-layer port (in progress).** `Doc` can't be ported alone. Its import closure is 73 files / 43.5k LOC: `Doc` → `CommonData` (window_tab) → completion, hover, `InternalCommand`, `WindowCommonData` → `WindowTabData` → everything. So 5.10 + 5.11 are one **bottom-up port of Lapce's data layer** (`*Data` structs + logic), with views rebuilt in GPUI separately (D22):
  - ✅ **Shim:** `floem-gpui` crate (engine, text, reactive bridge, paint, clipboard, keyboard, pointer, `prelude`). `lapce-gpui` uses it as `floem`. Engine paths are back to upstream (`crate::views::editor`, `crate::action::exec_after`, `crate::Clipboard`).
  - ✅ **Verbatim leaves:** `history.rs`, `id.rs`, `listener.rs`, `find.rs`, `lsp.rs`, `editor/location.rs` compile byte-identical (`tests/verbatim.rs`).
  - ✅ **Data layer compiles (2026-11-21):** all 73 closure files plus their non-view siblings (`terminal/{data,raw,tab}`, `file_explorer/node`, `panel/style`, `app/{grammars,logging}`). **61 files are byte-identical to lapce-app**, including `doc.rs`, `editor.rs`, `window_tab.rs`, `main_split.rs`, `command.rs`, `proxy.rs`, `palette.rs` and `completion.rs`. 17 are marked (`// GPUI:`/`// PORT`): 10 data-only splits of mixed files (`app`, `about`, `alert`, `plugin`, `editor/{view,diff,gutter}`, `panel/{call_hierarchy,implementation}_view`, `panel/document_symbol`), with their views cut and rebuilt in `ui/`; 3 `mod.rs` lists; and 4 adaptations (`keypress`, `keypress/keymap`, `config/color_theme`, `terminal/panel`). `tests/verbatim.rs` now auto-discovers files: a file with an upstream twin must be identical unless it is in `MARKED` with a marker.
    - Shim additions: `event::EventPropagation`, `keyboard::KeyEvent` (from a GPUI key-down, for the terminal), `quit_app`, std-mpsc `create_signal_from_channel` (Floem's default, not crossbeam), and `peniko/serde` (kurbo `Point`/`Size` in `WindowInfo`).
    - `keypress.rs` uses real Floem signals again (S5's local `RwSignal` stand-in was removed) with upstream `KeyPressData::new(cx, config)`.
    - lapce-gpui now has all of lapce-app's dependencies and its `updater`/`portable` features.
    - The Phase 2 `ui::window_tab` consumes the verbatim `ProxyData::notification` signal.
    - 78 tests green; the app starts cleanly.
  - ✅ **GPUI window on the real data (2026-11-21):**
    - `ui::app` mirrors Lapce's `launch`: `LapceDb` is provided as context, `AppData` is built verbatim, and the config watcher feeds `AppData::reload_config`. The grammar fetch, updater, single-instance socket, `create_windows` (folders, files, last-session restore), `new_window` and `run_app_command` (through a channel to the `App`) all work as upstream.
    - `ui::window::LapceWindow` is Lapce's `app_view` over a verbatim `WindowData`. Command-line files open via `GoToLocation`. Key-down and pointer-down go to `WindowData::key_down`, and menus go to `run_lapce_command`. Window size, focus and close go to `common.size` and `AppCommand`s.
    - It renders the active editor tab: tab strip from `EditorTabChild::view_info` memos, the editor as `EditorView::for_data(EditorData)`, the status line (mode, Ln/Col, language, proxy state) and the alert from `AlertBoxData`. Everything shown is read in one `ViewTracker` pass.
    - In hosted mode, keys bubble to the window, text goes to `EditorData::receive_char`, the pointer goes to `EditorData::pointer_*`, and `editor_style` runs as an effect on config and doc.
    - Floem context menus (`show_context_menu`) are shown as native menus.
    - The Phase 2/4 debug shell (`ui::window_tab`, `ui::workbench`) is removed. Every workbench command now runs Lapce's own `run_workbench_command`; commands whose views aren't ported change data only (e.g. `palette.command` moves focus to the palette).
    - Tests: `tests/common` (fake HOME for `LapceDb`), phase 2/4 rewritten on the real window, and `tests/app_shell.rs` checks open → load → type → save to disk through the window. 77 green.
  - ✅ **Gutter (5.6, Lapce level):** `ui/gutter.rs`. Width is computed as in `editor_gutter`. `EditorGutterView::paint` is ported verbatim in substance: line numbers (relative in modal), diff-change bars and the sticky-header area. Also ported: the breakpoint column (hover, then click toggles and sends to the debug adapters), code-lens icons, the code-action lightbulb, and wheel → `scroll_delta`. The folding column is hidden upstream (`.hide()`), so it is not shown.
  - ✅ **Lapce-level editor painting:** `editor/view.rs` now carries Lapce's `EditorView` verbatim: the struct, the effects of `editor_view` (sticky-header info, `update_highlights` on cursor move, repaint triggers), every `paint_*` method, and `View::paint`'s body as `EditorView::paint`. That covers current line, diff sections, find results, document highlights, bracket highlights and scope lines, sticky headers and the scrollbar. Hosted `ui::EditorView` builds it in its effect scope, with upstream's `is_active` closure and `terminal.breakline`, binds its `ViewId` to the entity and paints through it. The shim needed no changes.
  - ✅ **Verified** (`tests/editor_paint.rs`):
    - git diff → `doc.head_changes` → gutter bars;
    - a click in the gutter toggles a breakpoint;
    - `path:line:col` puts the cursor there on a fresh open (the 1:1 seen manually was a session-restored tab);
    - LSP diagnostics → `init_diagnostics` → wave-line extra style (squiggle) on the right line only.
  - ✅ Lapce's content-size rule (`max_line_width + 10`, local docs, `visual_line`) drives the hosted editor's scroll range.
  - ✅ **Find / replace widget (7.4, 2026-11-21):** `ui/find.rs`, one per hosted editor (as upstream, one per split) over the shared `find_editor` / `replace_editor`, built on the 7.6 `TextInput` with upstream's `is_focused` predicates verbatim. Upstream's match counter memo, button actions and pointer-down live in `editor::view::find_view`, because they call `EditorData`'s private find methods. The box `occlude`s, so clicks don't reach the editor. `tests/find.rs` covers the whole flow through GPUI dispatch: `cmd-f` opens it with the word at the cursor, typed text goes to the find editor, `enter` moves to the next match, Previous and whole-word are clicked, and `esc` closes it and gives keys back to the editor. Replace covers toggle, `tab` to the replace input, Replace Next and Replace All. The snapshot shows "1 of 4" with all matches boxed. Snapshot mode gained `LAPCE_GPUI_SNAPSHOT_COMMANDS` (Lapce commands run halfway to the capture).
  - ✅ **Phase 5 leftovers (2026-11-21):**
    - Phantom text (5.4): `tests/editor_paint.rs` injects LSP data and checks the line layouts. Inlay hints sit inline, toggled by `enable-inlay-hints`. Error lens draws its background, and the message too once `only-render-error-styling = false` (it is `true` by default, so only the background shows). Inline-completion ghost text appears without touching the buffer. Upstream quirk, kept as is: a diagnostic starting at column 0 also tints the previous line's background (`start <= end_offset` in the verbatim `doc.rs`). The on-screen look still needs a machine with a language server.
    - Mouse (5.8) and wrap: `tests/editor_mouse.rs` covers double-click (word), triple-click (line), alt-click multi-cursor with typing at every cursor, and wrap at the editor width (Lapce's default) vs `wrap-style = "none"`. GPUI's `simulate_mouse_down` always reports `click_count = 1`, so these tests send their own events.
    - Benchmarks (5.13): Floem 31fa8f44 has no `benches/`, so `tests/editor_perf.rs` (ignored, run with `--release`) scrolls a 100k-line file in the real window. Release, M-series: open + load + first frame 142 ms; p95 per frame 2.6 ms at 3 lines/frame and 3.1 ms at a page per frame, against an 8.3 ms budget (120 fps). GPU rasterization is not included.
    - Not covered: ctrl/cmd-click go-to-definition and hover popups need a language server (hover's UI is 7.3).
- **6.7 Status bar ✅ (2026-11-21):** `ui/status.rs` is Lapce's `status` with every item: modal mode (with the Visual Line/Block names), branch with `*` when there are diffs (click opens SCM references), error and warning counts across all files (click shows Problems), LSP progress, left/bottom/right container toggles, and `Ln, Col, Char` with selection info, line ending and language, each opening its palette. It writes `status_height`. The window's stub status line and its proxy-state text are gone, since upstream has no proxy text there. `tests/status.rs` (3 tests) uses a real git repo for the branch.
- **6.6 Panel containers ✅ (2026-11-21):** `ui/panel.rs` is Lapce's `panel_container_view` / `panel_view` / `panel_picker` over the verbatim `PanelData`. `LapceWindow::workbench` is Lapce's `workbench`: left container | (main split over the bottom container) | right container, and it writes `main_split.width` and `common.workbench_size`.
  - Layout: `picker | panel | panel | picker` per container (a column on the sides, a row at the bottom), sized by `PanelData::size`; the bottom one grows when maximized.
  - Picker clicks run `toggle_panel_visual`, with the active-panel underline on the edge facing the panel. Picker icons can be dragged onto either half of any container (GPUI `on_drag` / `on_drop`, `DragContent::Panel`, `move_panel_to_position`), and the hovered half is highlighted.
  - Resize handles use upstream's math and clamps. Pointer positions are converted to the handle's own coordinates as Floem delivered them; with window coordinates a 60px drag grew the panel by 146px, because the handle moves with the edge.
  - Panel contents are Phase 8: each shows its name and "ported in Phase 8". The placeholder sets no `Focus::Panel` on click, because upstream only sets it from each panel's own widgets.
  - `tests/panels.rs` (3 tests): containers follow `PanelData`, the status and picker toggles work, resizing, the 150px clamp, and a drag-and-drop move. `editor_paint`'s gutter click now uses the editor tab's position, since the left panel is shown by default.
- **6.1 Title bar ✅ (2026-11-21):** `ui/title.rs` is Lapce's `title` (`left` / `middle` / `right`) plus `window_controls_view` and the drag and resize areas.
  - Left: macOS traffic-light spacer; logo and `window_menu` button off macOS; remote button with proxy-state colors and its menu.
  - Middle: Jump Backward / Forward (enabled from `can_jump_location_*`), the workspace search box (help-and-file palette, or the workspace palette with no folder) and its Open Folder / Recent menu, Run and Debug.
  - Right: settings menu with the update entry and badge; window controls on Linux/Windows with `custom_titlebar`.
  - Empty parts are drag areas (`start_window_move`, double-click `titlebar_double_click`). The window opens like Lapce's: transparent titlebar on macOS (traffic lights at 12,12) and client decorations with `custom_titlebar` elsewhere. `title_height` is written, so the panels' `available_size` is right.
  - `window_menu` and `tab_secondary_click` are copied verbatim into `app.rs` (they only build menus).
  - Difference: popout menus open at the click, not below the button.
  - `tests/title.rs` (2). `phase4`'s neutral root click moved to an empty part of the status bar; the old spot now hits a panel icon.
- **6.2 Workspace tabs ✅:** `ui/workspace_tabs.rs` is `workspace_tab_header` and `workspace_title` over `WindowData`. It shows from two tabs, with upstream's tab width, click to activate, × for `CloseWorkspaceTab`, + for `NewWorkspaceTab`, and drag onto a tab's half to reorder (`move_tab`, 3px indicator). It writes `window_tab_header_height` and sets the OS window title ("ws - Lapce"). Per-tab views of closed tabs are dropped. `tests/workspace_tabs.rs`.
- **6.4 Editor tab header ✅:** `ui/editor_tab.rs`'s header was rewritten to Lapce's `editor_tab_header`.
  - Previous/Next Tab buttons, a horizontally scrolling strip that scrolls to the active tab, Split Horizontally and Close All.
  - Each tab: file icon (warn color when dirty with `tab-close-button = off`), italic name until confirmed, path tooltip, close button placed by `ui.tab-close-button` (unsaved dot until hovered), `tab-separator-height`, and active/inactive underline by focus.
  - Middle press closes; right-click opens `tab_secondary_click`.
  - Drag and drop: onto a tab's half reorders (`move_editor_tab_child`); onto the content's outer quarters splits (`move_editor_tab_child_to_new_split`), the middle moves the tab in, with the shaded `DragOverPosition`.
  - `tests/editor_tabs.rs` (3).
  - Not yet: the edge shadows when the strip is scrolled, and turning a vertical wheel into horizontal strip scroll (`VerticalScrollAsHorizontal`).
- **6.5 Tab children ✅ (editor ones):** `ui/diff_editor.rs` is the `DiffEditor` arm of `editor_tab_content` plus `diff_show_more_section_view`. Two full editor containers with upstream's `is_active` and `focus_right`, two-way scroll sync (upstream's effects), and "N Hidden Lines | Expand All / Up / Down" bars. Settings, theme colors and keymap show a Phase 9 placeholder, the plugin page (Volt) a Phase 8 one.
  - Breadcrumbs (`ui/breadcrumbs.rs`, `editor_breadcrumbs`) were missing from the editor container and are now added for editors and both diff sides: the workspace-relative path with separators, history version, `show-bread-crumbs`, scrolled to the end.
  - Fix: `EditorView` stopped mouse-down propagation, but upstream's handler is `on_event_cont`. Presses now reach the parents (diff side focus, editor tab focus, the root's pointer keymaps).
  - `tests/diff_editor.rs` (2). `editor_paint`'s gutter click now takes y from the editor's own origin.
- **6.8 Layout restore ✅:** saving and restoring are Lapce's verbatim `db.rs` / `WindowTabData::new`. The GPUI side adds `position` tracking (`observe_window_bounds`, Floem's `WindowMoved`). `tests/layout_restore.rs` saves a session (two splits, `b.txt` scrolled to 200, left panel at 300) with `save_window_tab`, opens a new window on the workspace, and gets the same files, splits, scroll offset and panel size back.
- **Phase 6 status:** all sub-phases are in.
  - Exit criterion ("restart restores the layout") is covered by the db round trip; a manual restart check on the real app is still to do.
  - Left over: the editor tab strip's shadows and vertical-wheel scrolling.
  - **Next:** Phase 7 (palette 7.1 first).

## Phase 7 progress
- **7.1 Palette ✅ (2026-11-21):** `ui/palette.rs` is Lapce's `palette` / `palette_input` / `palette_content` / `palette_item` / `palette_preview` over the verbatim `PaletteData` (every kind's items, fuzzy filtering, preview and run).
  - A layer over the window tab: a `palette-width` box with the 7.6 `TextInput` (focused while `Focus::Palette`, with the placeholder).
  - A virtual list of 25px rows (`uniform_list`), capped at `layout_rect.height * 0.45 - 36`, that keeps the selected row in view; a click sets `clicked_index`.
  - Rows follow upstream's per-kind formats: file icon, name and dim folder; symbol icon and container/path; run/debug icon; commands with keybinding chips; chooser entries; plain text. All use `focus_text` match highlights. "No matching results" when empty.
  - A preview editor container while `has_preview`; the box then fills the window tab's height.
  - Presses inside stop at the box. A press elsewhere moves focus, and `PaletteData`'s focus effect cancels the palette, as upstream.
  - `LapceWindow` now has Lapce's `window_tab` structure: the base layer (title, workbench, status) measures `layout_rect` and `common.window_origin` (its `on_resize` / `on_move`), with overlay layers on top. Nothing wrote these before, and the palette and later popups need them.
  - `tests/palette.rs` (4): the file palette lists the proxy's files, typing filters, Enter opens; arrow keys, Esc, clicking a row, a press outside closes; the command palette runs Split Vertical; the line palette previews, fills the height and jumps to line 4.
- **7.2–7.4 Popups ✅ (2026-11-21):** `ui/popups.rs` holds Lapce's `completion`, `hover`, `code_action` and `rename` layers over the verbatim data, placed by upstream's `*_origin()`. Each writes its size back into the data's `layout_rect` (upstream `on_resize`), which those origins read to flip and clamp. Presses and moves stop at the popup.
  - Completion: `completion-width`, max 400px, editor font. Kind letters (`completion_kind_to_str`) on the kind color at 30%; label or detail with match highlights; active row in view; click selects.
  - Hover: parsed markdown through a new `components::rich_text` (paints a shim `TextLayout`, wrapped at 600) and separators; max 300px, scrollable.
  - Code actions: 400px wide, titles on one line; click runs.
  - Rename: a 150px `TextInput` focused while active.
  - Upstream Lapce has no signature-help view, and inline completion is phantom text (done in Phase 5), so 7.4 needs nothing more.
  - **Bug found:** `EditorView` set the editor's `window_origin` on every prepaint without checking for a change. The completion popup tracks it through `completion_origin()`, so an open completion redrew the window forever (the tests hung). It is now only set on change, which also stops needless re-renders of everything else that reads it.
  - `tests/popups.rs` (4), driven by the data entry points (`CompletionData::receive`, `CodeActionData::show`, `RenameData::start`, hover content), since no language server runs in tests:
    - completion size, its size report and its position under the cursor; clicking "food" replaces "fo"
    - hover renders and hides
    - code actions take `Focus::CodeAction`; down moves; Esc closes
    - rename takes focus; typing replaces the placeholder; Esc closes
- **7.5 Alerts, About, messages ✅:**
  - `ui/about.rs` is `about_popup` + `exclusive_popup` over `AboutData`: half-transparent `LAPCE_DROPDOWN_SHADOW` backdrop (a press closes), logo, "Lapce", version, Website / GitHub / Discord / Matrix and Codicons links (`components::web_link` → `OpenWebUri`; `AboutUri` copied verbatim). Esc closes via `AboutData`'s keymaps.
  - `ui/messages.rs` is `window_message_view` over `messages` (LSP showMessage): a 360px column of cards on the right of the workbench with error/warning icon, bold title, text and close; double-click removes, right-click copies.
  - The alert box moved from the window root into the window-tab layer (upstream order: completion, hover, code action, rename, palette, about, alert).
- **7.7 Native dialogs ✅:** the shim's `floem::action::open_file` / `save_as` already ran GPUI's `prompt_for_paths` / `prompt_for_new_path`. Tests now prove Lapce's commands reach them, with GPUI's test platform answering the OS dialog: `open_file` opens the chosen file, `open_folder` switches the window's workspace, and Cmd+S on a new file asks where, then writes it there.
- `tests/dialogs.rs` (5).
- **Phase 7 ✅ (2026-11-21).** Exit criterion: every overlay opens from its command or keymap and dismisses as upstream:
  - palette: Esc, a press outside, run
  - completion: select
  - code actions and rename: Esc
  - About: Esc, backdrop
  - messages: close, double-click
  - alert: its buttons (Phase 4 test)
  - Not checked on screen: hover, completion and code actions need a language server, which this machine lacks.
  - **Next:** Phase 8 (panels).

## Phase 8 progress
- **Panel plumbing:** `ui/panel_section.rs` is `foldable_panel_section` + `PanelBuilder` (fold header, fixed / flexible / folded sizing, column or bottom row). `PanelContainerView::content` creates each ported panel's view once per (kind, position), like upstream's `tab` children; unported kinds keep the placeholder.
- **8.1 File explorer ✅ (2026-11-21):** `ui/file_explorer.rs` is `file_explorer_panel` / `file_explorer_view` / `file_node_text_view` / `file_node_input_view` / `open_editors_view` over the verbatim `FileExplorerData`.
  - A virtual list over `FileNodeVirtualList`; rows indent by level and show a chevron and an icon. Names are colored by git status, with a folder counting as modified when anything under it changed. The root also shows its path dimmed; the selected row is highlighted.
  - Click / double-click / right-click / middle press go to Lapce's handlers; `scroll_to_line` centers the line.
  - The inline naming input is a `TextInput` with the explorer as key focus, prefilled as upstream (name before the extension selected), with an error line; losing focus finishes naming.
  - The Open Editors section shows groups with close/unsaved, icon and italic name, and a press activates.
  - `blend_colors` and `initialize_naming_editor*` are copied verbatim.
  - **Fix in 7.6 `TextInput`:** with a `key_focus`, keys now go to it unfiltered. Upstream does that, and the explorer finishes naming on Enter; before, the input swallowed Enter for every owner.
  - **Upstream bug (not changed):** renaming a file that is open in an editor makes `lapce-proxy` panic. `GetInlayHints` unwraps `self.buffers.get(&path)` for the new path (lapce-proxy/src/dispatch.rs), and the proxy thread dies. The test renames a file that isn't open.
  - `tests/file_explorer.rs` (2), on real proxy directory reads:
    - the tree lists the files; a click expands `src` (lists `lib.rs`), selects it and focuses the panel
    - a double-click opens `beta.txt`, which then shows under Open Editors
    - rename: input focused with "alpha" selected; typing "gamma" + Enter renames on disk and the tree shows `gamma.txt`
- **8.2 Global search ✅ (2026-11-21):** `ui/global_search.rs` is `global_search_panel` / `search_result` over the verbatim `GlobalSearchData` (the proxy search runs as the input changes).
  - A bordered box with a `TextInput` focused while `Focus::Panel(Search)` (a press gives it that focus) and the Case / Whole Word / Regex toggles shared with find.
  - Results: file headers (chevron, icon, name, dim relative folder; a click folds the file) and "line: content" match rows with upstream's highlight offsets and `trim-search-results-whitespace`; a click runs `JumpToLocation`.
  - Upstream's nested variable-height virtual stacks are one `uniform_list` of single-line rows, which lays out the same.
- **8.3 Source control ✅:** `ui/source_control.rs` is `source_control_panel` / `file_diffs_view` over the verbatim `SourceControlData`.
  - Commit message: Lapce's editor (`EditorView::for_data_with`, active while `Focus::Panel(SourceControl)`, holding keyboard focus then) in a 120px box with the "Commit Message" placeholder, and the Commit button.
  - "Changes" (foldable): a row per file with a checkbox (`components::checkbox`, upstream's SVG verbatim), icon, name, dim folder and the diff-kind icon in its color. A click opens the file's changes; right-click offers Discard Changes. A press anywhere focuses the panel.
- `tests/search_scm.rs` (2), real proxy search and git:
  - search for "needle": 2 files, 5 rows; a header folds and unfolds; clicking `one.txt`'s match opens it at line 2
  - a repo with 3 changes: unticking `other.txt`, typing the message, Commit gives a commit with `kept.txt` and `new.txt` only (checked by `git show HEAD:<file>`, since same-size edits fool `git status`'s stat check right after libgit2 rewrites the index); the message editor is cleared
- `tests/title.rs` now writes a `.lapce/run.toml`. Without one, Lapce's Run and Debug palette opens a run.toml template in the editor, which takes focus and closes the palette; the old assertion only passed because that file loaded late.
- **Disk note:** the disk filled up (`target/` reached 63 GB of stale test binaries and incremental caches). Removing `cargo clean -p lapce-gpui`, `target/debug/incremental` and `target/release` freed 38 GB, all of it regenerable.
- **8.4 Problems ✅ (2026-11-21):** `ui/problems.rs` is `problem_panel` / `problem_section` / `file_view` / `item_view` / `related_view` over `main_split.diagnostics`.
  - Foldable "Errors" (bordered towards the next section) and "Warnings".
  - Per file: a collapsible header (chevron, icon, name, dim folder).
  - Per diagnostic: the severity icon, the message, and a jump (span offset when the doc has spans, else the LSP position); related information rows (link icon, "file [line, col]: message") jump too.
  - Upstream's indents; the per-file diagnostics effect is computed in the tracked pass.
- **8.5 Symbols / references / implementations / call hierarchy ✅:** `ui/symbol_panels.rs`, over the verbatim data and `VirtualList`s (flattened by their own `slice`, which reads the fold signals tracked).
  - Document symbols (active editor): fold chevron only with children, kind icon and color, name ("↵" for newlines), dim detail; a click jumps to `selection_range`.
  - References and implementations (`common_reference_panel`): file rows (chevron, file symbol, dim `{path:?}`) and "line content" rows; a click jumps.
  - Call hierarchy: chevron and row clicks send `CallHierarchyIncoming` the first time; a row click jumps to `from_range`; honors `scroll_to_line`.
  - Difference: upstream's `ReferencesRoot::total_len` counts folded children, so its list kept blank space when folded; here the list has exactly the visible rows.
- `tests/problem_symbols.rs` (4), fed through the entry points the language server's answers use (no language server in tests):
  - errors and warnings split by severity; a click jumps to (1, 3); a header collapses only its section
  - symbols: 4 rows, a click on "three" jumps to (2, 3), folding "one" hides "inner"
  - references: file + 2 lines, a click jumps, the file folds
  - call hierarchy: the root row jumps to its call site
  - Not checked on screen: they need a language server.
- **8.6 Plugins ✅ (2026-11-22):** `ui/plugins.rs` is `PluginPanelView` (upstream `plugin_panel` / `installed_view` / `available_view`) and `VoltView` (`plugin_info_view`, hosted by `EditorTabView` for `EditorTabChild::Volt`), over the verbatim `PluginData`.
  - Installed: icon, bold name, description, author and state ("Disabled" globally or for the workspace / "Upgrade" / "v{version}"); the settings icon opens `plugin_controls`; a row click sends `OpenVoltView`.
  - Available: the "Search extensions" `TextInput` on `query_editor` (focused while `Focus::Panel(Plugin)`), rows with the Install / Installing / Installed button; laying out the last row runs `load_more_available` (upstream: within 30px of the end).
  - Plugin page: 150px icon, name at 1.6× the UI font, description, repository link, author, version and the control button ("Installed ▼" / "Upgrade ▼" menus, Install, disabled while installing); README downloaded on a thread and parsed with Lapce's markdown, re-fetched on config change, "Loading README" until then.
  - Icons: SVG strings rasterized at exact size, image bytes decoded by GPUI (format sniffed), `extra/images/volt.png` as the fallback.
  - Difference: the page header is a row whose text wraps within the page (max 800 − 2×60), not upstream's absolutely-placed header that widens the page.
  - `tests/plugins.rs` (2), with the registry list replaced by two volts once the startup query settles: states (version, Disabled, Upgrade), Install → Installing, search box focus and typing; rows open the page, its Install shares the installing state, an installed volt shows "Installed ▼".
  - Snapshot of the real app shows the live registry list with icons. Not checked on screen: the plugin page and the README rendering (no command opens it in snapshot mode).
- **8.7 Debug ✅ (2026-11-22):** `ui/debug_panel.rs` is `DebugPanelView` (upstream `debug_panel` and its sections) over the verbatim `TerminalPanelData` / `RunDebugData`.
  - Processes (150px): mode icon (start / run errors / debug / disconnect), name, and on hover or when active the controls: Run → Restart, Stop, Close; Debug → Continue, Pause, Step Over/Into/Out, Restart, Stop, Close, enabled by paused/stopped as upstream. A click makes it active and focuses its terminal.
  - Variables: the active DAP's tree (only while paused and the process runs) through `DapVariable`'s `VirtualVector` slice, in a `uniform_list`; chevron (transparent for leaves), name, ": type" in the type color or " = value"; a click on an expandable row runs `toggle_expand` (lazy children).
  - Stack Frames: per thread (stopped thread first) a foldable header and frames (name + dim italic "file:line"; no source → dim); a click jumps and sends `DapFrameScopes`.
  - Breakpoints (150px): Remove icon, active checkbox, "file:line", dim folder; a click jumps to the line.
  - Difference: variable rows clip instead of scrolling horizontally.
  - `tests/debug_panel.rs` (2), no debug adapter: a Debug-mode process run in a real terminal (`sleep 30`) with its `DapData`, then a stop through `dap_stopped`. Checks the control enablement running vs paused, 3 variable rows, scope fold/unfold, the frame click jumping to (1, 3), and thread fold. Breakpoints: checkbox toggles `active`, the row jumps, Remove deletes.
  - Snapshot shows the four sections laid out (empty, no session). Not checked on screen: a live debug session (needs a debug adapter).
- **Phase 8 ✅** except 8.8, the terminal panel, which is Phase 9. The unported-panel placeholder now says Phase 9.

## Phase 9 progress
- **G32 decided (2026-11-22): ship all four** terminal additions (text styles, DECCKM, mouse reporting, IME). Each is marked `NEW` in the code.
- **9.1 Terminal element ✅ (2026-11-22):** `ui/terminal_view.rs` is `TerminalView` (entity: focus, mouse state, IME) + `TerminalElement`, drawing the verbatim `TerminalData`'s `Term`.
  - Lapce's architecture kept: the proxy owns the PTY; output is parsed on the terminal update thread (`terminal/event.rs`) and repaints the window; keys go through Lapce's keymaps to `send_keypress` / `receive_char`. The spike's per-frame parse budget (D17) isn't needed with that thread.
  - Drawing (upstream `paint*`): cell = advance of "W", `terminal_line_height` rows, glyphs centered like `char_y`; selection rows (block-aware) or the cursor line outside terminal mode; merged background runs; cursor filled when focused, outlined otherwise, `LAPCE_ERROR` / `TERMINAL_CURSOR` / `EDITOR_CARET`; dim 0.66 alpha, inverse, cursor cell takes the background; launch error text. Each row is shaped once and glyphs are placed on their cell columns (spike S7) instead of one layout per character.
  - Pointer: upstream's `MouseAction` machine verbatim (click clears, press-release selects, double click selects the word, right click copies inside the selection, ctrl-click opens `file.rs:line[:col]`), task terminals' Stop / Restart / Clear All menu, wheel through `wheel_scroll`. Resizes the grid and the PTY on layout.
  - NEW: italic; underline, double / curly / dotted / dashed underline, strikethrough; combining marks; SGR mouse reporting (press, release, drag, wheel; Shift keeps selection) and alternate-scroll arrows; IME (input handler, preedit at the cursor); DECCKM in `TerminalData::send_keypress` (`terminal/data.rs` is now in the verbatim test's `MARKED` list).
  - GPUI focus follows upstream's `is_focused` (panel focused and this is the active tab's terminal); keys still bubble to the root's routing.
  - Unit tests (5): text/runs/merged backgrounds/cursor column, bold isn't dim (`DIM_BOLD`) and inverse, the NEW styles, wide chars and the focused cursor cell, SGR encoding.
- **9.2 Terminal panel ✅ (first pass):** `ui/terminal_panel.rs` is `TerminalPanelView` (upstream `terminal_panel` / `terminal_tab_header` / `terminal_tab_split`): 200px tabs (state icon, title or run config name, Close, separator, active underline by panel focus), New Terminal, double click maximizes; the active tab's terminals side by side; one `TerminalView` per terminal kept while it exists (dropping it closes the PTY, as upstream).
  - `tests/terminal.rs` (3), real PTYs running `cat -v` so sent bytes echo back: typed text + Enter round-trip and the grid resized to the panel; New Terminal / Close; plain vs DECCKM arrows (`^[[A` / `^[OA`); press-release selection, click clears; with mouse reporting a click sends `^[[<0;1;1M` / `m` and makes no selection.
  - Snapshot of the real app: the login shell's prompt in the panel.
  - Not checked: the spike's interactive checklist (vim, htop, less, IME, resize redraws) on the real app; profiles menu and terminal splitting commands beyond what the data layer does.
- **9.3 Settings UI ✅ (2026-11-22):** `settings.rs` is upstream's data part (`SettingsValue`, `SettingsItem`, `SettingsData`; views removed, types made `pub`; in the verbatim test's `MARKED` list). `ui/settings.rs` is `SettingsView` and `ThemeColorSettingsView`, editor tab children (the editor tab now hosts plugin pages, settings and theme colors through one `child_view` cache).
  - Settings: the 200px switcher (kinds, "Plugin Settings" + plugins; the section at scroll + 30 highlighted; a click scrolls its header to the top), the "Search Settings" input (focused on open; upstream's filter effect), headers, and per item the bold name, the description and its control: 300px input written 500ms after the last edit (numbers must parse), checkbox (click on the description toggles and writes), or 250px dropdown (list below in a deferred overlay, max 200px, closes on a pick or an outside press).
  - Theme colors: search, then base / syntax / UI rows: key (as wide as the widest key, measured like upstream), 150px input kept in sync with the config, swatch, "Reset" while different from the default theme; 500ms after an edit it writes `color-theme.<kind>`, or resets when equal to the default.
  - Differences: theme color rows are one virtual list, so section headers take a row's height; settings items aren't capped at upstream's 300/400px max widths.
  - `tests/settings.rs` (3), against the fake HOME's `settings.toml` with the debounce on the test clock: bool toggle writes `modal = true`; a dropdown pick writes `color-theme`; the switcher scrolls UI's header to the list top and back; search filters items and keeps headers; the font-size input writes only after 500ms; a theme color edit writes `#123456`, shows Reset, and Reset removes it.
  - Snapshots of both editors in the real app. Not checked: plugin settings sections (no plugin with settings installed in tests).
- **9.4 Keymap editor ✅ (2026-11-22):** `ui/keymap.rs` is `KeymapView` (upstream `keymap_view` / `keyboard_picker_view`), an editor tab child.
  - "Search Key Bindings" (focused on open; upstream's filter over name, description, key labels and `when`; commands without a keymap after), the bold header, one `ui_line_height * 1.2` row per item (alternating `EDITOR_CURRENT_LINE`): description, key chips, mode chips (Modes column only when modal), `when`.
  - A row click opens the picker: the command, recorded keys (upstream rules: at most two, a third starts over, an unconfirmed lone modifier is replaced by the next key), Save (`KeyPressData::update_file`) / Cancel.
  - GPUI sends no key-down for bare modifiers: `ModifiersChangedEvent` stands in (a newly held modifier is a press with its own flag cleared, like upstream `get_key_modifiers`; a release is a key up), so modifier-only bindings record as upstream.
  - The plan's "conflict display" isn't in upstream; not added (parity).
  - `tests/keymap.rs` (2), against the fake HOME's `keymaps.toml`: search filters to one row; Ctrl held then Ctrl+K replaces it, Ctrl+J second, Save writes `key = "Ctrl+k Ctrl+j"` and the `-toggle_line_comment` unbind; three presses keep only the third; Cancel writes nothing; Ctrl alone saves `key = "Ctrl"`; no match, no rows.
  - Snapshot of the real app (empty scratch folder, so this repo's debug session is untouched).
  - Test fix: `tests/dialogs.rs` clicked the About box's center, which is the Website link, so each run opened lapce.dev in the browser; it now clicks the box's padding.
- **9.5 Multi-window ✅ (2026-11-22):** most of it came with Phases 1–6 (`ui/app.rs`: `new_window`, `CloseWindow` → `remove_window`, `WindowClosed` / `WindowGotFocus` from the root view's release / activation, position from bounds, restore of the last session's windows, `on_reopen`, the session saved on quit, the single-instance socket). Added here:
  - Floem `DroppedFile` (`app_view`): `on_drop::<ExternalPaths>` on the window root; a folder sends `AppCommand::NewWindow`, a file `GoToLocation` in the active window tab (each path like one upstream event).
  - Floem `AppConfig::exit_on_close` (on everywhere but macOS): `on_window_closed` quits when no window is left.
  - The socket listener is `ui::app::listen_local_socket` (split out of `start_services`, so tests can start it).
  - The plan's "quit flow with unsaved-changes prompts" and "drag a workspace to a new window" aren't in upstream (Quit is `quit_app`; only a dropped folder opens a window): not added (parity).
  - `tests/windows.rs` (3): New Window opens a GPUI window and registers its `WindowData`; activation sets `active_window`; Close Window in the second window removes both; a dropped file opens in the active tab, a dropped folder opens a window on it; `try_open_in_existing_process` from another thread reaches the running app's listener, gets "received", and the file opens.
  - Test setup: the fake HOME is now under `/tmp` on Unix (macOS's `$TMPDIR` made the socket path longer than its 104-byte limit).
  - Not checked: the real app with several windows by hand; quit-on-last-window (GPUI's test platform can't observe the quit).
- **9.6 Remote ✅ (2026-11-22, verification only):** nothing new to port. The data side is verbatim (`proxy/ssh.rs`, `proxy/wsl.rs`, `proxy/remote.rs`, `workspace.rs`, `palette.rs` with the SSH / WSL host kinds); the title bar's remote button (proxy-status colors, Connect to SSH Host / WSL / Disconnect menu) came with 6.x and the SSH / WSL palette rows with 7.1.
  - The plan's "reconnect" isn't in upstream (a failed remote stays Disconnected until the workspace is set again): not added (parity).
  - `tests/remote.rs` (1, Unix), with a stand-in `ssh` first on PATH (logs its arguments, exits 255 like an unreachable host; no network): Connect to SSH Host opens the SSH palette; `me@example.invalid:2222` + Enter replaces the window tab with a `RemoteSSH { me, example.invalid, 2222 }` workspace; its proxy runs `ssh … -p 2222 me@example.invalid uname -sm` and ends Disconnected; Disconnect From Remote goes back to a local workspace whose proxy connects.
  - Not checked: a real SSH host (proxy download and install on the remote), WSL (Windows only), and the button's colors on screen.
- **9.7 Updater UI ✅ (2026-11-22, verification only):** nothing new to port. `update.rs` and `RestartToUpdate` are verbatim; the hourly check (`ui/app.rs`, `updater` feature), `update::cleanup` at launch, and the title bar's settings menu entry + "1" badge came with 1.x / 6.x.
  - `tests/update.rs` (1), with a recording context-menu handler: no release or the running version → no badge, "No update available" (disabled); `99.0.0` → badge, "Restart to update (99.0.0)" (enabled); with `update_in_progress` → "Update in progress (99.0.0)" (disabled).
  - Not run: the restart itself (downloads from GitHub, extracts over the binary, relaunches). It depends on the release assets' names and the `.dmg` / archive layout, so it must be checked again once Phase 10.6 packages the GPUI app.
- **Phase 9 ✅ (2026-11-22).** Next: Phase 10 (parity hardening, performance, cutover), starting with 10.1's generated parity checklist.

## Phase 10 progress
- **10.1 Parity checklist ✅ (2026-11-22):** `tests/parity.rs` (3). Command handlers, palette data and settings data are verbatim, so "a handler exists" is true by construction; the checks are about the parts that were rewritten.
  - Theme keys (static): every `LapceColor::*` / `LapceIcons::*` used by lapce-app's non-copied files is used by lapce-gpui's own files (copied files skipped on both sides). 0 missing. A one-off scan of settings reads (`config.<core|editor|ui|terminal>.<field>`) the same way found none missing either (its 6 hits were method calls on an `editor` variable); not kept as a test because of those false positives. The settings editor lists every key from the config structs (9.3).
  - Every `PanelKind` renders its view; every `PaletteKind` opens and renders.
  - Every registry command (255: workbench, focus, edit, move, motion mode, multi-selection) runs in a real window on a Rust file; 238 run, 17 are skipped because they leave the app: open file / folder dialogs, Finder reveals and the `Open … Directory` commands, the remote-URL browser open, Restart to Update, Quit, Close Window, Install / Uninstall to PATH (admin prompt). With logging on, nothing but the empty fake HOME's warnings (no keymaps, grammars, plugins).
  - Shim audit: the only stub left in `floem-gpui` is `ViewId::inspect` (Open UI Inspector; GPUI has its own inspector, 10.5). `keyboard.rs`'s Shift tables for Windows / Linux are 10.3.
  - Cleanup: the "ported in Phase 9" panel placeholder was unreachable (every kind has a view) and is gone.
  - Not covered: the 17 skipped commands by hand; whether each command's *effect* matches upstream (the sweep only proves they run; feature tests cover the main ones).
- **10.2 Visual parity: skipped (2026-11-22, owner's decision).** No pixel comparison against the Floem app; visual polish of the editor is left to later maintenance. (Capturing the Floem app would need macOS Screen Recording permission or a capture hook in a patched Floem.) Each phase's snapshots of the GPUI app remain the visual check.
- **10.3 Platform matrix (in progress, 2026-11-22):** only macOS (Apple Silicon, Retina 2x) is available here; no Linux / Windows targets or machines, and no cross toolchains for the C dependencies.
  - Fixed: the Shift table on Linux and Windows was empty. GPUI's backends there fold Shift into symbols exactly like macOS (`keystroke_from_xkb`: shift dropped for one-char keys whose case doesn't change; Windows `get_keystroke_key` likewise), so every `shift+<digit/symbol>` binding (`shift+;`, `[ shift+9`, …) would never have matched. `floem-gpui/src/keyboard.rs` now uses `us_layout_pairs()` there (`ShiftMap::from_pairs`); a unit test drives folded keystrokes through `from_gpui` (21 pairs, ctrl kept, letters / unshifted untouched). Remaining: read the real layout (xkb keymap / `ToUnicodeEx`) for non-US layouts (`TODO(10.3)`).
  - CI (`.github/workflows/ci.yml`) already builds the whole workspace, `lapce-gpui` included, on ubuntu / macos / windows, but only for `master`, PRs and manual runs: a manual run on this branch is the first Linux / Windows compile of the port. `make ubuntu-deps` may need GPUI's Linux libraries (fontconfig, xkbcommon, wayland, vulkan; most already listed).
  - Needs hands on a machine: Linux X11 + Wayland and Windows runs; fractional scaling; IME (CJK) and dead keys on each platform, macOS included.
- **10.7 Cutover ✅ (2026-11-22, done ahead of 10.4–10.6 at the owner's request):**
  - Deleted: the Floem app (old `lapce-app`, ~50k lines), `spikes/` (~20k lines), and the tests that compared against them (`tests/verbatim.rs`, `tests/config_parity.rs`, the theme-key half of `tests/parity.rs`, the upstream parse comparison in `phase4.rs`; `floem-gpui`'s `text_shim_diff.rs` / `text_shim_perf.rs` against Floem's cosmic-text layout).
  - `lapce-gpui` is now `lapce-app` (crate `lapce_app`); its binary is `src/bin/lapce.rs` → `lapce`, same layout as before, so the Makefile, CI (`--features lapce-app/portable`), Dockerfiles and `lapce.spec` (`--package lapce-app`) are unchanged.
  - Root `Cargo.toml`: Floem workspace dependency, the `[patch."…/floem"]` editor-core patch and the `dpi` (winit) patch removed. `Cargo.lock`: 103 packages gone (Floem, winit, vello, wgpu-for-Floem, muda, rfd, …), none added or bumped. `wgpu` remains only as GPUI's Linux / web renderer.
  - Still from Floem's repo, on purpose: `floem_reactive` (Lapce's signals, decision D21) and the vendored `lapce-editor-core` (package name still `floem-editor-core`). `floem-gpui` is this repo's own GPUI code (imported as `floem` so Lapce's data code compiled unchanged); renaming it and the editor core is cosmetic.
  - Snapshot command is now `LAPCE_GPUI_SNAPSHOT=out.png cargo run --bin lapce --features lapce-app/visual-tests`.
  - Comments that cite `lapce-app/src/...` refer to the upstream Floem app (in git history and on `main`).
  - For 10.6: Docker builds use `--no-default-features`, which turns off `serde` (needed by `floem-gpui`'s engine types in settings) and `runtime-shaders`; check those builds compile.
- **6.3 Main split ✅ (2026-11-21, first pass):**
  - `ui/split.rs` `SplitView` per `SplitData` node: children laid out with `flex_grow(size)`/`flex_basis(0)`, Lapce's 1px borders and 4px drag handles (`split_resize_border` math verbatim).
  - Floem `on_resize`/`on_move` → each child's rect relative to the split and its window origin are written to `EditorTabData` (`editor_tab_update_layout`) or `SplitData`, only on change, so Lapce's split commands see real geometry.
  - `ui/editor_tab.rs` `EditorTabView` per editor tab: header (labels from `view_info` memos), content (gutter + editor), pointer-down → `Focus::Workbench` + `FocusEditorTab`, focus-follows-state, and Floem's `on_cleanup` for editors, tabs and splits.
  - `tests/splits.rs`: `split_vertical` gives equal halves side by side, and a 100px border drag resizes by exactly 100px.
  - Not yet: drag-and-drop of tabs between splits (6.4).
  - **Then:** Lapce's editor view and gutter (5.5/5.6 Lapce level) on the GPUI element.

- **5.1 Port Floem's editor engine:** bring `floem/src/views/editor/{mod,visual_line,text,text_document,phantom_text,layout,movement,actions,gutter,listener,keypress}` in-tree as `lapce-gpui/src/editor_engine/`, with the UI types removed.
- **5.2 Text layout abstraction:** replace cosmic-text `TextLayout` with a `LapceTextLayout` shim over GPUI `shape_text` that mirrors the exact Floem API the engine calls (`set_text`, `lines`, `layout_runs`, `hit_point`, `hit_position`, `size`; see `gpui-research/api-map.md` §6). Must support per-range color, weight and italic (`TextRun`), font fallback, hit-testing, wrap at width or column (`WrapStyle`), and Floem's vertical centering. **GPUI has no tab stops: shape `\t` as a space and widen it to the next tab stop (cosmic-text's rule), no offset map needed. Proven in spike S2 (`spikes/s02-editor`).**
- **5.3 `Lines` / visual-line cache:** keep the algorithm in `visual_line.rs` (VLine, RVLine, `ConfigId` invalidation, layout cache keyed by line + font config). Plug in the new `LineLayout`.
- **5.4 Phantom text and decorations:** inlay hints, error lens, inline completion ghost text, preedit (IME) text, completion lens, folded ranges, all via `PhantomTextLine`.
- **5.5 `EditorElement` (custom `gpui::Element`):** `request_layout`, `prepaint` (compute `ScreenLines` for the viewport), `paint`:
  - background, current-line highlight, selections (multi-cursor), cursors (block/bar/underline per mode, blink), bracket highlights, indent guides, whitespace rendering (`RenderWhitespace`), sticky headers, diagnostics squiggles, document highlights, find-match highlights, scroll-beyond-last-line, code lens rows, diff sections (`DiffSection`).
- **5.6 Gutter element:** line numbers (absolute and relative), fold markers, code-action lightbulb, git diff markers, breakpoints. Port `editor/gutter.rs`.
- **5.7 Scrolling:** custom scroll state (pixel offset, smooth scroll, `scroll_to_cursor`, center/top commands, scrollbar painting, minimap if enabled). GPUI `ScrollHandle` can't drive virtualized lines alone, so the element owns its scroll offset.
- **5.8 Mouse in editor:** click, drag-select, word/line select, alt-click multi-cursor, ctrl-click go-to-definition, hover delay → hover request, drag gutter.
- **5.9 IME:** implement `gpui::EntityInputHandler` (`text_for_range`, `selected_text_range`, `marked_text_range`, `replace_text_in_range`, `replace_and_mark_text_in_range`, `bounds_for_range`) and register it in `paint` via `window.handle_input`. `prefers_ime_for_printable_keys` returns false in vim Normal/Visual so a CJK IME doesn't swallow `j`/`k` (gap G5).
- **5.10 `Doc` integration:** `doc.rs` (2.4k LOC) becomes an `Entity<Doc>`: buffer, syntax/semantic styles, diagnostics, inlay hints, find results, history (`history.rs`), autosave. It emits `DocEvent`s and editors subscribe.
- **5.11 `EditorData` (3.9k LOC) logic:** keep it nearly verbatim (commands, LSP requests, completion trigger, snippets, rename, code actions, go-to, format-on-save). Swap signal access for `&mut self` + `cx`.
- **5.12 Modal editing:** vim normal/insert/visual and motion mode, cursor shapes, and `MotionModeCommand` via the existing core.
- **5.13 Benchmarks:** port `benches/visual_line.rs` and add a 100k-line file scroll benchmark. Target 120 fps scroll.

**Exit:** open, edit, save, undo/redo, multi-cursor, vim, wrap, IME, inlay hints and diagnostics all work in a single-editor window.

## Phase 6: Workbench layout (split, tabs, panels, title, status) ✅ (2026-11-21, branch `gpui/phase-1`)
- **6.1 Window chrome:** `title.rs` (533 LOC): custom titlebar, traffic lights inset on macOS (`TitlebarOptions`), Windows/Linux window controls, `drag_window_area` (`window.start_window_move`), resize edges (`drag_resize_window_area` → `window.start_window_resize` on Linux/Windows), menu button, workspace name, remote indicator, update badge.
- **6.2 Workspace tabs:** multiple `WindowTab`s per window (`workspace_tab_header`) with switching, closing and reordering.
- **6.3 Main split:** `main_split.rs` (3.1k LOC) as a recursive split tree (`SplitData` with `SplitContent::{EditorTab, Split}`), resizable borders, split/move/close/exchange commands, focus navigation.
- **6.4 Editor tabs:** `editor_tab.rs` + `editor_tab_header` / `editor_tab_content`: tab strip with icons, dirty dot, close button, overflow scroll, drag-and-drop reorder and drag tab to split (GPUI `.on_drag` / `.on_drop`), preview tabs, pinned/confirmed state, secondary-click menu.
- **6.5 Tab children:** `EditorTabChild::{Editor, DiffEditor, Settings, ThemeColorSettings, Keymap, Volt}` all render.
- **6.6 Panels framework:** `panel/{data,kind,position,style,view}.rs`: left/right/bottom containers, panel picker icons, drag panel icon between containers, maximize, show/hide, size persistence.
- **6.7 Status bar:** `status.rs`: mode, git branch, diagnostics count, progress messages, LSP status, cursor position, line ending, language picker, indent, encoding, panel toggles.
- **6.8 Layout persistence:** `db.rs` restore of window size/position, splits, open files, scroll offsets (`EditorInfo`) and panel state.

**Exit:** the full workbench shell with real editors in splits and tabs. Restart restores the layout.

## Phase 7: Overlays and editor-adjacent popups ✅ (2026-11-21, branch `gpui/phase-1`)
- **7.1 Palette** (`palette.rs` 1.8k LOC + `app.rs` palette_*): all `PaletteKind`s (files, commands, workspace symbols, document symbols, line, global search, workspaces, reference, themes, icon themes, languages, line endings, SSH host, run & debug, color theme, keymap, language). Input, fuzzy highlight, preview editor, `uniform_list`, keyboard navigation.
- **7.2 Completion popup:** kind icons, detail, documentation side panel, positioning at the cursor (`anchored`), filter on typing.
- **7.3 Hover:** markdown rendering (`markdown.rs` → `StyledText` with code-block highlighting), scrollable, positioned at the hovered word.
- **7.4 Code actions menu, rename box, signature help, inline completion UI, find/replace widget** (`find.rs`): regex, case, whole-word, and replace-all toggles.
- **7.5 Alerts and dialogs:** `alert.rs` (unsaved-changes confirm), `about.rs`, window messages (`window_message_view`), notifications/toasts.
- **7.6 Text input widget:** `InputEditor` (local editor state on `floem_editor_core` + ported keymaps) + single-line `InputElement`, as proven in spike S6. Covers all 12 `TextInputBuilder` call sites (placeholder, value, focus, key_focus composites, blur-commit). Use the D16 `RefCell` adapter for `KeyPressFocus`; check `window.is_window_active()` in blur handlers (G31).
- **7.7 Native dialogs:** keep `rfd` or use `cx.prompt_for_paths` / `prompt_for_new_path` for open folder, open file and save as.

**Exit:** every overlay reachable from keymaps works and dismisses correctly (Esc, click-outside, focus loss).

## Phase 8: Panels ✅ (2026-11-22, branch `gpui/phase-1`; 8.8 → Phase 9)
Port each one. Data logic is kept, the view is rewritten.
- **8.1 File explorer** (`file_explorer/*`, 1.3k): lazy tree with `uniform_list` over a flattened tree, expand/collapse, inline rename/new-file input, drag-drop move, context menu, git status coloring, reveal-in-explorer, open editors section.
- **8.2 Global search** (`global_search*`): input + options, grouped results, match highlighting, click to open.
- **8.3 Source control** (`source_control*`): commit message editor, changed files list, diff open, discard/stage, branch switching.
- **8.4 Problems panel**: grouped diagnostics with severity icons and related info.
- **8.5 Document symbols, references, implementations, call hierarchy:** trees with expand and jump.
- **8.6 Plugins panel** (`plugin_view.rs`, `plugin.rs` 1k): installed and marketplace lists, search, install/uninstall/enable/disable, icons from the registry (`img()` with remote URI), Volt detail page (markdown readme).
- **8.7 Debug panel** (`debug_view.rs` 763 + `debug.rs`): run configs, call stack, variables tree (lazy), breakpoints list, controls (continue/step/stop).
- **8.8 Terminal panel:** see Phase 9.

**Exit:** each panel matches the Floem version feature for feature (checklist per file).

## Phase 9: Terminal, settings, keymap editor, multi-window ✅ (2026-11-22, branch `gpui/phase-1`)
- **9.1 Terminal element:** `terminal/view.rs` (custom View, 799 LOC) becomes a `TerminalElement`: grid rendering from `alacritty_terminal` with batched `TextRun`s per row, cell backgrounds, cursor shapes, selection, URL detection and ctrl-click (`web_link.rs`), bold/italic/dim, wide chars, IME input, scrollback, mouse reporting modes, and bracketed paste. **Proven in spike S7 (D17):** row-shaped grid with per-cell glyph placement (about 1.1ms/frame), 8ms per-frame parse budget (60Hz during a 50MB flood). Test single cell-flag bits (`DIM_BOLD == DIM|BOLD`). Decide G32 (ship italic/undercurl/DECCKM/mouse reporting/IME, which Lapce lacks today).
- **9.2 Terminal panel:** tabs, split terminals, profiles, run/debug task terminals (`run.toml`), kill/restart, title updates.
- **9.3 Settings UI** (`settings.rs` 1.4k): sectioned and searchable settings from `structdesc`, typed inputs (bool/number/string/enum dropdown), live write-back to `settings.toml`, theme color editor (`ThemeColorSettings`).
- **9.4 Keymap editor** (`keymap.rs` 562): table, filter, record shortcut, conflict display.
- **9.5 Multi-window:** `new_window` / `close_window` / focus (`app.rs` launch, `WindowData`), open from CLI (`try_open_in_existing_process` local socket), drag a workspace to a new window, quit flow with unsaved-changes prompts.
- **9.6 Remote:** SSH/WSL connection UI, remote indicator, reconnect.
- **9.7 Updater UI:** `update.rs` check, download and restart prompt.

**Exit:** all secondary surfaces work and multiple windows behave correctly.

## Phase 10: Parity hardening, performance, cutover
- **10.1 Parity checklist:** generate it from the code. Every `LapceWorkbenchCommand` / `FocusCommand` / `EditCommand` variant, every `PaletteKind`, every `PanelKind`, every setting key, and every color-theme key gets a ✅ in the GPUI app. Automate with a test that iterates `strum::IntoEnumIterator` and asserts a handler exists.
- **10.2 Visual parity:** screenshot both apps on fixed fixtures (light/dark, every panel) and compare.
- **10.3 Platform matrix:** macOS (Metal), Linux X11 and Wayland (GPUI's Vulkan/blade renderer), Windows (DirectX). Check HiDPI, fractional scaling, IME (CJK) per platform, and dead keys.
- **10.4 Performance:** startup time, 100k-line file scroll, large-workspace file tree, terminal `cat` of a large file, memory. Profile with Tracy (`tracing` already present).
- **10.5 Accessibility and polish:** focus rings, keyboard-only navigation, animation (cursor blink, smooth scroll), drag feedback.
- **10.6 Packaging:** update `lapce.spec`, `docker-bake.hcl`, `extra/macos` bundle, Windows resource (`build.rs`, winresource), Linux desktop files, Makefile targets.
- **10.7 Cutover:** rename `lapce-gpui` → `lapce-app`, delete Floem deps from `Cargo.toml`, remove the `dpi`/winit patch, update docs and CHANGELOG.

---

## File-by-file rewrite map (lapce-app → lapce-gpui)

| Kind | Files |
|---|---|
| **Keep verbatim** (pure logic) | `command.rs`, `keypress/{condition,loader,keymap}.rs`, `config/{core,editor,terminal,ui,color_theme,icon_theme,watcher}.rs`, `db.rs`, `snippet.rs`, `lsp.rs`, `workspace.rs`, `update.rs` (logic), `proxy/{remote,ssh,wsl}.rs`, `app/{grammars,logging}.rs`, `tracing.rs`, `markdown.rs` (parse part), `history.rs` |
| **Re-plumb** (signals → entity fields, logic kept) | `window_tab.rs`, `main_split.rs`, `editor.rs`, `doc.rs`, `editor_tab.rs`, `palette.rs`, `completion.rs`, `code_action.rs`, `rename.rs`, `find.rs`, `hover.rs`, `inline_completion.rs`, `global_search.rs`, `source_control.rs`, `plugin.rs`, `debug.rs`, `file_explorer/data.rs`, `panel/data.rs`, `terminal/{data,tab,panel,event,raw}.rs`, `keypress.rs`, `proxy.rs`, `config.rs`, `window.rs`, `alert.rs`, `code_lens.rs`, `editor/{diff,location}.rs` |
| **Rewrite** (views/elements) | `app.rs` (view half, ~3.5k LOC), `title.rs`, `status.rs`, `about.rs`, `settings.rs` (view half), `keymap.rs` (view half), `text_input.rs`, `focus_text.rs`, `wave.rs`, `text_area.rs`, `web_link.rs`, `editor/view.rs`, `editor/gutter.rs`, `terminal/view.rs`, `file_explorer/view.rs`, all `panel/*_view.rs` + `panel/view.rs` + `panel/style.rs`, `config/{color,icon,svg}.rs` (GPUI types) |
| **Port from Floem upstream** | `floem/src/views/editor/*` (~11k) → `editor_engine/`, `floem/editor-core` (~8.8k) → `lapce-editor-core` crate |

## Effort estimate (one experienced Rust dev)
| Phase | Weeks |
|---|---|
| 1 Foundation | 1 |
| 2 State architecture | 2–3 |
| 3 Design system | 2 |
| 4 Input/keymaps | 1–2 |
| 5 Editor engine | 6–8 |
| 6 Workbench | 3 |
| 7 Overlays | 3 |
| 8 Panels | 3–4 |
| 9 Terminal/settings/windows | 3 |
| 10 Hardening/cutover | 2–3 |
| **Total** | **~26–32 weeks** |

## Biggest risks
1. **Reactive → entity model:** 430 signals plus effects form an implicit dependency graph. Converting it wholesale will miss update paths. Convert one `*Data` at a time using the Phase 2 recipe and add a test per converted effect.
2. **Editor text layout:** cosmic-text and GPUI shaping differ (wrap, tab handling, hit-testing). Isolate it behind `LineLayout` (5.2) so only one file deals with it.
3. **GPUI API churn:** GPUI is not API-stable. Pin it and upgrade in dedicated PRs.
4. **Linux/Windows:** GPUI support there is newer than on macOS. Test early (Phase 1 CI on all 3 OSes).
5. **GPL contamination:** never paste code from Zed's `editor`/`terminal_view`/`workspace`.
