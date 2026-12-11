//! Floem `window::WindowId`: an opaque id Lapce keys window data by.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(u64);

impl WindowId {
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub fn into_raw(self) -> u64 {
        self.0
    }
}

impl From<gpui::WindowId> for WindowId {
    fn from(id: gpui::WindowId) -> Self {
        Self(id.as_u64())
    }
}
