//! Lapce's UI, on GPUI (ported from the Floem UI; see `docs/gpui-migration-plan.md`).
//!
//! Lapce's data code (config, commands, keymaps, workspace tabs, editors, panels, proxy bridge)
//! lives in the top-level modules, mostly verbatim from the Floem app; `ui` is the GPUI views.

pub mod about;
pub mod alert;
pub mod app;
pub mod clipboard;
pub mod code_action;
pub mod code_lens;
pub mod command;
pub mod completion;
pub mod config;
pub mod db;
pub mod debug;
pub mod doc;
pub mod editor;
pub mod editor_tab;
pub mod editor_types;
pub mod file_explorer;
pub mod find;
pub mod global_search;
pub mod history;
pub mod hover;
pub mod id;
pub mod inline_completion;
pub mod keypress;
pub mod listener;
pub mod lsp;
pub mod main_split;
pub mod markdown;
pub mod palette;
pub mod panel;
pub mod plugin;
pub mod proxy;
pub mod rename;
pub mod settings;
pub mod snippet;
pub mod source_control;
pub mod terminal;
pub mod tracing;
pub mod ui;
pub mod update;
pub mod window;
pub mod window_tab;
pub mod workspace;

pub use ui::app::launch;
