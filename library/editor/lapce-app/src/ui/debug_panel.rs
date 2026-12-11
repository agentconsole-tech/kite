//! The debug panel (Phase 8.7): GPUI counterpart of Lapce's `debug_panel` /
//! `debug_processes` / `debug_process_icons` / `variables_view` / `debug_stack_frames` /
//! `debug_stack_traces` / `breakpoints_view` (lapce-app/src/panel/debug_view.rs), over the
//! verbatim `TerminalPanelData` (run/debug processes, DAPs) and `RunDebugData` (breakpoints).
//!
//! - **Processes** (150px): one row per run/debug terminal, oldest first: the mode icon (start /
//!   run errors / debug / disconnect for run or debug, running or stopped), the config name,
//!   and, while the row is hovered or is the active process, the controls. Run: Restart, Stop
//!   (disabled once stopped), Close. Debug: Continue / Step Over / Step Into / Step Out (enabled
//!   while paused), Pause (enabled while running), Restart, Stop, Close. A click makes the
//!   process active and focuses its terminal. The active row has `PANEL_CURRENT_BACKGROUND`,
//!   hovered rows 0.3 × `PANEL_HOVERED_BACKGROUND`.
//! - **Variables** (flexible): the active DAP's scope/variable tree while it is paused and its
//!   process is running, one `ui_line_height` row each, indented 10px per level: a chevron
//!   (transparent without children), the name, ": type" (type color) for expandable items, or
//!   " = value" for leaves. A click on an expandable item toggles it (`toggle_expand`, which
//!   fetches children lazily).
//! - **Stack Frames** (flexible): per thread of the active DAP (the stopped thread first) a
//!   header (the thread id; a click folds it), then, while expanded and paused, the frames:
//!   name and dim italic "file:line" (no source: dim, no file). A click jumps to the frame
//!   (when it has a source) and loads its scopes (`DapFrameScopes`).
//! - **Breakpoints** (150px): per breakpoint a Remove icon, the active checkbox (toggles), the
//!   "file:line" and the dim folder relative to the workspace; a click jumps to the line.
//!
//! Difference: variable rows don't scroll horizontally (upstream's `min_width_full` scroll);
//! long rows clip.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use floem::reactive::{SignalGet, SignalUpdate, SignalWith, ViewTracker};
use gpui::{
    AnyElement, Context, IntoElement, MouseButton, Render, Window, div, prelude::*,
    uniform_list,
};
use lapce_rpc::{
    dap_types::{DapId, StackFrame, ThreadId},
    terminal::TermId,
};

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    debug::{DapVariable, DapVariableViewdata, LapceBreakpoint, RunDebugMode},
    editor::location::{EditorLocation, EditorPosition},
    panel::{data::PanelSection, position::PanelPosition},
    terminal::panel::TerminalPanelData,
    ui::{
        components::{button::clickable_icon, checkbox::checkbox, icon::lapce_icon},
        panel_section::{SectionHeight, foldable_section, sections},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

#[derive(Clone)]
struct Process {
    term_id: TermId,
    name: String,
    mode: RunDebugMode,
    stopped: bool,
    paused: bool,
}

#[derive(Clone)]
struct Thread {
    dap_id: DapId,
    thread_id: ThreadId,
    expanded: floem::reactive::RwSignal<bool>,
    /// Empty while folded or running (upstream's `expanded && stopped`).
    frames: Vec<StackFrame>,
}

struct Frame {
    config: Arc<LapceConfig>,
    line_height: f32,
    processes: Vec<Process>,
    active_term: Option<TermId>,
    variables: DapVariable,
    threads: Vec<Thread>,
    breakpoints: Vec<(PathBuf, LapceBreakpoint)>,
    open: [bool; 4],
}

pub struct DebugPanelView {
    tab: Rc<WindowTabData>,
    position: PanelPosition,
    /// Upstream `is_hovered` per process row.
    hovered: Option<TermId>,
    tracker: ViewTracker,
}

/// The active DAP's process has exited (upstream's `process_stopped`, default true).
fn process_stopped(terminal: &TerminalPanelData, term_id: &TermId) -> bool {
    terminal
        .get_terminal(term_id)
        .and_then(|t| t.run_debug.with(|r| r.as_ref().map(|r| r.stopped)))
        .unwrap_or(true)
}

impl DebugPanelView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tab,
            position,
            hovered: None,
            tracker: ViewTracker::new(cx),
        }
    }

    fn read_frame(&self) -> Frame {
        let tab = &self.tab;
        let terminal = &tab.terminal;
        let processes = terminal
            .run_debug_process(true)
            .into_iter()
            .map(|(term_id, p)| {
                let dap_id = p.config.dap_id;
                let paused = terminal
                    .debug
                    .daps
                    .with(|daps| daps.get(&dap_id).map(|d| d.stopped))
                    .map(|s| s.get())
                    .unwrap_or(false);
                Process {
                    term_id,
                    name: p.config.name.clone(),
                    mode: p.mode,
                    stopped: p.stopped,
                    paused,
                }
            })
            .collect();

        let dap = terminal.get_active_dap(true);
        // upstream `variables_view`'s list
        let variables = dap
            .as_ref()
            .map(|dap| {
                if !dap.stopped.get() || process_stopped(terminal, &dap.term_id) {
                    DapVariable::default()
                } else {
                    dap.variables.get()
                }
            })
            .unwrap_or_default();
        // upstream `debug_stack_traces`' list
        let threads = match &dap {
            Some(dap) if !process_stopped(terminal, &dap.term_id) => {
                let main_thread = dap.thread_id.get();
                let stopped = dap.stopped.get();
                let mut threads: Vec<Thread> = dap
                    .stack_traces
                    .get()
                    .into_iter()
                    .map(|(thread_id, trace)| Thread {
                        dap_id: dap.dap_id,
                        thread_id,
                        expanded: trace.expanded,
                        frames: if trace.expanded.get() && stopped {
                            trace.frames.get().into_iter().collect()
                        } else {
                            Vec::new()
                        },
                    })
                    .collect();
                threads.sort_by_key(|t| main_thread != Some(t.thread_id));
                threads
            }
            _ => Vec::new(),
        };
        let breakpoints = terminal
            .debug
            .breakpoints
            .get()
            .into_iter()
            .flat_map(|(path, bps)| {
                bps.into_values().map(move |b| (path.clone(), b))
            })
            .collect();
        let open = |s| tab.panel.section_open(s).get();
        Frame {
            config: tab.common.config.get(),
            line_height: tab.common.ui_line_height.get() as f32,
            processes,
            active_term: terminal.debug.active_term.get(),
            variables,
            threads,
            breakpoints,
            open: [
                open(PanelSection::Process),
                open(PanelSection::Variable),
                open(PanelSection::StackFrame),
                open(PanelSection::Breakpoint),
            ],
        }
    }

    /// Upstream `debug_processes`.
    fn processes(
        &self,
        frame: &Frame,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = &frame.config;
        let hovered_bg = t.c(LapceColor::PANEL_HOVERED_BACKGROUND).opacity(0.3);
        let rows = frame.processes.iter().enumerate().map(|(i, p)| {
            let term_id = p.term_id;
            let is_active = frame.active_term == Some(term_id);
            let show_icons = is_active || self.hovered == Some(term_id);
            let icon = match (&p.mode, p.stopped) {
                (RunDebugMode::Run, false) => LapceIcons::START,
                (RunDebugMode::Run, true) => LapceIcons::RUN_ERRORS,
                (RunDebugMode::Debug, false) => LapceIcons::DEBUG,
                (RunDebugMode::Debug, true) => LapceIcons::DEBUG_DISCONNECT,
            };
            let terminal = self.tab.terminal.clone();
            div()
                .id(("debug-process", i))
                .debug_selector(move || format!("debug-process-{i}"))
                .flex()
                .w_full()
                .items_center()
                .py(sz(6.))
                .cursor_pointer()
                .when(is_active, |d| {
                    d.bg(t.c(LapceColor::PANEL_CURRENT_BACKGROUND))
                })
                .hover(move |s| s.bg(hovered_bg))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.hovered = Some(term_id);
                    } else if this.hovered == Some(term_id) {
                        this.hovered = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    terminal.debug.active_term.set(Some(term_id));
                    terminal.focus_terminal(term_id);
                })
                .child(div().my(sz(5.)).mx(sz(10.)).child(lapce_icon(
                    &config.ui_svg(icon),
                    Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                    t.icon_size(),
                )))
                .child(
                    div()
                        .flex_grow(1.)
                        .flex_basis(gpui::px(0.))
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(p.name.clone()),
                )
                .when(show_icons, |d| {
                    d.child(process_icons(&self.tab.terminal, p, i, t))
                })
        });
        div()
            .id("debug-processes")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    /// Upstream `variables_view`.
    fn variables(&self, frame: &Frame, t: &Theme) -> AnyElement {
        use floem::views::VirtualVector;
        let mut root = frame.variables.clone();
        let count = root.total_len();
        let rows: Vec<DapVariableViewdata> = root.slice(0..count).collect();
        let theme = t.clone();
        let terminal = self.tab.terminal.clone();
        let line_height = frame.line_height;
        let list =
            uniform_list("debug-variables", rows.len(), move |range, _, _| {
                let t = &theme;
                let config = &t.0;
                range
                    .map(|i| {
                        let node = &rows[i];
                        let reference = node.item.reference();
                        let ty = node.item.ty().unwrap_or("").to_string();
                        let type_exists = !ty.is_empty();
                        let chevron_color = if reference > 0 {
                            t.c(LapceColor::LAPCE_ICON_ACTIVE)
                        } else {
                            gpui::transparent_black()
                        };
                        let type_color = config
                            .style_color("type")
                            .map(crate::ui::to_hsla)
                            .unwrap_or(t.c(LapceColor::EDITOR_FOREGROUND));
                        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
                        let terminal = terminal.clone();
                        let parent = node.parent.clone();
                        div()
                            .id(("debug-variable", i))
                            .debug_selector(move || format!("debug-variable-{i}"))
                            .flex()
                            .items_center()
                            .w_full()
                            .h(sz(line_height))
                            .pr(sz(10.))
                            .pl(sz((node.level * 10) as f32))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .when(reference > 0, |d| d.hover(move |s| s.bg(hover)))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                if reference == 0 {
                                    return;
                                }
                                if let Some(dap) = terminal.get_active_dap(false) {
                                    let stopped = terminal
                                        .get_terminal(&dap.term_id)
                                        .and_then(|t| {
                                            t.run_debug.with_untracked(|r| {
                                                r.as_ref().map(|r| r.stopped)
                                            })
                                        })
                                        .unwrap_or(true);
                                    if !stopped {
                                        dap.toggle_expand(parent.clone(), reference);
                                    }
                                }
                            })
                            .child(div().ml(sz(10.)).child(lapce_icon(
                                &config.ui_svg(if node.expanded {
                                    LapceIcons::ITEM_OPENED
                                } else {
                                    LapceIcons::ITEM_CLOSED
                                }),
                                Some(chevron_color),
                                t.icon_size(),
                            )))
                            .child(node.item.name().to_string())
                            .when(type_exists && reference > 0, |d| {
                                d.child(": ").child(
                                    div().text_color(type_color).child(ty.clone()),
                                )
                            })
                            .when(reference == 0, |d| {
                                d.child(format!(
                                    " = {}",
                                    node.item.value().unwrap_or("")
                                ))
                            })
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            })
            .size_full();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(list)
            .into_any_element()
    }

    /// Upstream `debug_stack_traces` / `debug_stack_frames`.
    fn stack_frames(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let dim = t.c(LapceColor::EDITOR_DIM);
        let internal_command = self.tab.common.internal_command;
        let threads = frame.threads.iter().enumerate().map(|(ti, thread)| {
            let expanded = thread.expanded;
            let header = div()
                .id(("debug-thread", ti))
                .debug_selector(move || format!("debug-thread-{ti}"))
                .w_full()
                .px(sz(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    expanded.update(|e| *e = !*e);
                })
                .child(thread.thread_id.to_string());
            let dap_id = thread.dap_id;
            let frames = thread.frames.iter().enumerate().map(move |(fi, f)| {
                let full_path = f.source.as_ref().and_then(|s| s.path.clone());
                let (line, col) =
                    (f.line.saturating_sub(1), f.column.saturating_sub(1));
                let file = full_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let has_source = !file.is_empty();
                let frame_id = f.id;
                div()
                    .id(("debug-frame", ti * 10_000 + fi))
                    .debug_selector(move || format!("debug-frame-{ti}-{fi}"))
                    .flex()
                    .w_full()
                    .pl(sz(20.))
                    .pr(sz(10.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .when(!has_source, |d| d.text_color(dim))
                    .hover(move |s| s.bg(hover))
                    .when(has_source, |d| d.cursor_pointer())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if let Some(path) = full_path.clone() {
                            internal_command.send(InternalCommand::JumpToLocation {
                                location: EditorLocation {
                                    path,
                                    position: Some(EditorPosition::Position(
                                        lsp_types::Position {
                                            line: line as u32,
                                            character: col as u32,
                                        },
                                    )),
                                    scroll_offset: None,
                                    ignore_unconfirmed: false,
                                    same_editor_tab: false,
                                },
                            });
                        }
                        internal_command.send(InternalCommand::DapFrameScopes {
                            dap_id,
                            frame_id,
                        });
                    })
                    .child(f.name.clone())
                    .when(has_source, |d| {
                        d.child(
                            div()
                                .ml(sz(10.))
                                .text_color(dim)
                                .italic()
                                .child(format!("{file}:{}", f.line)),
                        )
                    })
            });
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(header)
                .children(frames)
        });
        div()
            .id("debug-stack-frames")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(threads)
            .into_any_element()
    }

    /// Upstream `breakpoints_view`.
    fn breakpoints(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let breakpoints = self.tab.terminal.debug.breakpoints;
        let internal_command = self.tab.common.internal_command;
        let workspace = self.tab.common.workspace.clone();
        let rows = frame.breakpoints.iter().enumerate().map(|(i, (path, bp))| {
            let line = bp.line;
            let full_path = path.clone();
            let rel = workspace
                .path
                .as_ref()
                .and_then(|w| path.strip_prefix(w).ok())
                .unwrap_or(path)
                .to_path_buf();
            let file_name = rel
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let folder = rel
                .parent()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let (close_path, toggle_path, jump_path) =
                (full_path.clone(), full_path.clone(), full_path);
            div()
                .id(("debug-breakpoint", i))
                .debug_selector(move || format!("debug-breakpoint-{i}"))
                .flex()
                .items_center()
                .w_full()
                .px(sz(10.))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    internal_command.send(InternalCommand::JumpToLocation {
                        location: EditorLocation {
                            path: jump_path.clone(),
                            position: Some(EditorPosition::Line(line)),
                            scroll_offset: None,
                            ignore_unconfirmed: false,
                            same_editor_tab: false,
                        },
                    });
                })
                .child(
                    div()
                        .debug_selector(move || {
                            format!("debug-breakpoint-remove-{i}")
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation()
                        })
                        .child(clickable_icon(
                            ("debug-breakpoint-remove", i),
                            t,
                            LapceIcons::CLOSE,
                            move |_, _| {
                                breakpoints.update(|b| {
                                    if let Some(b) = b.get_mut(&close_path) {
                                        b.remove(&line);
                                    }
                                });
                            },
                            false,
                            false,
                            "Remove",
                        )),
                )
                .child(
                    div()
                        .id(("debug-breakpoint-check", i))
                        .debug_selector({
                            let active = bp.active;
                            move || format!("debug-breakpoint-check-{i}-{active}")
                        })
                        .mr(sz(6.))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            breakpoints.update(|b| {
                                if let Some(bp) = b
                                    .get_mut(&toggle_path)
                                    .and_then(|b| b.get_mut(&line))
                                {
                                    bp.active = !bp.active;
                                }
                            });
                        })
                        .child(checkbox(t, bp.active)),
                )
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(format!("{file_name}:{}", line + 1)),
                )
                .when(!folder.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_grow(1.)
                            .flex_basis(gpui::px(0.))
                            .min_w_0()
                            .ml(sz(6.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(t.c(LapceColor::EDITOR_DIM))
                            .child(folder),
                    )
                })
        });
        div()
            .id("debug-breakpoints")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }
}

/// Upstream `debug_process_icons`.
fn process_icons(
    terminal: &TerminalPanelData,
    p: &Process,
    i: usize,
    t: &Theme,
) -> AnyElement {
    let term_id = p.term_id;
    let (paused, stopped) = (p.paused, p.stopped);
    let icon = |name: &'static str,
                icon: &'static str,
                disabled: bool,
                tooltip: &'static str,
                f: fn(&TerminalPanelData, TermId)| {
        let terminal = terminal.clone();
        div()
            .debug_selector(move || {
                format!("debug-process-{i}-{name}-{}", !disabled)
            })
            .mr(sz(4.))
            .child(clickable_icon(
                (name, i),
                t,
                icon,
                move |_, _| f(&terminal, term_id),
                false,
                disabled,
                tooltip,
            ))
            .into_any_element()
    };
    let restart = icon(
        "restart",
        LapceIcons::DEBUG_RESTART,
        false,
        "Restart",
        |t, id| {
            t.restart_run_debug(id);
        },
    );
    let stop = icon("stop", LapceIcons::DEBUG_STOP, stopped, "Stop", |t, id| {
        t.stop_run_debug(id);
    });
    let close = icon("close", LapceIcons::CLOSE, false, "Close", |t, id| {
        t.close_terminal(&id);
    });
    let icons: Vec<AnyElement> = match p.mode {
        RunDebugMode::Run => vec![restart, stop, close],
        RunDebugMode::Debug => vec![
            icon(
                "continue",
                LapceIcons::DEBUG_CONTINUE,
                !paused || stopped,
                "Continue",
                |t, id| {
                    t.dap_continue(id);
                },
            ),
            icon(
                "pause",
                LapceIcons::DEBUG_PAUSE,
                paused || stopped,
                "Pause",
                |t, id| {
                    t.dap_pause(id);
                },
            ),
            icon(
                "step-over",
                LapceIcons::DEBUG_STEP_OVER,
                !paused || stopped,
                "Step Over",
                |t, id| {
                    t.dap_step_over(id);
                },
            ),
            icon(
                "step-into",
                LapceIcons::DEBUG_STEP_INTO,
                !paused || stopped,
                "Step Into",
                |t, id| {
                    t.dap_step_into(id);
                },
            ),
            icon(
                "step-out",
                LapceIcons::DEBUG_STEP_OUT,
                !paused || stopped,
                "Step Out",
                |t, id| {
                    t.dap_step_out(id);
                },
            ),
            restart,
            stop,
            close,
        ],
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        // upstream: the first icon has a 4px (run) / 6px (debug) left margin
        .pl(sz(if p.mode == RunDebugMode::Run { 4. } else { 6. }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(icons)
        .into_any_element()
}

impl Render for DebugPanelView {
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
        let panel = self.tab.panel.clone();
        let empty = || div().into_any_element();
        let processes = if frame.open[0] {
            self.processes(&frame, &t, cx)
        } else {
            empty()
        };
        let variables = if frame.open[1] {
            self.variables(&frame, &t)
        } else {
            empty()
        };
        let stack_frames = if frame.open[2] {
            self.stack_frames(&frame, &t)
        } else {
            empty()
        };
        let breakpoints = if frame.open[3] {
            self.breakpoints(&frame, &t)
        } else {
            empty()
        };
        let section = |id, name, s, height, content| {
            foldable_section(
                &t,
                id,
                name,
                panel.section_open(s),
                height,
                self.position,
                content,
            )
            .into_any_element()
        };
        sections(
            self.position,
            vec![
                section(
                    "processes",
                    "Processes",
                    PanelSection::Process,
                    SectionHeight::Px(150.),
                    processes,
                ),
                section(
                    "variables",
                    "Variables",
                    PanelSection::Variable,
                    SectionHeight::Flex,
                    variables,
                ),
                section(
                    "stack-frames",
                    "Stack Frames",
                    PanelSection::StackFrame,
                    SectionHeight::Flex,
                    stack_frames,
                ),
                section(
                    "breakpoints",
                    "Breakpoints",
                    PanelSection::Breakpoint,
                    SectionHeight::Px(150.),
                    breakpoints,
                ),
            ],
        )
        .debug_selector(|| "debug-panel".into())
        .line_height(gpui::relative(1.6))
        .text_color(t.c(LapceColor::PANEL_FOREGROUND))
    }
}
