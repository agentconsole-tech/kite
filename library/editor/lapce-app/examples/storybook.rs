//! Phase 3 exit check: every Lapce primitive in Lapce Dark and Lapce Light.
//!   cargo run -p lapce-app --example storybook
//!   LAPCE_GPUI_SNAPSHOT=out.png cargo run -p lapce-app --example storybook --features visual-tests
//!   STORYBOOK_SCALE=1.5 ... (ui.scale)

use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Context, IntoElement, Render, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use lapce_app::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    ui::components::{
        clickable_icon, focus_text, lapce_icon, not_clickable_icon,
        tooltip::tooltip_box, ui_icon, wave_box,
    },
    ui::snapshot::Snapshot,
    ui::theme::{Theme, apply_ui_scale, sz},
    workspace::{LapceWorkspace, LapceWorkspaceType},
};

fn load_theme(theme: &str, scale: f32) -> Arc<LapceConfig> {
    let dir = std::env::temp_dir()
        .join(format!("lapce-storybook-{}", theme.replace(' ', "-")));
    std::fs::create_dir_all(dir.join(".lapce")).unwrap();
    std::fs::write(
        dir.join(".lapce/settings.toml"),
        format!("[core]\ncolor-theme = \"{theme}\"\n[ui]\nscale = {scale}\n"),
    )
    .unwrap();
    let ws = LapceWorkspace {
        kind: LapceWorkspaceType::Local,
        path: Some(dir),
        last_open: 0,
    };
    Arc::new(LapceConfig::load(&ws, &[], &[]))
}

struct Storybook {
    themes: Vec<Theme>,
    snapshot: Snapshot,
}

fn column(t: &Theme, cx: &mut Context<Storybook>) -> impl IntoElement {
    let label = |s: &'static str| {
        div()
            .mt(sz(10.))
            .text_size(sz(11.))
            .text_color(t.c(LapceColor::EDITOR_DIM))
            .child(s)
    };
    let (file_svg, file_color) = t.0.file_svg(std::path::Path::new("main.rs"));
    let id: gpui::SharedString = t.0.color_theme.name.clone().into();
    div()
        .flex_1()
        .p(sz(16.))
        .flex()
        .flex_col()
        .gap(sz(4.))
        .bg(t.c(LapceColor::PANEL_BACKGROUND))
        .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
        .font_family(t.ui_font_family())
        .text_size(t.font_size())
        .child(div().text_size(sz(16.)).child(id.clone()))
        .child(label("ui icons (svg().data, tinted)"))
        .child(
            div().flex().gap(sz(8.)).children(
                [
                    LapceIcons::FILE,
                    LapceIcons::SEARCH,
                    LapceIcons::SETTINGS,
                    LapceIcons::ERROR,
                    LapceIcons::WARNING,
                    LapceIcons::DEBUG,
                ]
                .map(|i| ui_icon(t, i, t.c(LapceColor::LAPCE_ICON_ACTIVE))),
            ),
        )
        .child(label("file icon from icon theme (main.rs)"))
        .child(lapce_icon(
            &file_svg,
            file_color.map(lapce_app::ui::to_hsla),
            t.icon_size(),
        ))
        .child(label(
            "clickable_icon: normal · active · disabled · not_clickable",
        ))
        .child(
            div()
                .flex()
                .gap(sz(4.))
                .child(clickable_icon(
                    (id.clone(), 1usize),
                    t,
                    LapceIcons::SEARCH,
                    |_, _| {},
                    false,
                    false,
                    "Search",
                ))
                .child(clickable_icon(
                    (id.clone(), 2usize),
                    t,
                    LapceIcons::SETTINGS,
                    |_, _| {},
                    true,
                    false,
                    "Settings (active)",
                ))
                .child(clickable_icon(
                    (id.clone(), 3usize),
                    t,
                    LapceIcons::CLOSE,
                    |_, _| {},
                    false,
                    true,
                    "Close (disabled)",
                ))
                .child(not_clickable_icon(
                    (id.clone(), 4usize),
                    t,
                    LapceIcons::ERROR,
                    false,
                    false,
                    "Errors",
                )),
        )
        .child(label("tooltip_label box"))
        .child(
            div()
                .flex()
                .child(cx.new(|_| tooltip_box(t.clone(), "Toggle Terminal"))),
        )
        .child(label(
            "focus_text: fuzzy match highlight (palette / file picker)",
        ))
        .child(focus_text(
            "lapce-app/src/main_split.rs",
            &[10, 11, 12, 15, 21],
            t.c(LapceColor::EDITOR_FOCUS),
        ))
        .child(label("focus_text truncated with \"...\" (narrow)"))
        .child(div().w(sz(140.)).child(focus_text(
            "lapce-app/src/main_split.rs",
            &[10, 11, 12],
            t.c(LapceColor::EDITOR_FOCUS),
        )))
        .child(label("wave_box"))
        .child(
            div()
                .w(sz(200.))
                .h(sz(8.))
                .child(wave_box(t.c(LapceColor::LAPCE_ERROR))),
        )
}

impl Render for Storybook {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        apply_ui_scale(self.themes[0].0.ui.scale(), window);
        self.snapshot.tick(window, cx);
        let cols: Vec<_> = self
            .themes
            .clone()
            .iter()
            .map(|t| column(t, cx).into_any_element())
            .collect();
        div().size_full().flex().children(cols)
    }
}

fn main() {
    let scale: f32 = std::env::var("STORYBOOK_SCALE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1.0);
    gpui_platform::application().run(move |cx: &mut App| {
        lapce_app::ui::assets::register_fonts(cx);
        let themes = vec![
            Theme(load_theme("Lapce Dark", scale)),
            Theme(load_theme("Lapce Light", scale)),
        ];
        let bounds = Bounds::centered(None, size(px(980.), px(560.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Storybook {
                    themes,
                    snapshot: Snapshot::from_env(),
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
