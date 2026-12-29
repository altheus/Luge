use super::*;
use super::super::performance::{snapshot, Command};

#[test]
fn performance_reader_preserves_all_lines_and_closes_on_permission_loss() {
    let (_f, app, _) = ready();
    let doc = page(&app);
    let keys = rows(&doc).map(|r| text(&r["key"])).collect::<Vec<_>>();
    assert!(keys.windows(4).any(|w| w == ["source-code", "diag-measure", "diag-performance", "diag-reset-performance"]));
    let lines = (0..25).map(|n| format!("{n:02} {}", "x".repeat(65))).collect::<Vec<_>>();
    let editor = app.editor().unwrap();
    editor.over(snapshot(&lines));
    let doc = page(&app);
    let over = &doc["over"];
    assert_eq!(over["kind"], "read");
    assert_eq!(over["buttons"], json!([]));
    assert_eq!(over["parts"][1][1], lines.join("\n"));
    assert_eq!(snapshot(&[]).doc["parts"][1][1], "No samples yet.");

    app.state.borrow_mut().adult = false;
    editor.draw();
    let doc = page(&app);
    assert!(doc["over"].is_null());
    for key in ["diag-measure", "diag-performance", "diag-reset-performance"] {
        assert!(!rows(&doc).any(|r| r["key"] == key));
        ok(&app, key);
    }
    editor.performance(Command::View);
    assert!(app.ui.take().is_none());
}

#[test]
fn late_performance_view_cannot_follow_a_switch() {
    let (f, app, _) = ready();
    page(&app);
    let editor = app.editor().unwrap();
    switch(&f);
    ok(&app, "diag-performance");
    editor.performance(Command::View);
    assert!(app.ui.take().is_none());
}
