//! Phase 8.4 / 8.5: the problems, document symbol, references and call hierarchy panels over
//! Lapce's data, fed through the same entry points the language server's answers use (no
//! language server runs in tests): diagnostics in `get_diagnostic_data`, symbols as
//! `SymbolData`, references through `init_implementation_root`, and a call hierarchy root.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    editor::EditorData,
    panel::{
        call_hierarchy_view::CallHierarchyItemData,
        document_symbol::{SymbolData, SymbolInformationItemData},
        implementation_view::init_implementation_root,
        kind::PanelKind,
    },
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::{file::PathObject, file_line::FileLine};
use lsp_types::{
    CallHierarchyItem, Diagnostic, DiagnosticSeverity, DocumentSymbol, Position,
    Range, SymbolKind, Url,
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

fn show_panel(tab: &WindowTabData, vcx: &mut VisualTestContext, kind: PanelKind) {
    tab.panel.show_panel(&kind);
    tab.common.focus.set(Focus::Panel(kind));
    frame(vcx);
    frame(vcx);
}

fn cursor_pos(e: &EditorData) -> (usize, usize) {
    let offset = e.cursor().with_untracked(|c| c.offset());
    e.doc().buffer.with_untracked(|b| {
        lapce_core::buffer::rope_text::RopeText::offset_to_line_col(b, offset)
    })
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    EditorData,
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
    frame(vcx);
    let e = tab.main_split.active_editor.get_untracked().unwrap();
    (dir, tab, e, vcx)
}

fn active_line(tab: &WindowTabData) -> usize {
    cursor_pos(&tab.main_split.active_editor.get_untracked().unwrap()).0
}

#[gpui::test]
fn problems_lists_by_severity_and_jumps(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, e, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");
    let diag = |line: u32, sev, msg: &str| Diagnostic {
        range: Range::new(Position::new(line, 3), Position::new(line, 6)),
        severity: Some(sev),
        message: msg.to_string(),
        ..Default::default()
    };
    // what the proxy's PublishDiagnostics does
    let data = tab.main_split.get_diagnostic_data(&path);
    data.diagnostics.set(im::vector![
        diag(1, DiagnosticSeverity::ERROR, "bad two"),
        diag(2, DiagnosticSeverity::WARNING, "odd three"),
    ]);
    e.doc().init_diagnostics();

    show_panel(&tab, vcx, PanelKind::Problem);
    assert!(bounds(vcx, "problems").is_some(), "panel rendered");
    assert!(bounds(vcx, "problem-error-file-lib.rs").is_some());
    assert!(
        bounds(vcx, "problem-error-lib.rs-0").is_some(),
        "the error row"
    );
    assert!(
        bounds(vcx, "problem-error-lib.rs-1").is_none(),
        "one error only"
    );
    assert!(
        bounds(vcx, "problem-warning-lib.rs-0").is_some(),
        "the warning row"
    );

    // click the error: the cursor goes to its start (line 2, col 4)
    let row = bounds(vcx, "problem-error-lib.rs-0").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_line(
        &tab
    ) == 1));
    assert_eq!(cursor_pos(&e), (1, 3));

    // the file header collapses its rows
    let header = bounds(vcx, "problem-error-file-lib.rs").unwrap();
    vcx.simulate_click(header.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "problem-error-lib.rs-0").is_none());
    assert!(
        bounds(vcx, "problem-warning-lib.rs-0").is_some(),
        "warnings unaffected"
    );
}

#[gpui::test]
fn document_symbols_fold_and_jump(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, e, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");
    #[allow(deprecated)]
    let sym = |name: &str, line: u32, children: Option<Vec<DocumentSymbol>>| {
        DocumentSymbol {
            name: name.to_string(),
            detail: Some(format!("fn {name}()")),
            kind: SymbolKind::FUNCTION,
            tags: None,
            deprecated: None,
            range: Range::new(Position::new(line, 0), Position::new(line, 11)),
            selection_range: Range::new(
                Position::new(line, 3),
                Position::new(line, 6),
            ),
            children,
        }
    };
    // what `Doc::get_document_symbol` builds from the response
    let scope = tab.scope;
    let items = vec![
        scope.create_rw_signal(SymbolInformationItemData::from((
            sym("one", 0, Some(vec![sym("inner", 0, None)])),
            scope,
        ))),
        scope.create_rw_signal(SymbolInformationItemData::from((
            sym("three", 2, None),
            scope,
        ))),
    ];
    e.doc()
        .document_symbol_data
        .set(Some(SymbolData::new(items, path, scope)));

    show_panel(&tab, vcx, PanelKind::DocumentSymbol);
    // file root, one, inner, three
    assert!(bounds(vcx, "document-symbol-3").is_some(), "four rows");

    // click "three": jumps to its selection range
    let row = bounds(vcx, "document-symbol-3").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_line(
        &tab
    ) == 2));
    assert_eq!(cursor_pos(&e), (2, 3));

    // fold "one": "inner" goes away
    let fold = bounds(vcx, "document-symbol-fold-1").unwrap();
    vcx.simulate_click(fold.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "document-symbol-3").is_none(), "three rows");
}

#[gpui::test]
fn references_group_by_file_and_jump(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, e, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");
    let line = |l: u32, c: u32| FileLine {
        path: path.clone(),
        position: Position::new(l, c),
        content: format!("line {l}"),
    };
    // what the references response builds
    tab.main_split.references.set(init_implementation_root(
        vec![line(1, 3), line(2, 3)],
        tab.scope,
    ));

    show_panel(&tab, vcx, PanelKind::References);
    assert!(bounds(vcx, "references").is_some());
    // file + 2 lines
    assert!(bounds(vcx, "reference-2").is_some());
    let row = bounds(vcx, "reference-2").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_line(
        &tab
    ) == 2));
    assert_eq!(cursor_pos(&e), (2, 3));

    // fold the file
    let fold = bounds(vcx, "reference-fold-0").unwrap();
    vcx.simulate_click(fold.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "reference-1").is_none(), "lines folded");
}

#[gpui::test]
fn call_hierarchy_shows_and_jumps(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, e, vcx) = setup(cx);
    let path = dir.path().join("lib.rs");
    let item = CallHierarchyItem {
        name: "two".to_string(),
        kind: SymbolKind::FUNCTION,
        tags: None,
        detail: Some("fn two()".to_string()),
        uri: Url::from_file_path(&path).unwrap(),
        range: Range::new(Position::new(1, 0), Position::new(1, 11)),
        selection_range: Range::new(Position::new(1, 3), Position::new(1, 6)),
        data: None,
    };
    // what `call_hierarchy` sets from the prepare response
    let root = tab.scope.create_rw_signal(CallHierarchyItemData {
        view_id: floem::ViewId::new(),
        item: std::rc::Rc::new(item),
        from_range: Range::new(Position::new(1, 3), Position::new(1, 6)),
        init: true,
        open: tab.scope.create_rw_signal(true),
        children: tab.scope.create_rw_signal(Vec::new()),
    });
    tab.call_hierarchy_data.root.set(Some(root));

    show_panel(&tab, vcx, PanelKind::CallHierarchy);
    assert!(bounds(vcx, "call-hierarchy").is_some());
    let row = bounds(vcx, "call-hierarchy-item-0").expect("the root row");
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_line(
        &tab
    ) == 1));
    assert_eq!(cursor_pos(&e), (1, 3));
}
