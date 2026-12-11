//! Phase 5 single-editor window: a Floem `Editor` + `TextDocument` hosted by the GPUI element,
//! styled from your Lapce config, keys through Lapce's keymaps.
//!   cargo run -p lapce-app --example editor -- path/to/file
//!   LAPCE_GPUI_SNAPSHOT=out.png cargo run -p lapce-app --example editor --features visual-tests -- file

use std::rc::Rc;

use floem::{
    reactive::{Scope, SignalUpdate},
    views::editor::{Editor, text_document::TextDocument},
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, Render, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use lapce_app::{
    config::{LapceConfig, color::LapceColor},
    keypress::KeyPressData,
    ui::color,
    ui::editor_view::{EditorView, editor_style, simple_styling},
    ui::snapshot::Snapshot,
    workspace::LapceWorkspace,
};

struct Root {
    editor: Entity<EditorView>,
    config: std::sync::Arc<LapceConfig>,
    snapshot: Snapshot,
}

impl Render for Root {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.snapshot.tick(window, cx);
        div()
            .size_full()
            .bg(color(&self.config, LapceColor::EDITOR_BACKGROUND))
            .child(self.editor.clone())
    }
}

fn main() {
    let path = std::env::args().nth(1);
    let text = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_else(|| include_str!("../src/ui/editor_view.rs").to_string());
    gpui_platform::application().run(move |cx: &mut App| {
        lapce_app::ui::assets::register_fonts(cx);
        floem::reactive::init(cx);
        floem::text::shaper::install(cx.text_system().clone());
        let config = std::sync::Arc::new(LapceConfig::load(
            &LapceWorkspace::default(),
            &[],
            &[],
        ));
        let keypress =
            Rc::new(KeyPressData::new(floem::reactive::Scope::new(), &config));
        let scope = Scope::new();
        let doc = Rc::new(TextDocument::new(scope, text));
        let editor = Editor::new(
            scope,
            doc,
            Rc::new(simple_styling(&config)),
            config.core.modal,
        );
        editor.es.set(editor_style(
            &config,
            lapce_core::indent::IndentStyle::Spaces(4),
        ));
        // EDITOR_SELECT="a..b,c..d" (byte ranges) for visual checks of (multi-)selections
        if let Ok(sel) = std::env::var("EDITOR_SELECT") {
            let mut selection = lapce_core::selection::Selection::new();
            for r in sel.split(',') {
                if let Some((a, b)) = r.split_once("..") {
                    let (a, b) = (a.parse().unwrap_or(0), b.parse().unwrap_or(0));
                    selection.add_region(lapce_core::selection::SelRegion::new(
                        a, b, None,
                    ));
                }
            }
            editor.cursor.update(|c| c.set_insert(selection));
        }
        let bounds = Bounds::centered(None, size(px(900.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let editor = cx.new(|cx| EditorView::new(editor, keypress, cx));
                window.focus(&editor.read(cx).focus.clone(), cx);
                cx.new(|_| Root {
                    editor,
                    config,
                    snapshot: Snapshot::from_env(),
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
