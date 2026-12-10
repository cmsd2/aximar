use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use tokio::sync::Mutex;

use crate::capture::CaptureOutputSink;
use crate::commands::CommandEffect;
use crate::log::ServerLog;
use crate::notebook::Notebook;
use crate::session::SessionManager;

pub type NotebookId = String;

/// The user's language, such as `es`, or `None` for English.  Shared by a
/// registry's notebooks: each session sets Maxima's language from it when
/// it starts and before each cell (see `MaximaProcess::use_language`).
pub type SharedLanguage = Arc<RwLock<Option<String>>>;

/// Per-notebook state: notebook data, Maxima session, output capture, and server log.
pub struct NotebookContext {
    pub notebook: Arc<Mutex<Notebook>>,
    pub session: Arc<SessionManager>,
    pub capture_sink: Arc<CaptureOutputSink>,
    pub server_log: Arc<ServerLog>,
    pub path: Option<PathBuf>,
    /// Set to stop a run of all cells after the cell running now.
    pub run_all_cancel: Arc<AtomicBool>,
}

impl Default for NotebookContext {
    fn default() -> Self {
        Self::new()
    }
}

impl NotebookContext {
    pub fn new() -> Self {
        Self::with(Notebook::new())
    }

    /// A context around the given notebook
    fn with(notebook: Notebook) -> Self {
        let server_log = Arc::new(ServerLog::new());
        let capture_sink = Arc::new(CaptureOutputSink::new(server_log.clone()));
        NotebookContext {
            notebook: Arc::new(Mutex::new(notebook)),
            session: Arc::new(SessionManager::new()),
            capture_sink,
            server_log,
            path: None,
            run_all_cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Cheaply cloneable snapshot of Arc references from a NotebookContext.
/// Avoids holding the registry lock during long operations.
#[derive(Clone)]
pub struct NotebookContextRef {
    pub id: NotebookId,
    /// The user's language, shared by every notebook in the registry
    pub language: SharedLanguage,
    pub notebook: Arc<Mutex<Notebook>>,
    pub session: Arc<SessionManager>,
    pub capture_sink: Arc<CaptureOutputSink>,
    pub server_log: Arc<ServerLog>,
    pub path: Option<PathBuf>,
    pub run_all_cancel: Arc<AtomicBool>,
}

impl NotebookContextRef {
    /// Stop a run of all cells in this notebook after the cell running now.
    pub fn cancel_run_all(&self) {
        self.run_all_cancel.store(true, Ordering::SeqCst);
    }
}

/// Summary info for listing notebooks.
#[derive(Debug, Clone, serde::Serialize)]
pub struct NotebookInfo {
    pub id: String,
    pub title: String,
    pub path: Option<String>,
    pub is_active: bool,
}

const DEFAULT_NOTEBOOK_ID: &str = "default";

/// Registry of open notebooks. Wraps a map from NotebookId to NotebookContext.
pub struct NotebookRegistry {
    notebooks: HashMap<NotebookId, NotebookContext>,
    active: NotebookId,
    next_counter: u32,
    language: SharedLanguage,
}

impl Default for NotebookRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl NotebookRegistry {
    /// Create a new registry with one default notebook.
    pub fn new() -> Self {
        let mut notebooks = HashMap::new();
        notebooks.insert(DEFAULT_NOTEBOOK_ID.to_string(), NotebookContext::new());
        NotebookRegistry {
            notebooks,
            active: DEFAULT_NOTEBOOK_ID.to_string(),
            next_counter: 1,
            language: SharedLanguage::default(),
        }
    }

    /// Give the first notebook a built-in template's cells, with nothing
    /// to undo.  The app does this at startup, before a window or client
    /// has read the notebook.  Loading a template later replaces the
    /// cells a window may already show, and running one of those sends a
    /// cell ID the notebook no longer has.
    pub fn start_with_template(&mut self, template_id: &str) -> Result<(), String> {
        let file = crate::notebooks::data::template_file(template_id)
            .ok_or_else(|| format!("No template named '{template_id}'"))?;
        self.notebooks.insert(
            DEFAULT_NOTEBOOK_ID.to_string(),
            NotebookContext::with(Notebook::from_file(file)),
        );
        Ok(())
    }

    /// Set the language of Maxima's translated messages in every notebook:
    /// `None` or `en` for English.  Each session picks it up before its
    /// next cell.
    pub fn set_language(&self, language: Option<String>) {
        *self.language.write().unwrap() = language;
    }

    /// The language set with [`set_language`](Self::set_language)
    pub fn language(&self) -> Option<String> {
        self.language.read().unwrap().clone()
    }

    /// Get a cheaply cloneable reference to a notebook context.
    pub fn get(&self, id: &str) -> Result<NotebookContextRef, String> {
        let ctx = self
            .notebooks
            .get(id)
            .ok_or_else(|| format!("Notebook '{}' not found", id))?;
        Ok(NotebookContextRef {
            id: id.to_string(),
            language: self.language.clone(),
            notebook: ctx.notebook.clone(),
            session: ctx.session.clone(),
            capture_sink: ctx.capture_sink.clone(),
            server_log: ctx.server_log.clone(),
            path: ctx.path.clone(),
            run_all_cancel: ctx.run_all_cancel.clone(),
        })
    }

    /// A new context outside the registry, for a session of its own such as
    /// a list of cells runs in. It shares the registry's language, and
    /// [`list`](Self::list) doesn't show it.
    pub fn detached(&self, id: &str) -> NotebookContextRef {
        let ctx = NotebookContext::new();
        NotebookContextRef {
            id: id.to_string(),
            language: self.language.clone(),
            notebook: ctx.notebook,
            session: ctx.session,
            capture_sink: ctx.capture_sink,
            server_log: ctx.server_log,
            path: None,
            run_all_cancel: ctx.run_all_cancel,
        }
    }

    /// Get the active notebook's ID.
    pub fn active_id(&self) -> &str {
        &self.active
    }

    /// Set the active notebook.
    pub fn set_active(&mut self, id: &str) -> Result<(), String> {
        if !self.notebooks.contains_key(id) {
            return Err(format!("Notebook '{}' not found", id));
        }
        self.active = id.to_string();
        Ok(())
    }

    /// Create a new notebook, returning its ID.
    pub fn create(&mut self) -> NotebookId {
        self.insert(NotebookContext::new())
    }

    /// Create a notebook with no cells (see `Notebook::empty`)
    pub fn create_empty(&mut self) -> NotebookId {
        self.insert(NotebookContext::with(Notebook::empty()))
    }

    fn insert(&mut self, context: NotebookContext) -> NotebookId {
        let id = format!("nb-{}", self.next_counter);
        self.next_counter += 1;
        self.notebooks.insert(id.clone(), context);
        id
    }

    /// Remove a notebook from the registry. Returns the context for cleanup.
    /// Cannot close the last notebook.
    pub fn close(&mut self, id: &str) -> Result<NotebookContext, String> {
        if self.notebooks.len() <= 1 {
            return Err("Cannot close the last notebook".to_string());
        }
        let ctx = self
            .notebooks
            .remove(id)
            .ok_or_else(|| format!("Notebook '{}' not found", id))?;
        // If the active notebook was closed, switch to another one
        if self.active == id {
            self.active = self.notebooks.keys().next().unwrap().clone();
        }
        Ok(ctx)
    }

    /// List all open notebooks with summary info.
    pub fn list(&self) -> Vec<NotebookInfo> {
        self.notebooks
            .iter()
            .map(|(id, ctx)| {
                let title = ctx
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Untitled".to_string());
                NotebookInfo {
                    id: id.clone(),
                    title,
                    path: ctx.path.as_ref().map(|p| p.to_string_lossy().to_string()),
                    is_active: *id == self.active,
                }
            })
            .collect()
    }

    /// Record the file a notebook was opened from or saved to, or clear it
    /// (`None`) when its cells no longer match a file.  Returns the effect
    /// for front ends to report, so the window can follow the path.  A
    /// running Maxima session keeps its working directory until it restarts.
    pub fn set_path(&mut self, id: &str, path: Option<PathBuf>) -> Result<CommandEffect, String> {
        let ctx = self
            .notebooks
            .get_mut(id)
            .ok_or_else(|| format!("Notebook '{}' not found", id))?;
        let reported = path.as_ref().map(|p| p.to_string_lossy().to_string());
        ctx.path = path;
        Ok(CommandEffect::PathChanged { path: reported })
    }

    /// Get a context ref for the active notebook.
    pub fn active_context(&self) -> Result<NotebookContextRef, String> {
        self.get(&self.active)
    }

    /// Resolve a notebook_id: use the given ID if Some, otherwise the active notebook.
    pub fn resolve(&self, notebook_id: Option<&str>) -> Result<NotebookContextRef, String> {
        let id = notebook_id.unwrap_or(&self.active);
        self.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_registry_has_one_notebook() {
        let reg = NotebookRegistry::new();
        assert_eq!(reg.list().len(), 1);
        assert_eq!(reg.active_id(), DEFAULT_NOTEBOOK_ID);
    }

    #[test]
    fn get_default_notebook() {
        let reg = NotebookRegistry::new();
        let ctx = reg.get(DEFAULT_NOTEBOOK_ID).unwrap();
        assert_eq!(ctx.id, DEFAULT_NOTEBOOK_ID);
    }

    #[test]
    fn start_with_template_fills_the_first_notebook() {
        let mut reg = NotebookRegistry::new();
        reg.start_with_template("welcome").unwrap();
        let ctx = reg.active_context().unwrap();
        assert_eq!(ctx.id, DEFAULT_NOTEBOOK_ID);
        let nb = ctx.notebook.try_lock().unwrap();
        assert!(nb.cells().len() > 1);
        assert_eq!(nb.metadata()["aximar"]["template_id"], "welcome");
        // The window reads these cells first, so no undo leads back to an
        // empty cell with an ID the window never saw
        assert!(!nb.can_undo());
    }

    #[test]
    fn start_with_unknown_template_errors() {
        let mut reg = NotebookRegistry::new();
        assert!(reg.start_with_template("no-such-template").is_err());
        let ctx = reg.active_context().unwrap();
        assert_eq!(ctx.notebook.try_lock().unwrap().cells().len(), 1);
    }

    #[test]
    fn get_nonexistent_notebook_errors() {
        let reg = NotebookRegistry::new();
        assert!(reg.get("nonexistent").is_err());
    }

    #[test]
    fn create_notebook() {
        let mut reg = NotebookRegistry::new();
        let id = reg.create();
        assert_eq!(reg.list().len(), 2);
        assert!(reg.get(&id).is_ok());
    }

    #[test]
    fn create_empty_notebook() {
        let mut reg = NotebookRegistry::new();
        let id = reg.create_empty();
        let ctx = reg.get(&id).unwrap();
        assert!(ctx.notebook.try_lock().unwrap().cells().is_empty());
        let other = reg.create();
        let ctx = reg.get(&other).unwrap();
        assert_eq!(ctx.notebook.try_lock().unwrap().cells().len(), 1);
    }

    #[test]
    fn close_notebook() {
        let mut reg = NotebookRegistry::new();
        let id = reg.create();
        reg.close(&id).unwrap();
        assert_eq!(reg.list().len(), 1);
    }

    #[test]
    fn close_last_notebook_errors() {
        let mut reg = NotebookRegistry::new();
        assert!(reg.close(DEFAULT_NOTEBOOK_ID).is_err());
    }

    #[test]
    fn close_active_switches_to_another() {
        let mut reg = NotebookRegistry::new();
        let id = reg.create();
        reg.set_active(&id).unwrap();
        reg.close(&id).unwrap();
        assert_eq!(reg.active_id(), DEFAULT_NOTEBOOK_ID);
    }

    #[test]
    fn set_active_nonexistent_errors() {
        let mut reg = NotebookRegistry::new();
        assert!(reg.set_active("nonexistent").is_err());
    }

    #[test]
    fn resolve_with_none_uses_active() {
        let reg = NotebookRegistry::new();
        let ctx = reg.resolve(None).unwrap();
        assert_eq!(ctx.id, DEFAULT_NOTEBOOK_ID);
    }

    #[test]
    fn resolve_with_id_uses_id() {
        let mut reg = NotebookRegistry::new();
        let id = reg.create();
        let ctx = reg.resolve(Some(&id)).unwrap();
        assert_eq!(ctx.id, id);
    }

    #[test]
    fn set_path() {
        let mut reg = NotebookRegistry::new();
        reg.set_path(DEFAULT_NOTEBOOK_ID, Some(PathBuf::from("/tmp/test.ipynb")))
            .unwrap();
        let info = reg.list();
        assert_eq!(info[0].path.as_deref(), Some("/tmp/test.ipynb"));
    }
}
