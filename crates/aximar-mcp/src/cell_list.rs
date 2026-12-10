//! The sessions `evaluate_cells` runs lists of cells in.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use aximar_core::cell_list::{Cell, CellResult, CellSession};
use aximar_core::maxima::output::OutputSink;
use aximar_core::maxima::types::SessionStatus;
use aximar_core::registry::NotebookContextRef;
use aximar_core::session_ops;

use crate::server::{ClientCell, ExpressionLabels, ServerCore};

/// How many sessions `evaluate_cells` keeps unless `--cell-cache-size`
/// says otherwise.
pub const DEFAULT_CELL_CACHE_SIZE: usize = 4;

/// A Maxima session outside the registry, running one list of cells at a
/// time: `list_sessions` doesn't show it, and no other tool reaches it.
pub struct CellListSession {
    ctx: NotebookContextRef,
}

impl CellListSession {
    /// Start a new session with the server's settings. It reports its
    /// output and status to no window, since it belongs to no notebook.
    pub(crate) async fn start(core: &ServerCore) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = format!("cells-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let ctx = core.registry.lock().await.detached(&id);
        session_ops::ensure_session(
            &ctx,
            &core.settings(),
            |ctx| ctx.capture_sink.clone() as Arc<dyn OutputSink>,
            |_ctx| None,
            &core.catalog,
            None,
        )
        .await
        .map_err(|e| format!("Failed to start session: {e}"))?;
        Ok(CellListSession { ctx })
    }
}

/// A failed cell's result when it couldn't run at all.
fn failure(message: String) -> serde_json::Value {
    serde_json::json!({ "error": message, "is_error": true })
}

impl CellSession for CellListSession {
    type Env = ServerCore;
    type Output = serde_json::Value;

    fn alive(&self) -> bool {
        self.ctx.session.status() == SessionStatus::Ready
    }

    async fn run_cell(
        &mut self,
        core: &ServerCore,
        cell: &Cell,
        above: &[String],
    ) -> CellResult<serde_json::Value> {
        // Running a cell would start a new Maxima without the earlier
        // cells' state, and give a wrong result rather than an error
        if !self.alive() {
            return CellResult::Failed(failure(
                "The session's Maxima stopped before this cell ran".to_string(),
            ));
        }
        let labels = ExpressionLabels::ClientCell(ClientCell {
            id: cell.id.clone(),
            cells_above: above.to_vec(),
        });
        match core.evaluate_in(&self.ctx, &cell.code, labels).await {
            Ok(result) if result["is_error"] == true => CellResult::Failed(result),
            Ok(result) => CellResult::Ok(result),
            Err(message) => CellResult::Failed(failure(message)),
        }
    }

    async fn close(self) {
        if let Err(e) = self.ctx.session.stop().await {
            tracing::warn!("Error stopping cell-list session {}: {e}", self.ctx.id);
        }
    }
}
