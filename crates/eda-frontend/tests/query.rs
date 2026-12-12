//! Incremental parsing: unchanged files are memo hits; a change to a file
//! or to one of its includes re-parses exactly the affected files.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use eda_frontend::{PreprocessOptions, Workspace};
use std::path::PathBuf;

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eda-frontend-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn unchanged_files_are_cache_hits() {
    let mut ws = Workspace::new(PreprocessOptions::default());
    let a = ws.set_file("a.v", "module a; endmodule");
    let b = ws.set_file("b.v", "module b; endmodule");
    let pa = ws.parse(a).unwrap();
    let pb = ws.parse(b).unwrap();
    assert_eq!(ws.stats().executions, 2);
    // Again: no re-execution, same Arc.
    let pa2 = ws.parse(a).unwrap();
    assert!(std::sync::Arc::ptr_eq(&pa, &pa2));
    assert_eq!(ws.stats().executions, 2);
    // Setting the same text is a no-op.
    assert_eq!(ws.set_file("a.v", "module a; endmodule"), a);
    ws.parse(a).unwrap();
    assert_eq!(ws.stats().executions, 2);
    // Changing b re-parses b only.
    let b2 = ws.set_file("b.v", "module b2; endmodule");
    assert_ne!(b, b2);
    let pb2 = ws.parse(b2).unwrap();
    assert!(pb2.unit.module("b2").is_some());
    let pa3 = ws.parse(a).unwrap();
    assert!(std::sync::Arc::ptr_eq(&pa, &pa3));
    assert_eq!(ws.stats().executions, 3);
    assert!(pb.unit.module("b").is_some());
}

#[test]
fn include_changes_invalidate_includers() {
    let dir = tmp_dir("inc");
    std::fs::write(dir.join("w.vh"), "`define W 4\n").unwrap();
    let mut ws = Workspace::new(PreprocessOptions::default());
    let top = dir.join("top.v");
    let t = ws.set_file(
        &top,
        "`include \"w.vh\"\nmodule t; wire [`W-1:0] x; endmodule\n",
    );
    let other = ws.set_file(dir.join("o.v"), "module o; endmodule\n");
    let p1 = ws.parse(t).unwrap();
    assert!(!p1.has_errors(), "{:?}", p1.diagnostics);
    assert_eq!(p1.includes.len(), 1);
    ws.parse(other).unwrap();
    let runs = ws.stats().executions;
    // Unchanged: hit.
    ws.parse(t).unwrap();
    assert_eq!(ws.stats().executions, runs);
    // Edit the include: the includer re-parses, the other file does not.
    ws.set_file(dir.join("w.vh"), "`define W 9\n");
    let p2 = ws.parse(t).unwrap();
    assert!(!p2.has_errors());
    assert_ne!(p1.unit, p2.unit);
    let runs2 = ws.stats().executions;
    assert_eq!(runs2, runs + 1);
    ws.parse(other).unwrap();
    assert_eq!(ws.stats().executions, runs2);
    // Missing include: reported once, with a span in the includer.
    let m = ws.set_file(
        dir.join("m.v"),
        "`include \"nope.vh\"\nmodule m; endmodule\n",
    );
    let pm = ws.parse(m).unwrap();
    assert_eq!(pm.diagnostics.len(), 1);
    assert_eq!(pm.diagnostics[0].code.as_deref(), Some("V0105"));
    let rendered = ws.sources().render(&pm.diagnostics[0]);
    assert!(rendered.contains("m.v:1:"), "{rendered}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn options_change_reparses() {
    let mut ws = Workspace::new(PreprocessOptions::default());
    let f = ws.set_file(
        "f.v",
        "`ifdef X module x; endmodule `else module y; endmodule `endif",
    );
    assert!(ws.parse(f).unwrap().unit.module("y").is_some());
    ws.set_options(PreprocessOptions {
        defines: vec![("X".into(), String::new())],
        ..PreprocessOptions::default()
    });
    assert!(ws.parse(f).unwrap().unit.module("x").is_some());
}
