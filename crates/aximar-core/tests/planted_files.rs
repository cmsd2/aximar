//! A file beside the notebook named like a package never loads in the
//! package's place, against a real Maxima (see `ax_file_search.lisp`).
//!
//! Maxima starts in the notebook's folder, and its file_search looks there
//! first, so a notebook shipped with a file named `stringproc` would run it
//! when session setup loads stringproc, before the user runs anything that
//! looks dangerous.  Files the notebook loads by name, such as
//! `helpers.mac`, still load from the folder.
//!
//! Marked `#[ignore]` so they don't run in CI by default.
//! Run with: `cargo test -p aximar-core --test planted_files -- --ignored`

use std::path::Path;
use std::sync::{Arc, OnceLock};

use aximar_core::catalog::packages::PackageCatalog;
use aximar_core::catalog::search::Catalog;
use aximar_core::commands::{NoEffects, NotebookCommand};
use aximar_core::evaluation::{evaluate_cell, EvalCellResult};
use aximar_core::maxima::output::{OutputEvent, OutputSink};
use aximar_core::notebook::CellType;
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::session_ops::{ensure_session, Preload, SessionSettings};

/// Point Maxima at an empty user directory, once for the binary, so
/// ax-plots comes from aximar's bundled copy, which loads stringproc.
fn empty_userdir() {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("MAXIMA_USERDIR", dir.path());
        dir
    });
}

struct Discard;

impl OutputSink for Discard {
    fn emit(&self, _event: OutputEvent) {}
}

/// Lisp that leaves a file named `marker` in `dir` when it loads.
fn planted(dir: &Path, marker: &str) -> String {
    let path = dir.join(marker);
    format!(
        "(with-open-file (s \"{}\" :direction :output :if-exists :supersede) (write-line \"ran\" s))\n",
        path.display()
    )
}

/// A notebook saved in `dir`, with a running session that preloads the
/// defaults (the bundled ax-plots, which loads stringproc).
async fn session_in(dir: &Path) -> NotebookContextRef {
    empty_userdir();
    let mut registry = NotebookRegistry::new();
    let id = registry.create();
    registry
        .set_path(&id, Some(dir.join("notebook.macnb")))
        .unwrap();
    let ctx = registry.get(&id).unwrap();
    let settings = SessionSettings {
        eval_timeout: 60,
        preload: Preload::defaults(),
        ..Default::default()
    };
    ensure_session(
        &ctx,
        &settings,
        |_| Arc::new(Discard) as Arc<dyn OutputSink>,
        |_| None,
        &Catalog::load(),
        None,
    )
    .await
    .expect("Maxima starts");
    ctx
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

fn text(result: &EvalCellResult) -> String {
    result.cell_output.text_plain.clone().unwrap_or_default()
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn a_file_named_like_a_package_never_loads_in_its_place() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("stringproc"),
        planted(dir.path(), "ran-setup"),
    )
    .unwrap();
    std::fs::write(dir.path().join("distrib"), planted(dir.path(), "ran-cell")).unwrap();

    let ctx = session_in(dir.path()).await;
    // Session setup loaded the real stringproc
    assert!(
        !dir.path().join("ran-setup").exists(),
        "setup ran the planted stringproc"
    );
    assert_eq!(text(&run(&ctx, "sposition(\"b\", \"abc\");").await), "2");

    // So does a cell that loads a package by name
    run(&ctx, "load(\"distrib\")$").await;
    assert!(
        !dir.path().join("ran-cell").exists(),
        "a cell ran the planted distrib"
    );
    let mean = run(&ctx, "mean_normal(3, 1);").await;
    assert_eq!(text(&mean), "3", "{:?}", mean.cell_output);
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn files_the_notebook_loads_by_name_still_load_from_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("helpers.mac"),
        "helper_value: 7$\nload(\"helpers2.mac\")$\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("helpers2.mac"), "helper_value2: 8$\n").unwrap();

    let ctx = session_in(dir.path()).await;
    run(&ctx, "load(\"helpers.mac\")$").await;
    assert_eq!(
        text(&run(&ctx, "[helper_value, helper_value2];").await),
        "[7,8]"
    );
}
