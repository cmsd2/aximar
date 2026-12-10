//! How an evaluation on the legacy path ends: the end marker on stdout
//! and stderr, with no timed wait (the cell-execution requirement
//! "Results return without a fixed wait").
//!
//! Marked `#[ignore]` because they need Maxima.  Set
//! `AXIMAR_TEST_DOCKER_IMAGE` to run them on the Docker backend (GCL in
//! the `aximar/maxima` image) instead of the local Maxima.
//!
//! Run with: `cargo test -p aximar-core --test eval_end -- --ignored --nocapture`

use std::sync::Arc;
use std::time::{Duration, Instant};

use aximar_core::catalog::search::Catalog;
use aximar_core::maxima::backend::Backend;
use aximar_core::maxima::output::OutputSink;
use aximar_core::maxima::protocol;
use aximar_core::maxima::types::EvalResult;
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::session_ops::{ensure_session, SessionSettings};

/// A ready session on the backend the environment picks.
struct Session {
    ctx: NotebookContextRef,
    catalog: Catalog,
}

impl Session {
    async fn start() -> Self {
        let backend = match std::env::var("AXIMAR_TEST_DOCKER_IMAGE") {
            Ok(image) if !image.is_empty() => Backend::Docker {
                engine: "docker".into(),
                image,
            },
            _ => Backend::Local,
        };
        let mut registry = NotebookRegistry::new();
        let id = registry.create();
        let ctx = registry.get(&id).unwrap();
        let catalog = Catalog::load();
        let settings = SessionSettings {
            backend,
            maxima_path: None,
            eval_timeout: 30,
            ..Default::default()
        };
        ensure_session(
            &ctx,
            &settings,
            |ctx| ctx.capture_sink.clone() as Arc<dyn OutputSink>,
            |_| None,
            &catalog,
            None,
        )
        .await
        .expect("Maxima starts");
        Session { ctx, catalog }
    }

    /// Evaluate `input` with no cell, as `evaluate_expression` does.
    async fn eval(&self, input: &str) -> EvalResult {
        let mut guard = self.ctx.session.lock().await;
        let process = guard.try_begin_eval().unwrap();
        let result = protocol::evaluate(process, "expr", input, &self.catalog, 30)
            .await
            .unwrap();
        guard.end_eval();
        result
    }
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn trivial_eval_latency() {
    let session = Session::start().await;
    // Warm up: the first evaluation after start can load code
    session.eval("1+1;").await;

    let mut times: Vec<Duration> = Vec::new();
    for _ in 0..10 {
        let start = Instant::now();
        let r = session.eval("1+1;").await;
        times.push(start.elapsed());
        assert_eq!(r.latex.as_deref(), Some("2"), "{r:?}");
    }
    times.sort();
    let median = (times[4] + times[5]) / 2;
    println!("trivial_eval_latency: median {median:?}, all {times:?}");
    assert!(
        median < Duration::from_millis(50),
        "median {median:?} should be under 50 ms; all {times:?}"
    );
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn stderr_warning_stays_with_its_cell() {
    let session = Session::start().await;
    // `warn` writes to *error-output*: "WARNING: careful" on SBCL,
    // "Warning: SIMPLE-WARNING: careful" on GCL
    let r = session.eval("?warn(\"careful\")$").await;
    assert!(r.text_output.contains("careful"), "{r:?}");

    let next = session.eval("1+1;").await;
    assert!(!next.text_output.contains("careful"), "{next:?}");
    assert_eq!(next.latex.as_deref(), Some("2"), "{next:?}");

    // Stderr between stdout lines stays in one cell too
    let r = session
        .eval("print(\"before\")$ ?warn(\"middle\")$ print(\"after\")$")
        .await;
    for word in ["before", "middle", "after"] {
        assert!(r.text_output.contains(word), "{word}: {r:?}");
    }
    let next = session.eval("2+2;").await;
    assert!(!next.text_output.contains("middle"), "{next:?}");
    assert_eq!(next.latex.as_deref(), Some("4"), "{next:?}");
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn percent_after_an_eval_is_the_result() {
    let session = Session::start().await;
    session.eval("7;").await;
    let r = session.eval("% + 1;").await;
    assert_eq!(r.latex.as_deref(), Some("8"), "{r:?}");

    // A silent result is still the last result
    session.eval("x: 20$").await;
    let r = session.eval("% + 1;").await;
    assert_eq!(r.latex.as_deref(), Some("21"), "{r:?}");

    // After an error `%` is the result before it
    let e = session.eval("1/0;").await;
    assert!(e.is_error, "{e:?}");
    let r = session.eval("%;").await;
    assert_eq!(r.latex.as_deref(), Some("21"), "{r:?}");
}

#[tokio::test]
#[ignore = "requires Maxima to be installed"]
async fn error_cell_reports_its_error() {
    let session = Session::start().await;

    let r = session.eval("1/0;").await;
    assert!(r.is_error, "{r:?}");
    let id = r.error_info.as_ref().map(|i| i.id.as_str());
    assert_eq!(id, Some("error.division_by_zero"), "{r:?}");
    let next = session.eval("1+1;").await;
    assert!(!next.is_error, "{next:?}");
    assert_eq!(next.latex.as_deref(), Some("2"), "{next:?}");

    // A syntax error goes to stderr on SBCL and stdout on GCL
    let r = session.eval("foo(;").await;
    assert!(r.is_error, "{r:?}");
    let error = r.error.clone().unwrap_or_default();
    assert!(error.contains("incorrect syntax"), "{r:?}");
    let next = session.eval("3+3;").await;
    assert!(!next.is_error, "{next:?}");
    assert_eq!(next.latex.as_deref(), Some("6"), "{next:?}");
}
