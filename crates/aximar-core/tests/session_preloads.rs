//! What a new session preloads, against a real Maxima.
//!
//! The Maxima user directory is an empty temporary folder for this whole
//! test binary, so ax-plots always comes from aximar's bundled copy.
//! `session_preloads_installed.rs` covers an installed ax-plots.
//!
//! Marked `#[ignore]` so they don't run in CI by default.
//! Run with: `cargo test -p aximar-core --test session_preloads -- --ignored`

use std::sync::{Arc, Mutex, OnceLock};

use aximar_core::catalog::packages::PackageCatalog;
use aximar_core::catalog::search::Catalog;
use aximar_core::commands::{NoEffects, NotebookCommand};
use aximar_core::evaluation::{evaluate_cell, EvalCellResult};
use aximar_core::maxima::output::{OutputEvent, OutputSink};
use aximar_core::notebook::CellType;
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::session_ops::{ensure_session, Preload, SessionSettings};

/// Point Maxima at an empty user directory, once for the binary.
fn empty_userdir() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("MAXIMA_USERDIR", dir.path());
        dir
    });
}

/// Taken by tests that load distrib.  distrib loads draw, which SBCL
/// compiles into the user directory on first use; sessions compiling it at
/// once into the same empty folder overwrite each other's files.
static COMPILES_DRAW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Keeps every line the process reports, as the server log does.
#[derive(Default)]
struct Lines(Mutex<Vec<OutputEvent>>);

impl OutputSink for Lines {
    fn emit(&self, event: OutputEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// A notebook with a running session that preloads `preload`, and the
/// lines its process reported.
async fn session(preload: Vec<Preload>) -> (NotebookContextRef, Arc<Lines>) {
    empty_userdir();
    let mut registry = NotebookRegistry::new();
    let id = registry.create();
    let ctx = registry.get(&id).unwrap();
    let lines = Arc::new(Lines::default());
    let sink = lines.clone();
    let settings = SessionSettings {
        eval_timeout: 60,
        preload,
        ..Default::default()
    };
    ensure_session(
        &ctx,
        &settings,
        move |_| sink as Arc<dyn OutputSink>,
        |_| None,
        &Catalog::load(),
        None,
    )
    .await
    .expect("Maxima starts");
    (ctx, lines)
}

/// Run `input` as a new code cell.
async fn run(ctx: &NotebookContextRef, input: &str) -> EvalCellResult {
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
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn setup_is_one_evaluation() {
    let _turn = COMPILES_DRAW.lock().await;
    let (ctx, _) = session(vec![Preload::AxPlots, Preload::Package("distrib".into())]).await;
    let mut guard = ctx.session.lock().await;
    assert_eq!(guard.process_mut().unwrap().evaluations(), 1);
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn first_client_cell_is_number_1() {
    let (ctx, _) = session(Preload::defaults()).await;
    let result = run(&ctx, "1+1;").await;
    assert_eq!(result.execution_count, 1);
    assert_eq!(result.cell_output.text_plain.as_deref(), Some("2"));
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn default_preload_plots() {
    let (ctx, _) = session(Preload::defaults()).await;
    let result = run(&ctx, "ax_draw2d(explicit(x, x, 0, 1))$").await;
    assert!(
        result.cell_output.plot_data.is_some(),
        "{:?}",
        result.cell_output
    );
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn no_preloads_leaves_ax_draw2d_undefined() {
    let (ctx, _) = session(vec![]).await;
    let output = run(&ctx, "ax_draw2d(explicit(x, x, 0, 1));")
        .await
        .cell_output;
    assert!(output.plot_data.is_none(), "{output:?}");
    assert_eq!(
        output.text_plain.as_deref(),
        Some("ax_draw2d(explicit(x,x,0,1))"),
        "{output:?}"
    );
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn preloaded_share_package() {
    let _turn = COMPILES_DRAW.lock().await;
    let (ctx, _) = session(vec![Preload::AxPlots, Preload::Package("distrib".into())]).await;
    let output = run(&ctx, "pdf_normal(0, 0, 1);").await.cell_output;
    assert_eq!(
        output.text_plain.as_deref(),
        Some("1/(sqrt(2)*sqrt(%pi))"),
        "{output:?}"
    );
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn plot2d_works_with_no_preloads() {
    let (ctx, _) = session(vec![]).await;
    let output = run(&ctx, "plot2d(sin(x), [x, 0, 1])$").await.cell_output;
    assert!(output.plot_svg.is_some(), "{output:?}");
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn failed_preload_is_logged_and_the_session_starts() {
    let _turn = COMPILES_DRAW.lock().await;
    let (ctx, lines) = session(vec![
        Preload::Package("no_such_package".into()),
        Preload::Package("distrib".into()),
    ])
    .await;

    let failures = ctx.session.failed_preloads();
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(failures[0].package, "no_such_package");
    assert!(
        failures[0].message.contains("no_such_package not found"),
        "{failures:?}"
    );
    let logged = lines.0.lock().unwrap().iter().any(|event| {
        event.stream == "stderr" && event.line.contains("preload no_such_package failed")
    });
    assert!(logged, "no log line names the failed preload");

    // The session runs cells, and the preload after the failed one loaded
    let output = run(&ctx, "1+1;").await.cell_output;
    assert_eq!(output.text_plain.as_deref(), Some("2"));
    let output = run(&ctx, "pdf_normal(0, 0, 1);").await.cell_output;
    assert_eq!(output.text_plain.as_deref(), Some("1/(sqrt(2)*sqrt(%pi))"));
}
