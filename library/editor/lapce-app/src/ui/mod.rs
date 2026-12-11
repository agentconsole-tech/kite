//! GPUI views and app shell. Lapce's data modules live at their Lapce paths (`crate::doc`,
//! `crate::window_tab`, ...); everything GPUI-specific lives here.

pub mod about;
pub mod alert;
pub mod app;
pub mod assets;
pub mod breadcrumbs;
pub mod components;
pub mod debug_panel;
pub mod diff_editor;
pub mod editor_tab;
pub mod editor_view;
pub mod file_explorer;
pub mod find;
pub mod global_search;
pub mod gutter;
pub mod menu;
pub mod messages;
pub mod palette;
pub mod panel;
pub mod panel_section;
pub mod plugins;
pub mod popups;
pub mod problems;
pub mod keymap;
pub mod settings;
pub mod snapshot;
pub mod source_control;
pub mod split;
pub mod status;
pub mod symbol_panels;
pub mod terminal_panel;
pub mod terminal_view;
pub mod text_input;
pub mod theme;
pub mod title;
pub mod window;
pub mod workspace_tabs;

// Small rendering helpers shared by views.

use gpui::Hsla;

use crate::config::LapceConfig;

/// Theme color by `LapceColor::*` name, converted from the config's `peniko::Color` to GPUI at the
/// render boundary (decision D18).
pub fn color(config: &LapceConfig, name: &str) -> Hsla {
    to_hsla(config.color(name))
}

pub use floem::to_hsla;
