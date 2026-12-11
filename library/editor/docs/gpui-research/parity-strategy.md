# Parity strategy: how "nothing missed" is enforced

Memory and manual QA miss things. Every guarantee below is either **generated from source** or **checked by a test**.

## Layer 1: Generated inventories (static surface)
`python3 docs/gpui-research/gen_inventory.py` → `inventory/01..07`. Re-run after every rebase on upstream Lapce; a diff in the inventory = new feature to port.

| Inventory | Becomes this automated check in `lapce-gpui` |
|---|---|
| 01 commands/kinds | `#[test] every_command_has_handler`: iterate `LapceWorkbenchCommand::iter()` etc. (strum) and assert the GPUI dispatcher returns `Handled` (no `unimplemented!`) |
| 01 `PaletteKind`, `PanelKind`, `EditorTabChild`, `Focus` | exhaustive `match` in the GPUI render code (no `_ =>` arm allowed; enforce with `#[deny(clippy::wildcard_enum_match_arm)]` in those modules) |
| 02 settings | `#[test] every_setting_is_read`: for each key, change it in a test config and assert an observable change (render count or state). Settings UI test: every key appears in the settings view |
| 02 theme keys / `LapceColor` | `#[test] every_color_used`: grep-free, since the theme bridge records accessed keys during a full-UI render in a `VisualTestContext`; diff against the 163 keys |
| 03 keybindings | S5 test promoted to permanent test: all 270 default bindings resolve identically |
| 04 menus | snapshot test of built menu trees (labels + command ids) vs the Floem app's menu definitions |
| 05 views | each of the 104 view fns + 6 custom views gets a counterpart tracked in the checklist; `VisualTestContext` smoke test renders each surface |
| 06 reactive graph | for each of the 69 effects: a test that performs the *writer* action and asserts the *dependent* UI updated (this is what catches missing `cx.notify()`/`observe`) |
| 07 Floem symbols | at cutover, `cargo tree -i floem` must be empty |

## Layer 2: Behavior capture (dynamic surface, before porting each area)
Inventories don't capture *behavior* (timings, edge cases, focus rules). Before porting an area, the owner writes a short **behavior spec** in `docs/gpui-research/behavior/<area>.md` by reading the Floem code **and** exercising the running app (`cargo run --bin lapce`):
- every event handler in that area's files (inventory/05 "EventListener kinds" column) → what it does
- focus rules (what gets focus after open/close/escape)
- keyboard navigation inside the surface
- empty/loading/error states
- persistence (what `db.rs` saves for it)
- reference screenshots, light + dark

Areas (one spec each): editor, gutter, editor tabs, split, palette (per kind), completion, hover, signature, code actions, rename, find/replace, file explorer, global search, source control, problems, symbols, references/implementations/call hierarchy, plugins, debug, terminal, settings, keymap editor, title bar, status bar, alerts/about/messages, window/workspace tabs.

## Layer 3: Visual regression
Fixed fixture workspace (`fixtures/workspace/`) + fixed window size + both themes. Capture screenshots of each surface from the Floem app (baseline) and the GPUI app; diff with a tolerance. Run per PR for converted surfaces.

**Capture mechanism (proven in S2):** build with gpui `test-support` and call `window.render_to_image()` two or three frames after the state is set. It renders the real Metal frame to an `RgbaImage` offscreen (no screen-recording permission, works in CI). See `spikes/s02-editor --features snapshot`. The Floem baseline still needs a screen capture of the old app (one-time, manual or via `screencapture` on a machine with permission).

## Layer 4: Logic stays the same code
The less logic is rewritten, the less can drift:
- `lapce-core`, `lapce-rpc`, `lapce-proxy`: untouched (only the import path for editor-core changes)
- `*Data` logic: moved verbatim; only state access changes (signal → field + `cx`). Review diffs with `--word-diff` to confirm only plumbing changed
- Floem editor engine: ported with its own unit tests kept and run

## Definition of done per phase
1. All inventory rows for that phase ticked
2. Behavior specs for its areas written and passing (manual checklist → automated where possible)
3. Visual diff within tolerance
4. No new `TODO(gpui)` left in the phase's files (`rg "TODO\(gpui\)"` must be empty)

Phase 10 then only aggregates: run all of the above on all three OSes. No new discovery should happen there.
