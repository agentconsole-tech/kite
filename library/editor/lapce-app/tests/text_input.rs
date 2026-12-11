//! Phase 7.6: Lapce's text input (`ui::text_input`) on a real local `EditorData`, driven through
//! GPUI dispatch (`simulate_input` / `simulate_keystrokes` / mouse events / the IME handler).
//!
//! The host is a minimal window root over Lapce's real `WindowData` (like `LapceWindow`): keys
//! that bubble go to `WindowTabData::key_down`, so both input kinds are covered: inputs with
//! keyboard focus (keymap search, settings, file-explorer naming) and `is_focused` inputs whose
//! keys the window routes by `Focus` (palette).

mod common;

use std::{cell::Cell, rc::Rc};

use common::*;
use floem::{
    ViewId,
    reactive::{SignalGet, SignalWith, create_rw_signal},
    window::WindowId,
};
use gpui::{
    ClipboardItem, Context, Entity, EntityInputHandler, FocusHandle, IntoElement,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Render,
    VisualTestContext, Window, div, point, prelude::*, px,
};
use lapce_app::{
    palette::kind::PaletteKind,
    ui::{
        app::AppState,
        text_input::{self, TextInput, TextInputBuilder},
    },
    window::{TabsInfo, WindowData, WindowInfo},
    window_tab::{Focus, WindowTabData},
    workspace::LapceWorkspace,
};

const CMD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};
const WORD: &str = if cfg!(target_os = "macos") {
    "alt"
} else {
    "ctrl"
};

/// Window root as `LapceWindow` does it (key routing, focus fallback to the root).
struct Host {
    data: WindowData,
    focus: FocusHandle,
    inputs: Vec<(Entity<TextInput>, f32)>,
}

impl Render for Host {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if !self.focus.contains_focused(window, cx)
            && !text_input::claims_focus(window)
        {
            window.focus(&self.focus, cx);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(8.))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let data = this.data.clone();
                // proposed window.rs guard: text keys belong to the input with keyboard focus
                let tab = data.active_window_tab().unwrap();
                if tab.common.keyboard_focus.get_untracked().is_some()
                    && text_input::is_text_key(e)
                {
                    return;
                }
                let handled =
                    lapce_app::clipboard::with_clipboard(cx, |_| data.key_down(e));
                if handled {
                    cx.stop_propagation();
                }
            }))
            .children(
                self.inputs
                    .iter()
                    .map(|(i, w)| div().w(px(*w)).child(i.clone())),
            )
    }
}

type Build = dyn FnOnce(
    &Rc<WindowTabData>,
    &mut Window,
    &mut Context<Host>,
) -> Vec<(Entity<TextInput>, f32)>;

fn open_host(
    cx: &mut gpui::TestAppContext,
    build: Box<Build>,
) -> (Entity<Host>, Rc<WindowTabData>, &mut VisualTestContext) {
    let (dir, ws) = workspace("");
    // the workspace folder must outlive the window (its proxy watches it)
    std::mem::forget(dir);
    open_host_ws(cx, ws, build)
}

fn open_host_ws(
    cx: &mut gpui::TestAppContext,
    ws: LapceWorkspace,
    build: Box<Build>,
) -> (Entity<Host>, Rc<WindowTabData>, &mut VisualTestContext) {
    fake_home();
    cx.executor().allow_parking();
    cx.update(|cx| {
        floem::reactive::init(cx);
        floem::text::shaper::install(cx.text_system().clone());
        AppState::init(Vec::new(), cx);
    });
    let tab_cell: Rc<std::cell::RefCell<Option<Rc<WindowTabData>>>> = Rc::default();
    let tc = tab_cell.clone();
    let (view, vcx) = cx.add_window_view(move |window, cx| {
        let app = AppState::app(cx);
        let info = WindowInfo {
            size: floem::kurbo::Size::new(800.0, 600.0),
            pos: floem::kurbo::Point::ZERO,
            maximised: false,
            tabs: TabsInfo {
                active_tab: 0,
                workspaces: vec![ws],
            },
        };
        let data = WindowData::new(
            WindowId::from(window.window_handle().window_id()),
            create_rw_signal(ViewId::new()),
            info,
            app.window_scale,
            app.latest_release.read_only(),
            app.plugin_paths.clone(),
            app.app_command,
        );
        let tab = data.active_window_tab().unwrap();
        let focus = cx.focus_handle();
        tab.common.view_id.get_untracked().bind(
            cx.entity_id(),
            Some((window.window_handle(), focus.clone())),
        );
        let inputs = build(&tab, window, cx);
        *tc.borrow_mut() = Some(tab);
        Host {
            data,
            focus,
            inputs,
        }
    });
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    let tab = tab_cell.borrow().clone().unwrap();
    (view, tab, vcx)
}

fn text(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> String {
    vcx.update(|_, cx| i.read(cx).doc().buffer.with_untracked(|b| b.to_string()))
}

fn selection(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> (usize, usize) {
    vcx.update(|_, cx| {
        i.read(cx).cursor().with_untracked(|c| match &c.mode {
            lapce_core::cursor::CursorMode::Insert(s) => {
                let r = s.regions()[0];
                (r.start, r.end)
            }
            _ => (c.offset(), c.offset()),
        })
    })
}

fn keys(vcx: &mut VisualTestContext, k: &str) {
    vcx.simulate_keystrokes(k);
    vcx.run_until_parked();
}

/// A bare input like the keymap search (`build` + placeholder + keyboard_navigable +
/// request_focus).
fn search_input(
    tab: &Rc<WindowTabData>,
    cx: &mut Context<Host>,
) -> Entity<TextInput> {
    let (scope, editors, common) =
        (tab.scope, tab.main_split.editors, tab.common.clone());
    cx.new(|cx| {
        TextInputBuilder::new()
            .build(scope, editors, common, cx)
            .placeholder(|| "Search Key Bindings".to_string())
            .keyboard_navigable()
            .request_focus()
    })
}

#[gpui::test]
fn typing_placeholder_and_single_line(cx: &mut gpui::TestAppContext) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let (_host, tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let i = search_input(tab, cx);
            s.set(Some(i.clone()));
            vec![(i, 300.)]
        }),
    );
    let input = slot.take().unwrap();
    let (id, editor_id) =
        vcx.update(|_, cx| (input.read(cx).id(), input.read(cx).editor().id()));
    // `build` registered a local editor in `Editors`
    assert!(tab.main_split.editors.editor_untracked(editor_id).is_some());

    // request_focus → keyboard focus, like Floem's FocusGained
    let (kb, shown) = vcx.update(|_, cx| {
        (
            input.read(cx).has_keyboard_focus(),
            input.read(cx).placeholder_shown(),
        )
    });
    assert!(kb, "request_focus gives keyboard focus");
    assert_eq!(tab.common.keyboard_focus.get_untracked(), Some(id));
    assert!(shown, "placeholder painted while empty");

    // typing: GPUI input handler → EditorData::receive_char → the input's Doc
    vcx.simulate_input("hello");
    vcx.run_until_parked();
    assert_eq!(text(&input, vcx), "hello");
    assert!(!vcx.update(|_, cx| input.read(cx).placeholder_shown()));

    // Enter: Lapce binds it to insert_new_line here; single line swallows it
    keys(vcx, "enter");
    assert_eq!(text(&input, vcx), "hello");
    keys(vcx, "shift-enter");
    assert_eq!(text(&input, vcx), "hello");

    // committed text with newlines (IME / dictation) is flattened
    vcx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_text_in_range(None, " a\nb", window, cx)
        })
    });
    vcx.run_until_parked();
    assert_eq!(text(&input, vcx), "hello a b");

    // backspace through the keymap
    keys(vcx, "backspace");
    assert_eq!(text(&input, vcx), "hello a ");

    // dropping the input removes its local editor (upstream on_cleanup)
    vcx.update(|_, cx| {
        _host.update(cx, |h, cx| {
            h.inputs.clear();
            cx.notify();
        });
    });
    drop(input);
    vcx.run_until_parked();
    assert!(tab.main_split.editors.editor_untracked(editor_id).is_none());
}

#[gpui::test]
fn movement_and_selection_keys(cx: &mut gpui::TestAppContext) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let (_host, _tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let i = search_input(tab, cx);
            s.set(Some(i.clone()));
            vec![(i, 300.)]
        }),
    );
    let input = slot.take().unwrap();
    vcx.simulate_input("hello world");
    vcx.run_until_parked();
    assert_eq!(selection(&input, vcx), (11, 11));

    keys(vcx, &format!("{WORD}-left"));
    assert_eq!(selection(&input, vcx), (6, 6), "word left");
    keys(vcx, "left");
    assert_eq!(selection(&input, vcx), (5, 5));
    keys(vcx, "shift-left shift-left");
    assert_eq!(selection(&input, vcx), (5, 3), "shift extends");
    vcx.simulate_input("LL");
    vcx.run_until_parked();
    assert_eq!(
        text(&input, vcx),
        "helLL world",
        "typing replaces the selection"
    );

    keys(vcx, &format!("{CMD}-a"));
    let (a, b) = selection(&input, vcx);
    assert_eq!((a.min(b), a.max(b)), (0, 11), "select all");
    keys(vcx, "right");
    assert_eq!(
        selection(&input, vcx),
        (11, 11),
        "right collapses to the end"
    );

    keys(vcx, "home");
    let home = selection(&input, vcx);
    keys(vcx, "end");
    assert_eq!(selection(&input, vcx), (11, 11));
    assert_eq!(home, (0, 0), "home");

    keys(vcx, &format!("{CMD}-z"));
    assert_ne!(text(&input, vcx), "helLL world", "undo");
    keys(vcx, &format!("{CMD}-shift-z"));
    assert_eq!(text(&input, vcx), "helLL world", "redo");
}

#[gpui::test]
fn clipboard_copy_and_paste(cx: &mut gpui::TestAppContext) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let (_host, _tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let i = search_input(tab, cx);
            s.set(Some(i.clone()));
            vec![(i, 300.)]
        }),
    );
    let input = slot.take().unwrap();
    vcx.simulate_input("copy me");
    vcx.run_until_parked();
    keys(vcx, &format!("{CMD}-a {CMD}-c"));
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("copy me")
    );

    keys(vcx, "end");
    vcx.write_to_clipboard(ClipboardItem::new_string("!".into()));
    keys(vcx, &format!("{CMD}-v"));
    assert_eq!(text(&input, vcx), "copy me!");

    // a multi-line paste stays on one line
    vcx.write_to_clipboard(ClipboardItem::new_string("one\ntwo\n".into()));
    keys(vcx, &format!("{CMD}-a {CMD}-v"));
    assert_eq!(text(&input, vcx), "one two");

    keys(vcx, &format!("{CMD}-a {CMD}-x"));
    assert_eq!(text(&input, vcx), "");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("one two")
    );
}

#[gpui::test]
fn focus_and_blur_callbacks(cx: &mut gpui::TestAppContext) {
    type Counts = Rc<[Cell<usize>; 4]>;
    let counts: Counts = Rc::default();
    let slot: Rc<std::cell::RefCell<Vec<Entity<TextInput>>>> = Rc::default();
    let (s, c) = (slot.clone(), counts.clone());
    let (_host, tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let (scope, editors, common) =
                (tab.scope, tab.main_split.editors, tab.common.clone());
            let (c1, c2, c3, c4) = (c.clone(), c.clone(), c.clone(), c.clone());
            let a = cx.new(|cx| {
                TextInputBuilder::new()
                    .build(scope, editors, common.clone(), cx)
                    .request_focus()
                    .on_focus_gained(move || c1[0].set(c1[0].get() + 1))
                    .on_focus_lost(move || c2[1].set(c2[1].get() + 1))
            });
            let b = cx.new(|cx| {
                TextInputBuilder::new()
                    .value("second")
                    .build(scope, editors, common, cx)
                    .keyboard_navigable()
                    .on_focus_gained(move || c3[2].set(c3[2].get() + 1))
                    .on_focus_lost(move || c4[3].set(c4[3].get() + 1))
            });
            s.borrow_mut().extend([a.clone(), b.clone()]);
            vec![(a, 300.), (b, 300.)]
        }),
    );
    let (a, b) = {
        let v = slot.borrow();
        (v[0].clone(), v[1].clone())
    };
    let get = |i: usize| counts[i].get();
    assert_eq!((get(0), get(1), get(2), get(3)), (1, 0, 0, 0), "a focused");
    assert_eq!(text(&b, vcx), "second", "value(..)");
    assert!(
        vcx.update(|_, cx| b.read(cx).doc().is_pristine()),
        "value is pristine"
    );

    // click b (keyboard_navigable) → a loses focus, b gains it
    let bb = vcx.update(|_, cx| b.read(cx).bounds()).unwrap();
    vcx.simulate_click(bb.center(), Modifiers::default());
    vcx.run_until_parked();
    assert_eq!((get(0), get(1), get(2), get(3)), (1, 1, 1, 0), "a → b");
    let b_id = vcx.update(|_, cx| b.read(cx).id());
    assert_eq!(tab.common.keyboard_focus.get_untracked(), Some(b_id));
    assert!(!vcx.update(|_, cx| a.read(cx).has_keyboard_focus()));

    // G31: deactivating the window is not a blur
    vcx.deactivate_window();
    vcx.run_until_parked();
    assert_eq!(get(3), 0, "no FocusLost on window deactivation");
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert_eq!((get(2), get(3)), (1, 0), "re-activation is not a new focus");

    // typed text goes to b
    keys(vcx, &format!("{CMD}-a"));
    vcx.simulate_input("B");
    vcx.run_until_parked();
    assert_eq!(text(&b, vcx), "B");
    assert_eq!(text(&a, vcx), "");

    // ViewId::request_focus (file explorer naming) moves keyboard focus back to a
    let a_id = vcx.update(|_, cx| a.read(cx).id());
    a_id.request_focus();
    vcx.run_until_parked();
    assert_eq!((get(0), get(3)), (2, 1));
    assert_eq!(tab.common.keyboard_focus.get_untracked(), Some(a_id));
}

#[gpui::test]
fn ime_preedit_and_commit(cx: &mut gpui::TestAppContext) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let (_host, _tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let i = search_input(tab, cx);
            s.set(Some(i.clone()));
            vec![(i, 300.)]
        }),
    );
    let input = slot.take().unwrap();
    vcx.simulate_input("ab");
    vcx.run_until_parked();
    keys(vcx, "left");

    // composition: phantom preedit at the caret, the doc is unchanged
    vcx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "にほ", Some(2..2), window, cx)
        })
    });
    vcx.run_until_parked();
    assert_eq!(text(&input, vcx), "ab");
    let (marked, all, sel) = vcx.update(|window, cx| {
        input.update(cx, |i, cx| {
            let mut adj = None;
            (
                i.marked_text_range(window, cx),
                i.text_for_range(0..4, &mut adj, window, cx),
                i.selected_text_range(false, window, cx).map(|s| s.range),
            )
        })
    });
    assert_eq!(marked, Some(1..3));
    assert_eq!(all.as_deref(), Some("aにほb"));
    assert_eq!(sel, Some(3..3), "caret at the end of the marked text");
    let bounds = vcx.update(|window, cx| {
        let eb = input.read(cx).bounds().unwrap();
        input.update(cx, |i, cx| i.bounds_for_range(3..3, eb, window, cx))
    });
    assert!(bounds.is_some_and(|b| b.size.height > px(0.)));

    // commit
    vcx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_text_in_range(None, "日本", window, cx)
        })
    });
    vcx.run_until_parked();
    assert_eq!(text(&input, vcx), "a日本b");
    let marked = vcx.update(|window, cx| {
        input.update(cx, |i, cx| i.marked_text_range(window, cx))
    });
    assert_eq!(marked, None);
    assert_eq!(selection(&input, vcx), (7, 7));

    // unmark (focus change mid-composition) commits the preedit
    vcx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "x", None, window, cx);
            i.unmark_text(window, cx);
        })
    });
    vcx.run_until_parked();
    assert_eq!(text(&input, vcx), "a日本xb");
}

#[gpui::test]
fn palette_input_is_focused_by_focus_and_routed_by_window(
    cx: &mut gpui::TestAppContext,
) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let (_host, tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            // upstream `palette_input`
            let editor = tab.palette.input_editor.clone();
            let focus = tab.common.focus;
            let tab2 = tab.clone();
            let i = cx.new(|cx| {
                TextInputBuilder::new()
                    .is_focused(move || focus.get() == Focus::Palette)
                    .build_editor(editor, cx)
                    .placeholder(move || tab2.palette.placeholder_text().to_owned())
            });
            s.set(Some(i.clone()));
            vec![(i, 400.)]
        }),
    );
    let input = slot.take().unwrap();
    let focused = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| input.read(cx).focus.is_focused(window))
    };
    assert!(!focused(vcx), "not focused while Focus::Workbench");
    assert!(!vcx.update(|_, cx| input.read(cx).placeholder_shown()));

    // Lapce's palette command (through the window's keymap routing)
    tab.palette.run(PaletteKind::SshHost);
    vcx.run_until_parked();
    assert!(focused(vcx), "GPUI focus follows is_focused");
    assert!(
        !vcx.update(|_, cx| input.read(cx).has_keyboard_focus()),
        "but no keyboard focus: the window routes keys to the palette"
    );
    assert!(vcx.update(|_, cx| input.read(cx).placeholder_shown()));

    vcx.simulate_input("abc");
    vcx.run_until_parked();
    assert_eq!(
        tab.palette
            .input_editor
            .doc()
            .buffer
            .with_untracked(|b| b.to_string()),
        "abc"
    );
    // a Move key: window → PaletteData → forwarded to its input editor
    keys(vcx, "left");
    assert_eq!(selection(&input, vcx), (2, 2));

    // escape: window → palette `modal_close` → Focus::Workbench → the input lets go
    keys(vcx, "escape");
    assert_ne!(tab.common.focus.get_untracked(), Focus::Palette);
    assert!(!focused(vcx), "focus released");
}

#[gpui::test]
fn mouse_click_double_click_and_scroll(cx: &mut gpui::TestAppContext) {
    let slot: Rc<Cell<Option<Entity<TextInput>>>> = Rc::default();
    let s = slot.clone();
    let long = "the quick brown fox jumps over the lazy dog again and again";
    let (_host, _tab, vcx) = open_host(
        cx,
        Box::new(move |tab, _, cx| {
            let (scope, editors, common) =
                (tab.scope, tab.main_split.editors, tab.common.clone());
            let i = cx.new(|cx| {
                TextInputBuilder::new()
                    .value(long)
                    .build(scope, editors, common, cx)
                    .keyboard_navigable()
            });
            s.set(Some(i.clone()));
            vec![(i, 120.)]
        }),
    );
    let input = slot.take().unwrap();
    let b = vcx.update(|_, cx| input.read(cx).bounds()).unwrap();
    let y = b.center().y;

    // click at the left edge: caret 0, keyboard focus (keyboard_navigable)
    vcx.simulate_click(point(b.origin.x + px(10.), y), Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(selection(&input, vcx), (0, 0));
    assert!(vcx.update(|_, cx| input.read(cx).has_keyboard_focus()));
    assert_eq!(vcx.update(|_, cx| input.read(cx).scroll_x()), 0.0);

    // end: the text scrolls to keep the caret visible
    keys(vcx, "end");
    let sx = vcx.update(|_, cx| input.read(cx).scroll_x());
    assert!(sx > 100.0, "scrolled: {sx}");
    keys(vcx, "home");
    assert_eq!(vcx.update(|_, cx| input.read(cx).scroll_x()), 0.0);

    // double-click on "quick" selects the word
    let x = b.origin.x + px(10. + 30.);
    for count in [1, 2] {
        vcx.simulate_event(MouseDownEvent {
            position: point(x, y),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            position: point(x, y),
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: count,
        });
    }
    vcx.run_until_parked();
    assert_eq!(selection(&input, vcx), (4, 9), "word 'quick'");

    // triple-click selects all
    vcx.simulate_event(MouseDownEvent {
        position: point(x, y),
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 3,
        first_mouse: false,
    });
    vcx.run_until_parked();
    assert_eq!(selection(&input, vcx), (0, long.len()));
}
