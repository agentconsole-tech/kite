//! Phase 5.13: scroll benchmark on a 100k-line file in the real window (Lapce `Doc` + Floem
//! engine + GPUI element). Each step is one wheel event and one full frame (layout, prepaint,
//! paint into the test renderer): Lapce's effects, `screen_lines`, text layout of newly visible
//! lines and the editor's paint code. GPU rasterization is not included.
//!
//! Upstream Floem (31fa8f44) has no `benches/` to port, so this is the plan's own target:
//! 120 fps = 8.3 ms per frame.
//!
//! Run: `cargo test -p lapce-app --release --test editor_perf -- --ignored --nocapture`

mod common;

use std::time::{Duration, Instant};

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TouchPhase, point, px};
use lapce_app::{editor_tab::EditorTabChild, window_tab::WindowTabData};
use lapce_rpc::file::PathObject;

fn active_editor(tab: &WindowTabData) -> Option<lapce_app::editor::EditorData> {
    let id = tab.main_split.active_editor_tab.get_untracked()?;
    let editor_tab = tab
        .main_split
        .editor_tabs
        .with_untracked(|t| t.get(&id).copied())?;
    let child = editor_tab
        .with_untracked(|t| t.children.get(t.active).map(|c| c.2.clone()))?;
    match child {
        EditorTabChild::Editor(id) => tab.main_split.editors.editor_untracked(id),
        _ => None,
    }
}

fn sample(n: usize) -> String {
    let mut s = String::with_capacity(n * 48);
    for i in 0..n {
        s.push_str(&match i % 8 {
            0 => format!("fn function_{i}(arg: usize) -> usize {{\n"),
            1 => "\tlet mut total = arg; // tab-indented line\n".to_string(),
            2 => "    for x in 0..10 { total += x * 2; }\n".to_string(),
            3 => "\t\tif total > 100 {\treturn total; }\n".to_string(),
            4 => format!("    let s = \"string literal number {i} ok\";\n"),
            5 => "    // A fairly long comment line that will definitely need to wrap when the window is narrow enough to force it\n".to_string(),
            6 => "    total\n".to_string(),
            _ => "}\n".to_string(),
        });
    }
    s
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

#[gpui::test]
#[ignore]
fn scroll_100k_lines(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let n = 100_000;
    let text = sample(n);
    let (dir, ws) = workspace("");
    let file = dir.path().join("big.rs");
    std::fs::write(&file, &text).unwrap();

    let t = Instant::now();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(60), |_| {
        active_editor(&tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded);
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    eprintln!("open + load + first frame: {:?}", t.elapsed());
    let e = active_editor(&tab).unwrap();

    let line_height = e.common.config.get_untracked().editor.line_height() as f32;
    let mut run = |label: &str, step: f32, steps: usize| {
        let mut frames = Vec::with_capacity(steps);
        for _ in 0..steps {
            let t = Instant::now();
            vcx.simulate_event(ScrollEvent {
                position: point(px(300.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-step))),
                modifiers: Modifiers::none(),
                touch_phase: TouchPhase::Moved,
                source: Default::default(),
            });
            vcx.update(|window, _| window.refresh());
            vcx.run_until_parked();
            frames.push(t.elapsed());
        }
        frames.sort();
        let total: Duration = frames.iter().sum();
        eprintln!(
            "{label}: {steps} frames, mean {:?}, p50 {:?}, p95 {:?}, max {:?}",
            total / steps as u32,
            percentile(&frames, 0.5),
            percentile(&frames, 0.95),
            frames[frames.len() - 1],
        );
        percentile(&frames, 0.95)
    };

    // a few lines per frame (trackpad), then a page per frame (fast flick: all lines new)
    let slow = run("3 lines/frame", line_height * 3.0, 300);
    let fast = run("1 page/frame", line_height * 40.0, 300);
    let y = e.editor.viewport.get_untracked().y0;
    eprintln!(
        "scrolled to y = {y} (line {})",
        (y / line_height as f64) as usize
    );
    assert!(y > 0.0, "it scrolled");

    if !cfg!(debug_assertions) {
        let budget = Duration::from_micros(8_333);
        assert!(slow < budget, "p95 {slow:?} over the 120 fps budget");
        assert!(fast < budget, "p95 {fast:?} over the 120 fps budget");
    }
}
