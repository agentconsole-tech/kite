//! Phase 7.6 demo: Lapce's text input (`ui::text_input`) on real local `EditorData`s, styled from
//! your Lapce config, keys through Lapce's keymaps, routed like the real window.
//!   cargo run -p lapce-app --example text_input
//!   LAPCE_GPUI_SNAPSHOT=out.png cargo run -p lapce-app --example text_input --features visual-tests
//!
//! Rows: an empty input with a placeholder (keymap search), a value with a selection (settings),
//! an IME composition (preedit underline), a long value scrolled to keep the caret visible, and a
//! rename-style box with the editor font. Click an input to type into it.

use std::rc::Rc;

use floem::{
    ViewId,
    reactive::{SignalGet, SignalUpdate, SignalWith, create_rw_signal},
    window::WindowId,
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, EntityInputHandler, FocusHandle,
    IntoElement, KeyDownEvent, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use lapce_core::{buffer::rope_text::RopeText, selection::Selection};
use lapce_app::{
    config::color::LapceColor,
    ui::{
        app::{AppState, init_platform},
        color,
        snapshot::Snapshot,
        text_input::{self, TextInput, TextInputBuilder},
        theme::{self, Theme},
    },
    window::{TabsInfo, WindowData, WindowInfo},
    window_tab::WindowTabData,
    workspace::LapceWorkspace,
};

struct Root {
    data: WindowData,
    tab: Rc<WindowTabData>,
    focus: FocusHandle,
    rows: Vec<(&'static str, Entity<TextInput>, f32, bool)>,
    snapshot: Snapshot,
    started: bool,
}

impl Render for Root {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.snapshot.tick(window, cx);
        let config = self.tab.common.config.get_untracked();
        theme::apply_ui_scale(self.data.window_scale.get_untracked(), window);
        if !self.started {
            self.started = true;
            self.demo_state(window, cx);
        }
        if !self.focus.contains_focused(window, cx)
            && !text_input::claims_focus(window)
        {
            window.focus(&self.focus, cx);
        }
        let t = Theme(config.clone());
        let c = |n| color(&config, n);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(theme::sz(14.))
            .p(theme::sz(20.))
            .bg(c(LapceColor::PANEL_BACKGROUND))
            .text_color(c(LapceColor::EDITOR_FOREGROUND))
            .font_family(t.ui_font_family())
            .text_size(t.font_size())
            .track_focus(&self.focus)
            // `app_view`: keys that bubble go to `WindowData::key_down`
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if this.tab.common.keyboard_focus.get_untracked().is_some()
                    && text_input::is_text_key(e)
                {
                    return;
                }
                let data = this.data.clone();
                if lapce_app::clipboard::with_clipboard(cx, |_| data.key_down(e)) {
                    cx.stop_propagation();
                }
            }))
            .children(self.rows.iter().map(|(label, input, w, editor_font)| {
                let mut boxed = div()
                    .w(theme::sz(*w))
                    .border_1()
                    .rounded(theme::sz(6.))
                    .border_color(c(LapceColor::LAPCE_BORDER))
                    .bg(c(LapceColor::EDITOR_BACKGROUND))
                    .child(input.clone());
                if *editor_font {
                    // Lapce `rename`: the editor font on the container
                    boxed = boxed
                        .font_family(
                            theme::font_from_list(&config.editor.font_family).family,
                        )
                        .text_size(px(config.editor.font_size() as f32));
                }
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sz(12.))
                    .child(
                        div()
                            .w(theme::sz(230.))
                            .text_color(c(LapceColor::EDITOR_DIM))
                            .child(*label),
                    )
                    .child(boxed)
            }))
    }
}

impl Root {
    /// Selection, IME composition and scrolled caret for the visual check.
    fn demo_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.rows[1].1.clone();
        settings
            .read(cx)
            .cursor()
            .update(|c| c.set_insert(Selection::region(6, 11)));
        let ime = self.rows[2].1.clone();
        ime.update(cx, |i, cx| {
            let len = i.doc().buffer.with_untracked(|b| b.len());
            i.cursor().update(|c| c.set_insert(Selection::caret(len)));
            i.replace_and_mark_text_in_range(
                None,
                "にほんご",
                Some(4..4),
                window,
                cx,
            );
        });
        let long = self.rows[3].1.clone();
        long.read(cx).cursor().update(|c| {
            let len = c.offset().max(64);
            c.set_insert(Selection::caret(len))
        });
        // keyboard focus on the IME row (caret drawn); the others show theirs on click
        ime.update(cx, |i, cx| i.focus_keyboard(window, cx));
    }
}

fn main() {
    gpui_platform::application().run(move |cx: &mut App| {
        init_platform(cx);
        AppState::init(Vec::new(), cx);
        let bounds = Bounds::centered(None, size(px(760.), px(330.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let app = AppState::app(cx);
                    let info = WindowInfo {
                        size: floem::kurbo::Size::new(760.0, 330.0),
                        pos: floem::kurbo::Point::ZERO,
                        maximised: false,
                        tabs: TabsInfo {
                            active_tab: 0,
                            workspaces: vec![LapceWorkspace::default()],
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
                    let (scope, editors, common) =
                        (tab.scope, tab.main_split.editors, tab.common.clone());
                    let mk = |value: Option<&'static str>,
                              placeholder: Option<&'static str>,
                              cx: &mut Context<Root>| {
                        let common = common.clone();
                        cx.new(move |cx| {
                            let mut b = TextInputBuilder::new();
                            if let Some(v) = value {
                                b = b.value(v);
                            }
                            let mut i =
                                b.build(scope, editors, common, cx).keyboard_navigable();
                            if let Some(p) = placeholder {
                                i = i.placeholder(move || p.to_string());
                            }
                            i
                        })
                    };
                    let rows = vec![
                        (
                            "keymap: placeholder",
                            mk(None, Some("Search Key Bindings"), cx),
                            300.,
                            false,
                        ),
                        (
                            "settings: value + selection",
                            mk(Some("hello world"), None, cx),
                            300.,
                            false,
                        ),
                        ("IME composition", mk(Some("input: "), None, cx), 300., false),
                        (
                            "long value, caret at end",
                            mk(
                                Some(
                                    "the quick brown fox jumps over the lazy dog, again and again",
                                ),
                                None,
                                cx,
                            ),
                            200.,
                            false,
                        ),
                        (
                            "rename: editor font",
                            mk(Some("fn text_input_full"), None, cx),
                            150.,
                            true,
                        ),
                    ];
                    Root {
                        data,
                        tab,
                        focus,
                        rows,
                        snapshot: Snapshot::from_env(),
                        started: false,
                    }
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
