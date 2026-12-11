//! The diff editor tab child (Phase 6.5): GPUI counterpart of the `EditorTabChild::DiffEditor`
//! arm of Lapce's `editor_tab_content` and of `diff_show_more_section_view`
//! (lapce-app/src/editor/diff.rs), over the verbatim `DiffEditorData`.
//!
//! - Two hosted editors (gutter + editor + find view each), left with a right border, sharing the
//!   width equally. Upstream's `is_active`: the diff editor's tab is the active editor tab, the
//!   workbench has focus, and `focus_right` picks the side. A press on a side sets `focus_right`.
//! - Scrolling is mirrored both ways with upstream's two effects (`viewport` → other side's
//!   `scroll_to`).
//! - Each skipped run of unchanged lines (`DiffLines::Both` with `skip`) shows an
//!   "N Hidden Lines | Expand All | Expand Up | Expand Down" bar over the right editor's line,
//!   with the wave background; the buttons run `expand_diff_lines` on both sides.

use std::rc::Rc;

use floem::reactive::{Scope, SignalGet, SignalUpdate, SignalWith, ViewTracker};
use gpui::{
    AnyElement, Context, Entity, IntoElement, MouseButton, Render, Window, div,
    prelude::*, px,
};
use lapce_core::buffer::diff::{DiffExpand, DiffLines, expand_diff_lines};

use crate::{
    config::{color::LapceColor, icon::LapceIcons},
    editor::{EditorData, EditorViewKind, diff::DiffEditorData},
    ui::{
        breadcrumbs::BreadcrumbsView,
        components::{icon::lapce_icon, wave::wave_box},
        editor_view::EditorView,
        find::FindView,
        gutter::GutterView,
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

struct Side {
    data: EditorData,
    breadcrumbs: Entity<BreadcrumbsView>,
    view: Entity<EditorView>,
    gutter: Entity<GutterView>,
    find: Entity<FindView>,
}

pub struct DiffEditorView {
    diff: DiffEditorData,
    left: Side,
    right: Side,
    /// Upstream's scroll-sync effects live here; disposed with the view.
    effects: Scope,
    tracker: ViewTracker,
}

/// Upstream `DiffShowMoreSection`.
#[derive(Clone, Copy)]
struct ShowMore {
    left_actual_line: usize,
    right_actual_line: usize,
    lines: usize,
    /// y of the bar inside the right editor (viewport-relative).
    y: f64,
}

impl DiffEditorView {
    pub fn new(
        diff: DiffEditorData,
        tab: Rc<WindowTabData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = tab.common.focus;
        let active_editor_tab = tab.main_split.active_editor_tab;
        let focus_right = diff.focus_right;
        let diff_editor_tab_id = diff.editor_tab_id;
        // upstream `is_active` for the diff editor
        let is_active = move |tracked: bool| {
            let focus = if tracked {
                focus.get()
            } else {
                focus.get_untracked()
            };
            if let Focus::Workbench = focus {
                let active_editor_tab = if tracked {
                    active_editor_tab.get()
                } else {
                    active_editor_tab.get_untracked()
                };
                let diff_editor_tab_id = if tracked {
                    diff_editor_tab_id.get()
                } else {
                    diff_editor_tab_id.get_untracked()
                };
                Some(diff_editor_tab_id) == active_editor_tab
            } else {
                false
            }
        };
        let left_active = move |track: bool| {
            is_active(track)
                && if track {
                    !focus_right.get()
                } else {
                    !focus_right.get_untracked()
                }
        };
        let right_active = move |track: bool| {
            is_active(track)
                && if track {
                    focus_right.get()
                } else {
                    focus_right.get_untracked()
                }
        };
        let keypress = Rc::new(tab.common.keypress.get_untracked());
        let left = {
            let data = diff.left.clone();
            let view = cx.new(|cx| {
                EditorView::for_data_with(
                    data.clone(),
                    keypress.clone(),
                    &tab,
                    left_active,
                    cx,
                )
            });
            let find =
                cx.new(|cx| FindView::with_active(&data, &tab, left_active, cx));
            let gutter = cx.new(|cx| GutterView::new(data.clone(), tab.clone(), cx));
            let breadcrumbs = cx.new(|cx| {
                BreadcrumbsView::new(data.clone(), tab.workspace.clone(), cx)
            });
            Side {
                data,
                breadcrumbs,
                view,
                gutter,
                find,
            }
        };
        let right = {
            let data = diff.right.clone();
            let view = cx.new(|cx| {
                EditorView::for_data_with(
                    data.clone(),
                    keypress.clone(),
                    &tab,
                    right_active,
                    cx,
                )
            });
            let find =
                cx.new(|cx| FindView::with_active(&data, &tab, right_active, cx));
            let gutter = cx.new(|cx| GutterView::new(data.clone(), tab.clone(), cx));
            let breadcrumbs = cx.new(|cx| {
                BreadcrumbsView::new(data.clone(), tab.workspace.clone(), cx)
            });
            Side {
                data,
                breadcrumbs,
                view,
                gutter,
                find,
            }
        };

        // upstream's scroll sync, verbatim
        let effects = diff.scope.create_child();
        let left_viewport = diff.left.viewport();
        let left_scroll_to = diff.left.scroll_to();
        let right_viewport = diff.right.viewport();
        let right_scroll_to = diff.right.scroll_to();
        effects.create_effect(move |_| {
            let left_viewport = left_viewport.get();
            if right_viewport.get_untracked() != left_viewport {
                right_scroll_to.set(Some(left_viewport.origin().to_vec2()));
            }
        });
        effects.create_effect(move |_| {
            let right_viewport = right_viewport.get();
            if left_viewport.get_untracked() != right_viewport {
                left_scroll_to.set(Some(right_viewport.origin().to_vec2()));
            }
        });

        Self {
            diff,
            left,
            right,
            effects,
            tracker: ViewTracker::new(cx),
        }
    }

    /// The side that should hold keyboard focus (upstream `focus_right`).
    pub fn focused_view(&self) -> Entity<EditorView> {
        if self.diff.focus_right.get_untracked() {
            self.right.view.clone()
        } else {
            self.left.view.clone()
        }
    }

    pub fn sides(&self) -> (&EditorData, &EditorData) {
        (&self.left.data, &self.right.data)
    }
}

impl Drop for DiffEditorView {
    fn drop(&mut self) {
        self.effects.dispose();
    }
}

/// Upstream `each_fn` + the per-section position from its style closure.
fn read_sections(
    right: &EditorData,
) -> (std::sync::Arc<crate::config::LapceConfig>, Vec<ShowMore>) {
    let config = right.common.config.get();
    let line_height = config.editor.line_height() as f64;
    let screen_lines = right.screen_lines().get();
    let viewport = right.viewport().get();
    let sections = right.kind.with(|kind| {
        let EditorViewKind::Diff(diff_info) = kind else {
            return Vec::new();
        };
        diff_info
            .changes
            .iter()
            .filter_map(|change| {
                let DiffLines::Both(info) = change else {
                    return None;
                };
                let skip = info.skip.as_ref()?;
                let (right_actual_line, skip_start, lines) =
                    (info.right.start, skip.start, skip.len());
                let mut right_line = right_actual_line + skip_start;
                let is_before_skip = if right_line > 0 {
                    right_line -= 1;
                    true
                } else {
                    right_line += lines;
                    false
                };
                let line_info = screen_lines.info_for_line(right_line)?;
                let mut y = line_info.y - viewport.y0;
                if is_before_skip {
                    y += line_height
                } else {
                    y -= line_height
                }
                Some(ShowMore {
                    left_actual_line: info.left.start,
                    right_actual_line,
                    lines,
                    y,
                })
            })
            .collect()
    });
    (config, sections)
}

fn hosted(
    side: &Side,
    border_right: Option<gpui::Hsla>,
    focus_right: bool,
    diff: &DiffEditorData,
) -> AnyElement {
    let focus = diff.focus_right;
    div()
        .flex()
        .flex_col()
        .h_full()
        .flex_basis(px(0.))
        .flex_grow(1.)
        .min_w_0()
        .when_some(border_right, |d, c| d.border_r_1().border_color(c))
        // upstream `on_event_cont(PointerDown)` on each side
        .on_any_mouse_down(move |_, _, _| {
            if focus.get_untracked() != focus_right {
                focus.set(focus_right);
            }
        })
        .child(side.breadcrumbs.clone())
        .child(
            div()
                .relative()
                .flex()
                .flex_grow(1.)
                .min_h_0()
                .child(side.gutter.clone())
                .child(
                    div()
                        .flex_grow(1.)
                        .min_w_0()
                        .h_full()
                        .child(side.view.clone()),
                )
                .child(side.find.clone()),
        )
        .into_any_element()
}

impl Render for DiffEditorView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let right = self.right.data.clone();
        let (config, sections) = self.tracker.track(move || read_sections(&right));
        let t = Theme(config.clone());
        let line_height = config.editor.line_height() as f32;
        let fg = t.c(LapceColor::EDITOR_FOREGROUND);
        let wave = t.c(LapceColor::PANEL_BACKGROUND);
        let (left_kind, right_kind) = (self.left.data.kind, self.right.data.kind);
        let right_scroll_delta = self.right.data.editor.scroll_delta;

        let expand = move |section: ShowMore, how: fn() -> DiffExpand| {
            left_kind.update(|editor_view| {
                if let EditorViewKind::Diff(diff_info) = editor_view {
                    expand_diff_lines(
                        &mut diff_info.changes,
                        section.left_actual_line,
                        how(),
                        false,
                    );
                }
            });
            right_kind.update(|editor_view| {
                if let EditorViewKind::Diff(diff_info) = editor_view {
                    expand_diff_lines(
                        &mut diff_info.changes,
                        section.right_actual_line,
                        how(),
                        true,
                    );
                }
            });
        };
        let button = |id: (&'static str, usize),
                      icon: &'static str,
                      label: &'static str,
                      section: ShowMore,
                      how: fn() -> DiffExpand| {
            div()
                .id(id)
                .debug_selector(move || format!("{}-{}", id.0, id.1))
                .flex()
                .h_full()
                .ml(sz(10.))
                .items_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    expand(section, how);
                })
                .child(lapce_icon(&config.ui_svg(icon), Some(fg), t.icon_size()))
                .child(div().ml(sz(6.)).child(label))
        };
        let bars = sections.iter().enumerate().map(|(i, section)| {
            let section = *section;
            div()
                .id(("diff-show-more", i))
                .debug_selector(move || format!("diff-show-more-{i}"))
                .absolute()
                .left_0()
                .w_full()
                .top(sz(section.y as f32 + line_height + 1.0))
                .h(sz(line_height))
                .flex()
                .justify_center()
                .items_center()
                .cursor_default()
                .on_scroll(move |e, window, _| {
                    let d = e.delta.pixel_delta(window.line_height());
                    right_scroll_delta.set(floem::kurbo::Vec2::new(
                        -f32::from(d.x) as f64,
                        -f32::from(d.y) as f64,
                    ));
                })
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .child(wave_box(wave)),
                )
                .child(
                    div()
                        .relative()
                        .child(format!("{} Hidden Lines", section.lines)),
                )
                .child(div().relative().ml(sz(10.)).child("|"))
                .child(button(
                    ("diff-expand-all", i),
                    LapceIcons::FOLD,
                    "Expand All",
                    section,
                    || DiffExpand::All,
                ))
                .child(div().relative().ml(sz(10.)).child("|"))
                .child(button(
                    ("diff-expand-up", i),
                    LapceIcons::FOLD_UP,
                    "Expand Up",
                    section,
                    || DiffExpand::Up(10),
                ))
                .child(div().relative().ml(sz(10.)).child("|"))
                .child(button(
                    ("diff-expand-down", i),
                    LapceIcons::FOLD_DOWN,
                    "Expand Down",
                    section,
                    || DiffExpand::Down(10),
                ))
        });

        div()
            .relative()
            .flex()
            .size_full()
            .child(hosted(
                &self.left,
                Some(t.c(LapceColor::LAPCE_BORDER)),
                false,
                &self.diff,
            ))
            .child(hosted(&self.right, None, true, &self.diff))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .overflow_hidden()
                    .children(bars),
            )
    }
}
