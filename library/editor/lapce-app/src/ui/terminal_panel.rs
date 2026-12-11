//! The terminal panel (Phase 9.2): GPUI counterpart of Lapce's `terminal_panel` /
//! `terminal_tab_header` / `terminal_tab_split` / `terminal_tab_content`
//! (lapce-app/src/panel/terminal_view.rs), over the verbatim `TerminalPanelData`.
//!
//! - **Header** (bordered below): the terminal tabs, 200px each, scrolling horizontally: the
//!   icon (terminal, or the run/debug state: start / run errors / debug / disconnect), the title
//!   (the run config's name for task terminals, else the terminal's title), Close, and a
//!   separator on the right. The active tab is underlined (2px, `LAPCE_TAB_ACTIVE_UNDERLINE`
//!   while the panel has focus, else the inactive color). A press activates a tab. Then the
//!   New Terminal button. A double click on the header maximizes the panel.
//! - **Content**: the active tab's terminals side by side (split terminals), each padded 10px
//!   horizontally, a border between them; a press makes one the tab's active terminal. Every
//!   tab's terminal views stay alive while their terminals exist (upstream's `tab` view), and
//!   are dropped when their terminal goes (`TerminalView`'s drop closes the PTY, as upstream).
//! - A press anywhere gives the panel focus.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use floem::reactive::{SignalGet, SignalUpdate, SignalWith, ViewTracker};
use gpui::{
    AnyElement, Context, Entity, IntoElement, MouseButton, Render, Window, div,
    prelude::*, px,
};
use lapce_rpc::terminal::TermId;

use crate::{
    command::LapceWorkbenchCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    debug::RunDebugMode,
    panel::kind::PanelKind,
    terminal::{data::TerminalData, tab::TerminalTabData},
    ui::{
        components::{button::clickable_icon, icon::lapce_icon},
        terminal_view::TerminalView,
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

struct TabRow {
    tab: TerminalTabData,
    title: String,
    icon: &'static str,
    terminals: Vec<TerminalData>,
}

struct Frame {
    config: Arc<LapceConfig>,
    tabs: Vec<TabRow>,
    active: usize,
    focused: bool,
}

pub struct TerminalPanelView {
    tab: Rc<WindowTabData>,
    views: HashMap<TermId, Entity<TerminalView>>,
    tracker: ViewTracker,
}

impl TerminalPanelView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            views: HashMap::new(),
            tracker: ViewTracker::new(cx),
        }
    }

    /// The view of a terminal (tests).
    pub fn terminal_view(&self, term_id: TermId) -> Option<Entity<TerminalView>> {
        self.views.get(&term_id).cloned()
    }

    fn read_frame(&self) -> Frame {
        let terminal = &self.tab.terminal;
        let (active, tabs) = terminal
            .tab_info
            .with(|info| (info.active, info.tabs.clone()));
        let tabs = tabs
            .into_iter()
            .enumerate()
            .map(|(i, (index, tab))| {
                // upstream keeps each tab's index signal current
                if index.get_untracked() != i {
                    index.set(i);
                }
                let active_terminal = tab.active_terminal(true);
                let run = active_terminal.as_ref().and_then(|t| {
                    t.run_debug.with(|r| {
                        r.as_ref()
                            .map(|r| (r.config.name.clone(), r.mode, r.stopped))
                    })
                });
                let title = match &run {
                    Some((name, _, _)) => name.clone(),
                    None => active_terminal
                        .as_ref()
                        .map(|t| t.title.get())
                        .unwrap_or_default(),
                };
                let icon = match run {
                    Some((_, RunDebugMode::Run, false)) => LapceIcons::START,
                    Some((_, RunDebugMode::Run, true)) => LapceIcons::RUN_ERRORS,
                    Some((_, RunDebugMode::Debug, false)) => LapceIcons::DEBUG,
                    Some((_, RunDebugMode::Debug, true)) => {
                        LapceIcons::DEBUG_DISCONNECT
                    }
                    None => LapceIcons::TERMINAL,
                };
                let terminals = tab
                    .terminals
                    .get()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (index, t))| {
                        if index.get_untracked() != i {
                            index.set(i);
                        }
                        t
                    })
                    .collect();
                TabRow {
                    tab,
                    title,
                    icon,
                    terminals,
                }
            })
            .collect();
        Frame {
            config: self.tab.common.config.get(),
            tabs,
            active,
            focused: self.tab.common.focus.get()
                == Focus::Panel(PanelKind::Terminal),
        }
    }

    /// Upstream `terminal_tab_header`.
    fn header(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let config = &frame.config;
        let underline = t.c(if frame.focused {
            LapceColor::LAPCE_TAB_ACTIVE_UNDERLINE
        } else {
            LapceColor::LAPCE_TAB_INACTIVE_UNDERLINE
        });
        let border = t.c(LapceColor::LAPCE_BORDER);
        let tabs = frame.tabs.iter().enumerate().map(|(i, row)| {
            let terminal = self.tab.terminal.clone();
            let close_terminal = terminal.clone();
            let terminal_tab_id = row.tab.terminal_tab_id;
            let is_active = i == frame.active;
            div()
                .id(("terminal-tab", i))
                .debug_selector(move || format!("terminal-tab-{i}"))
                .relative()
                .flex_none()
                .flex()
                .items_center()
                .w(sz(200.))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    if terminal.tab_info.with_untracked(|tab| tab.active) != i {
                        terminal.tab_info.update(|tab| tab.active = i);
                        terminal.update_debug_active_term();
                    }
                })
                .child(div().px(sz(10.)).py(sz(12.)).child(lapce_icon(
                    &config.ui_svg(row.icon),
                    Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                    t.icon_size(),
                )))
                .child(
                    div()
                        .flex_grow(1.)
                        .flex_basis(px(0.))
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .mx(sz(6.))
                        .debug_selector(move || format!("terminal-tab-close-{i}"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation()
                        })
                        .child(clickable_icon(
                            ("terminal-tab-close", i),
                            t,
                            LapceIcons::CLOSE,
                            move |_, _| {
                                close_terminal.close_tab(Some(terminal_tab_id))
                            },
                            false,
                            false,
                            "Close",
                        )),
                )
                // the separator: header height − 15, on the right
                .child(
                    div()
                        .absolute()
                        .top(sz(7.5))
                        .bottom(sz(7.5))
                        .right_0()
                        .border_r_1()
                        .border_color(border),
                )
                // the active underline, 3px in from each side
                .when(is_active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left(sz(3.))
                            .right(sz(3.))
                            .h(sz(2.))
                            .bg(underline),
                    )
                })
        });
        let workbench_command = self.tab.common.workbench_command;
        let panel = self.tab.panel.clone();
        div()
            .id("terminal-header")
            .debug_selector(|| "terminal-header".into())
            .flex()
            .flex_none()
            .w_full()
            .items_center()
            .border_b_1()
            .border_color(border)
            .on_click(move |e, _, _| {
                if e.click_count() == 2 {
                    panel.toggle_maximize(&PanelKind::Terminal);
                }
            })
            .child(
                div()
                    .id("terminal-tabs")
                    .flex()
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                div()
                    .px(sz(10.))
                    .debug_selector(|| "terminal-new".into())
                    .child(clickable_icon(
                        "terminal-new",
                        t,
                        LapceIcons::ADD,
                        move |_, _| {
                            workbench_command
                                .send(LapceWorkbenchCommand::NewTerminalTab)
                        },
                        false,
                        false,
                        "New Terminal",
                    )),
            )
            .into_any_element()
    }

    /// The view for a terminal, created once.
    fn view_for(
        &mut self,
        terminal: &TerminalData,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        if let Some(v) = self.views.get(&terminal.term_id) {
            return v.clone();
        }
        let (data, panel) = (terminal.clone(), self.tab.terminal.clone());
        let view = cx.new(|cx| TerminalView::new(data, panel, cx));
        self.views.insert(terminal.term_id, view.clone());
        view
    }
}

impl Render for TerminalPanelView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());

        // upstream `on_cleanup`: a terminal's view goes with the terminal
        let alive: Vec<TermId> = frame
            .tabs
            .iter()
            .flat_map(|r| r.terminals.iter().map(|t| t.term_id))
            .collect();
        self.views.retain(|id, _| alive.contains(id));
        for row in &frame.tabs {
            for terminal in &row.terminals {
                self.view_for(terminal, cx);
            }
        }

        let border = t.c(LapceColor::LAPCE_BORDER);
        // upstream `terminal_tab_split` for the active tab
        let content = frame.tabs.get(frame.active).map(|row| {
            let active = row.tab.active;
            let splits = row.terminals.iter().enumerate().map(|(i, terminal)| {
                let view = self.views[&terminal.term_id].clone();
                div()
                    .id(("terminal-split", i))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(sz(10.))
                    .when(i > 0, |d| d.border_l_1().border_color(border))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| active.set(i))
                    .on_mouse_down(MouseButton::Right, move |_, _, _| active.set(i))
                    .child(view)
            });
            div().flex().size_full().children(splits)
        });

        let focus = self.tab.common.focus;
        div()
            .id("terminal-panel")
            .debug_selector(|| "terminal-panel".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .text_color(t.c(LapceColor::PANEL_FOREGROUND))
            .on_any_mouse_down(move |_, _, _| {
                if focus.get_untracked() != Focus::Panel(PanelKind::Terminal) {
                    focus.set(Focus::Panel(PanelKind::Terminal));
                }
            })
            .child(self.header(&frame, &t))
            .child(div().relative().flex_1().min_h_0().children(content))
    }
}
