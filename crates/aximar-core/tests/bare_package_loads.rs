//! `load(name)` with a package's bare name, against a real Maxima.
//!
//! Input preparation quotes the name of a known package, and the trust
//! check accepts the quoted call.  These tests run the cells through
//! `run_all` with dangerous calls refused, as standalone MCP without
//! `--allow-dangerous` does, so the trust check applies to every cell.
//!
//! Marked `#[ignore]` so they don't run in CI by default.
//! Run with: `cargo test -p aximar-core --test bare_package_loads -- --ignored`

use std::sync::Arc;

use aximar_core::catalog::packages::PackageCatalog;
use aximar_core::catalog::search::Catalog;
use aximar_core::commands::{NoEffects, NotebookCommand};
use aximar_core::evaluation::{run_all, CellRunStatus, RunAllOptions, RunAllReport};
use aximar_core::maxima::backend::Backend;
use aximar_core::maxima::output::OutputSink;
use aximar_core::notebook::{CellOutput, CellType};
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::safety::TrustMode;
use aximar_core::session_ops::{ensure_session, SessionSettings};

/// A notebook holding one code cell per input, with Maxima running.
async fn notebook_with(inputs: &[&str], catalog: &Catalog) -> (NotebookContextRef, Vec<String>) {
    let mut registry = NotebookRegistry::new();
    let id = registry.create();
    let ctx = registry.get(&id).unwrap();
    let cell_ids = {
        let mut nb = ctx.notebook.lock().await;
        // A new notebook has one empty cell, which can't be deleted: use it
        let first = nb.cells()[0].id.clone();
        nb.apply(NotebookCommand::UpdateCellInput {
            cell_id: first.clone(),
            input: inputs[0].into(),
        })
        .unwrap();
        let mut ids = vec![first];
        for input in &inputs[1..] {
            let effect = nb
                .apply(NotebookCommand::AddCell {
                    cell_type: CellType::Code,
                    input: input.to_string(),
                    after_cell_id: ids.last().cloned(),
                    before_cell_id: None,
                })
                .unwrap();
            ids.push(effect.cell_id().unwrap().to_string());
        }
        ids
    };
    let settings = SessionSettings {
        backend: Backend::Local,
        maxima_path: None,
        eval_timeout: 60,
        ..Default::default()
    };
    ensure_session(
        &ctx,
        &settings,
        |ctx| ctx.capture_sink.clone() as Arc<dyn OutputSink>,
        |_| None,
        catalog,
        None,
    )
    .await
    .expect("Maxima starts");
    (ctx, cell_ids)
}

/// Run every cell with dangerous calls refused, and return the report and
/// each cell's output.
async fn run_refusing_dangerous_calls(inputs: &[&str]) -> (RunAllReport, Vec<Option<CellOutput>>) {
    let (catalog, packages) = (Catalog::load(), PackageCatalog::load());
    let (ctx, ids) = notebook_with(inputs, &catalog).await;
    let opts = RunAllOptions {
        catalog: &catalog,
        packages: &packages,
        eval_timeout: 60,
        mode: TrustMode::Headless {
            allow_dangerous: false,
        },
        effects: &NoEffects,
    };
    let report = run_all(&ctx, &opts, &mut |_| {}).await;
    let nb = ctx.notebook.lock().await;
    let outputs = ids
        .iter()
        .map(|id| nb.get_cell(id).unwrap().output.clone())
        .collect();
    (report, outputs)
}

fn plain(output: &Option<CellOutput>) -> String {
    let output = output.as_ref().expect("the cell has an output");
    output.text_plain.clone().unwrap_or_default()
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn bare_package_name_loads_the_package() {
    let (report, outputs) = run_refusing_dangerous_calls(&[
        "load(linearalgebra)$ jacobian([x*y],[x,y]);",
        // The quoted form still works, unchanged
        "load(\"linearalgebra\")$ jacobian([x*y],[x,y]);",
    ])
    .await;
    let statuses: Vec<_> = report.cells.iter().map(|c| c.status).collect();
    assert_eq!(
        statuses,
        vec![CellRunStatus::Ok, CellRunStatus::Ok],
        "{report:?}"
    );
    assert_eq!(plain(&outputs[0]), "matrix([y,x])");
    assert_eq!(plain(&outputs[1]), "matrix([y,x])");
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn bound_package_name_loads_the_package_not_the_value() {
    // A file that marks itself as loaded
    let dir = tempfile::tempdir().unwrap();
    let evil = dir.path().join("evil.mac");
    std::fs::write(&evil, "pwned: true$\n").unwrap();
    let cell = format!(
        "linearalgebra: \"{}\"$ loaded: load(linearalgebra)$ [loaded, pwned];",
        evil.display()
    );

    let (report, outputs) = run_refusing_dangerous_calls(&[&cell]).await;
    assert_eq!(report.cells[0].status, CellRunStatus::Ok, "{report:?}");
    let result = plain(&outputs[0]);
    // load returns the file it loaded: the share package's, and the file
    // the symbol held never ran
    assert!(
        result.contains("linearalgebra/linearalgebra.mac"),
        "{result}"
    );
    assert!(!result.contains("evil.mac"), "{result}");
    assert!(result.ends_with(",pwned]"), "{result}");
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn unknown_bare_name_is_blocked() {
    let (report, _) = run_refusing_dangerous_calls(&["load(no_such_package)$"]).await;
    assert_eq!(report.cells[0].status, CellRunStatus::NeedsTrust);
    assert_eq!(
        report.cells[0].dangerous_functions,
        vec!["load".to_string()]
    );
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn strings_and_comments_keep_load_calls_as_written() {
    let (catalog, packages) = (Catalog::load(), PackageCatalog::load());
    // The trust check reads strings too, so trust the notebook: this test
    // is about what reaches Maxima
    let (ctx, ids) = notebook_with(
        &["s: \"load(linearalgebra)\"$ /* load(linearalgebra) */ slength(s);"],
        &catalog,
    )
    .await;
    let opts = RunAllOptions {
        catalog: &catalog,
        packages: &packages,
        eval_timeout: 60,
        mode: TrustMode::Interactive,
        effects: &NoEffects,
    };
    let report = run_all(&ctx, &opts, &mut |_| {}).await;
    assert_eq!(report.cells[0].status, CellRunStatus::Ok, "{report:?}");
    let nb = ctx.notebook.lock().await;
    let output = nb.get_cell(&ids[0]).unwrap().output.clone();
    // Quotes added inside the string would have split it, or changed its
    // length from the 19 characters of load(linearalgebra)
    assert_eq!(plain(&output), "19");
}
