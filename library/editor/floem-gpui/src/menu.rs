//! Floem `menu` data types (same API). Shown as native menus by the handler lapce-app installs
//! (`action::set_context_menu_handler`).

use std::sync::atomic::AtomicU64;

pub enum MenuEntry {
    Separator,
    Item(MenuItem),
    SubMenu(Menu),
}

pub struct Menu {
    pub item: MenuItem,
    pub children: Vec<MenuEntry>,
}

impl From<Menu> for MenuEntry {
    fn from(m: Menu) -> MenuEntry {
        MenuEntry::SubMenu(m)
    }
}

impl Menu {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            item: MenuItem::new(title),
            children: Vec::new(),
        }
    }

    pub fn entry(mut self, entry: impl Into<MenuEntry>) -> Self {
        self.children.push(entry.into());
        self
    }

    pub fn separator(self) -> Self {
        self.entry(MenuEntry::Separator)
    }
}

pub struct MenuItem {
    pub id: String,
    pub title: String,
    pub enabled: bool,
    pub action: Option<Box<dyn Fn()>>,
}

impl From<MenuItem> for MenuEntry {
    fn from(i: MenuItem) -> MenuEntry {
        MenuEntry::Item(i)
    }
}

impl MenuItem {
    pub fn new(title: impl Into<String>) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            id: id.to_string(),
            title: title.into(),
            enabled: true,
            action: None,
        }
    }

    pub fn action(mut self, action: impl Fn() + 'static) -> Self {
        self.action = Some(Box::new(action));
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}
