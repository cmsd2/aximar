use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerInfo};
use rmcp::{tool, tool_handler, tool_router};
use tokio::sync::Mutex;

use aximar_core::catalog::doc_index::LanguageChain;
use aximar_core::catalog::packages::PackageCatalog;
use aximar_core::catalog::queries::{self as catalog_queries, FunctionDocs};
use aximar_core::catalog::search::Catalog;
use aximar_core::cell_list::{check_cells, Cell, CellListRunner};
use aximar_core::commands::{CommandEffect, EffectSink, NotebookCommand};
use aximar_core::evaluation::{
    check_cell_trust, evaluate_cell, prepare_input, run_all, translate_input, CellRun,
    CellRunStatus, InputError, RunAllOptions, RunAllReport, StopReason,
};
use aximar_core::maxima::labels::LabelContext;
use aximar_core::maxima::output::OutputSink;
use aximar_core::maxima::protocol;
use aximar_core::maxima::types::EvalResult;
use aximar_core::notebooks::{data as notebook_data, io as notebook_io};
use aximar_core::registry::{NotebookContextRef, NotebookRegistry};
use aximar_core::safety::{self, TrustDecision, TrustMode};
use aximar_core::session_ops::{
    self, SessionSettings, SessionSettingsProvider, SessionStatusCallback,
};

use crate::capture::CaptureOutputSink;
use crate::cell_list::{CellListSession, DEFAULT_CELL_CACHE_SIZE};
use crate::notebook::CellType;
use crate::params::*;

/// Factory function that builds a process output sink for a given notebook.
/// Args: (notebook_id, capture_sink) → process_sink.
///
/// In standalone mode, the factory returns the capture sink directly.
/// In connected mode, the factory wraps it in a MultiOutputSink that also
/// feeds the Tauri frontend.
pub type ProcessSinkFactory =
    Arc<dyn Fn(&str, &Arc<CaptureOutputSink>) -> Arc<dyn OutputSink> + Send + Sync>;

/// Called with a notebook ID and each change made to that notebook.
pub type NotebookChangeCallback = Arc<dyn Fn(&str, CommandEffect) + Send + Sync>;

/// Called with a notebook ID and a lifecycle event, such as "created".
pub type NotebookLifecycleCallback = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// How a connected-mode server reaches the window that embeds it.
pub struct ConnectedHooks {
    pub process_sink_factory: ProcessSinkFactory,
    pub on_notebook_change: NotebookChangeCallback,
    pub on_notebook_lifecycle: NotebookLifecycleCallback,
    pub on_session_status: SessionStatusCallback,
}

// ── Shared server core ────────────────────────────────────────────────

/// Forwards effects to the notebook-change callback, which queues them for
/// the window in connected mode and is absent when standalone.
pub(crate) struct ClientEffects<'a>(&'a ServerCore);

impl EffectSink for ClientEffects<'_> {
    fn effect(
        &self,
        notebook_id: &str,
        _notebook: &aximar_core::notebook::Notebook,
        effect: &CommandEffect,
    ) {
        self.0.notify_notebook_change(notebook_id, effect.clone());
    }
}

/// Whose labels an expression's `%oN` and bare `%` refer to.
pub(crate) enum ExpressionLabels {
    /// The server notebook's (notebook mode): `%o4` is its cell's `Out[4]`.
    Notebook,
    /// Maxima's own (simple mode): a simple session is a plain Maxima
    /// session, so the expression goes as typed, apart from Unicode.
    /// Clients that resolve labels themselves rely on this.
    Maxima,
    /// A cell of a notebook the client keeps itself.
    ClientCell(ClientCell),
}

/// A cell of a notebook an MCP client keeps itself (the VS Code
/// extension), run through `evaluate_expression`.
pub(crate) struct ClientCell {
    pub id: String,
    /// IDs of the code cells above it, in order
    pub cells_above: Vec<String>,
}

/// Why an expression didn't evaluate.
enum EvalFailure {
    /// Its input was refused: a label with no value, or a rejected character
    Input(String),
    Other(String),
}

/// Shared state and logic used by both `AximarMcpServer` (notebook mode)
/// and `SimpleMcpServer` (simple mode).
#[derive(Clone)]
pub struct ServerCore {
    pub(crate) registry: Arc<Mutex<NotebookRegistry>>,
    pub(crate) catalog: Arc<Catalog>,
    pub(crate) packages: Arc<PackageCatalog>,
    pub(crate) session_settings: SessionSettingsProvider,
    pub(crate) process_sink_factory: ProcessSinkFactory,
    pub(crate) on_notebook_change: Option<NotebookChangeCallback>,
    pub(crate) on_notebook_lifecycle: Option<NotebookLifecycleCallback>,
    pub(crate) on_session_status: Option<SessionStatusCallback>,
    /// Interactive in connected mode, where the notebook's trust flag
    /// decides; headless when standalone.
    pub(crate) trust_mode: TrustMode,
    /// Runs `evaluate_cells`, keeping the sessions of lists that succeeded.
    /// Server clones share it, as they share the registry, so stateless
    /// HTTP requests reuse each other's sessions.
    pub(crate) cell_runner: Arc<CellListRunner<CellListSession>>,
}

impl ServerCore {
    /// Create a core for standalone mode (headless).
    pub fn new(
        registry: Arc<Mutex<NotebookRegistry>>,
        catalog: Arc<Catalog>,
        packages: Arc<PackageCatalog>,
        session_settings: SessionSettingsProvider,
        allow_dangerous: bool,
    ) -> Self {
        let process_sink_factory: ProcessSinkFactory =
            Arc::new(|_id, capture| capture.clone() as Arc<dyn OutputSink>);
        Self {
            registry,
            catalog,
            packages,
            session_settings,
            process_sink_factory,
            on_notebook_change: None,
            on_notebook_lifecycle: None,
            on_session_status: None,
            trust_mode: TrustMode::Headless { allow_dangerous },
            cell_runner: Arc::new(CellListRunner::new(DEFAULT_CELL_CACHE_SIZE)),
        }
    }

    /// Keep up to `size` sessions for `evaluate_cells` to reuse; 0 keeps
    /// none.
    pub fn with_cell_cache_size(mut self, size: usize) -> Self {
        self.cell_runner = Arc::new(CellListRunner::new(size));
        self
    }

    /// Create a core for connected mode (GUI) with custom callbacks.
    pub fn new_connected(
        registry: Arc<Mutex<NotebookRegistry>>,
        catalog: Arc<Catalog>,
        packages: Arc<PackageCatalog>,
        session_settings: SessionSettingsProvider,
        hooks: ConnectedHooks,
    ) -> Self {
        Self {
            registry,
            catalog,
            packages,
            session_settings,
            process_sink_factory: hooks.process_sink_factory,
            on_notebook_change: Some(hooks.on_notebook_change),
            on_notebook_lifecycle: Some(hooks.on_notebook_lifecycle),
            on_session_status: Some(hooks.on_session_status),
            trust_mode: TrustMode::Interactive,
            cell_runner: Arc::new(CellListRunner::new(DEFAULT_CELL_CACHE_SIZE)),
        }
    }

    // ── Helpers ───────────────────────────────────────────────────

    /// Resolve a notebook context from an optional ID (defaults to active).
    pub(crate) async fn resolve_context(
        &self,
        notebook_id: Option<&str>,
    ) -> Result<NotebookContextRef, String> {
        let reg = self.registry.lock().await;
        reg.resolve(notebook_id)
    }

    /// Invoke the notebook-change callback if one is registered (connected mode).
    pub(crate) fn notify_notebook_change(&self, notebook_id: &str, effect: CommandEffect) {
        if let Some(ref cb) = self.on_notebook_change {
            cb(notebook_id, effect);
        }
    }

    /// Report effects to the connected window as they happen (no-op when
    /// standalone, like notify_notebook_change).
    pub(crate) fn effect_sink(&self) -> ClientEffects<'_> {
        ClientEffects(self)
    }

    /// Record or clear a notebook's file path, and tell the window.
    pub(crate) async fn record_path(
        &self,
        notebook_id: &str,
        path: Option<&str>,
    ) -> Result<(), String> {
        let effect = self
            .registry
            .lock()
            .await
            .set_path(notebook_id, path.map(std::path::PathBuf::from))?;
        self.notify_notebook_change(notebook_id, effect);
        Ok(())
    }

    /// Invoke the lifecycle callback if one is registered (connected mode).
    pub(crate) fn notify_lifecycle(&self, notebook_id: &str, event_type: &str) {
        if let Some(ref cb) = self.on_notebook_lifecycle {
            cb(notebook_id, event_type);
        }
    }

    /// Why a run was blocked, and what would let it run.
    pub(crate) fn blocked_message(&self, functions: &[String]) -> String {
        blocked_message(functions, self.trust_mode)
    }

    /// The session settings in force now (in connected mode, the app's).
    pub(crate) fn settings(&self) -> SessionSettings {
        (self.session_settings)()
    }

    /// Ensure Maxima session is started for the given notebook context.
    pub(crate) async fn ensure_session(&self, ctx: &NotebookContextRef) -> Result<(), String> {
        let factory = self.process_sink_factory.clone();
        session_ops::ensure_session(
            ctx,
            &self.settings(),
            move |ctx| (factory)(&ctx.id, &ctx.capture_sink),
            |_ctx| None, // MCP doesn't surface envelope frames anywhere
            &self.catalog,
            self.on_session_status.as_ref(),
        )
        .await
        .map_err(|e| e.to_string())
    }

    // ── Shared tool implementations ──────────────────────────────

    pub(crate) async fn do_search_functions(
        &self,
        query: &str,
        language: Option<&str>,
    ) -> Result<String, String> {
        let chain = chain_for(language);
        let results = catalog_queries::search(&self.catalog, &self.packages, query, &chain);
        if results.is_empty() {
            return success_json(&serde_json::json!({
                "results": [],
                "message": format!("No functions matching '{query}'")
            }));
        }
        let items: Vec<serde_json::Value> = results
            .iter()
            .map(|hit| {
                let mut item = serde_json::json!({
                    "name": hit.name,
                    "signatures": [hit.signature],
                    "description": hit.summary,
                    "language": hit.language,
                    "package": hit.package,
                });
                // Only the catalog's ranking has scores; the rest follow it
                if let Some(score) = hit.score {
                    item["score"] = score.into();
                }
                if !hit.documented {
                    item["undocumented"] = true.into();
                }
                item
            })
            .collect();
        success_json(&serde_json::json!({ "results": items }))
    }

    pub(crate) async fn do_get_function_docs(
        &self,
        name: &str,
        language: Option<&str>,
    ) -> Result<String, String> {
        let chain = chain_for(language);
        match catalog_queries::docs(&self.catalog, &self.packages, name, &chain) {
            FunctionDocs::Documented(resolved) => {
                let entry = &resolved.entry;
                // The body where there is one, else the summary, each in
                // its own language
                let (docs, docs_language) = if entry.body_md.is_empty() {
                    (&entry.summary, &resolved.summary_language)
                } else {
                    (&entry.body_md, &resolved.body_language)
                };
                let mut result = serde_json::json!({
                    "name": name,
                    "signatures": [entry.signature],
                    "description": entry.summary,
                    "description_language": resolved.summary_language,
                    "examples": entry.examples,
                    "see_also": entry.see_also,
                    "full_docs": docs,
                    "language": docs_language,
                    "package": resolved.package,
                });
                if let Some(from) = &resolved.fallback_from {
                    result["fallback_from"] = from.as_str().into();
                }
                if resolved.stale {
                    result["stale"] = true.into();
                    result["english_signatures"] = resolved.english_signatures.clone().into();
                }
                success_json(&result)
            }
            FunctionDocs::InPackages {
                packages,
                signature,
            } => {
                let description = format!(
                    "{} It has no documentation. {}",
                    catalog_queries::provided_by(&packages),
                    catalog_queries::load_hint(&packages)
                );
                let names: Vec<&str> = packages.iter().map(|p| p.name.as_str()).collect();
                success_json(&serde_json::json!({
                    "name": name,
                    "signatures": signature.into_iter().collect::<Vec<_>>(),
                    "description": description,
                    "examples": [],
                    "see_also": [],
                    "full_docs": description,
                    "language": aximar_core::catalog::doc_index::ENGLISH,
                    "package": names.join(" or "),
                    "packages": names,
                    "undocumented": true,
                }))
            }
            FunctionDocs::NotFound { suggestions } if suggestions.is_empty() => {
                error_result(format!("Function '{name}' not found"))
            }
            FunctionDocs::NotFound { suggestions } => error_result(format!(
                "Function '{name}' not found. Did you mean: {}?",
                suggestions.join(", ")
            )),
        }
    }

    pub(crate) async fn do_list_deprecated(&self) -> Result<String, String> {
        let results = self.catalog.find_deprecated();
        success_json(&serde_json::json!({
            "count": results.len(),
            "deprecated": results,
        }))
    }

    pub(crate) async fn do_complete_function(&self, prefix: &str) -> Result<String, String> {
        let results = catalog_queries::complete(&self.catalog, &self.packages, prefix);

        let items: Vec<serde_json::Value> = results
            .iter()
            .map(|r| {
                let mut obj = serde_json::json!({
                    "name": r.name,
                    "signature": r.signature,
                    "description": r.description,
                    "insert_text": r.insert_text,
                });
                if let Some(pkg) = &r.package {
                    obj["package"] = serde_json::json!(pkg);
                }
                obj
            })
            .collect();
        success_json(&serde_json::json!({ "completions": items }))
    }

    pub(crate) async fn do_search_packages(&self, query: &str) -> Result<String, String> {
        let results = self.packages.search(query);
        if results.is_empty() {
            return success_json(&serde_json::json!({
                "results": [],
                "message": format!("No packages matching '{query}'")
            }));
        }
        let items: Vec<serde_json::Value> = results
            .iter()
            .map(|r| {
                serde_json::json!({
                    "name": r.package.name,
                    "description": r.package.description,
                    "functions": r.package.functions,
                    "score": r.score,
                })
            })
            .collect();
        success_json(&serde_json::json!({ "results": items }))
    }

    pub(crate) async fn do_list_packages(&self) -> Result<String, String> {
        let all = self.packages.all();
        let items: Vec<serde_json::Value> = all
            .iter()
            .map(|p| {
                serde_json::json!({
                    "name": p.name,
                    "description": p.description,
                    "function_count": p.functions.len(),
                })
            })
            .collect();
        success_json(&serde_json::json!({
            "count": items.len(),
            "packages": items,
        }))
    }

    pub(crate) async fn do_get_package(&self, name: &str) -> Result<String, String> {
        match self.packages.get(name) {
            Some(pkg) => success_json(&serde_json::json!({
                "name": pkg.name,
                "description": pkg.description,
                "functions": pkg.functions,
                "load_command": format!("load(\"{}\")$", pkg.name),
            })),
            None => error_result(format!("Package '{name}' not found")),
        }
    }

    /// Evaluate an expression.  As a client's cell it gets the next gutter
    /// number, and its labels follow the same rules as this notebook's own
    /// cells.
    pub(crate) async fn do_evaluate_expression(
        &self,
        expression: &str,
        notebook_id: Option<&str>,
        labels: ExpressionLabels,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        let result = self.evaluate_in(&ctx, expression, labels).await?;
        success_json(&result)
    }

    /// Evaluate an expression in this context, as `evaluate_expression`
    /// does. A Maxima error is a result with `is_error` set; an `Err` means
    /// the expression couldn't run.
    pub(crate) async fn evaluate_in(
        &self,
        ctx: &NotebookContextRef,
        expression: &str,
        labels: ExpressionLabels,
    ) -> Result<serde_json::Value, String> {
        let maxima_labels = matches!(labels, ExpressionLabels::Maxima);
        let cell = match labels {
            ExpressionLabels::ClientCell(cell) => Some(cell),
            _ => None,
        };
        // A client cell starts the session before it takes a number: a new
        // session numbers runs from 1, so a count taken before would repeat
        if cell.is_some() {
            if let Err(e) = self.ensure_session(ctx).await {
                return Err(format!("Failed to start session: {e}"));
            }
        }
        let (decision, labels, count) = {
            let mut nb = ctx.notebook.lock().await;
            let decision = safety::check_trust(&nb, expression, &self.packages, self.trust_mode);
            match &cell {
                Some(cell) if !matches!(decision, TrustDecision::NeedsTrust { .. }) => {
                    let labels = nb.client_cell_label_context(&cell.cells_above);
                    (decision, labels, Some(nb.next_execution_count()))
                }
                _ => (decision, nb.expression_label_context(), None),
            }
        };
        if let TrustDecision::NeedsTrust { functions } = decision {
            return Err(self.blocked_message(&functions));
        }

        let outcome = self
            .evaluate_prepared(ctx, expression, (!maxima_labels).then_some(&labels))
            .await;

        // Record the client cell's run, with its label when it has an output
        if let (Some(cell), Some(count)) = (&cell, count) {
            let label = match &outcome {
                Ok(result) if !result.is_error => result.output_label.clone(),
                _ => None,
            };
            ctx.notebook
                .lock()
                .await
                .record_client_run(&cell.id, count, label);
        }

        match outcome {
            Ok(eval_result) => Ok(serde_json::json!({
                "text_output": eval_result.text_output,
                "latex": eval_result.latex,
                "text_plain": eval_result.text_plain,
                "plot_svg": eval_result.plot_svg,
                "plot_data": eval_result.plot_data,
                "image_png": eval_result.image_png,
                "error": eval_result.error,
                "is_error": eval_result.is_error,
                "duration_ms": eval_result.duration_ms,
                "output_label": eval_result.output_label,
                "execution_count": count,
            })),
            // A client cell shows a label with no value as its own error
            Err(EvalFailure::Input(message)) if count.is_some() => Ok(serde_json::json!({
                "error": message,
                "is_error": true,
                "execution_count": count,
            })),
            Err(EvalFailure::Input(message)) | Err(EvalFailure::Other(message)) => Err(message),
        }
    }

    /// Run a list of cells in a session of their own, reusing a kept
    /// session that ran a prefix of them. Refuses an empty list, a repeated
    /// ID, or a dangerous call in any cell before running anything.
    pub(crate) async fn do_evaluate_cells(&self, cells: Vec<Cell>) -> Result<String, String> {
        check_cells(&cells)?;
        // As evaluate_expression checks its input, but for every cell first,
        // so a refused list runs none of them
        let blank = aximar_core::notebook::Notebook::new();
        let mut blocked: Vec<String> = Vec::new();
        for cell in &cells {
            let decision = safety::check_trust(&blank, &cell.code, &self.packages, self.trust_mode);
            if let TrustDecision::NeedsTrust { functions } = decision {
                for f in functions {
                    if !blocked.contains(&f) {
                        blocked.push(f);
                    }
                }
            }
        }
        if !blocked.is_empty() {
            return error_result(self.blocked_message(&blocked));
        }

        let outcome = self
            .cell_runner
            .run(self, &cells, || CellListSession::start(self))
            .await?;
        let mut result = outcome.output;
        result["cell_id"] = outcome.cell_id.into();
        result["reused_cells"] = outcome.reused.into();
        success_json(&result)
    }

    /// Prepare an expression with these labels and evaluate it.
    async fn evaluate_prepared(
        &self,
        ctx: &NotebookContextRef,
        expression: &str,
        labels: Option<&LabelContext>,
    ) -> Result<EvalResult, EvalFailure> {
        // Unicode, and label references as for cells unless the expression
        // keeps Maxima's own labels
        let prepared = match labels {
            Some(labels) => prepare_input(expression, labels, &self.packages),
            None => translate_input(expression, &self.packages),
        }
        .map_err(|InputError(m)| EvalFailure::Input(m))?;

        self.ensure_session(ctx)
            .await
            .map_err(|e| EvalFailure::Other(format!("Failed to start session: {e}")))?;

        let mut guard = ctx.session.lock().await;
        let process = guard
            .try_begin_eval()
            .map_err(|e| EvalFailure::Other(format!("Session not ready: {e}")))?;

        // Clear the capture sink under the session lock, so a cell that is
        // still evaluating keeps its output
        ctx.capture_sink.take_cell_output();

        let result = protocol::evaluate_with_packages(
            process,
            "__ephemeral__",
            &prepared,
            &self.catalog,
            &self.packages,
            self.settings().eval_timeout,
        )
        .await;

        guard.end_eval();
        result.map_err(|e| EvalFailure::Other(format!("Evaluation failed: {e}")))
    }

    pub(crate) async fn do_get_session_status(
        &self,
        notebook_id: Option<&str>,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        let status = ctx.session.status();
        success_json(&serde_json::json!({
            "status": format!("{:?}", status),
            "failed_preloads": ctx.session.failed_preloads(),
        }))
    }

    pub(crate) async fn do_restart_session(
        &self,
        notebook_id: Option<&str>,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        // Stop current session
        if let Err(e) = ctx.session.stop().await {
            tracing::warn!("Error stopping session: {e}");
        }

        // Start fresh
        match self.ensure_session(&ctx).await {
            Ok(()) => success_json(&serde_json::json!({
                "restarted": true,
                "status": format!("{:?}", ctx.session.status()),
            })),
            Err(e) => error_result(format!("Failed to restart: {e}")),
        }
    }

    pub(crate) async fn do_list_variables(
        &self,
        notebook_id: Option<&str>,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        if let Err(e) = self.ensure_session(&ctx).await {
            return error_result(format!("Failed to start session: {e}"));
        }

        let mut guard = ctx.session.lock().await;
        let process = match guard.try_begin_eval() {
            Ok(p) => p,
            Err(e) => return error_result(format!("Session not ready: {e}")),
        };

        let result = protocol::query_variables(process).await;
        guard.end_eval();

        match result {
            Ok(vars) => success_json(&serde_json::json!({ "variables": vars })),
            Err(e) => error_result(format!("Failed to query variables: {e}")),
        }
    }

    pub(crate) async fn do_kill_variable(
        &self,
        name: &str,
        notebook_id: Option<&str>,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        if let Err(e) = self.ensure_session(&ctx).await {
            return error_result(format!("Failed to start session: {e}"));
        }

        let mut guard = ctx.session.lock().await;
        let process = match guard.try_begin_eval() {
            Ok(p) => p,
            Err(e) => return error_result(format!("Session not ready: {e}")),
        };

        let result = protocol::kill_variable(process, name).await;
        guard.end_eval();

        match result {
            Ok(()) => success_json(&serde_json::json!({ "killed": name })),
            Err(e) => error_result(format!("Failed to kill variable: {e}")),
        }
    }

    pub(crate) async fn do_get_server_log(
        &self,
        notebook_id: Option<&str>,
        stream: Option<&str>,
        limit: Option<usize>,
    ) -> Result<String, String> {
        let ctx = self.resolve_context(notebook_id).await?;
        let entries = ctx.server_log.get(limit, stream);
        let lines: Vec<serde_json::Value> = entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "stream": e.stream,
                    "line": e.line,
                    "timestamp": e.timestamp,
                })
            })
            .collect();
        success_json(&serde_json::json!({
            "count": lines.len(),
            "log": lines,
        }))
    }

    pub(crate) async fn do_create_session(&self, path: Option<&str>) -> Result<String, String> {
        let mut reg = self.registry.lock().await;
        let id = reg.create();
        if let Some(p) = path {
            let _ = reg.set_path(&id, Some(std::path::PathBuf::from(p)));
        }
        drop(reg);
        self.notify_lifecycle(&id, "created");
        success_json(&serde_json::json!({ "session_id": id }))
    }

    pub(crate) async fn do_close_session(&self, session_id: &str) -> Result<String, String> {
        // Validate the session exists
        {
            let reg = self.registry.lock().await;
            if let Err(e) = reg.get(session_id) {
                return error_result(e);
            }
        }

        // In connected mode, emit close_requested and let the frontend mediate
        if self.on_notebook_lifecycle.is_some() {
            self.notify_lifecycle(session_id, "close_requested");
            return success_json(&serde_json::json!({
                "status": "pending_confirmation",
                "session_id": session_id,
            }));
        }

        // Standalone mode: close directly
        let session = {
            let reg = self.registry.lock().await;
            match reg.get(session_id) {
                Ok(ctx) => ctx.session.clone(),
                Err(e) => return error_result(e),
            }
        };
        let _ = session.stop().await;
        let mut reg = self.registry.lock().await;
        match reg.close(session_id) {
            Ok(_) => {
                drop(reg);
                self.notify_lifecycle(session_id, "closed");
                success_json(&serde_json::json!({
                    "closed": true,
                    "session_id": session_id,
                }))
            }
            Err(e) => error_result(e),
        }
    }

    pub(crate) async fn do_list_sessions(&self) -> Result<String, String> {
        let reg = self.registry.lock().await;
        let notebooks = reg.list();
        success_json(&serde_json::json!({
            "active_session_id": reg.active_id(),
            "sessions": notebooks,
        }))
    }
}

// ── AximarMcpServer (notebook mode) ───────────────────────────────────

#[derive(Clone)]
pub struct AximarMcpServer {
    #[allow(dead_code)]
    tool_router: rmcp::handler::server::router::tool::ToolRouter<Self>,
    pub(crate) core: ServerCore,
}

impl AximarMcpServer {
    /// Create a server for standalone mode (headless, stdio transport).
    pub fn new(
        registry: Arc<Mutex<NotebookRegistry>>,
        catalog: Arc<Catalog>,
        packages: Arc<PackageCatalog>,
        session_settings: SessionSettingsProvider,
        allow_dangerous: bool,
    ) -> Self {
        let core = ServerCore::new(
            registry,
            catalog,
            packages,
            session_settings,
            allow_dangerous,
        );
        Self::from_core(core)
    }

    /// Create a server for connected mode (embedded in Tauri) with a custom
    /// process sink factory and callbacks for GUI synchronization.
    pub fn new_connected(
        registry: Arc<Mutex<NotebookRegistry>>,
        catalog: Arc<Catalog>,
        packages: Arc<PackageCatalog>,
        session_settings: SessionSettingsProvider,
        hooks: ConnectedHooks,
    ) -> Self {
        let core = ServerCore::new_connected(registry, catalog, packages, session_settings, hooks);
        Self::from_core(core)
    }

    /// Build from an existing `ServerCore`.
    pub fn from_core(core: ServerCore) -> Self {
        AximarMcpServer {
            tool_router: Self::tool_router(),
            core,
        }
    }
}

// ── Tool implementations (notebook mode — all tools) ──────────────────

#[tool_router]
impl AximarMcpServer {
    // ── Documentation tools ───────────────────────────────────────

    #[tool(
        description = "Search the Maxima function catalog by name or description. Returns matching functions with signatures and brief descriptions. Searches across 2500+ built-in and package functions. Supports partial name matching (e.g. \"integ\" finds integrate) and description keywords (e.g. \"matrix inverse\"). Pass `language` (e.g. \"es\") to match and describe functions in that language, with English where there is no translation; each result's `language` names its description's language."
    )]
    async fn search_functions(
        &self,
        Parameters(params): Parameters<SearchFunctionsParams>,
    ) -> Result<String, String> {
        self.core
            .do_search_functions(&params.query, params.language.as_deref())
            .await
    }

    #[tool(
        description = "Get full documentation for a Maxima function, including usage, examples, and related functions. Falls back to a catalog summary if full docs are unavailable. Suggests similar function names if the exact name is not found. Pass `language` (e.g. \"es\") for documentation in that language: `language` and `description_language` name the language of `full_docs` and `description`, `fallback_from` says the function isn't documented in the language asked for, and `stale` with `english_signatures` says a translation may be out of date."
    )]
    async fn get_function_docs(
        &self,
        Parameters(params): Parameters<GetFunctionDocsParams>,
    ) -> Result<String, String> {
        self.core
            .do_get_function_docs(&params.name, params.language.as_deref())
            .await
    }

    #[tool(
        description = "List Maxima functions that are deprecated, obsolete, or superseded. Returns names, descriptions, and suggested replacements where available. Consider calling this at the start of a session to avoid using obsolete functions in your notebook."
    )]
    async fn list_deprecated(&self) -> Result<String, String> {
        self.core.do_list_deprecated().await
    }

    #[tool(
        description = "Autocomplete a Maxima function name prefix. Returns matching function names with signatures. Includes both built-in and package functions alongside each other."
    )]
    async fn complete_function(
        &self,
        Parameters(params): Parameters<CompleteFunctionParams>,
    ) -> Result<String, String> {
        self.core.do_complete_function(&params.prefix).await
    }

    // ── Package tools ─────────────────────────────────────────────

    #[tool(
        description = "Search available Maxima packages by name or description. Returns packages with their load paths and function lists. Load a package in a code cell with load(\"name\")$ before using its functions."
    )]
    async fn search_packages(
        &self,
        Parameters(params): Parameters<SearchPackagesParams>,
    ) -> Result<String, String> {
        self.core.do_search_packages(&params.query).await
    }

    #[tool(
        description = "List all available Maxima packages that can be loaded with load(\"name\")$. Use get_package to see what functions a specific package provides."
    )]
    async fn list_packages(&self) -> Result<String, String> {
        self.core.do_list_packages().await
    }

    #[tool(
        description = "Get details of a specific Maxima package, including description and list of functions it provides. Load a package in a code cell with load(\"name\")$ before using its functions."
    )]
    async fn get_package(
        &self,
        Parameters(params): Parameters<GetPackageParams>,
    ) -> Result<String, String> {
        self.core.do_get_package(&params.name).await
    }

    // ── Notebook lifecycle tools ──────────────────────────────────

    #[tool(description = "List all open notebooks with their IDs, titles, and active status.")]
    async fn list_notebooks(&self) -> Result<String, String> {
        let reg = self.core.registry.lock().await;
        let notebooks = reg.list();
        success_json(&serde_json::json!({
            "active_notebook_id": reg.active_id(),
            "notebooks": notebooks,
        }))
    }

    #[tool(
        description = "Create a new notebook with its own independent Maxima session. Returns the new notebook's ID. Variables and definitions in one notebook are isolated from other notebooks."
    )]
    async fn create_notebook(&self) -> Result<String, String> {
        let mut reg = self.core.registry.lock().await;
        let id = reg.create();
        drop(reg);
        self.core.notify_lifecycle(&id, "created");
        success_json(&serde_json::json!({ "notebook_id": id }))
    }

    #[tool(
        description = "Close a notebook and stop its Maxima session. Cannot close the last notebook. In the GUI, the user will be prompted to confirm if there are unsaved changes."
    )]
    async fn close_notebook(
        &self,
        Parameters(params): Parameters<CloseNotebookParams>,
    ) -> Result<String, String> {
        // Validate the notebook exists before doing anything
        {
            let reg = self.core.registry.lock().await;
            if let Err(e) = reg.get(&params.notebook_id) {
                return error_result(e);
            }
        }

        // In connected mode, emit close_requested and let the frontend mediate
        if self.core.on_notebook_lifecycle.is_some() {
            self.core
                .notify_lifecycle(&params.notebook_id, "close_requested");
            return success_json(&serde_json::json!({
                "status": "pending_confirmation",
                "notebook_id": params.notebook_id,
            }));
        }

        // Standalone mode: close directly
        let session = {
            let reg = self.core.registry.lock().await;
            match reg.get(&params.notebook_id) {
                Ok(ctx) => ctx.session.clone(),
                Err(e) => return error_result(e),
            }
        };
        let _ = session.stop().await;
        let mut reg = self.core.registry.lock().await;
        match reg.close(&params.notebook_id) {
            Ok(_) => {
                drop(reg);
                self.core.notify_lifecycle(&params.notebook_id, "closed");
                success_json(&serde_json::json!({
                    "closed": true,
                    "notebook_id": params.notebook_id,
                }))
            }
            Err(e) => error_result(e),
        }
    }

    #[tool(
        description = "Switch the active notebook. Most tools default to the active notebook when notebook_id is omitted."
    )]
    async fn switch_notebook(
        &self,
        Parameters(params): Parameters<SwitchNotebookParams>,
    ) -> Result<String, String> {
        let mut reg = self.core.registry.lock().await;
        match reg.set_active(&params.notebook_id) {
            Ok(()) => {
                drop(reg);
                self.core
                    .notify_lifecycle(&params.notebook_id, "active_changed");
                success_json(&serde_json::json!({
                    "active_notebook_id": params.notebook_id,
                }))
            }
            Err(e) => error_result(e),
        }
    }

    // ── Cell management tools ─────────────────────────────────────

    #[tool(
        description = "List all cells in the notebook with their IDs, types, status, and content preview. Shows a truncated preview of each cell's input and output. Use get_cell for full content."
    )]
    async fn list_cells(
        &self,
        Parameters(params): Parameters<NotebookIdParam>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let nb = ctx.notebook.lock().await;
        let summaries: Vec<CellSummary> = nb
            .cells()
            .iter()
            .map(|c| CellSummary {
                id: c.id.clone(),
                cell_type: c.cell_type,
                input: c.input.clone(),
                status: c.status,
                has_output: c.output.is_some(),
                output_preview: c.output.as_ref().map(|o| output_preview(&o.text_output)),
            })
            .collect();
        success_json(&summaries)
    }

    #[tool(
        description = "Get full details of a specific cell, including its input, output, status, and raw Maxima I/O log. Output includes text_output (print statements, warnings, provisos), LaTeX-rendered result, plot SVGs, and any errors."
    )]
    async fn get_cell(
        &self,
        Parameters(params): Parameters<CellIdParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let nb = ctx.notebook.lock().await;
        let Some(cell) = nb.get_cell(&params.cell_id) else {
            return error_result(format!("Cell '{}' not found", params.cell_id));
        };
        let mut json = serde_json::to_value(cell).map_err(|e| e.to_string())?;
        // MCP's text is English whatever the window's language: Maxima's
        // translated message is for the window
        if let Some(output) = json.get_mut("output").and_then(|o| o.as_object_mut()) {
            output.remove("error_translated");
        }
        success_json(&json)
    }

    #[tool(
        description = "Add a new cell to the notebook. Returns the new cell's ID.

Unicode Greek letters (α, β, γ, θ, π, etc.) are supported in code cells and translated to Maxima symbols automatically. For markdown cells: use real newlines (not literal \\n) for line breaks, and single backslashes for LaTeX commands (e.g. \\sin, \\varphi).

Output works like normal Maxima: statements ending with `;` display their result, statements ending with `$` are silent. The last statement's result is rendered as LaTeX when it ends with `;`. End the last statement with `$` to suppress all output.

Best practice: run each cell immediately after creating it (using run_cell) to verify the output before proceeding."
    )]
    async fn add_cell(
        &self,
        Parameters(params): Parameters<AddCellParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let cell_type = match params.cell_type.as_deref() {
            Some("markdown") => CellType::Markdown,
            _ => CellType::Code,
        };
        let input = params.input.unwrap_or_default();
        let mut nb = ctx.notebook.lock().await;
        let effect = nb.apply(NotebookCommand::AddCell {
            cell_type,
            input,
            after_cell_id: params.after_cell_id,
            before_cell_id: None,
        })?;
        let cell_id = effect.cell_id().unwrap_or("").to_string();
        drop(nb);
        self.core.notify_notebook_change(&ctx.id, effect);
        success_json(&serde_json::json!({ "cell_id": cell_id }))
    }

    #[tool(
        description = "Update a cell's content, type, or both in a single call. Provide only the fields you want to change.

Unicode Greek letters (α, β, γ, θ, π, etc.) are supported in code cells and translated to Maxima symbols automatically. For markdown cells: use real newlines (not literal \\n) for line breaks, and single backslashes for LaTeX commands (e.g. \\sin, \\varphi).

Output works like normal Maxima: statements ending with `;` display their result, statements ending with `$` are silent. The last statement's result is rendered as LaTeX when it ends with `;`. End the last statement with `$` to suppress all output.

Best practice: run each cell immediately after updating it (using run_cell) to verify the output before moving on."
    )]
    async fn update_cell(
        &self,
        Parameters(params): Parameters<UpdateCellParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let mut nb = ctx.notebook.lock().await;
        let mut last_effect = None;
        // Apply input update if provided
        if let Some(input) = params.input {
            last_effect = Some(nb.apply(NotebookCommand::UpdateCellInput {
                cell_id: params.cell_id.clone(),
                input,
            })?);
        }
        // Apply cell type toggle if the requested type differs
        if let Some(ref type_str) = params.cell_type {
            let requested = match type_str.as_str() {
                "markdown" => CellType::Markdown,
                _ => CellType::Code,
            };
            if let Some(cell) = nb.get_cell(&params.cell_id) {
                if cell.cell_type != requested {
                    last_effect = Some(nb.apply(NotebookCommand::ToggleCellType {
                        cell_id: params.cell_id.clone(),
                    })?);
                }
            } else {
                return error_result(format!("Cell '{}' not found", params.cell_id));
            }
        }
        drop(nb);
        if let Some(effect) = last_effect {
            self.core.notify_notebook_change(&ctx.id, effect);
        }
        success_json(&serde_json::json!({ "updated": true }))
    }

    #[tool(description = "Delete a cell from the notebook. Cannot delete the last remaining cell.")]
    async fn delete_cell(
        &self,
        Parameters(params): Parameters<CellIdParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let mut nb = ctx.notebook.lock().await;
        let effect = nb.apply(NotebookCommand::DeleteCell {
            cell_id: params.cell_id.clone(),
        })?;
        drop(nb);
        self.core.notify_notebook_change(&ctx.id, effect.clone());
        match effect {
            CommandEffect::NoOp { reason } => error_result(reason),
            _ => success_json(&serde_json::json!({ "deleted": true })),
        }
    }

    #[tool(description = "Move a cell up or down in the notebook.")]
    async fn move_cell(
        &self,
        Parameters(params): Parameters<MoveCellParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let mut nb = ctx.notebook.lock().await;
        let effect = nb.apply(NotebookCommand::MoveCell {
            cell_id: params.cell_id.clone(),
            direction: params.direction.clone(),
        })?;
        drop(nb);
        self.core.notify_notebook_change(&ctx.id, effect.clone());
        match effect {
            CommandEffect::NoOp { reason } => error_result(reason),
            _ => success_json(&serde_json::json!({ "moved": true })),
        }
    }

    // ── Execution tools ───────────────────────────────────────────

    #[tool(
        description = "Execute a notebook cell. Auto-starts the Maxima session if needed. Returns the evaluation result including text output, LaTeX, plots, and errors.

Output works like normal Maxima: statements ending with `;` display their result, statements ending with `$` are silent. The last statement's result is rendered as LaTeX when it ends with `;`. End the last statement with `$` to suppress all output.

Plots: plot2d and plot3d produce inline SVG returned in the result. Prefer these over the draw package, which outputs to gnuplot directly and won't be captured.

Best practice: run each cell immediately after creating it before moving on to the next. This ensures earlier definitions are available to later cells and lets you catch errors early."
    )]
    async fn run_cell(
        &self,
        Parameters(params): Parameters<CellIdParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;

        // The trust check; in connected mode a blocked cell also shows the
        // window's trust banner
        let decision = check_cell_trust(
            &ctx,
            &params.cell_id,
            &self.core.packages,
            self.core.trust_mode,
            &self.core.effect_sink(),
        )
        .await
        .map_err(|e| e.to_string())?;
        if let TrustDecision::NeedsTrust { functions } = decision {
            return match self.core.trust_mode {
                TrustMode::Interactive => success_json(&serde_json::json!({
                    "cell_id": params.cell_id,
                    "needs_notebook_trust": true,
                    "dangerous_functions": functions,
                    "message": self.core.blocked_message(&functions),
                })),
                TrustMode::Headless { .. } => error_result(self.core.blocked_message(&functions)),
            };
        }

        if let Err(e) = self.core.ensure_session(&ctx).await {
            return error_result(format!("Failed to start session: {e}"));
        }

        use aximar_core::error::AppError;

        match evaluate_cell(
            &ctx,
            &params.cell_id,
            &self.core.catalog,
            &self.core.packages,
            self.core.settings().eval_timeout,
            &self.core.effect_sink(),
        )
        .await
        {
            Ok(result) => success_json(&serde_json::json!({
                "cell_id": params.cell_id,
                "execution_count": result.execution_count,
                "text_output": result.cell_output.text_output,
                "latex": result.cell_output.latex,
                "text_plain": result.cell_output.text_plain,
                "plot_svg": result.cell_output.plot_svg,
                "plot_data": result.cell_output.plot_data,
                "image_png": result.cell_output.image_png,
                "error": result.cell_output.error,
                "is_error": result.cell_output.is_error,
                "duration_ms": result.cell_output.duration_ms,
                "output_label": result.cell_output.output_label,
            })),
            Err(AppError::CellIsRaw) => success_json(&serde_json::json!({
                "cell_id": params.cell_id,
                "message": "Raw cell: nothing to execute"
            })),
            Err(AppError::CellIsMarkdown) => success_json(&serde_json::json!({
                "cell_id": params.cell_id,
                "message": "Markdown cell — nothing to execute"
            })),
            Err(AppError::EmptyInput) => success_json(&serde_json::json!({
                "cell_id": params.cell_id,
                "message": "Empty cell — nothing to execute"
            })),
            Err(e) => error_result(format!("Evaluation failed: {e}")),
        }
    }

    #[tool(
        description = "Execute all code cells in the notebook in order. Stops at the first cell that errors, fails to run, or is blocked because the notebook is untrusted; later cells are reported with status \"not_run\". Check the top-level `success` field: it is true only when every code cell ran without error. When it is false, `stop_reason` says why: \"error\", \"needs_trust\", \"failed\", or \"cancelled\" (the user stopped the run from the desktop window).

Each entry in `results` has a `status`: \"ok\" (ran cleanly), \"empty\" (nothing to execute), \"error\" (Maxima reported an error; see `error`), \"needs_trust\" (skipped because the notebook is untrusted; see `dangerous_functions` and trust the notebook in the GUI), \"failed\" (could not run; see `error`), or \"not_run\" (skipped because an earlier cell stopped the run). When building a notebook, prefer running cells individually with run_cell to verify each result before proceeding."
    )]
    async fn run_all_cells(
        &self,
        Parameters(params): Parameters<NotebookIdParam>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        if let Err(e) = self.core.ensure_session(&ctx).await {
            return error_result(format!("Failed to start session: {e}"));
        }

        let opts = RunAllOptions {
            catalog: &self.core.catalog,
            packages: &self.core.packages,
            eval_timeout: self.core.settings().eval_timeout,
            mode: self.core.trust_mode,
            effects: &self.core.effect_sink(),
        };
        let report = run_all(&ctx, &opts, &mut |_| {}).await;
        success_json(&run_all_summary(&report, self.core.trust_mode))
    }

    #[tool(
        description = "Evaluate a Maxima expression without creating a notebook cell. Good for quick calculations and checks. Auto-starts the session if needed. The expression is ephemeral (no cell is created), but session state persists — variables and definitions set here are available to subsequent cells and expressions.

Unicode Greek letters (α, β, γ, θ, π, etc.) are translated to Maxima symbols automatically. Statements ending with `;` display their result, statements ending with `$` are silent. The last statement's result is rendered as LaTeX when it ends with `;`. End the last statement with `$` to suppress all output."
    )]
    async fn evaluate_expression(
        &self,
        Parameters(params): Parameters<EvaluateExpressionParams>,
    ) -> Result<String, String> {
        self.core
            .do_evaluate_expression(
                &params.expression,
                params.notebook_id.as_deref(),
                ExpressionLabels::Notebook,
            )
            .await
    }

    // ── Session tools ─────────────────────────────────────────────

    #[tool(
        description = "Get the current Maxima session status: Starting, Ready, Busy, Stopped, or Error, and any packages the session failed to preload (`failed_preloads`, each with `package` and Maxima's `message`)."
    )]
    async fn get_session_status(
        &self,
        Parameters(params): Parameters<NotebookIdParam>,
    ) -> Result<String, String> {
        self.core
            .do_get_session_status(params.notebook_id.as_deref())
            .await
    }

    #[tool(
        description = "Restart the Maxima session. Kills the current process and starts a new one. All session state is lost, including variables, function definitions, and loaded packages. You will need to re-run cells or re-load packages after restarting."
    )]
    async fn restart_session(
        &self,
        Parameters(params): Parameters<NotebookIdParam>,
    ) -> Result<String, String> {
        self.core
            .do_restart_session(params.notebook_id.as_deref())
            .await
    }

    #[tool(
        description = "List all user-defined variables in the current Maxima session. Internal Maxima and package variables are filtered out — only variables you have explicitly assigned are shown."
    )]
    async fn list_variables(
        &self,
        Parameters(params): Parameters<NotebookIdParam>,
    ) -> Result<String, String> {
        self.core
            .do_list_variables(params.notebook_id.as_deref())
            .await
    }

    #[tool(
        description = "Remove a variable from the Maxima session (equivalent to `kill(name)` in Maxima). For reproducible notebooks, prefer adding a code cell with kill(name)$ instead, so the operation is visible and re-runnable."
    )]
    async fn kill_variable(
        &self,
        Parameters(params): Parameters<KillVariableParams>,
    ) -> Result<String, String> {
        self.core
            .do_kill_variable(&params.name, params.notebook_id.as_deref())
            .await
    }

    // ── Log tools ─────────────────────────────────────────────────

    #[tool(
        description = "Get the raw Maxima I/O log for a specific cell, showing stdin/stdout/stderr streams. Useful for debugging unexpected output or protocol-level issues when a cell's parsed result doesn't match expectations."
    )]
    async fn get_cell_output_log(
        &self,
        Parameters(params): Parameters<CellIdParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let nb = ctx.notebook.lock().await;
        match nb.get_cell(&params.cell_id) {
            Some(cell) => {
                let lines: Vec<serde_json::Value> = cell
                    .raw_output
                    .iter()
                    .map(|e| {
                        serde_json::json!({
                            "stream": e.stream,
                            "line": e.line,
                            "timestamp": e.timestamp,
                        })
                    })
                    .collect();
                success_json(&serde_json::json!({ "log": lines }))
            }
            None => error_result(format!("Cell '{}' not found", params.cell_id)),
        }
    }

    #[tool(
        description = "Get the server-wide Maxima output log. Useful for debugging session startup or crash issues. Supports optional stream filter (\"stdout\", \"stderr\", or \"stdin\") and a limit on the number of entries returned."
    )]
    async fn get_server_log(
        &self,
        Parameters(params): Parameters<GetServerLogParams>,
    ) -> Result<String, String> {
        self.core
            .do_get_server_log(
                params.notebook_id.as_deref(),
                params.stream.as_deref(),
                params.limit,
            )
            .await
    }

    // ── Notebook I/O tools ────────────────────────────────────────

    #[tool(
        description = "Save the current notebook to a file in Jupyter .ipynb format. The saved file is compatible with Jupyter and other .ipynb tools."
    )]
    async fn save_notebook(
        &self,
        Parameters(params): Parameters<NotebookPathParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let nb = ctx.notebook.lock().await;
        let saved = notebook_io::save(std::path::Path::new(&params.path), &nb);
        drop(nb);

        match saved {
            Ok(()) => {
                // The notebook now belongs to this file
                self.core.record_path(&ctx.id, Some(&params.path)).await?;
                success_json(&serde_json::json!({
                    "saved": true,
                    "path": params.path,
                }))
            }
            Err(e) => error_result(e),
        }
    }

    #[tool(
        description = "Open a Jupyter .ipynb notebook file and load it into the editor, replacing the current notebook state. Supports standard .ipynb format from Jupyter and other compatible tools."
    )]
    async fn open_notebook(
        &self,
        Parameters(params): Parameters<NotebookPathParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        let path = std::path::Path::new(&params.path);
        match notebook_io::open(path, &self.core.catalog, &self.core.packages) {
            Ok(file) => {
                let mut nb = ctx.notebook.lock().await;
                let effect = nb.apply(NotebookCommand::LoadNotebook { file: file.into() })?;
                let cell_count = nb.cells().len();
                drop(nb);
                self.core.notify_notebook_change(&ctx.id, effect);
                self.core.record_path(&ctx.id, Some(&params.path)).await?;
                success_json(&serde_json::json!({
                    "opened": true,
                    "path": params.path,
                    "cell_count": cell_count,
                }))
            }
            Err(e) => error_result(e),
        }
    }

    #[tool(
        description = "List available notebook templates with their IDs, titles, and descriptions."
    )]
    async fn list_templates(&self) -> Result<String, String> {
        let templates = notebook_data::list_templates();
        let items: Vec<serde_json::Value> = templates
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "title": t.title,
                    "description": t.description,
                    "cell_count": t.cell_count,
                })
            })
            .collect();
        success_json(&serde_json::json!({ "templates": items }))
    }

    #[tool(
        description = "Load a template into the notebook, replacing current content. Use list_templates first to see available template IDs and descriptions. Warning: this replaces all existing cells in the notebook."
    )]
    async fn load_template(
        &self,
        Parameters(params): Parameters<LoadTemplateParams>,
    ) -> Result<String, String> {
        let ctx = self
            .core
            .resolve_context(params.notebook_id.as_deref())
            .await?;
        match notebook_data::template_file(&params.template_id) {
            Some(file) => {
                let mut nb = ctx.notebook.lock().await;
                let effect = nb.apply(NotebookCommand::LoadNotebook { file: file.into() })?;
                let cell_count = nb.cells().len();
                drop(nb);
                self.core.notify_notebook_change(&ctx.id, effect);
                // The cells no longer match any file the notebook came from
                self.core.record_path(&ctx.id, None).await?;
                success_json(&serde_json::json!({
                    "loaded": true,
                    "template_id": params.template_id,
                    "cell_count": cell_count,
                }))
            }
            None => {
                let available = notebook_data::list_templates();
                let ids: Vec<&str> = available.iter().map(|t| t.id.as_str()).collect();
                error_result(format!(
                    "Template '{}' not found. Available: {}",
                    params.template_id,
                    ids.join(", ")
                ))
            }
        }
    }
}

// ── ServerHandler implementation (notebook mode) ──────────────────────

#[tool_handler]
impl rmcp::handler::server::ServerHandler for AximarMcpServer {
    fn get_info(&self) -> ServerInfo {
        let mut capabilities = ServerCapabilities::default();
        capabilities.tools = Some(Default::default());

        ServerInfo::new(capabilities)
            .with_server_info(
                Implementation::new("aximar-mcp", env!("CARGO_PKG_VERSION"))
                    .with_title("Aximar MCP Server")
                    .with_description("MCP server for the Maxima computer algebra system"),
            )
            .with_instructions(
                "Aximar provides access to the Maxima computer algebra system. \
                 You can search function documentation, create and run notebook cells \
                 with Maxima expressions, inspect variables, and manage the session.\n\n\
                 Prefer Unicode Greek letters (α, β, γ, δ, θ, λ, μ, π, σ, φ, ω, etc.) \
                 everywhere — in Maxima code, markdown cells, comments, and when presenting \
                 results. Write π rather than %pi, ∞ rather than inf, etc. The Aximar \
                 protocol translates Unicode Greek to the corresponding Maxima symbols \
                 automatically, so % forms are not required. Notation that isn't Maxima syntax, such as ∑, ∫, ∂, ≈, ° or 2π, is \
                 rejected with a hint: write sum(...), integrate(...), diff(...), 2*π.\n\n\
                 When building a notebook, run each code cell immediately after creating it \
                 before moving on to the next cell. This ensures earlier definitions are \
                 available to later cells and lets you catch errors early.\n\n\
                 To clear a variable binding, add a code cell with `kill(varname)$` and run it. \
                 This keeps the operation visible in the notebook so it works when re-run from \
                 scratch. The kill_variable tool is fine for ad-hoc cleanup, but when building a \
                 notebook that should work start to finish, prefer a code cell.\n\n\
                 Markdown cell escaping: cell input strings are stored verbatim, not \
                 interpreted as JSON escape sequences. Use real newlines (not \\n literals) \
                 for line breaks. For LaTeX in markdown, use single backslashes \
                 (e.g. `\\sin`, `\\circ`, `\\varphi`) — do not double-escape them.\n\n\
                 For plotting, prefer `plot2d` and `plot3d` over the `draw` package \
                 (`draw2d`, `draw3d`). The plot functions produce inline SVG that Aximar \
                 can capture and display in the notebook, while draw outputs to gnuplot \
                 directly and the resulting plot will not be visible. `plot2d` supports \
                 implicit equations natively (e.g. `plot2d(x^2+y^2=1, [x,-2,2], [y,-2,2])`).\n\n\
                 At the start of a session, consider calling `list_deprecated` to check \
                 whether any functions you plan to use are deprecated or obsolete. The tool \
                 returns suggested replacements where available.\n\n\
                 Many Maxima functions live in loadable packages (e.g. `distrib`, \
                 `linearalgebra`, `draw`). Use `search_packages` or `list_packages` to \
                 discover available packages and `get_package` to see what functions a \
                 package provides. Load a package with a code cell containing \
                 `load(\"name\")$`.\n\n\
                 Cell output works like normal Maxima: statements ending with `;` \
                 display their result, statements ending with `$` are silent. The \
                 last statement's result is rendered as LaTeX when it ends with `;`. \
                 End the last statement with `$` to suppress all output. Use \
                 `print(expr)` for explicit plain text or `tex(expr)` for rendered \
                 LaTeX at any point. User `tex()` calls appear as rendered LaTeX \
                 blocks in the text output — useful in loops, e.g. \
                 `for n:1 thru 3 do (print(\"n =\", n, \":\"), tex(f(n)))` produces \
                 labelled rendered math for each iteration.\n\n\
                 Symbolic vs numeric gotcha: Maxima keeps expressions like \
                 `cos(2*%pi*0.73)` symbolic because `%pi` is a symbolic constant — \
                 the result is an unevaluated `cos(1.46*%pi)`, not a float. This \
                 causes severe performance problems when building large numeric lists \
                 (e.g. random sampling). Always wrap such expressions in `float()` to \
                 force numeric evaluation: \
                 `float(sqrt(-2*log(u1)) * cos(2*%pi*u2))`. The same applies to any \
                 expression involving symbolic constants (%pi, %e, %phi, etc.) when \
                 you need a numeric result.\n\n\
                 IMPORTANT: The comma operator in Maxima is NOT a statement separator — \
                 `a, b` means `ev(a, b)` (re-evaluate a with b as an ev-flag). Writing \
                 `print(\"hello\"), print(x)` will fail because `print(x)` evaluates to a \
                 value which is not a valid ev-flag. To sequence expressions, use separate \
                 statements (`print(\"hello\")$ print(x);`), a `block()`, or a single \
                 `print(\"hello\", x)` call.\n\n\
                 When working with multiple notebooks, use `list_notebooks` to see all open \
                 notebooks, `create_notebook` to open a new one, `close_notebook` to remove \
                 one, and `switch_notebook` to change the active default. Most tools accept \
                 an optional `notebook_id` parameter — when omitted, they target the active \
                 notebook.",
            )
    }
}

// ── run_all_cells result classification ───────────────────────────────

/// The `run_all_cells` entry for one cell.
pub(crate) fn cell_run_entry(run: &CellRun, mode: TrustMode) -> serde_json::Value {
    let mut entry = serde_json::json!({
        "cell_id": run.cell_id,
        "status": run.status.as_str(),
        "success": matches!(run.status, CellRunStatus::Ok | CellRunStatus::Empty),
    });
    match run.status {
        CellRunStatus::Ok => {
            if let Some(n) = run.execution_count {
                entry["execution_count"] = n.into();
            }
        }
        CellRunStatus::Error => {
            entry["execution_count"] = serde_json::json!(run.execution_count);
            entry["error"] = serde_json::json!(run.error.clone().unwrap_or_default());
        }
        CellRunStatus::Failed => {
            entry["error"] = serde_json::json!(run.error.clone().unwrap_or_default());
        }
        CellRunStatus::NeedsTrust => {
            entry["dangerous_functions"] = serde_json::json!(run.dangerous_functions);
            entry["message"] = blocked_message(&run.dangerous_functions, mode).into();
        }
        CellRunStatus::Empty | CellRunStatus::NotRun => {}
    }
    entry
}

/// Why a run was blocked, and what would let it run.  Connected to the
/// desktop app, the user can trust the notebook there.  Standalone, the
/// client can't change the server's switches, so the message only says the
/// server doesn't allow the calls; `docs/mcp-server.md` tells the operator
/// about `--allow-dangerous`.
pub(crate) fn blocked_message(functions: &[String], mode: TrustMode) -> String {
    let remedy = match mode {
        TrustMode::Interactive => {
            "The notebook is untrusted; trust it in the Aximar window to run dangerous calls."
        }
        TrustMode::Headless { .. } => "This server doesn't allow dangerous calls.",
    };
    safety::blocked_message(functions, remedy)
}

/// Build the top-level `run_all_cells` response.
pub(crate) fn run_all_summary(report: &RunAllReport, mode: TrustMode) -> serde_json::Value {
    let count = |statuses: &[CellRunStatus]| {
        report
            .cells
            .iter()
            .filter(|c| statuses.contains(&c.status))
            .count()
    };
    let cells_run = count(&[
        CellRunStatus::Ok,
        CellRunStatus::Empty,
        CellRunStatus::Error,
    ]);
    let cells_not_run = count(&[CellRunStatus::NeedsTrust, CellRunStatus::NotRun]);
    let cells_total = report.cells.len();

    let message = match (&report.stopped_at, report.stop_reason) {
        (Some(cell_id), Some(reason)) => {
            let why = match reason {
                StopReason::Error => format!("Cell '{cell_id}' produced an error"),
                StopReason::NeedsTrust => match mode {
                    TrustMode::Interactive => format!(
                        "Cell '{cell_id}' was not run because the notebook is untrusted; trust it in the Aximar window and run again"
                    ),
                    TrustMode::Headless { .. } => format!(
                        "Cell '{cell_id}' was not run because it calls dangerous functions this server doesn't allow"
                    ),
                },
                StopReason::Failed => format!("Cell '{cell_id}' could not be run"),
                StopReason::Cancelled => format!("The run was cancelled before cell '{cell_id}'"),
            };
            format!("{why}. Stopped; {cells_not_run} cell(s) not run.")
        }
        _ => format!("All {cells_total} code cell(s) ran without error."),
    };

    let results: Vec<serde_json::Value> = report
        .cells
        .iter()
        .map(|run| cell_run_entry(run, mode))
        .collect();
    serde_json::json!({
        "success": report.success(),
        "cells_total": cells_total,
        "cells_run": cells_run,
        "cells_not_run": cells_not_run,
        "stopped_at": report.stopped_at,
        "stop_reason": report.stop_reason.map(StopReason::as_str),
        "message": message,
        "results": results,
    })
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;

/// The chain for a tool's optional `language`: that language then English,
/// or English alone, as the tools answered before languages
fn chain_for(language: Option<&str>) -> LanguageChain {
    match language {
        Some(tag) => LanguageChain::new(&[tag]),
        None => LanguageChain::english(),
    }
}
