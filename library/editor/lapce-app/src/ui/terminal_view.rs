//! One terminal (Phase 9.1): GPUI counterpart of Lapce's `TerminalView`
//! (lapce-app/src/terminal/view.rs), drawing the verbatim `TerminalData`'s alacritty `Term`.
//!
//! Lapce's design is kept: the proxy owns the PTY, output is parsed into the `Term` on the
//! terminal update thread (`terminal/event.rs`), which then asks the window to repaint; keys go
//! through Lapce's keymaps to `TerminalData` (`send_keypress` / `receive_char`).
//!
//! **Drawing** (upstream `paint` / `paint_content` / `paint_line_content`, the spike S7 way):
//! - cell size: the advance of "W" in the terminal font, `terminal_line_height` rows; glyphs
//!   vertically centered in the row like upstream's `char_y`
//! - the selection (whole rows between start and end, block-aware), or, outside terminal mode
//!   (modal), the cursor's row in `EDITOR_CURRENT_LINE`
//! - per row: merged background runs (cells whose background differs from
//!   `TERMINAL_BACKGROUND`), the cursor (filled when focused, else outlined; `LAPCE_ERROR` once
//!   a run/debug process stopped, `TERMINAL_CURSOR` in terminal mode, else `EDITOR_CARET`), then
//!   the text. Colors are Lapce's `terminal_get_color`; dim is 0.66 alpha; inverse swaps; the
//!   cell under a focused cursor takes the background color; bold is the bold face.
//! - upstream lays out one text layout per character; here each row is shaped once (style runs)
//!   and every glyph is placed on its cell's column, so the grid stays exact.
//! - a launch error replaces the grid with "Terminal failed to launch. Error: ..."
//!
//! **Pointer** (upstream's `MouseAction` state machine, verbatim): a click clears the selection
//! (ctrl-click opens a `path.rs:line[:col]` link in the editor); press-move-release selects the
//! range; a double click selects the word (alacritty semantic search); a right click inside the
//! selection copies it. The wheel scrolls the scrollback (`wheel_scroll`).
//!
//! **NEW (G32, not in Lapce; decided 2026-11-22: ship all four):**
//! - italic text; underline, double / curly / dotted / dashed underline and strikethrough
//!   (upstream collected no underlines and ignored italic); combining marks draw with their cell
//! - mouse reporting (SGR, `ESC [ < b ; x ; y M/m`) while the program asks for it (htop, tmux,
//!   vim `mouse=a`): presses, releases, drags and the wheel go to the program; Shift keeps
//!   Lapce's selection. In the alternate screen with alternate scroll, the wheel sends arrows.
//! - IME: the view is a GPUI input handler in terminal mode; the preedit is drawn at the cursor
//!   and the committed text goes to `receive_char`
//! - application cursor keys (DECCKM) are in `TerminalData::send_keypress`

use std::{sync::Arc, time::SystemTime};

use alacritty_terminal::{
    grid::Dimensions,
    index::Side,
    selection::{Selection, SelectionType},
    term::{TermMode, cell::Flags, test::TermSize},
};
use floem::{
    ViewId,
    action::show_context_menu,
    menu::{Menu, MenuItem},
    peniko::kurbo::Point,
    reactive::{SignalGet, SignalTrack, SignalWith, ViewTracker},
    views::editor::{core::register::Clipboard, text::SystemClipboard},
};
use gpui::{
    App, Bounds, Context, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Font, FontStyle, FontWeight, GlobalElementId,
    Hitbox, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, ScrollEvent,
    ShapedLine, Style, TextRun, UTF16Selection, UnderlineStyle, Window, div, fill,
    point, prelude::*, px, relative, size,
};
use lapce_core::mode::Mode;
use lsp_types::Position;
use regex::Regex;
use unicode_width::UnicodeWidthChar;

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor},
    editor::location::{EditorLocation, EditorPosition},
    keypress::KeyPressFocus,
    panel::kind::PanelKind,
    terminal::{data::TerminalData, panel::TerminalPanelData},
    ui::{theme::font_from_list, to_hsla},
    window_tab::Focus,
};

/// Threshold used for double_click/triple_click.
const CLICK_THRESHOLD: u128 = 400;

// ---------------------------------------------------------------------------------------------
// Rows: renderable content → paint-ready rows (UI-free, unit tested)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decoration {
    Underline,
    DoubleUnderline, // NEW
    Undercurl,       // NEW
    Dotted,          // NEW
    Dashed,          // NEW
    Strike,          // NEW
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellStyle {
    pub fg: Hsla,
    pub bold: bool,
    pub italic: bool, // NEW
}

#[derive(Debug, Default, Clone)]
pub struct Row {
    /// The cells' text (blanks skipped), shaped as one line.
    pub text: String,
    /// (byte offset in `text`, grid column) per cell with text
    pub cols: Vec<(usize, usize)>,
    /// (byte length, style) runs covering `text`
    pub runs: Vec<(usize, CellStyle)>,
    /// merged background spans (col start, col end, color)
    pub bgs: Vec<(usize, usize, Hsla)>,
    pub decorations: Vec<(usize, usize, Decoration, Hsla)>,
    /// the cursor's (char, column) when it's on this row
    pub cursor: Option<(char, usize)>,
}

impl Row {
    pub fn col_of_byte(&self, byte: usize) -> (usize, usize) {
        match self.cols.binary_search_by_key(&byte, |(b, _)| *b) {
            Ok(i) => self.cols[i],
            Err(0) => (0, 0),
            Err(i) => self.cols[i - 1],
        }
    }

    fn style_of_byte(&self, byte: usize) -> Option<CellStyle> {
        let mut at = 0;
        for (len, s) in &self.runs {
            if byte < at + len {
                return Some(*s);
            }
            at += len;
        }
        None
    }
}

/// Upstream `paint_content`'s per-cell decisions, collected per visible row.
pub fn build_rows<T: alacritty_terminal::event::EventListener>(
    term: &alacritty_terminal::Term<T>,
    config: &LapceConfig,
    is_focused: bool,
) -> Vec<Row> {
    let content = term.renderable_content();
    let rows = term.screen_lines();
    let offset = content.display_offset as i32;
    let term_bg = to_hsla(config.color(LapceColor::TERMINAL_BACKGROUND));
    let cursor_point = content.cursor.point;
    let mut out: Vec<Row> = vec![Row::default(); rows];
    let mut last_style: Vec<Option<CellStyle>> = vec![None; rows];

    for item in content.display_iter {
        let point = item.point;
        let cell = item.cell;
        let r = point.line.0 + offset;
        if r < 0 || r as usize >= rows {
            continue;
        }
        let r = r as usize;
        let row = &mut out[r];
        let col = point.column.0;

        let mut bg = to_hsla(config.terminal_get_color(&cell.bg, content.colors));
        let mut fg = to_hsla(config.terminal_get_color(&cell.fg, content.colors));
        // `DIM_BOLD` is `DIM | BOLD`: test single bits like upstream (spike S7)
        if cell.flags.contains(Flags::DIM) || cell.flags.contains(Flags::DIM_BOLD) {
            fg = fg.opacity(0.66);
        }
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }

        if term_bg != bg {
            match row.bgs.last_mut() {
                Some((_, end, c)) if *c == bg && *end == col => *end += 1,
                _ => row.bgs.push((col, col + 1, bg)),
            }
        }

        if point == cursor_point {
            row.cursor = Some((cell.c, col));
        }

        let bold =
            cell.flags.contains(Flags::BOLD) || cell.flags.contains(Flags::DIM_BOLD);

        if point == cursor_point && is_focused {
            fg = term_bg;
        }

        // NEW: underline styles and strikethrough
        let deco = if cell.flags.contains(Flags::UNDERCURL) {
            Some(Decoration::Undercurl)
        } else if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
            Some(Decoration::DoubleUnderline)
        } else if cell.flags.contains(Flags::DOTTED_UNDERLINE) {
            Some(Decoration::Dotted)
        } else if cell.flags.contains(Flags::DASHED_UNDERLINE) {
            Some(Decoration::Dashed)
        } else if cell.flags.contains(Flags::UNDERLINE) {
            Some(Decoration::Underline)
        } else {
            None
        };
        let strike = cell
            .flags
            .contains(Flags::STRIKEOUT)
            .then_some(Decoration::Strike);
        for d in deco.into_iter().chain(strike) {
            match row.decorations.iter_mut().rev().find(|x| x.2 == d) {
                Some((_, end, _, c)) if *c == fg && *end == col => *end = col + 1,
                _ => row.decorations.push((col, col + 1, d, fg)),
            }
        }

        if cell.c == ' ' || cell.c == '\t' {
            continue;
        }
        let style = CellStyle {
            fg,
            bold,
            italic: cell.flags.contains(Flags::ITALIC),
        };
        let start = row.text.len();
        row.text.push(cell.c);
        if let Some(zw) = cell.zerowidth() {
            row.text.extend(zw.iter()); // NEW: combining marks with their base cell
        }
        let len = row.text.len() - start;
        row.cols.push((start, col));
        match (last_style[r], row.runs.last_mut()) {
            (Some(prev), Some((l, _))) if prev == style => *l += len,
            _ => row.runs.push((len, style)),
        }
        last_style[r] = Some(style);
    }
    out
}

/// NEW: an SGR mouse report.
pub fn sgr_mouse(button: u8, col: usize, row: usize, pressed: bool) -> String {
    format!(
        "\x1b[<{};{};{}{}",
        button,
        col + 1,
        row + 1,
        if pressed { 'M' } else { 'm' }
    )
}

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, Copy, Clone)]
enum MouseAction {
    #[default]
    None,
    LeftDown {
        pos: Point,
    },
    LeftOnce {
        pos: Point,
        time: SystemTime,
    },
    LeftSelect {
        start_pos: Point,
        end_pos: Point,
    },
    LeftOnceAndDown {
        pos: Point,
        time: SystemTime,
    },
    LeftDouble {
        pos: Point,
    },
    RightDown {
        pos: Point,
    },
    RightOnce {
        pos: Point,
    },
}

/// The terminal's font in a style.
fn term_font(config: &LapceConfig, bold: bool, italic: bool) -> Font {
    let mut f = font_from_list(config.terminal_font_family());
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f.style = FontStyle::Italic;
    }
    f
}

struct Frame {
    config: Arc<LapceConfig>,
    is_focused: bool,
    mode: Mode,
    stopped: bool,
    launch_error: Option<String>,
}

pub struct TerminalView {
    pub terminal: TerminalData,
    panel: TerminalPanelData,
    /// Lapce's `ViewId` for this view (`ClearTerminalBuffer` repaints through it).
    pub view_id: ViewId,
    focus: FocusHandle,
    tracker: ViewTracker,
    frame: Option<Frame>,
    /// Last laid-out size (px), as upstream's `size`.
    size: (f32, f32),
    /// (char width, char height, line height) for the last layout.
    metrics: (f32, f32, f32),
    hyper_regs: Vec<Regex>,
    previous_mouse_action: MouseAction,
    current_mouse_action: MouseAction,
    /// NEW: IME preedit at the cursor.
    preedit: Option<String>,
    /// NEW: wheel pixels not yet reported as whole lines (mouse reporting / alternate scroll).
    wheel_px: f32,
    /// A press started here (releases are delivered even outside).
    pressed: Option<MouseButton>,
    last_is_focused: bool,
    bound: bool,
}

impl TerminalView {
    pub fn new(
        terminal: TerminalData,
        panel: TerminalPanelData,
        cx: &mut Context<Self>,
    ) -> Self {
        // for rust
        let reg =
            regex::Regex::new("[\\w\\\\/-]+\\.(rs)?(toml)?:\\d+(:\\d+)?").unwrap();
        Self {
            terminal,
            panel,
            view_id: ViewId::new(),
            focus: cx.focus_handle(),
            tracker: ViewTracker::new(cx),
            frame: None,
            size: (0., 0.),
            metrics: (8., 16., 20.),
            hyper_regs: vec![reg],
            previous_mouse_action: Default::default(),
            current_mouse_action: Default::default(),
            preedit: None,
            wheel_px: 0.,
            pressed: None,
            last_is_focused: false,
            bound: false,
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    /// The grid size (columns, rows) of the last layout.
    pub fn grid_size(&self) -> (usize, usize) {
        let raw = self.terminal.raw.get_untracked();
        let raw = raw.read();
        (raw.term.columns(), raw.term.screen_lines())
    }

    /// (char width, line height) in px.
    pub fn cell_size(&self) -> (f32, f32) {
        (self.metrics.0, self.metrics.2)
    }

    /// Upstream's focus effect: the panel has focus and this is the active tab's terminal.
    fn read_frame(&self) -> Frame {
        let panel = &self.panel;
        let is_focused = panel.common.focus.get()
            == Focus::Panel(PanelKind::Terminal)
            && panel.active_tab(true).is_some_and(|tab| {
                tab.active_terminal(true).map(|t| t.term_id)
                    == Some(self.terminal.term_id)
            });
        // the raw terminal can be replaced (restart)
        self.terminal.raw.track();
        Frame {
            config: panel.common.config.get(),
            is_focused,
            mode: self.terminal.mode.get(),
            stopped: self
                .terminal
                .run_debug
                .with(|r| r.as_ref().map(|r| r.stopped).unwrap_or(false)),
            launch_error: self.terminal.launch_error.get(),
        }
    }

    fn term_point(&self, pos: Point) -> alacritty_terminal::index::Point {
        let raw = self.terminal.raw.get_untracked();
        let raw = raw.read();
        let (cw, _, lh) = self.metrics;
        let col = (pos.x / cw as f64) as usize;
        let line_no = pos.y as i32 / (lh as i32).max(1)
            - raw.term.grid().display_offset() as i32;
        alacritty_terminal::index::Point::new(
            alacritty_terminal::index::Line(line_no),
            alacritty_terminal::index::Column(col),
        )
    }

    /// Upstream `click`: ctrl-click on a `path.rs:line[:col]` jumps there.
    fn click(&self, pos: Point) -> Option<()> {
        let position = self.term_point(pos);
        let raw = self.terminal.raw.get_untracked();
        let raw = raw.read();
        let start_point = raw.term.semantic_search_left(position);
        let end_point = raw.term.semantic_search_right(position);
        let mut selection =
            Selection::new(SelectionType::Simple, start_point, Side::Left);
        selection.update(end_point, Side::Right);
        selection.include_all();
        if let Some(selection) = selection.to_range(&raw.term) {
            let content = raw.term.bounds_to_string(selection.start, selection.end);
            if let Some(match_str) =
                self.hyper_regs.iter().find_map(|x| x.find(&content))
            {
                let hyperlink = match_str.as_str();
                let content: Vec<&str> = hyperlink.split(':').collect();
                let (file, line, col) = (
                    content.first()?,
                    content.get(1).and_then(|x: &&str| x.parse::<u32>().ok())?,
                    content
                        .get(2)
                        .and_then(|x: &&str| x.parse::<u32>().ok())
                        .unwrap_or(0),
                );
                let parent_path = self.terminal.workspace.path.as_ref()?;
                self.panel.common.internal_command.send(
                    InternalCommand::JumpToLocation {
                        location: EditorLocation {
                            path: parent_path.join(file),
                            position: Some(EditorPosition::Position(Position::new(
                                line.saturating_sub(1),
                                col.saturating_sub(1),
                            ))),
                            scroll_offset: None,
                            ignore_unconfirmed: false,
                            same_editor_tab: false,
                        },
                    },
                );
                return Some(());
            }
        }
        None
    }

    fn update_mouse_action_by_down(&mut self, button: MouseButton, pos: Point) {
        let mut next_action = MouseAction::None;
        match self.current_mouse_action {
            MouseAction::None
            | MouseAction::LeftDouble { .. }
            | MouseAction::LeftSelect { .. }
            | MouseAction::RightOnce { .. } => {
                if button == MouseButton::Left {
                    next_action = MouseAction::LeftDown { pos };
                } else if button == MouseButton::Right {
                    next_action = MouseAction::RightDown { pos };
                }
            }
            MouseAction::LeftOnce { pos: last, time } => {
                let during_mills =
                    time.elapsed().map(|x| x.as_millis()).unwrap_or(u128::MAX);
                match (
                    button == MouseButton::Left,
                    pos == last,
                    during_mills < CLICK_THRESHOLD,
                ) {
                    (true, true, true) => {
                        next_action = MouseAction::LeftOnceAndDown { pos, time };
                    }
                    (true, _, _) => {
                        next_action = MouseAction::LeftDown { pos };
                    }
                    _ => {}
                }
            }
            MouseAction::LeftOnceAndDown { .. }
            | MouseAction::LeftDown { .. }
            | MouseAction::RightDown { .. } => {}
        }
        self.current_mouse_action = next_action;
    }

    fn update_mouse_action_by_up(&mut self, button: MouseButton, up: Point) {
        let mut next_action = MouseAction::None;
        let primary = button == MouseButton::Left;
        match self.current_mouse_action {
            MouseAction::None => {}
            MouseAction::LeftDown { pos } => match (primary, up == pos) {
                (true, true) => {
                    next_action = MouseAction::LeftOnce {
                        pos,
                        time: SystemTime::now(),
                    }
                }
                (true, false) => {
                    next_action = MouseAction::LeftSelect {
                        start_pos: pos,
                        end_pos: up,
                    };
                }
                _ => {}
            },
            MouseAction::LeftOnce { .. } => {}
            MouseAction::LeftSelect { .. } => {}
            MouseAction::LeftOnceAndDown { pos, time } => {
                let during_mills =
                    time.elapsed().map(|x| x.as_millis()).unwrap_or(u128::MAX);
                match (primary, up == pos, during_mills < CLICK_THRESHOLD) {
                    (true, true, true) => {
                        next_action = MouseAction::LeftDouble { pos };
                    }
                    (true, true, false) => {
                        next_action = MouseAction::LeftOnce {
                            pos: up,
                            time: SystemTime::now(),
                        };
                    }
                    (true, false, _) => {
                        next_action = MouseAction::LeftSelect {
                            start_pos: pos,
                            end_pos: up,
                        };
                    }
                    _ => {}
                }
            }
            MouseAction::LeftDouble { .. } => {}
            MouseAction::RightDown { pos } => {
                if button == MouseButton::Right && up == pos {
                    next_action = MouseAction::RightOnce { pos };
                }
            }
            MouseAction::RightOnce { .. } => {}
        }
        self.previous_mouse_action = self.current_mouse_action;
        self.current_mouse_action = next_action;
    }

    /// Upstream `event_before_children(PointerUp)`.
    fn pointer_up(&mut self, button: MouseButton, pos: Point, control: bool) {
        self.update_mouse_action_by_up(button, pos);
        let raw = self.terminal.raw.get_untracked();
        let mut clear_selection = false;
        match self.current_mouse_action {
            MouseAction::LeftOnce { pos, .. } => {
                clear_selection = true;
                if control && self.click(pos).is_some() {
                    return;
                }
            }
            MouseAction::LeftSelect { start_pos, end_pos } => {
                let mut selection = Selection::new(
                    SelectionType::Simple,
                    self.term_point(start_pos),
                    Side::Left,
                );
                selection.update(self.term_point(end_pos), Side::Right);
                selection.include_all();
                raw.write().term.selection = Some(selection);
            }
            MouseAction::LeftDouble { pos } => {
                let position = self.term_point(pos);
                let mut raw = raw.write();
                let start_point = raw.term.semantic_search_left(position);
                let end_point = raw.term.semantic_search_right(position);
                let mut selection =
                    Selection::new(SelectionType::Simple, start_point, Side::Left);
                selection.update(end_point, Side::Right);
                selection.include_all();
                raw.term.selection = Some(selection);
            }
            MouseAction::RightOnce { pos } => {
                let position = self.term_point(pos);
                let raw = raw.read();
                if let Some(selection) = &raw
                    .term
                    .selection
                    .as_ref()
                    .and_then(|x| x.to_range(&raw.term))
                {
                    if selection.contains(position) {
                        let mut clipboard = SystemClipboard::new();
                        let content = raw
                            .term
                            .bounds_to_string(selection.start, selection.end);
                        if !content.is_empty() {
                            clipboard.put_string(content);
                        }
                    }
                    clear_selection = true;
                }
            }
            _ => {
                clear_selection = true;
            }
        }
        if clear_selection {
            raw.write().term.selection = None;
        }
    }

    /// Upstream's secondary-click menu for task terminals (`tab_secondary_click`).
    fn task_menu(&self) {
        if self.terminal.run_debug.get_untracked().is_none() {
            return;
        }
        let internal_command = self.panel.common.internal_command;
        let term_id = self.terminal.term_id;
        let view_id = self.view_id;
        // upstream passes the tab and terminal indexes it was created with
        let (tab_index, terminal_index) = self
            .panel
            .tab_info
            .with_untracked(|info| {
                info.tabs.iter().find_map(|(ti, tab)| {
                    tab.terminals.with_untracked(|ts| {
                        ts.iter().find_map(|(i, t)| {
                            (t.term_id == term_id)
                                .then(|| (ti.get_untracked(), i.get_untracked()))
                        })
                    })
                })
            })
            .unwrap_or((0, 0));
        let menu = Menu::new("")
            .entry(MenuItem::new("Stop").action(move || {
                internal_command.send(InternalCommand::StopTerminal { term_id });
            }))
            .entry(MenuItem::new("Restart").action(move || {
                internal_command.send(InternalCommand::RestartTerminal { term_id });
            }))
            .entry(MenuItem::new("Clear All").action(move || {
                internal_command.send(InternalCommand::ClearTerminalBuffer {
                    view_id,
                    tab_index,
                    terminal_index,
                });
            }));
        show_context_menu(menu, None);
    }

    /// NEW: the program wants mouse events (and SGR encoding).
    fn mouse_reporting(&self) -> bool {
        let raw = self.terminal.raw.get_untracked();
        let mode = *raw.read().term.mode();
        mode.intersects(
            TermMode::MOUSE_REPORT_CLICK
                | TermMode::MOUSE_DRAG
                | TermMode::MOUSE_MOTION,
        ) && mode.contains(TermMode::SGR_MOUSE)
    }

    fn write(&self, s: String) {
        self.panel
            .common
            .proxy
            .terminal_write(self.terminal.term_id, s);
    }

    /// The viewport cell under a local point.
    fn cell_at(&self, pos: Point) -> (usize, usize) {
        let (cw, _, lh) = self.metrics;
        let (cols, rows) = self.grid_size();
        (
            ((pos.x.max(0.) / cw as f64) as usize).min(cols.saturating_sub(1)),
            ((pos.y.max(0.) / lh as f64) as usize).min(rows.saturating_sub(1)),
        )
    }

    /// Upstream `compute_layout`: resize the grid and the PTY when the size changes.
    fn layout(&mut self, w: f32, h: f32, metrics: (f32, f32, f32)) {
        if w <= 0. || h <= 0. {
            return;
        }
        if (w, h) == self.size && metrics == self.metrics {
            return;
        }
        self.size = (w, h);
        self.metrics = metrics;
        let (cw, _, lh) = metrics;
        let width = ((w / cw).floor() as usize).max(1);
        let height = ((h / lh).floor() as usize).max(1);
        let raw = self.terminal.raw.get_untracked();
        raw.write().term.resize(TermSize::new(width, height));
        self.panel.common.proxy.terminal_resize(
            self.terminal.term_id,
            width,
            height,
        );
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        self.view_id.unbind();
        self.panel
            .common
            .proxy
            .terminal_close(self.terminal.term_id);
    }
}

/// NEW: IME in the terminal. Text reaches the PTY through `receive_char` (terminal mode only).
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        Some(self.preedit.clone().unwrap_or_default())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let n = self
            .preedit
            .as_ref()
            .map_or(0, |p| p.encode_utf16().count());
        Some(UTF16Selection {
            range: n..n,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.preedit.as_ref().map(|p| 0..p.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.preedit.take() {
            self.terminal.receive_char(&p);
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit = None;
        self.terminal.receive_char(text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let raw = self.terminal.raw.get_untracked();
        let raw = raw.read();
        let c = raw.term.grid().cursor.point;
        let off = raw.term.grid().display_offset() as i32;
        let (cw, _, lh) = self.metrics;
        Some(Bounds::new(
            element_bounds.origin
                + point(
                    px(c.column.0 as f32 * cw),
                    px((c.line.0 + off) as f32 * lh),
                ),
            size(px(cw), px(lh)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.terminal.mode.get_untracked() == Mode::Terminal
    }
}

impl Render for TerminalView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if !self.bound {
            self.bound = true;
            self.view_id.bind(cx.entity_id(), None);
        }
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        // GPUI focus follows upstream's `is_focused` (text only reaches the focused element);
        // keys still bubble to the window root, which routes them by `Focus` to `TerminalData`
        let focused = self.focus.is_focused(window);
        if frame.is_focused && !focused && window.is_window_active() {
            window.focus(&self.focus, cx);
        } else if self.last_is_focused && !frame.is_focused && focused {
            window.blur(cx);
        }
        self.last_is_focused = frame.is_focused;
        self.frame = Some(frame);
        let term_id = self.terminal.term_id;
        div()
            .size_full()
            .track_focus(&self.focus)
            .debug_selector(move || format!("terminal-{}", term_id.0))
            .child(TerminalElement { view: cx.entity() })
    }
}

// ---------------------------------------------------------------------------------------------
// The element
// ---------------------------------------------------------------------------------------------

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

pub struct Prepaint {
    rows: Vec<Row>,
    shaped: Vec<ShapedLine>,
    /// x of each cell's first glyph in its shaped row, per row (parallel to `Row::cols`)
    cell_x: Vec<Vec<Pixels>>,
    hitbox: Hitbox,
    /// (char width, char height, line height)
    metrics: (f32, f32, f32),
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepaint>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut s = Style::default();
        s.size.width = relative(1.).into();
        s.size.height = relative(1.).into();
        (window.request_layout(s, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Prepaint> {
        let view = self.view.read(cx);
        let frame = view.frame.as_ref()?;
        let config = frame.config.clone();
        let is_focused = frame.is_focused;
        let terminal = view.terminal.clone();
        let fs = px(config.terminal_font_size() as f32);
        // upstream `char_size`: "W" in the terminal font
        let w = window.text_system().shape_line(
            "W".into(),
            fs,
            &[TextRun {
                len: 1,
                font: term_font(&config, false, false),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let metrics = (
            f32::from(w.width),
            f32::from(w.ascent + w.descent),
            config.terminal_line_height() as f32,
        );
        self.view.update(cx, |v, _| {
            v.layout(
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
                metrics,
            )
        });

        let raw = terminal.raw.get_untracked();
        let rows = build_rows(&raw.read().term, &config, is_focused);
        let mut shaped = Vec::with_capacity(rows.len());
        let mut cell_x = Vec::with_capacity(rows.len());
        for row in &rows {
            let runs: Vec<TextRun> = row
                .runs
                .iter()
                .map(|(len, s)| TextRun {
                    len: *len,
                    font: term_font(&config, s.bold, s.italic),
                    color: s.fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                })
                .collect();
            let line = window.text_system().shape_line(
                row.text.clone().into(),
                fs,
                &runs,
                None,
            );
            cell_x
                .push(row.cols.iter().map(|(b, _)| line.x_for_index(*b)).collect());
            shaped.push(line);
        }
        let hitbox = window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal);
        Some(Prepaint {
            rows,
            shaped,
            cell_x,
            hitbox,
            metrics,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Option<Prepaint>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(p) = prepaint.take() else { return };
        let view = self.view.read(cx);
        let Some(frame) = view.frame.as_ref() else {
            return;
        };
        let config = frame.config.clone();
        let (cw, char_h, lh) = p.metrics;
        let fs = px(config.terminal_font_size() as f32);
        let o = bounds.origin;
        let focus = view.focus.clone();
        let preedit = view.preedit.clone();
        let (mode, stopped, is_focused) =
            (frame.mode, frame.stopped, frame.is_focused);
        let launch_error = frame.launch_error.clone();
        let raw = view.terminal.raw.get_untracked();
        let c = |name: &str| to_hsla(config.color(name));
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
            Bounds::new(o + point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
        };

        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if let Some(error) = launch_error {
                let text = format!("Terminal failed to launch. Error: {error}");
                let line = window.text_system().shape_line(
                    text.clone().into(),
                    fs,
                    &[TextRun {
                        len: text.len(),
                        font: term_font(&config, false, false),
                        color: c(LapceColor::EDITOR_FOREGROUND),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let y = (lh - char_h) / 2.;
                let _ = line.paint(
                    o + point(px(6.), px(y)),
                    px(char_h),
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                return;
            }

            // selection, or the cursor line outside terminal mode
            {
                let raw = raw.read();
                let term = &raw.term;
                let content = term.renderable_content();
                if let Some(selection) = content.selection.as_ref() {
                    let start_line = (selection.start.line.0
                        + content.display_offset as i32)
                        .max(0) as usize;
                    let start_col = selection.start.column.0;
                    let end_line = (selection.end.line.0
                        + content.display_offset as i32)
                        .max(0) as usize;
                    let end_col = selection.end.column.0;
                    for line in start_line..end_line + 1 {
                        let left_col = if selection.is_block || line == start_line {
                            start_col
                        } else {
                            0
                        };
                        let right_col = if selection.is_block || line == end_line {
                            end_col + 1
                        } else {
                            term.last_column().0
                        };
                        let y0 = line as f32 * lh;
                        window.paint_quad(fill(
                            rect(
                                left_col as f32 * cw,
                                y0,
                                right_col as f32 * cw,
                                y0 + lh,
                            ),
                            c(LapceColor::EDITOR_SELECTION),
                        ));
                    }
                } else if mode != Mode::Terminal {
                    let y = (content.cursor.point.line.0
                        + content.display_offset as i32)
                        as f32
                        * lh;
                    window.paint_quad(fill(
                        rect(0., y, f32::from(bounds.size.width), y + lh),
                        c(LapceColor::EDITOR_CURRENT_LINE),
                    ));
                }
            }

            for (r, (row, shaped)) in p.rows.iter().zip(&p.shaped).enumerate() {
                let y = r as f32 * lh;
                // upstream `paint_line_content`: backgrounds, cursor, text
                for (s, e, color) in &row.bgs {
                    window.paint_quad(fill(
                        rect(*s as f32 * cw, y, *e as f32 * cw, y + lh),
                        *color,
                    ));
                }
                if let Some((ch, x)) = row.cursor {
                    let w = ch.width().unwrap_or(1) as f32 * cw;
                    let b = rect(x as f32 * cw, y, x as f32 * cw + w, y + lh);
                    let cursor_color = if mode == Mode::Terminal {
                        if stopped {
                            c(LapceColor::LAPCE_ERROR)
                        } else {
                            c(LapceColor::TERMINAL_CURSOR)
                        }
                    } else {
                        c(LapceColor::EDITOR_CARET)
                    };
                    if is_focused {
                        window.paint_quad(fill(b, cursor_color));
                    } else {
                        window.paint_quad(gpui::outline(
                            b,
                            cursor_color,
                            gpui::BorderStyle::Solid,
                        ));
                    }
                }
                // glyphs on their cells' columns, vertically centered like upstream's `char_y`
                let baseline = o.y
                    + px(y + (lh - f32::from(shaped.ascent + shaped.descent)) / 2.)
                    + shaped.ascent;
                for run in shaped.runs.iter() {
                    for g in &run.glyphs {
                        let (cell_byte, col) = row.col_of_byte(g.index);
                        let Some(style) = row.style_of_byte(g.index) else {
                            continue;
                        };
                        let ci = row
                            .cols
                            .binary_search_by_key(&cell_byte, |(b, _)| *b)
                            .unwrap_or(0);
                        let dx = g.position.x - p.cell_x[r][ci];
                        let origin = point(o.x + px(col as f32 * cw) + dx, baseline);
                        let _ = if g.is_emoji {
                            window.paint_emoji(origin, run.font_id, g.id, fs)
                        } else {
                            window.paint_glyph(
                                origin,
                                run.font_id,
                                g.id,
                                fs,
                                style.fg,
                            )
                        };
                    }
                }
                // NEW: decorations
                for (s, e, d, color) in &row.decorations {
                    let (x0, x1) = (*s as f32 * cw, *e as f32 * cw);
                    let line_at = |f: f32| rect(x0, y + lh * f, x1, y + lh * f + 1.);
                    match d {
                        Decoration::Strike => {
                            window.paint_quad(fill(line_at(0.5), *color))
                        }
                        Decoration::Underline => {
                            window.paint_quad(fill(line_at(0.88), *color))
                        }
                        Decoration::DoubleUnderline => {
                            window.paint_quad(fill(line_at(0.82), *color));
                            window.paint_quad(fill(line_at(0.94), *color));
                        }
                        Decoration::Dotted | Decoration::Dashed => {
                            let (on, gap): (f32, f32) = if *d == Decoration::Dotted {
                                (1., 2.)
                            } else {
                                (4., 3.)
                            };
                            let mut x = x0;
                            while x < x1 {
                                let b = line_at(0.88);
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(o.x + px(x), b.origin.y),
                                        size(px(on.min(x1 - x)), px(1.)),
                                    ),
                                    *color,
                                ));
                                x += on + gap;
                            }
                        }
                        Decoration::Undercurl => {
                            let style = UnderlineStyle {
                                color: Some(*color),
                                thickness: px(1.),
                                wavy: true,
                            };
                            window.paint_underline(
                                o + point(px(x0), px(y + lh * 0.8)),
                                px(x1 - x0),
                                &style,
                            );
                        }
                    }
                }
                // NEW: the IME preedit at the cursor
                if let (Some(pe), Some((_, x))) = (&preedit, row.cursor) {
                    let run = TextRun {
                        len: pe.len(),
                        font: term_font(&config, false, false),
                        color: c(LapceColor::TERMINAL_FOREGROUND),
                        background_color: Some(c(LapceColor::TERMINAL_BACKGROUND)),
                        underline: Some(UnderlineStyle {
                            color: Some(c(LapceColor::TERMINAL_FOREGROUND)),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        pe.clone().into(),
                        fs,
                        &[run],
                        None,
                    );
                    let _ = line.paint(
                        o + point(px(x as f32 * cw), px(y + (lh - char_h) / 2.)),
                        px(char_h),
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        });

        // ---- pointer ----
        let local = move |pos: gpui::Point<Pixels>| {
            let d = pos - o;
            Point::new(f32::from(d.x) as f64, f32::from(d.y) as f64)
        };
        let hitbox = p.hitbox;
        let v = self.view.clone();
        window.on_mouse_event({
            let v = v.clone();
            let hitbox = hitbox.clone();
            move |e: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.is_hovered(window) {
                    return;
                }
                v.update(cx, |this, cx| {
                    this.pressed = Some(e.button);
                    let pos = local(e.position);
                    // NEW: mouse reporting (Shift keeps Lapce's selection)
                    if this.mouse_reporting() && !e.modifiers.shift {
                        let btn = match e.button {
                            MouseButton::Left => 0,
                            MouseButton::Middle => 1,
                            MouseButton::Right => 2,
                            _ => return,
                        };
                        let (col, row) = this.cell_at(pos);
                        this.write(sgr_mouse(btn, col, row, true));
                        return;
                    }
                    this.update_mouse_action_by_down(e.button, pos);
                    cx.notify();
                });
                // upstream `on_event_cont`: the press continues to the panel (focus, active)
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            let hitbox = hitbox.clone();
            move |e: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                v.update(cx, |this, _| {
                    // NEW: drags reported while the program asked for them
                    let Some(button) = this.pressed else { return };
                    if !hitbox.is_hovered(window) || !this.mouse_reporting() {
                        return;
                    }
                    let raw = this.terminal.raw.get_untracked();
                    let mode = *raw.read().term.mode();
                    if !mode
                        .intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                    {
                        return;
                    }
                    let btn = match button {
                        MouseButton::Left => 32,
                        MouseButton::Middle => 33,
                        MouseButton::Right => 34,
                        _ => return,
                    };
                    let (col, row) = this.cell_at(local(e.position));
                    this.write(sgr_mouse(btn, col, row, true));
                });
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &MouseUpEvent, phase, _, cx| {
                if !phase.bubble() {
                    return;
                }
                v.update(cx, |this, cx| {
                    if this.pressed.take().is_none() {
                        return;
                    }
                    let pos = local(e.position);
                    if this.mouse_reporting() && !e.modifiers.shift {
                        let btn = match e.button {
                            MouseButton::Left => 0,
                            MouseButton::Middle => 1,
                            MouseButton::Right => 2,
                            _ => return,
                        };
                        let (col, row) = this.cell_at(pos);
                        this.write(sgr_mouse(btn, col, row, false));
                        return;
                    }
                    this.pointer_up(e.button, pos, e.modifiers.control);
                    if e.button == MouseButton::Right {
                        this.task_menu();
                    }
                    cx.notify();
                });
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &ScrollEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.should_handle_scroll(window) {
                    return;
                }
                v.update(cx, |this, cx| {
                    let lh = this.metrics.2;
                    let dy = f32::from(e.delta.pixel_delta(px(lh)).y);
                    let raw = this.terminal.raw.get_untracked();
                    let mode = *raw.read().term.mode();
                    let reporting = this.mouse_reporting();
                    let alt_scroll = mode
                        .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL);
                    if reporting || alt_scroll {
                        // NEW: whole lines to the program
                        this.wheel_px += dy;
                        let lines = (this.wheel_px / lh) as i32;
                        this.wheel_px -= lines as f32 * lh;
                        let (col, row) = this.cell_at(local(e.position));
                        for _ in 0..lines.unsigned_abs() {
                            if reporting {
                                let btn = if lines > 0 { 64 } else { 65 };
                                this.write(sgr_mouse(btn, col, row, true));
                            } else {
                                let app = mode.contains(TermMode::APP_CURSOR);
                                let key = match (lines > 0, app) {
                                    (true, true) => "\x1bOA",
                                    (true, false) => "\x1b[A",
                                    (false, true) => "\x1bOB",
                                    (false, false) => "\x1b[B",
                                };
                                this.write(key.to_string());
                            }
                        }
                    } else {
                        // upstream: `wheel_scroll(pointer_event.delta.y)` (Floem's delta is
                        // GPUI's negated)
                        this.terminal.wheel_scroll(-dy as f64);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        Term,
        event::VoidListener,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;

    fn term(bytes: &[u8]) -> Term<VoidListener> {
        let mut term =
            Term::new(Config::default(), &TermSize::new(20, 3), VoidListener);
        let mut p: Processor = Processor::new();
        for b in bytes {
            p.advance(&mut term, *b);
        }
        term
    }

    fn config() -> LapceConfig {
        LapceConfig::load(&crate::workspace::LapceWorkspace::default(), &[], &[])
    }

    #[test]
    fn rows_text_runs_and_backgrounds() {
        let config = config();
        // "ab" plain, "cd" red on green, then bold "e"
        let t = term(b"ab\x1b[31;42mcd\x1b[0m\x1b[1me");
        let rows = build_rows(&t, &config, false);
        let r = &rows[0];
        assert_eq!(r.text, "abcde");
        assert_eq!(r.cols, vec![(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
        assert_eq!(r.runs.len(), 3, "plain, red, bold");
        assert!(r.runs[2].1.bold);
        assert_eq!(r.bgs.len(), 1);
        assert_eq!((r.bgs[0].0, r.bgs[0].1), (2, 4), "merged green run");
        let green = to_hsla(config.terminal_get_color(
            &alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Green,
            ),
            &Default::default(),
        ));
        assert_eq!(r.bgs[0].2, green);
        assert_eq!(r.cursor.map(|c| c.1), Some(5), "cursor after 'e'");
    }

    #[test]
    fn bold_is_not_dim_and_inverse_swaps() {
        let config = config();
        let t = term(b"\x1b[1mB\x1b[0m\x1b[2mD\x1b[0m\x1b[7mI");
        let rows = build_rows(&t, &config, false);
        let r = &rows[0];
        let style = |i: usize| r.style_of_byte(i).unwrap();
        assert_eq!(
            style(0).fg.a,
            1.0,
            "bold isn't dimmed (DIM_BOLD == DIM|BOLD)"
        );
        assert!((style(1).fg.a - 0.66).abs() < 0.01, "dim is 0.66 alpha");
        let term_bg = to_hsla(config.color(LapceColor::TERMINAL_BACKGROUND));
        assert_eq!(style(2).fg, term_bg, "inverse: fg takes the background");
        assert_eq!(r.bgs.last().map(|b| (b.0, b.1)), Some((2, 3)));
    }

    #[test]
    fn new_italic_and_decorations() {
        let config = config();
        let t = term(b"\x1b[3mi\x1b[0m\x1b[4mu\x1b[0m\x1b[4:3mc\x1b[0m\x1b[9ms\x1b[0m\x1b[4:2md");
        let rows = build_rows(&t, &config, false);
        let r = &rows[0];
        assert!(r.style_of_byte(0).unwrap().italic);
        let decos: Vec<_> = r.decorations.iter().map(|d| (d.0, d.2)).collect();
        assert_eq!(
            decos,
            vec![
                (1, Decoration::Underline),
                (2, Decoration::Undercurl),
                (3, Decoration::Strike),
                (4, Decoration::DoubleUnderline),
            ]
        );
    }

    #[test]
    fn focused_cursor_cell_takes_background_and_wide_chars() {
        let config = config();
        let t = term("界x\x1b[2D".as_bytes());
        let rows = build_rows(&t, &config, true);
        let r = &rows[0];
        assert_eq!(r.text, "界x");
        assert_eq!(r.cols, vec![(0, 0), (3, 2)], "x sits on column 2");
        assert_eq!(r.cursor, Some(('界', 0)));
        let term_bg = to_hsla(config.color(LapceColor::TERMINAL_BACKGROUND));
        assert_eq!(r.style_of_byte(0).unwrap().fg, term_bg);
    }

    #[test]
    fn sgr_reports() {
        assert_eq!(sgr_mouse(0, 4, 2, true), "\x1b[<0;5;3M");
        assert_eq!(sgr_mouse(64, 0, 0, true), "\x1b[<64;1;1M");
        assert_eq!(sgr_mouse(0, 4, 2, false), "\x1b[<0;5;3m");
    }
}
