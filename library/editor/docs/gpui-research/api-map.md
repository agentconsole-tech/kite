# Floem → GPUI API map

Every GPUI symbol below was located in `gpui-pre 0.3.12` source (file:line given where useful).
Column "Lapce usage" is measured in `lapce-app/src`. ✅ = direct equivalent, 🟡 = equivalent with a behavior difference (see gaps-and-risks.md), 🔴 = must be built.

## 1. Application, windows, platform

| Floem | Lapce usage | GPUI | Status |
|---|---|---|---|
| `floem::Application::new().window(..).run()` | `app.rs` `launch()` | `gpui_platform::application().run(\|cx\| cx.open_window(opts, \|w, cx\| cx.new(..)))` | ✅ |
| `new_window(.., WindowConfig)` | 6 | `cx.open_window(WindowOptions { window_bounds, titlebar, window_decorations, .. })` | ✅ |
| `close_window(id)` | ✓ | `window.remove_window()` | ✅ |
| `quit_app()` | ✓ | `cx.quit()` + `cx.on_app_quit` | ✅ |
| `action::set_window_maximized`, `minimize_window` | ✓ | `window.zoom_window()`, `window.minimize_window()` | ✅ |
| `action::focus_window` | ✓ | `window.activate_window()` | ✅ |
| `drag_window_area` | 5 | `.window_control_area(WindowControlArea::Drag)` or `window.start_window_move()` (`window.rs:3237`) | ✅ |
| `drag_resize_window_area(ResizeDirection)` | 12 | `window.start_window_resize(ResizeEdge)` (`window.rs:2721`) + `WindowDecorations::Client` | 🟡 Linux-only effect; macOS/Windows use OS frame |
| custom titlebar (`core.custom_titlebar`) | `title.rs` | `TitlebarOptions { appears_transparent, traffic_light_position }`; `gpui_component::TitleBar` | ✅ |
| window title / edited dot | ✓ | `window.set_window_title`, `window.set_window_edited` | ✅ |
| native app menu (`window_menu`) | 15 `Menu::new` | `cx.set_menus(Vec<Menu>)` (`app.rs:2902`) with `MenuItem::action` | ✅ |
| context menus via `muda` (native on macOS/Windows) | 12 triggers | `gpui_component::native_menu::NativeMenu` (macOS/Windows native, fallback popup elsewhere) or `menu::ContextMenu`/`PopupMenu` | 🟡 items must be GPUI `Action`s |
| file dialogs (`rfd` via `floem::action::open_file/save_as`) | 18 | `cx.prompt_for_paths(PathPromptOptions)`, `cx.prompt_for_new_path(dir, name)` | ✅ (or keep `rfd`) |
| alert/confirm dialogs | `alert.rs` (custom) | keep custom in-window dialog, or `window.prompt(level, msg, detail, buttons)` (`window.rs:6959`) | ✅ |
| open file from OS ("Open with Lapce") | `listen_local_socket` | keep the socket; also `cx.on_open_urls` | ✅ |
| clipboard `SystemClipboard` | 28 | `cx.write_to_clipboard(ClipboardItem)`, `cx.read_from_clipboard()` | ✅ |
| open URL / reveal in Finder | ✓ | `cx.open_url`, `cx.reveal_path` | ✅ |
| dock menu | — | `set_dock_menu` | ✅ (new capability) |

## 2. Reactivity → entities

| Floem (`floem::reactive`) | Count | GPUI | Notes |
|---|---|---|---|
| `RwSignal<T>` field in `*Data` | 430 | plain field in `Entity<T>` | 41 signal-bearing structs → see inventory/06 |
| `signal.get()` / `.with()` in view closure | many | read in `Render::render` via `self.x` or `entity.read(cx).x` | whole view re-renders on `cx.notify()` |
| `signal.set()` / `.update()` | many | `entity.update(cx, \|this, cx\| { ..; cx.notify() })` | **must call `cx.notify()`**, the #1 source of "UI didn't update" bugs |
| `create_memo` | 50 | cached field recomputed in the mutating method, or computed in `render` | |
| `create_effect` | 69 | `cx.observe(&entity, ..)` / `cx.subscribe(&entity, ..)` / direct method call from the writer | keep the returned `Subscription` alive in the struct |
| `Scope`, `scope.dispose()` | 131 | entity lifetime; drop `Subscription`s | |
| `create_ext_action(cx, closure)` | 69 | `cx.spawn(async move \|this, cx\| { let r = bg.await; this.update(cx, ..) })` | |
| `create_signal_from_channel` | 10 | `cx.spawn` loop over `smol::channel::Receiver` / `futures::channel::mpsc` | proxy notifications |
| `provide_context` / `use_context` | 2 / 27 | `impl Global for T` + `cx.set_global` / `cx.global::<T>()`, or pass `Entity` handles | |
| `batch(..)` | 10 | not needed: notifications coalesce per frame | |
| `Trigger` | — | `cx.notify()` / `EventEmitter` | |

## 3. Views and layout

| Floem view | Count | GPUI | Status |
|---|---|---|---|
| `stack`, `h_stack`, `v_stack`, `container` | 140 / 1 / — / 116 | `div().flex()/.flex_row()/.flex_col()` | ✅ |
| `label(move \|\| ..)`, `text(..)` | 85 / 88 | `div().child(SharedString)`, `StyledText` | ✅ |
| `rich_text` | 3 | `StyledText::new(text).with_runs(..)` / `.with_highlights(..)` | ✅ |
| `svg(move \|\| svg_string)` | 51 | tinted: `svg().data(bytes).text_color(c)`; full-color: exact-size `img(ImageSource::Custom)` (see D11) | ✅ verified S3 |
| `img(move \|\| bytes)` | 6 | `img(ImageSource::Image(Arc<Image>))` from bytes | ✅ |
| `empty()` | 60 | `div()` | ✅ |
| `scroll(..)` | 38 | `.id(..).overflow_y_scroll()` + `ScrollHandle`; `gpui_component::scroll::Scrollbar` | ✅ |
| `clip` | 8 | `.overflow_hidden()` | ✅ |
| `dyn_stack(each, key, view)` | 38 | `.children(iter.map(..))` (keyed by element `id`) | ✅ |
| `dyn_container` | 3 | `match` inside `render` | ✅ |
| `virtual_stack` | 13 | `uniform_list(id, count, \|range, w, cx\| ..)` (fixed height) / `list(ListState)` (variable) | ✅ |
| `tab(active, items, ..)` | 4 | render only the active child; `gpui_component::tab::TabBar` for headers | ✅ |
| `checkbox` | 4 | `gpui_component::checkbox::Checkbox` | ✅ |
| `tooltip` | 2 + `tooltip_label` helper | `.tooltip(\|w, cx\| ..)` / `gpui_component::tooltip::Tooltip` | ✅ |
| popups positioned at cursor (completion/hover/code action) | — | `deferred(anchored().position(p).child(..))` | ✅ |
| `.style(\|s\| ..)` | ~hundreds (per-file count in inventory/05) | `Styled` builder methods; conditional style via `.when(cond, \|d\| ..)` | ✅ |
| hover/active/focus style | ✓ | `.hover(\|s\| ..)`, `.active(..)`, `.focus(..)`, `.group_hover(..)` | ✅ |
| `taffy` layout | 4 direct | GPUI uses taffy internally; same flexbox semantics | ✅ |
| drag & drop (`draggable`, `on_drop`, `DragContent`) | 6 + 2 `DragContent` kinds | `.on_drag(value, \|v, offset, w, cx\| preview_view)`, `.on_drop::<T>(..)`, `.drag_over::<T>(..)` | ✅ |
| external file drop | — | `FileDropEvent` / `ExternalPaths` | ✅ |
| resizable splits/panels | `split_resize_border` | `gpui_component::resizable` or custom drag handle | ✅ |

## 4. Custom views → `gpui::Element`

| Floem `impl View` | File | GPUI approach |
|---|---|---|
| `EditorView` | `editor/view.rs:1066` | custom `Element` (`request_layout`/`prepaint`/`paint`), paints with `ShapedLine::paint`, `paint_quad`, `paint_path`; `window.handle_input(..)` for IME |
| `EditorGutterView` | `editor/gutter.rs:111` | custom `Element` or a child painted inside `EditorElement` |
| `TerminalView` | `terminal/view.rs:494` | custom `Element`, batched `TextRun`s per grid row |
| `TextInput` | `text_input.rs:519` | small single-line `Element` on the ported editor engine (same keymap behavior), **or** `gpui_component::input::Input` where Lapce keymaps aren't needed |
| `FocusText` | `focus_text.rs:164` | `StyledText::with_highlights` (fuzzy-match indices → bold/colored runs) |
| `WaveBox` | `wave.rs:15` | `canvas(..)` + `PathBuilder` |

## 5. Events and input

| Floem | GPUI |
|---|---|
| `on_click_stop` / `on_click_cont` / `on_double_click` / `on_secondary_click` | `.on_click(..)` (+ `event.click_count()`), `.on_mouse_down(MouseButton::Right, ..)`; stop vs continue → `cx.stop_propagation()` |
| `EventListener::PointerDown/Up/Move/Wheel` | `.on_mouse_down/up/move`, `.on_scroll_wheel` (`ScrollWheelEvent = ScrollEvent`) |
| `EventListener::KeyDown` | `.on_key_down(..)` + `.track_focus(&focus_handle)` |
| `EventListener::FocusGained/Lost` | `window.on_focus_in/out(&handle, ..)` |
| `EventListener::WindowResized/WindowClosed/WindowGotFocus` | `window.observe_window_bounds`, `on_window_should_close`, `observe_window_activation` |
| `EventListener::ImePreedit/ImeCommit` | `EntityInputHandler` (`input.rs:26`): `replace_and_mark_text_in_range`, `replace_text_in_range`, `marked_text_range`, `bounds_for_range` |
| `keyboard_navigable`, `request_focus` | `FocusHandle`, `.tab_index(..)`, `window.focus(&handle)` |
| `KeyEvent{ key, modifiers }` | `KeyDownEvent{ keystroke: Keystroke{ key, modifiers, key_char }, is_held }` |
| modifiers-only events | `ModifiersChangedEvent` |
| cursor icon | `.cursor(CursorStyle::..)` |

## 6. Text

| Floem / cosmic-text | GPUI |
|---|---|
| `TextLayout::new_with_text(text, AttrsList)` | `window.text_system().shape_text(text, font_size, &[TextRun], wrap_width, None)` → `SmallVec<[WrappedLine; 1]>` |
| `Attrs { family, weight, style, color, font_size, line_height }` per range | `TextRun { len, font: Font{family, weight, style, features, fallbacks}, color, background_color, underline, strikethrough }`; line height passed at paint |
| `hit_point(Point) -> HitPoint{index, is_inside}` | `WrappedLineLayout::index_for_position` / `closest_index_for_position` (`line_layout.rs:368/381`) |
| `hit_position(idx) -> HitPosition{point, glyph_ascent, glyph_descent}` | `position_for_index(idx, line_height)` (`line_layout.rs:448`) + `ascent()/descent()` |
| `layout_runs()` (visual rows of a wrapped line) | `wrap_boundaries()` + `unwrapped_layout.runs()` (`ShapedRun { glyphs: [ShapedGlyph{id, position, index}] }`) |
| `size()` | `WrappedLineLayout::size(line_height)` |
| `set_tab_width` | **none** → see G1 |
| `Wrap::Word` / width | `wrap_width: Some(px)`; column wrap = width from monospace advance × columns |
| font features / ligatures | `FontFeatures` (`font_features.rs:8`) |
| font fallback | `FontFallbacks` |
| bundled fonts (`vendored-fonts`) | `cx.text_system().add_fonts(Vec<Cow<[u8]>>)` |

**Shim (D6):** implement `LapceTextLayout` exposing exactly what Floem's editor engine calls:
`set_text`, `set_size`, `set_tab_width`, `lines`, `lines_range`, `layout_runs` (→ `LayoutRun{line_i, text, glyphs, line_y, line_top, line_height, line_w, max_ascent, max_descent}`), `hit_point`, `hit_position`, `size`. Measured call counts in the engine: `.lines` 51, `.line_height` 23, `.glyphs` 13, `.hit_position` 6, `.layout_runs` 5, `.hit_point` 4, `.set_text` 7.

## 7. Floem editor engine (port target)

`floem/src/views/editor/*` (~11k LOC). Coupling measured per file:

| File | LOC | reactive refs | text-layout refs | view/paint refs | Port effort |
|---|---|---|---|---|---|
| `visual_line.rs` | 3604 | 4 | 107 | 0 | **Low:** swap in `LapceTextLayout` |
| `mod.rs` (`Editor`) | 1618 | 37 | 13 | 23 | Medium: signals → fields |
| `view.rs` | 1335 | 13 | 8 | 34 | **Rewrite** as `EditorElement` |
| `movement.rs` | 906 | 2 | 0 | 1 | Low |
| `keypress/key.rs` | 819 | 6 | 0 | 0 | Low: key type translation |
| `text.rs` (`Document`, `Styling` traits) | 817 | 7 | 11 | 28 | Medium: color/font types |
| `text_document.rs` | 369 | 7 | 0 | 3 | Low |
| `gutter.rs` | 236 | 3 | 9 | 19 | Rewrite paint |
| `phantom_text.rs` | 207 | 0 | 2 | 0 | Low |
| `actions.rs`, `movement`, `command`, `id`, `color`, `layout`, `listener` | ~500 | few | few | few | Low |

`Editor` methods Lapce calls (count): `line_height` 49, `doc` 38, `doc_signal` 12, `id` 11, `receive_char` 7, `update_doc` 6, `text_layout` 4, `points_of_offset` 4, `vline_of_rvline` 2, `page_move` 2, `offset_to_line_col` 2, `offset_of_point` 2, plus `single_click/double_click/triple_click/pointer_up`, `iter_rvlines_over`, `line_col_of_point_with_phantom`, `max_line_width`, `last_vline`, `last_line`, `rvline_of_line`, `vline_of_line`, `config_id`, `recreate_view_effects`, `reset`, `scroll`, `text_prov`, `lines`, `rope_text`. The ported `Editor` **must keep these signatures** (with `cx` added) so `lapce-app` logic moves verbatim.
