# Spikes: the research gate

A spike is a small, throwaway GPUI program in `spikes/sNN-*` (standalone cargo workspace, same pinned deps as `spikes/s00-hello`). Each one retires one or more **H/M** risks from gaps-and-risks.md **before** the real port touches that area.

**Rule:** Phase N may not start until every spike it depends on is ✅. If a spike fails, the plan is changed *now* (record it in the README decision log), not in Phase 10.

| Spike | Proves | Retires | Blocks phase | Status |
|---|---|---|---|---|
| S0 | Stack builds and runs on macOS dev machine | G18 (mac) | 1 | ✅ `spikes/s00-hello` |
| S1 | Entity/notify pattern at Lapce scale | G2, G16 | 2 | ✅ `spikes/s01-state` (5 experiments + 4 real-window benches) |
| S2 | Editor text layout shim + tabs + scroll | G1, G6, G10, G11, G21 | 5 | ✅ `spikes/s02-editor` (see its README) |
| S3 | Icons: monochrome + color + runtime-loaded | G3, G4 | 3 | ✅ `spikes/s03-icons` (42/42 pixel checks) |
| S4 | IME + modal keys | G5 | 4 | ◐ `spikes/s04-ime`: automated 13/13 ✅; manual real-IME checklist pending (README) |
| S5 | Lapce keymap engine on GPUI + menus via one action | G7, G8 | 4 | ✅ `spikes/s05-keymap` (828-run differential vs original engine, 0 diffs) |
| S6 | `LapceInput` single-line input on the editor engine | G12 | 7 | ✅ `spikes/s06-input` (10/10 + visual; all 12 call sites mapped) |
| S7 | Terminal grid rendering perf | G13 | 9 | ✅ `spikes/s07-terminal` (9 unit + 7 pixel checks; 50MB flood at 60Hz); interactive checklist pending |
| S8 | Markdown → StyledText with code highlighting | G14 | 7 | ✅ `spikes/s08-markdown` (10 unit + 25 window checks, dark + light; real `markdown.rs` + lapce-core highlighting) |
| S9 | Multi-window + local-socket open-in-existing-process | G22 | 9 | ✅ `spikes/s09-windows` (6 GPUI tests + scripted OS check on real lapce-gpui code); Lapce has no quit prompt, so parity by default and opt-in prompt proven; Dock-click checklist pending |
| S10 | Linux (X11 + Wayland) & Windows: build, CSD resize, titlebar | G9, G18 | 1/6 | ☐ |

---

## S1: Entities at scale
Build: a root `Workspace` entity holding a `FileTree` entity (100k flattened rows, `uniform_list`) and a `Palette` entity (fuzzy filter with `nucleo` over 100k items, typing updates).
Pass when:
- typing in the palette re-renders only the palette (log render counts per entity)
- tree scroll ≥ 120 fps on 100k rows (use GPUI profiler / frame timing)
- the `mutate(cx, |this| ..)` helper (always notifies) is ergonomic, so write the Phase 2 recipe from this code
- `ui.scale` 0.8/1.0/1.5 via `set_rem_size` scales everything

## S2: Editor engine core (largest spike, ~1 week)
Copy `floem/src/views/editor/visual_line.rs` + `phantom_text.rs` + `layout.rs` into the spike; implement `LapceTextLayout` (api-map.md §6) on GPUI `shape_text`; minimal `EditorElement` that paints visible lines of a `lapce-xi-rope` buffer.
Fixtures: `fixtures/tabs.rs` (mixed tabs/spaces), `fixtures/long_lines.txt` (wrap), `fixtures/unicode.txt` (CJK, emoji, combining marks, Arabic), a 100k-line file.
Pass when:
- tab expansion: cursor x and click hit-test land on correct buffer offsets for `tab_width` 2/4/8 (unit tests comparing offsets)
- wrap by width and by column match Floem's `Lines` output for the same text (golden test: run Floem's `visual_line` tests unchanged against the shim; `lapce-app/benches/visual_line.rs` ported)
- baseline/centering pixel-matches Floem within 1px (screenshot of both apps on same fixture)
- custom scroll: wheel/trackpad, scrollbar drag, `scroll_beyond_last_line`, 100k lines ≥ 120 fps
- inlay-hint phantom text shifts cursor positions correctly
- record: how RTL renders (accept/document)

## S3: Icons
Pass when: a codicon tinted via `svg().text_color()`, a multi-color icon-theme SVG via `img()`, and an SVG loaded from a runtime directory (simulating a plugin icon theme) all render; switching the icon theme at runtime updates them.

## S4: IME and modal input
Element implementing `EntityInputHandler` with a `mode: Normal | Insert` flag.
Pass when (macOS with Japanese + Pinyin IME, Linux with fcitx/ibus later in S10):
- Insert: `ni` → `に`, preedit underline shows at cursor, candidate window positioned via `bounds_for_range`
- Normal: `j`/`k` move (not composed); `jj` chord works
- dead keys (`option+e e` → `é`) work in Insert
- Cmd/Ctrl shortcuts never reach the IME

## S5: Keymaps and menus
Embed `lapce-app/src/keypress/{key,press,keymap,loader,condition}.rs` + `defaults/keymaps-*.toml`.
Pass when:
- a test iterates **all 270 default bindings** (inventory/03), synthesizes `Keystroke`s, and gets the same command id as the Floem engine under the same `when`/mode
- multi-chord (`ctrl+k ctrl+s`) and user `keymaps.toml` override work
- a native context menu (`NativeMenu`) and the macOS app menu dispatch `RunLapceCommand { cmd }` into the engine

## S6: LapceInput
Single-line input built on S2's engine + S5 keymaps: selection, word movement, clipboard, IME, placeholder, vim off/on.
Pass when it can replace every `text_input(..)` call site listed in inventory/05.

## S7: Terminal
`alacritty_terminal` + grid `Element`. Run `cat` on a 50 MB file, `htop`, `vim`, a 256-color/truecolor test, and a wide-char (CJK) test.
Pass when: no dropped frames on idle, ≤ 1 frame lag on `cat`, correct colors/bold/italic/underline/cursor shapes, selection + copy, mouse reporting in `htop`.

## S8: Markdown
Feed `markdown.rs` output (hover from rust-analyzer, a plugin README) into `StyledText`.
Pass when: headings, bold/italic, inline code, links (clickable), lists, and fenced code with syntax colors render; long hover scrolls.

**Result (2026-11-21): PASS.** `spikes/s08-markdown` runs:
- Lapce's `markdown.rs`, copied with three marked additions
- the `floem-gpui` text shim, as a path dependency
- `lapce-core` `Syntax`, with the user's installed grammars

It has 10/10 run-mapping tests and 25/25 window checks in both themes: pixel colors for rust/toml/bash fences, heading ink ratio 1.96, bold ink, real italic slant, monospace advances, link underline, a synthetic click calling back with the URL, and wheel scroll to the end of both panels.

Key findings:
- GPUI `TextRun` has no font size, so each shim line becomes its own `InteractiveText` with its own `text_size`.
- Lapce never stored link targets. The port changes `MarkdownContent::Text(TextLayout, Vec<MarkdownLink>)`.
- Lapce emits no list markers. The spike adds them as NEW; recommend shipping them.

Recipe in the spike README.

## S9: Multi-window lifecycle
Pass when: two windows each with two workspace tabs; closing the last window keeps the process on macOS (like Floem today); `lapce <path>` from a second process opens in the running instance via the local socket; quit with unsaved changes prompts once per dirty doc (or mirrors upstream exactly).

**Result (2026-11-21): PASS.** `spikes/s09-windows` drives the real port: `lapce-gpui` is a read-only path dependency (`AppData`, `WindowData`, `WindowTabData`, `LapceDb`, the socket functions, `ui::app`, and `LapceWindow` unchanged as each window's content). The spike adds only what the shell lacks.

The run happens on a temp HOME. The binary refuses any HOME outside /tmp, so it never touches the real Lapce socket or session.

Evidence:
- 6/6 GPUI test-platform tests:
  - 2 windows × 2 workspace tabs: header click, next/previous/new/close tab, title
  - close window and last window: session written, nothing quits; reopen; menu actions with 0 windows
  - socket: file → active window's active tab, folder → new tab
  - quit parity
  - opt-in prompt: exactly one per dirty doc, in its own window and tab; Cancel aborts; Save writes
  - session restore of 2×2 with active tabs
- `scripts/os_check.sh`: a real app process, plus real second processes that exit 0 in about 0.02 s after forwarding. Checked from outside:
  - the process is alive with 0 windows
  - the Dock's `applicationShouldHandleReopen:` sent to the real `NSApp.delegate` opens a window
  - Quit via the menu action exits 0 with the session saved

Key findings:
- **Upstream Lapce never prompts on quit, window close or workspace-tab close.** `Quit => floem::quit_app()`, and unsaved edits are dropped (`insert_unsaved_buffer` is commented out). The only "save changes?" alert is when closing one editor-tab child. The default stays at parity. Recommendation: ship the proven per-doc prompt as NEW (plan 9.5 lists it).
- GPUI's macOS delegate has no `applicationShouldTerminate:` (Floem/winit has none either). A Dock › Quit or logout can't be cancelled, so a prompt covers only the in-app Quit.
- With 0 windows (normal on macOS), menu actions have no window to go to. The fix is an app-level `cx.on_action` fallback.
- Lapce silently drops `lapce <file>` when no window is open. The fix (NEW) opens a window for it.
- Workspace tabs added after the window opens need their Floem view id bound. The workspace-tab header and title must live in `LapceWindow` itself, because Lapce's own `NewWindow` goes through `ui::app::new_window`.

Exact edits for `ui/window.rs` and `ui/app.rs` are in the spike README's "Phase 9 recipe".

## S10: Other platforms
CI matrix (GitHub Actions): `ubuntu-latest` (X11 + Wayland features), `windows-latest`, `macos-latest` (with Xcode, no `runtime_shaders`). Build `s00-hello` + `s02-editor`.
Pass when: builds green; on Linux, client-side decorations resize from all 8 edges and move by titlebar drag; macOS traffic lights positioned with `custom_titlebar`.


## S11: Floem's reactive runtime under GPUI views (2026-11-21) — PASS

**Question:** can the editor stack keep its signal-based model (`floem_reactive`) while GPUI does the rendering, with exact re-render targeting, async results from other threads, timers, and Floem's cancellation semantics?

**Built:** `lapce-gpui/src/reactive.rs`, which has three parts:
- `ViewTracker`: a per-view `create_tracker` that queues the entity's `EntityId` on change; one foreground task flushes it with `cx.notify(id)`.
- `create_ext_action`: a per-app queue plus a waker; the action runs on the main thread in a child scope.
- `exec_after`/`TimerToken`: on GPUI's executor.

**Results** (`tests/reactive_bridge.rs`, 8 tests):

| Check | Result |
|---|---|
| Only views that read a changed signal re-render (cached and uncached); a batch of changes gives one render | ✅ |
| Dependencies are re-tracked every render (start/stop reading a signal) | ✅ |
| A signal set while another entity is mid-update reaches the right view | ✅ |
| `create_ext_action` from a background thread runs on the main thread | ✅ |
| Disposing the scope before the result arrives cancels the action (Floem semantics; Lapce relies on it when an editor closes during an LSP request) | ✅ (found and fixed during the spike) |
| `exec_after` fires after the delay; `cancel` stops it | ✅ |
| Tracking cost | 2,000 signal reads/render: 0.24 ms release |

**Found:** a process-global ext-action queue would let two GPUI apps in one process (parallel tests) drain each other's jobs. The queue is per app.
