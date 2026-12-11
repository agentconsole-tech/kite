//! Offscreen frame capture for visual checks (parity strategy Layer 3, decision D10).
//! `LAPCE_GPUI_SNAPSHOT=out.png cargo run --bin lapce --features lapce-app/visual-tests [-- <folder>]`
//! renders a few frames, writes the image and quits. Optional `LAPCE_GPUI_SNAPSHOT_FRAMES`
//! (default 3) waits longer, e.g. for the proxy to connect. Optional
//! `LAPCE_GPUI_SNAPSHOT_COMMANDS=search,toggle_...` runs those Lapce commands (by name, as menus
//! do) halfway to the capture, to snapshot surfaces that need a command to open.

use gpui::{App, Window};

#[derive(Default)]
pub struct Snapshot {
    target: Option<(String, u32, u32)>,
    commands: Vec<String>,
}

impl Snapshot {
    pub fn from_env() -> Self {
        let frames = std::env::var("LAPCE_GPUI_SNAPSHOT_FRAMES")
            .ok()
            .and_then(|f| f.parse().ok())
            .unwrap_or(3);
        Self {
            target: std::env::var("LAPCE_GPUI_SNAPSHOT")
                .ok()
                .map(|p| (p, 0, frames)),
            commands: std::env::var("LAPCE_GPUI_SNAPSHOT_COMMANDS")
                .map(|c| {
                    c.split(',')
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Call from the root view's `render`.
    pub fn tick(&mut self, window: &mut Window, cx: &mut App) {
        let Some((path, n, wait)) = self.target.as_mut() else {
            return;
        };
        *n += 1;
        if *n == (*wait / 2).max(1) {
            for c in std::mem::take(&mut self.commands) {
                window.dispatch_action(
                    Box::new(super::menu::RunLapceCommand::new(c)),
                    cx,
                );
            }
        }
        if *n >= *wait {
            save(window, path);
            cx.quit();
        } else {
            window.request_animation_frame();
        }
    }
}

#[cfg(feature = "visual-tests")]
fn save(window: &Window, path: &str) {
    match window.render_to_image() {
        Ok(img) => match img.save(path) {
            Ok(()) => eprintln!(
                "snapshot written: {path} ({}x{})",
                img.width(),
                img.height()
            ),
            Err(err) => eprintln!("snapshot save failed: {err}"),
        },
        Err(err) => eprintln!("snapshot render failed: {err:?}"),
    }
}

#[cfg(not(feature = "visual-tests"))]
fn save(_: &Window, _: &str) {
    eprintln!("LAPCE_GPUI_SNAPSHOT needs `--features lapce-app/visual-tests`");
}
