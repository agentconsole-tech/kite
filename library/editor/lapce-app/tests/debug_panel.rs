//! Phase 8.7: the debug panel over Lapce's run/debug data. No debug adapter runs in tests: a
//! debug process is started in a terminal the way `run_in_terminal` does it (the program is
//! `sleep`), its `DapData` is registered, and a stop arrives through `dap_stopped`, the entry
//! point of the adapter's Stopped event (stack traces and the first scope's variables).

mod common;

use std::{collections::HashMap, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    debug::{DapData, LapceBreakpoint, RunDebugMode, RunDebugProcess},
    editor::EditorData,
    panel::kind::PanelKind,
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::{
    dap_types::{RunDebugConfig, Scope, StackFrame, Stopped, ThreadId, Variable},
    file::PathObject,
};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(
    vcx: &mut VisualTestContext,
    s: &str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let s: &'static str = Box::leak(s.to_string().into_boxed_str());
    vcx.debug_bounds(s)
}

fn click(vcx: &mut VisualTestContext, s: &str) {
    let b = bounds(vcx, s).unwrap_or_else(|| panic!("{s} not rendered"));
    vcx.simulate_click(b.center(), Modifiers::none());
    frame(vcx);
}

fn cursor_pos(e: &EditorData) -> (usize, usize) {
    let offset = e.cursor().with_untracked(|c| c.offset());
    e.doc().buffer.with_untracked(|b| {
        lapce_core::buffer::rope_text::RopeText::offset_to_line_col(b, offset)
    })
}

fn active_pos(tab: &WindowTabData) -> (usize, usize) {
    cursor_pos(&tab.main_split.active_editor.get_untracked().unwrap())
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, "fn one() {}\nfn two() {}\nfn three() {}\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| e.doc().loaded())
    }));
    (dir, tab, vcx)
}

fn show_debug(tab: &WindowTabData, vcx: &mut VisualTestContext) {
    tab.panel.show_panel(&PanelKind::Debug);
    tab.common.focus.set(Focus::Panel(PanelKind::Debug));
    frame(vcx);
    frame(vcx);
}

#[gpui::test]
fn debug_process_stack_and_variables(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");

    // what `run_in_terminal` does for a debug session
    let config: RunDebugConfig = serde_json::from_value(serde_json::json!({
        "name": "debug me",
        "program": "sleep",
        "args": ["30"],
    }))
    .unwrap();
    let dap_id = config.dap_id;
    let term_tab = tab.terminal.new_tab_run_debug(
        Some(RunDebugProcess {
            mode: RunDebugMode::Debug,
            config,
            stopped: false,
            created: std::time::Instant::now(),
            is_prelaunch: false,
        }),
        None,
    );
    let term_id = term_tab.active_terminal(false).unwrap().term_id;
    tab.terminal.debug.active_term.set(Some(term_id));
    tab.terminal.debug.daps.update(|daps| {
        daps.insert(
            dap_id,
            DapData::new(tab.scope, dap_id, term_id, tab.common.clone()),
        );
    });
    show_debug(&tab, vcx);

    assert!(bounds(vcx, "debug-panel").is_some(), "panel rendered");
    assert!(bounds(vcx, "debug-process-0").is_some(), "the process row");
    // the active process shows its controls; running: Pause on, stepping off
    assert!(bounds(vcx, "debug-process-0-pause-true").is_some());
    assert!(bounds(vcx, "debug-process-0-continue-false").is_some());
    assert!(bounds(vcx, "debug-process-0-step-over-false").is_some());
    assert!(bounds(vcx, "debug-process-0-stop-true").is_some());
    assert!(
        bounds(vcx, "debug-variable-0").is_none(),
        "no variables yet"
    );

    // the adapter stops on thread 1
    let frame_json = |id: usize, name: &str, src: Option<&std::path::Path>| {
        let mut v = serde_json::json!({
            "id": id, "name": name, "line": 2, "column": 4,
        });
        if let Some(p) = src {
            v["source"] = serde_json::json!({ "path": p });
        }
        serde_json::from_value::<StackFrame>(v).unwrap()
    };
    let stopped: Stopped = serde_json::from_value(
        serde_json::json!({"reason": "breakpoint", "threadId": 1}),
    )
    .unwrap();
    let thread: ThreadId = serde_json::from_value(serde_json::json!(1)).unwrap();
    let traces = HashMap::from([(
        thread,
        vec![
            frame_json(7, "two", Some(&path)),
            frame_json(8, "main", None),
        ],
    )]);
    let scope: Scope = serde_json::from_value(serde_json::json!({
        "name": "Locals", "variablesReference": 10, "expensive": false,
    }))
    .unwrap();
    let var = |name: &str, value: &str, ty: &str, reference: usize| -> Variable {
        serde_json::from_value(serde_json::json!({
            "name": name, "value": value, "type": ty, "variablesReference": reference,
        }))
        .unwrap()
    };
    tab.terminal.dap_stopped(
        &dap_id,
        &stopped,
        &traces,
        &[(
            scope,
            vec![var("x", "1", "i32", 0), var("s", "S", "Struct", 11)],
        )],
    );
    frame(vcx);
    frame(vcx);

    // paused: stepping on, Pause off
    assert!(bounds(vcx, "debug-process-0-continue-true").is_some());
    assert!(bounds(vcx, "debug-process-0-pause-false").is_some());
    // Locals, x, s
    assert!(
        bounds(vcx, "debug-variable-2").is_some(),
        "three variable rows"
    );
    assert!(bounds(vcx, "debug-variable-3").is_none());
    // the stopped thread is expanded with both frames
    assert!(bounds(vcx, "debug-thread-0").is_some());
    assert!(bounds(vcx, "debug-frame-0-1").is_some(), "two frames");

    // a frame with a source jumps there (line 2, column 4)
    tab.main_split
        .active_editor
        .get_untracked()
        .unwrap()
        .cursor()
        .update(|c| c.set_offset(0, false, false));
    click(vcx, "debug-frame-0-0");
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_pos(
        &tab
    ) == (1, 3)));

    // the thread header folds its frames
    click(vcx, "debug-thread-0");
    assert!(bounds(vcx, "debug-frame-0-0").is_none());
    click(vcx, "debug-thread-0");
    assert!(bounds(vcx, "debug-frame-0-0").is_some());

    // clicking the scope collapses it; again expands it
    click(vcx, "debug-variable-0");
    assert!(bounds(vcx, "debug-variable-1").is_none(), "Locals folded");
    click(vcx, "debug-variable-0");
    assert!(bounds(vcx, "debug-variable-2").is_some(), "Locals unfolded");
}

#[gpui::test]
fn debug_breakpoints_toggle_jump_remove(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");
    let breakpoints = tab.terminal.debug.breakpoints;
    breakpoints.update(|b| {
        b.entry(path.clone()).or_default().insert(
            2,
            LapceBreakpoint {
                id: None,
                verified: false,
                message: None,
                line: 2,
                offset: 24,
                dap_line: None,
                active: true,
            },
        );
    });
    show_debug(&tab, vcx);
    assert!(
        bounds(vcx, "debug-breakpoint-0").is_some(),
        "breakpoint row"
    );
    assert!(bounds(vcx, "debug-breakpoint-check-0-true").is_some());

    // the checkbox toggles `active`
    click(vcx, "debug-breakpoint-check-0-true");
    assert!(bounds(vcx, "debug-breakpoint-check-0-false").is_some());
    assert!(
        !breakpoints.with_untracked(|b| b[&path][&2].active),
        "deactivated"
    );

    // the row jumps to the line
    let row = bounds(vcx, "debug-breakpoint-0").unwrap();
    // right edge: past the icons and the label
    let point = gpui::point(row.right() - gpui::px(5.), row.center().y);
    vcx.simulate_click(point, Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_pos(
        &tab
    )
    .0 == 2));

    // Remove drops it
    click(vcx, "debug-breakpoint-remove-0");
    assert!(bounds(vcx, "debug-breakpoint-0").is_none());
    assert!(breakpoints.with_untracked(|b| b[&path].is_empty()));
}
