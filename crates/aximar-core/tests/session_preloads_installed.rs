//! An ax-plots preload when mxpm installed ax-plots, against a real Maxima.
//!
//! The Maxima user directory for this test binary holds a stand-in
//! ax-plots package, as mxpm lays one out, that defines only a marker
//! function.  `session_preloads.rs` covers the bundled copy.
//!
//! Marked `#[ignore]` so it doesn't run in CI by default.
//! Run with: `cargo test -p aximar-core --test session_preloads_installed -- --ignored`

use std::sync::Arc;

use aximar_core::catalog::packages::PackageCatalog;
use aximar_core::catalog::search::Catalog;
use aximar_core::commands::{NoEffects, NotebookCommand};
use aximar_core::evaluation::evaluate_cell;
use aximar_core::maxima::output::OutputSink;
use aximar_core::notebook::{CellOutput, CellType};
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::session_ops::{ensure_session, Preload, SessionSettings};

async fn run(ctx: &NotebookContextRef, input: &str) -> CellOutput {
    let cell_id = {
        let mut nb = ctx.notebook.lock().await;
        let effect = nb
            .apply(NotebookCommand::AddCell {
                cell_type: CellType::Code,
                input: input.to_string(),
                after_cell_id: None,
                before_cell_id: None,
            })
            .unwrap();
        effect.cell_id().unwrap().to_string()
    };
    let (catalog, packages) = (Catalog::load(), PackageCatalog::load());
    evaluate_cell(ctx, &cell_id, &catalog, &packages, 60, &NoEffects)
        .await
        .unwrap_or_else(|e| panic!("{input} failed to run: {e}"))
        .cell_output
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn installed_ax_plots_replaces_the_bundled_copy() {
    let userdir = tempfile::tempdir().unwrap();
    let package = userdir.path().join("ax-plots");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(package.join(".mxpm.json"), "{}").unwrap();
    std::fs::write(
        package.join("ax-plots.mac"),
        "ax_installed_marker() := 42$\n",
    )
    .unwrap();
    std::env::set_var("MAXIMA_USERDIR", userdir.path());

    let mut registry = NotebookRegistry::new();
    let id = registry.create();
    let ctx = registry.get(&id).unwrap();
    let settings = SessionSettings {
        eval_timeout: 60,
        preload: vec![Preload::AxPlots],
        ..Default::default()
    };
    ensure_session(
        &ctx,
        &settings,
        |ctx| ctx.capture_sink.clone() as Arc<dyn OutputSink>,
        |_| None,
        &Catalog::load(),
        None,
    )
    .await
    .expect("Maxima starts");

    assert!(ctx.session.failed_preloads().is_empty());
    let output = run(&ctx, "ax_installed_marker();").await;
    assert_eq!(output.text_plain.as_deref(), Some("42"), "{output:?}");
    // The bundled copy, which defines ax_draw2d, never ran
    let output = run(&ctx, "ax_draw2d(explicit(x, x, 0, 1));").await;
    assert!(output.plot_data.is_none(), "{output:?}");
    assert_eq!(
        output.text_plain.as_deref(),
        Some("ax_draw2d(explicit(x,x,0,1))"),
        "{output:?}"
    );
}
