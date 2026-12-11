//! Lapce's UI primitives on GPUI (Phase 3.3–3.4). Each mirrors a Floem helper in lapce-app with
//! the same sizes, colors and states; sizes go through [`crate::ui::theme::sz`] so `ui.scale` works.

pub mod button;
pub mod checkbox;
pub mod focus_text;
pub mod icon;
pub mod rich_text;
pub mod tooltip;
pub mod wave;
pub mod web_link;

pub use button::{clickable_icon, not_clickable_icon};
pub use focus_text::focus_text;
pub use icon::{lapce_icon, ui_icon};
pub use tooltip::tooltip_label;
pub use wave::wave_box;
