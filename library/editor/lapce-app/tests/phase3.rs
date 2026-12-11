//! Phase 3: theme/units, components, menus.

use std::{cell::Cell, rc::Rc, str::FromStr, sync::Arc};

use gpui::{
    Bounds, Context, IntoElement, Modifiers, Pixels, Render, TestAppContext, Window,
    div, point, prelude::*, px,
};
use lapce_app::{
    config::{LapceConfig, icon::LapceIcons},
    ui::components::{clickable_icon, focus_text::focus_highlights},
    ui::menu::{MenuClosures, app_menus, menu_command_ids},
    ui::theme::{Theme, apply_ui_scale, sz},
    workspace::{LapceWorkspace, LapceWorkspaceType},
};

fn config_with(settings: &str) -> (tempfile::TempDir, Arc<LapceConfig>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".lapce")).unwrap();
    std::fs::write(dir.path().join(".lapce/settings.toml"), settings).unwrap();
    let ws = LapceWorkspace {
        kind: LapceWorkspaceType::Local,
        path: Some(dir.path().to_path_buf()),
        last_open: 0,
    };
    let c = Arc::new(LapceConfig::load(&ws, &[], &[]));
    (dir, c)
}

struct Probe {
    config: Arc<LapceConfig>,
    widths: Rc<std::cell::RefCell<Vec<Pixels>>>,
}

impl Render for Probe {
    fn render(
        &mut self,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> impl IntoElement {
        apply_ui_scale(self.config.ui.scale(), window);
        let w = self.widths.clone();
        div()
            .flex()
            .on_children_prepainted(move |b: Vec<Bounds<Pixels>>, _, _| {
                *w.borrow_mut() = b.iter().map(|b| b.size.width).collect()
            })
            .child(div().w(sz(100.)).h(px(4.)).flex_none())
    }
}

#[gpui::test]
fn ui_scale_scales_lapce_sizes(cx: &mut TestAppContext) {
    for (scale, want) in [(1.0, 100.0), (1.5, 150.0), (0.8, 80.0)] {
        let (_d, config) = config_with(&format!("[ui]\nscale = {scale}\n"));
        let widths = Rc::new(std::cell::RefCell::new(Vec::new()));
        let w = widths.clone();
        let (_v, vcx) = cx.add_window_view(move |_, _| Probe { config, widths: w });
        vcx.run_until_parked();
        assert_eq!(
            widths.borrow()[0],
            px(want),
            "ui.scale {scale}: Lapce padding/size 100 → {want}px"
        );
    }
}

#[test]
fn focus_highlights_follow_lapce_rules() {
    let c = gpui::red();
    // adjacent indices merge; multi-byte char covered fully; out-of-range and mid-char skipped
    let h = focus_highlights("aé日b", &[0, 1, 3, 2, 99], c);
    let ranges: Vec<_> = h.iter().map(|(r, _)| r.clone()).collect();
    assert_eq!(ranges, vec![0..6]);
    assert!(
        h.iter()
            .all(|(_, s)| s.font_weight == Some(gpui::FontWeight::BOLD)
                && s.color == Some(c))
    );
}

struct Buttons {
    theme: Theme,
    clicks: Rc<Cell<u32>>,
    disabled: bool,
}

impl Render for Buttons {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = self.clicks.clone();
        div().child(clickable_icon(
            "b",
            &self.theme,
            LapceIcons::SEARCH,
            move |_, _| c.set(c.get() + 1),
            false,
            self.disabled,
            "Search",
        ))
    }
}

#[gpui::test]
fn clickable_icon_clicks_unless_disabled(cx: &mut TestAppContext) {
    for (disabled, expect) in [(false, 1), (true, 0)] {
        let (_d, config) = config_with("");
        let clicks = Rc::new(Cell::new(0));
        let c = clicks.clone();
        let (_v, vcx) = cx.add_window_view(move |_, _| Buttons {
            theme: Theme(config),
            clicks: c,
            disabled,
        });
        vcx.run_until_parked();
        vcx.simulate_click(point(px(8.), px(8.)), Modifiers::none());
        assert_eq!(clicks.get(), expect, "disabled={disabled}");
    }
}

#[test]
fn app_menu_commands_are_real_lapce_commands() {
    let ids = menu_command_ids(&app_menus());
    assert!(ids.len() >= 15, "{ids:?}");
    for id in &ids {
        let known = lapce_app::command::LapceWorkbenchCommand::from_str(id).is_ok()
            || lapce_core::command::EditCommand::from_str(id).is_ok()
            || lapce_core::command::FocusCommand::from_str(id).is_ok();
        assert!(
            known,
            "menu command `{id}` is not in Lapce's command registry"
        );
    }
}

#[gpui::test]
fn menu_closures_run_once(cx: &mut TestAppContext) {
    let (_d, config) = config_with("");
    let ran = Rc::new(Cell::new(0));
    let (_v, vcx) = cx.add_window_view(move |_, _| Buttons {
        theme: Theme(config),
        clicks: Rc::default(),
        disabled: false,
    });
    let r = ran.clone();
    let action = vcx
        .update(|_, cx| MenuClosures::register(cx, move |_, _| r.set(r.get() + 1)));
    vcx.update(|window, cx| MenuClosures::run(action.id, window, cx));
    vcx.update(|window, cx| MenuClosures::run(action.id, window, cx));
    assert_eq!(ran.get(), 1);
}

struct Overflowing {
    heights: Rc<std::cell::RefCell<Vec<Pixels>>>,
}

impl Render for Overflowing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let h = self.heights.clone();
        // a column shorter than its content: flex items shrink
        div()
            .h(px(40.))
            .flex()
            .flex_col()
            .on_children_prepainted(move |b: Vec<Bounds<Pixels>>, _, _| {
                *h.borrow_mut() = b.iter().map(|b| b.size.height).collect()
            })
            .child(div().h(px(30.)).flex_shrink_0())
            .child(lapce_app::ui::components::focus_text(
                "src/main.rs",
                &[0, 1],
                gpui::red(),
            ))
            .child(div().h(px(30.)).flex_shrink_0())
    }
}

/// Regression (storybook at ui.scale 1.5): overflow_hidden made focus_text shrink to 0 height.
#[gpui::test]
fn focus_text_keeps_its_height_in_an_overflowing_column(cx: &mut TestAppContext) {
    let heights = Rc::new(std::cell::RefCell::new(Vec::new()));
    let h = heights.clone();
    let (_v, vcx) = cx.add_window_view(move |_, _| Overflowing { heights: h });
    vcx.run_until_parked();
    assert!(
        heights.borrow()[1] > px(5.),
        "focus_text height {:?}",
        heights.borrow()[1]
    );
}
