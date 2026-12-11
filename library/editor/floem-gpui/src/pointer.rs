//! Lapce's pointer-button keymap keys, fed from GPUI mouse events.
#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub enum PointerButton {
    Mouse(MouseButton),
    Unknown(u16),
}

impl PointerButton {
    pub fn is_primary(&self) -> bool {
        self.mouse_button() == MouseButton::Primary
    }

    pub fn is_secondary(&self) -> bool {
        self.mouse_button() == MouseButton::Secondary
    }

    pub fn is_auxiliary(&self) -> bool {
        self.mouse_button() == MouseButton::Auxiliary
    }

    pub fn mouse_button(self) -> MouseButton {
        match self {
            PointerButton::Mouse(m) => m,
            PointerButton::Unknown(_) => MouseButton::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash, Ord, PartialOrd)]
pub enum MouseButton {
    Primary,
    Secondary,
    Auxiliary,
    X1,
    X2,
    None,
}

impl From<gpui::MouseButton> for PointerButton {
    fn from(b: gpui::MouseButton) -> Self {
        PointerButton::Mouse(match b {
            gpui::MouseButton::Left => MouseButton::Primary,
            gpui::MouseButton::Right => MouseButton::Secondary,
            gpui::MouseButton::Middle => MouseButton::Auxiliary,
            gpui::MouseButton::Navigate(gpui::NavigationDirection::Back) => {
                MouseButton::X1
            }
            gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward) => {
                MouseButton::X2
            }
        })
    }
}

// GPUI: Floem's pointer events, as the editor engine and Lapce's editor take them.
use peniko::kurbo::Point;

use crate::keyboard::Modifiers;

fn mods(m: &gpui::Modifiers) -> Modifiers {
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::CONTROL, m.control);
    mods.set(Modifiers::ALT, m.alt);
    mods.set(Modifiers::SHIFT, m.shift);
    mods.set(Modifiers::META, m.platform);
    mods
}

/// Floem `PointerInputEvent` (positions are view-relative, like Floem's).
#[derive(Debug, Clone)]
pub struct PointerInputEvent {
    pub pos: Point,
    pub button: PointerButton,
    pub modifiers: Modifiers,
    pub count: u8,
}

impl PointerInputEvent {
    pub fn from_down(
        e: &gpui::MouseDownEvent,
        origin: gpui::Point<gpui::Pixels>,
    ) -> Self {
        let p = e.position - origin;
        Self {
            pos: Point::new(f32::from(p.x) as f64, f32::from(p.y) as f64),
            button: e.button.into(),
            modifiers: mods(&e.modifiers),
            count: e.click_count.min(u8::MAX as usize) as u8,
        }
    }

    pub fn from_up(
        e: &gpui::MouseUpEvent,
        origin: gpui::Point<gpui::Pixels>,
    ) -> Self {
        let p = e.position - origin;
        Self {
            pos: Point::new(f32::from(p.x) as f64, f32::from(p.y) as f64),
            button: e.button.into(),
            modifiers: mods(&e.modifiers),
            count: e.click_count.min(u8::MAX as usize) as u8,
        }
    }
}

/// Floem `PointerMoveEvent`.
#[derive(Debug, Clone)]
pub struct PointerMoveEvent {
    pub pos: Point,
    pub modifiers: Modifiers,
}

impl PointerMoveEvent {
    pub fn from_move(
        e: &gpui::MouseMoveEvent,
        origin: gpui::Point<gpui::Pixels>,
    ) -> Self {
        let p = e.position - origin;
        Self {
            pos: Point::new(f32::from(p.x) as f64, f32::from(p.y) as f64),
            modifiers: mods(&e.modifiers),
        }
    }
}
