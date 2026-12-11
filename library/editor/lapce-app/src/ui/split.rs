//! The main split tree (Phase 6.3): GPUI counterpart of Lapce's `split_list`, `split_border`
//! and `split_resize_border` (lapce-app/src/app.rs) over `MainSplitData`'s `SplitData`.
//!
//! - Children are laid out in the split's direction with `flex_grow(size)` / `flex_basis(0)`
//!   (Lapce's style), each an [`EditorTabView`] or a nested [`SplitView`].
//! - Floem `on_resize` / `on_move`: each child's laid-out rect (relative to the split) and window
//!   origin are written back to `EditorTabData` (`editor_tab_update_layout`) or `SplitData`,
//!   only when they change. Lapce's split commands (move/focus by direction, resize) read them.
//! - Borders: a 1px line centered in a 4px strip at each child boundary (`split_border`).
//! - Resize: a 4px handle at each boundary; dragging redistributes the two neighbours' sizes as
//!   fractions of the total, exactly as `split_resize_border`.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use floem::{
    kurbo::{Point, Rect},
    reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, ViewTracker},
};
use gpui::{
    AnyElement, Bounds, Context, Entity, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, Window, canvas, div, prelude::*, px,
};

use crate::{
    config::{LapceConfig, color::LapceColor},
    main_split::{SplitContent, SplitData, SplitDirection},
    ui::{color, editor_tab::EditorTabView},
    window_tab::WindowTabData,
};

enum Child {
    EditorTab(Entity<EditorTabView>),
    Split(Entity<SplitView>),
}

impl Child {
    fn element(&self) -> AnyElement {
        match self {
            Child::EditorTab(e) => e.clone().into_any_element(),
            Child::Split(e) => e.clone().into_any_element(),
        }
    }
}

pub struct SplitView {
    tab: Rc<WindowTabData>,
    split: RwSignal<SplitData>,
    children: HashMap<u64, Child>,
    tracker: ViewTracker,
    /// Laid-out bounds of each child (by index) and of the split itself, last frame.
    child_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Active resize drag: (boundary index, pointer offset inside the 4px handle).
    drag: Rc<Cell<Option<(usize, f64)>>>,
}

struct Frame {
    config: Arc<LapceConfig>,
    direction: SplitDirection,
    children: Vec<(f64, SplitContent)>,
    /// Each child's `layout_rect` (relative to this split), as Lapce's border views read them.
    rects: Vec<Rect>,
}

/// Lapce `split_resize_border`'s `content_rect`.
fn content_rect(tab: &WindowTabData, content: &SplitContent, tracked: bool) -> Rect {
    let main_split = &tab.main_split;
    match content {
        SplitContent::EditorTab(editor_tab_id) => {
            let t = if tracked {
                main_split
                    .editor_tabs
                    .with(|tabs| tabs.get(editor_tab_id).copied())
            } else {
                main_split
                    .editor_tabs
                    .with_untracked(|tabs| tabs.get(editor_tab_id).copied())
            };
            match t {
                Some(t) if tracked => t.with(|t| t.layout_rect),
                Some(t) => t.with_untracked(|t| t.layout_rect),
                None => Rect::ZERO,
            }
        }
        SplitContent::Split(split_id) => {
            let s = if tracked {
                main_split
                    .splits
                    .with(|splits| splits.get(split_id).copied())
            } else {
                main_split
                    .splits
                    .with_untracked(|splits| splits.get(split_id).copied())
            };
            match s {
                Some(s) if tracked => s.with(|s| s.layout_rect),
                Some(s) => s.with_untracked(|s| s.layout_rect),
                None => Rect::ZERO,
            }
        }
    }
}

impl SplitView {
    pub fn new(
        tab: Rc<WindowTabData>,
        split: RwSignal<SplitData>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tab,
            split,
            children: HashMap::new(),
            tracker: ViewTracker::new(cx),
            child_bounds: Rc::default(),
            bounds: Rc::default(),
            drag: Rc::default(),
        }
    }

    fn child(
        &mut self,
        content: &SplitContent,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = content.id();
        if let Some(c) = self.children.get(&id) {
            return Some(c.element());
        }
        let tab = self.tab.clone();
        let child = match content {
            SplitContent::EditorTab(editor_tab_id) => {
                let editor_tab = tab
                    .main_split
                    .editor_tabs
                    .with_untracked(|tabs| tabs.get(editor_tab_id).copied())?;
                Child::EditorTab(
                    cx.new(|cx| EditorTabView::new(tab.clone(), editor_tab, cx)),
                )
            }
            SplitContent::Split(split_id) => {
                let split = tab
                    .main_split
                    .splits
                    .with_untracked(|splits| splits.get(split_id).copied())?;
                Child::Split(cx.new(|cx| SplitView::new(tab.clone(), split, cx)))
            }
        };
        let element = child.element();
        self.children.insert(id, child);
        Some(element)
    }
}

impl Drop for SplitView {
    fn drop(&mut self) {
        // Floem `split_list` on_cleanup: dispose the split's scope once it's gone
        let Some(split_id) = self.split.try_get_untracked().map(|s| s.split_id)
        else {
            return;
        };
        if self
            .tab
            .main_split
            .splits
            .with_untracked(|splits| splits.contains_key(&split_id))
        {
            return;
        }
        if let Some(scope) = self.split.try_get_untracked().map(|s| s.scope) {
            scope.dispose();
        }
    }
}

fn read_frame(tab: &WindowTabData, split: RwSignal<SplitData>) -> Option<Frame> {
    let config = tab.common.config.get();
    let (direction, children) = split.try_with(|s| {
        s.map(|s| {
            (
                s.direction,
                s.children
                    .iter()
                    .map(|(size, c)| (size.get(), c.clone()))
                    .collect::<Vec<_>>(),
            )
        })
    })?;
    let rects = children
        .iter()
        .map(|(_, c)| content_rect(tab, c, true))
        .collect();
    Some(Frame {
        config,
        direction,
        children,
        rects,
    })
}

/// Floem `on_resize`/`on_move` for one child: rect relative to the split, window origin.
fn record_layout(
    tab: &WindowTabData,
    content: &SplitContent,
    rect: Rect,
    origin: Point,
) {
    match content {
        SplitContent::EditorTab(editor_tab_id) => {
            let changed = tab
                .main_split
                .editor_tabs
                .with_untracked(|tabs| tabs.get(editor_tab_id).copied())
                .is_some_and(|t| {
                    t.with_untracked(|t| {
                        t.layout_rect != rect || t.window_origin != origin
                    })
                });
            if changed {
                tab.main_split.editor_tab_update_layout(
                    editor_tab_id,
                    Some(origin),
                    Some(rect),
                );
            }
        }
        SplitContent::Split(split_id) => {
            if let Some(split) = tab
                .main_split
                .splits
                .with_untracked(|splits| splits.get(split_id).copied())
            {
                let changed = split.with_untracked(|s| {
                    s.layout_rect != rect || s.window_origin != origin
                });
                if changed {
                    split.update(|s| {
                        s.layout_rect = rect;
                        s.window_origin = origin;
                    });
                }
            }
        }
    }
}

fn to_rect(b: Bounds<Pixels>, origin: gpui::Point<Pixels>) -> Rect {
    let x = f32::from(b.origin.x - origin.x) as f64;
    let y = f32::from(b.origin.y - origin.y) as f64;
    Rect::new(
        x,
        y,
        x + f32::from(b.size.width) as f64,
        y + f32::from(b.size.height) as f64,
    )
}

/// Lapce `split_resize_border`'s pointer-move handler.
fn resize(
    tab: &WindowTabData,
    split: RwSignal<SplitData>,
    index: usize,
    shift: f64,
) {
    let rects = split.with_untracked(|split| {
        split
            .children
            .iter()
            .map(|(_, c)| content_rect(tab, c, false))
            .collect::<Vec<Rect>>()
    });
    let direction = split.with_untracked(|s| s.direction);
    match direction {
        SplitDirection::Vertical => {
            let left = rects[index - 1].width();
            let right = rects[index].width();
            let left = left + shift;
            let right = right - shift;
            let total_width = rects.iter().map(|r| r.width()).sum::<f64>();
            split.with_untracked(|split| {
                for (i, (size, _)) in split.children.iter().enumerate() {
                    if i == index - 1 {
                        size.set(left / total_width);
                    } else if i == index {
                        size.set(right / total_width);
                    } else {
                        size.set(rects[i].width() / total_width);
                    }
                }
            })
        }
        SplitDirection::Horizontal => {
            let up = rects[index - 1].height();
            let down = rects[index].height();
            let up = up + shift;
            let down = down - shift;
            let total_height = rects.iter().map(|r| r.height()).sum::<f64>();
            split.with_untracked(|split| {
                for (i, (size, _)) in split.children.iter().enumerate() {
                    if i == index - 1 {
                        size.set(up / total_height);
                    } else if i == index {
                        size.set(down / total_height);
                    } else {
                        size.set(rects[i].height() / total_height);
                    }
                }
            })
        }
    }
}

impl Render for SplitView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (tab, split) = (self.tab.clone(), self.split);
        let Some(frame) = self.tracker.track(move || read_frame(&tab, split)) else {
            return div().into_any_element();
        };
        let config = frame.config.clone();
        let c = |name| color(&config, name);
        let vertical = frame.direction == SplitDirection::Vertical;

        let ids: Vec<u64> = frame.children.iter().map(|(_, c)| c.id()).collect();
        self.children.retain(|id, _| ids.contains(id));

        let mut items = Vec::new();
        for (i, (size, content)) in frame.children.iter().enumerate() {
            let Some(element) = self.child(content, cx) else {
                continue;
            };
            let child_bounds = self.child_bounds.clone();
            items.push(
                div()
                    .relative()
                    .flex_grow(*size as f32)
                    .flex_basis(px(0.))
                    .min_w_0()
                    .min_h_0()
                    .when(vertical, |d| d.h_full())
                    .when(!vertical, |d| d.w_full())
                    .child(element)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                child_bounds.borrow_mut().insert(i, bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
            );
        }

        // Lapce `split_border`: a 1px line centered in a 4px strip at each boundary
        let borders = frame.rects.iter().skip(1).map(|rect| {
            let line = div().bg(c(LapceColor::LAPCE_BORDER));
            let strip = div().absolute().flex().justify_center();
            if vertical {
                strip
                    .left(px(rect.x0 as f32 - 2.0))
                    .top_0()
                    .w(px(4.))
                    .h_full()
                    .flex_row()
                    .child(line.w(px(1.)).h_full())
            } else {
                strip
                    .top(px(rect.y0 as f32 - 2.0))
                    .left_0()
                    .h(px(4.))
                    .w_full()
                    .flex_col()
                    .child(line.h(px(1.)).w_full())
            }
        });

        // Lapce `split_resize_border`
        let dragging = self.drag.get().map(|(i, _)| i);
        let handles = frame.rects.iter().enumerate().skip(1).map(|(index, rect)| {
            let (drag, bounds, rects) =
                (self.drag.clone(), self.bounds.clone(), frame.rects.clone());
            let caret = c(LapceColor::EDITOR_CARET);
            let handle = div()
                .id(("split-resize", index))
                .absolute()
                .hover(move |s| s.bg(caret))
                .when(dragging == Some(index), |d| d.bg(caret))
                .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                    cx.stop_propagation();
                    let Some(b) = bounds.get() else { return };
                    let pos = if vertical {
                        f32::from(e.position.x - b.origin.x) as f64 - rects[index].x0
                    } else {
                        f32::from(e.position.y - b.origin.y) as f64 - rects[index].y0
                    };
                    drag.set(Some((index, pos)));
                });
            if vertical {
                handle
                    .left(px(rect.x0 as f32))
                    .top_0()
                    .w(px(4.))
                    .h_full()
                    .cursor_col_resize()
            } else {
                handle
                    .top(px(rect.y0 as f32))
                    .left_0()
                    .h(px(4.))
                    .w_full()
                    .cursor_row_resize()
            }
        });

        // After the children: record layouts (Floem on_resize/on_move) and drive a resize drag.
        let recorder = {
            let (tab, split) = (self.tab.clone(), self.split);
            let (child_bounds, own) =
                (self.child_bounds.clone(), self.bounds.clone());
            let drag = self.drag.clone();
            let children: Vec<SplitContent> =
                frame.children.iter().map(|(_, c)| c.clone()).collect();
            let entity = cx.entity().downgrade();
            canvas(
                move |bounds, _, _| {
                    own.set(Some(bounds));
                    let child_bounds = child_bounds.borrow();
                    for (i, content) in children.iter().enumerate() {
                        if let Some(b) = child_bounds.get(&i) {
                            let origin = Point::new(
                                f32::from(b.origin.x) as f64,
                                f32::from(b.origin.y) as f64,
                            );
                            record_layout(
                                &tab,
                                content,
                                to_rect(*b, bounds.origin),
                                origin,
                            );
                        }
                    }
                    (tab, split, drag, bounds)
                },
                move |_, (tab, split, drag, bounds), window, _| {
                    if drag.get().is_none() {
                        return;
                    }
                    {
                        let (tab, drag, entity) =
                            (tab.clone(), drag.clone(), entity.clone());
                        window.on_mouse_event(
                            move |e: &MouseMoveEvent, phase, _, cx| {
                                if !phase.bubble() {
                                    return;
                                }
                                let Some((index, start)) = drag.get() else {
                                    return;
                                };
                                let rect = content_rect(
                                    &tab,
                                    &split.with_untracked(|s| {
                                        s.children[index].1.clone()
                                    }),
                                    false,
                                );
                                let shift = if vertical {
                                    f32::from(e.position.x - bounds.origin.x) as f64
                                        - rect.x0
                                        - start
                                } else {
                                    f32::from(e.position.y - bounds.origin.y) as f64
                                        - rect.y0
                                        - start
                                };
                                resize(&tab, split, index, shift);
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            },
                        );
                    }
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && drag.take().is_some() {
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };

        div()
            .size_full()
            .relative()
            .flex()
            .when(vertical, |d| d.flex_row())
            .when(!vertical, |d| d.flex_col())
            .children(items)
            .children(borders)
            .children(handles)
            .child(recorder)
            .into_any_element()
    }
}
