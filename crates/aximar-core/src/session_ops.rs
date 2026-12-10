//! Shared session startup logic used by both the Tauri GUI and MCP server.
//!
//! This module provides [`ensure_session`] and [`spawn_and_init_session`] so that
//! both transports funnel through the same code path, avoiding duplication and
//! ensuring that status callbacks fire consistently.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::catalog::doc_index::maxima_userdir;
use crate::catalog::search::Catalog;
use crate::error::AppError;
use crate::maxima::backend::Backend;
use crate::maxima::envelope::EnvelopeObserver;
use crate::maxima::messages::messages_lisp_stdin;
use crate::maxima::output::OutputSink;
use crate::maxima::plotting::{plotting_init_code, plotting_lisp_stdin};
use crate::maxima::process::MaximaProcess;
use crate::maxima::protocol;
use crate::maxima::types::SessionStatus;
use crate::maxima::unicode::build_texput_init;
use crate::registry::NotebookContextRef;
use crate::session::PreloadFailure;

/// Callback invoked on session status transitions.
/// Parameters: `(notebook_id, new_status)`.
pub type SessionStatusCallback = Arc<dyn Fn(&str, SessionStatus) + Send + Sync>;

/// Which Maxima a session runs, how long one evaluation may take, and
/// what a new session loads before its first cell.
#[derive(Debug, Clone)]
pub struct SessionSettings {
    pub backend: Backend,
    pub maxima_path: Option<String>,
    pub eval_timeout: u64,
    pub preload: Vec<Preload>,
}

/// The local Maxima on the PATH, a 30-second timeout, and the default
/// preloads.
impl Default for SessionSettings {
    fn default() -> Self {
        SessionSettings {
            backend: Backend::Local,
            maxima_path: None,
            eval_timeout: 30,
            preload: Preload::defaults(),
        }
    }
}

/// A package a new session loads before its first cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preload {
    /// ax-plots: the package mxpm installed in the Maxima user directory,
    /// or aximar's bundled copy when there is none.
    AxPlots,
    /// A package loaded as `load("name")` would load it.
    Package(String),
}

impl Preload {
    /// What a session preloads unless told otherwise: ax-plots.
    pub fn defaults() -> Vec<Preload> {
        vec![Preload::AxPlots]
    }

    /// Read `none`, or a comma-separated list of package names, as
    /// `--preload` and `AXIMAR_PRELOAD` take them.  A name can't hold
    /// whitespace, a quote or a backslash, since it goes into Maxima code.
    pub fn parse_list(list: &str) -> Result<Vec<Preload>, String> {
        let list = list.trim();
        if list == "none" {
            return Ok(Vec::new());
        }
        list.split(',')
            .map(|name| {
                let name = name.trim();
                let plain = !name.is_empty()
                    && name
                        .chars()
                        .all(|c| !c.is_whitespace() && !c.is_control() && c != '"' && c != '\\');
                match name {
                    _ if !plain => Err(format!(
                        "invalid preload {name:?}: give `none` or package names separated by commas"
                    )),
                    "ax-plots" => Ok(Preload::AxPlots),
                    _ => Ok(Preload::Package(name.to_string())),
                }
            })
            .collect()
    }
}

impl fmt::Display for Preload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Preload::AxPlots => f.write_str("ax-plots"),
            Preload::Package(name) => f.write_str(name),
        }
    }
}

/// A Lisp helper for the setup evaluation: `ax__preload("name")` loads a
/// package inside `errcatch`, and when the load fails prints one line with
/// [`PRELOAD_FAILED`], the name and Maxima's error message.  Written from
/// Lisp, the line doesn't wrap at Maxima's line width.
const PRELOAD_LISP: &str = ":lisp (defun $ax__preload (name) \
    (when (null (cdr (meval `(($errcatch) (($load) ,name))))) \
    (format t \"~&~a ~a ~a~%\" \"aximar-preload-failed:\" name \
    (substitute #\\Space #\\Newline \
    (with-output-to-string (*standard-output*) (meval '(($errormsg))))))) '$done)\n";

/// Starts the line `ax__preload` prints for a package that failed to load.
/// The output parser drops lines holding `__AXIMAR_`, so this can't.
const PRELOAD_FAILED: &str = "aximar-preload-failed:";

/// The setup evaluation for a new session: the texput setup, the plot
/// options, then each preload in order.  `ax_plots_installed` says whether
/// `AxPlots` loads the installed package or evaluates the bundled copy.
pub fn setup_input(preloads: &[Preload], ax_plots_installed: bool) -> String {
    // Greek letters render correctly in TeX output
    let mut input = build_texput_init();
    input.push('\n');
    // plot2d writes SVG files, which the parser detects, instead of opening
    // a gnuplot window, which is no use to a notebook or MCP
    input.push_str("set_plot_option([plot_format, svg])$\n");
    for preload in preloads {
        match preload {
            Preload::AxPlots if !ax_plots_installed => {
                // ax_plot2d, ax_draw2d and ax_draw3d, from the bundled copy
                input.push_str(plotting_init_code().trim_end());
                input.push('\n');
            }
            Preload::AxPlots => input.push_str("ax__preload(\"ax-plots\")$\n"),
            Preload::Package(name) => input.push_str(&format!("ax__preload(\"{name}\")$\n")),
        }
    }
    input
}

/// Whether mxpm installed ax-plots in `userdir`: it writes `.mxpm.json`
/// into each package's folder.
pub fn ax_plots_installed_in(userdir: &Path) -> bool {
    userdir.join("ax-plots").join(".mxpm.json").is_file()
}

/// Whether a session on `backend` finds an installed ax-plots.  Only a
/// local Maxima shares this machine's user directory.
fn ax_plots_installed(backend: &Backend) -> bool {
    matches!(backend, Backend::Local)
        && maxima_userdir().is_some_and(|dir| ax_plots_installed_in(&dir))
}

/// The preloads the setup evaluation's output reports as failed.
pub fn preload_failures(output: &str) -> Vec<PreloadFailure> {
    output
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(PRELOAD_FAILED))
        .map(|rest| {
            let rest = rest.trim_start();
            let (package, message) = rest.split_once(' ').unwrap_or((rest, ""));
            PreloadFailure {
                package: package.to_string(),
                message: message.split_whitespace().collect::<Vec<_>>().join(" "),
            }
        })
        .collect()
}

impl SessionSettings {
    /// A provider that always gives these settings, for front ends whose
    /// settings can't change while they run.
    pub fn fixed(self) -> SessionSettingsProvider {
        Arc::new(move || self.clone())
    }
}

/// Gives the settings in force now.  Front ends call it each time a session
/// starts or a cell runs, so a change in the settings applies to the next
/// session without restarting the server.
pub type SessionSettingsProvider = Arc<dyn Fn() -> SessionSettings + Send + Sync>;

/// Spawn a new Maxima process and set it up: aximar's Lisp helpers, then
/// one evaluation with the texput setup, the plot options and the preloads
/// (see [`setup_input`]).  A preload that fails is logged and recorded on
/// the session, which starts anyway.
///
/// **Precondition:** the caller must have already called
/// `ctx.session.begin_start()` and notified any status callback with
/// `SessionStatus::Starting`.
///
/// On success the session transitions to `Ready`.
/// On failure the session transitions to `Error`.
pub async fn spawn_and_init_session(
    ctx: &NotebookContextRef,
    settings: &SessionSettings,
    output_sink: Arc<dyn OutputSink>,
    envelope_observer: Option<Arc<dyn EnvelopeObserver>>,
    catalog: &Catalog,
    on_status: Option<&SessionStatusCallback>,
) -> Result<(), AppError> {
    // ctx.path may be a directory (from create_session's path param) or a
    // file (from open_notebook). Use it directly if it's a directory,
    // otherwise take the parent.
    let cwd = ctx.path.as_deref().map(|p| {
        if p.is_dir() {
            p
        } else {
            p.parent().unwrap_or(p)
        }
    });
    let eval_timeout = settings.eval_timeout;
    match MaximaProcess::spawn_with_cwd_and_observer(
        settings.backend.clone(),
        settings.maxima_path.clone(),
        output_sink,
        cwd,
        envelope_observer,
    )
    .await
    {
        Ok(process) => {
            // The new process numbers its labels from the start again:
            // forget the old labels and number executions from 1 again
            ctx.notebook.lock().await.start_new_session();
            ctx.session.set_ready(process).await;

            let mut guard = ctx.session.lock().await;
            if let Ok(p) = guard.process_mut() {
                // Lisp helpers for plotting (ax__mktemp), which plot capture
                // needs whatever the session preloads
                p.write_stdin(plotting_lisp_stdin()).await.ok();
                // Maxima's error messages in the user's language, as well as
                // the English Aximar reads (ax_messages.lisp)
                p.write_stdin(messages_lisp_stdin()).await.ok();
                // ax__preload, for the setup evaluation.  The :lisp lines'
                // replies are read by the evaluation that follows.
                p.write_stdin(PRELOAD_LISP).await.ok();
                let installed = ax_plots_installed(&settings.backend);
                let setup = setup_input(&settings.preload, installed);
                match protocol::evaluate(p, "__init__", &setup, catalog, eval_timeout).await {
                    Ok(result) => {
                        // A line after an error counts as part of it, so
                        // a marker can land in the error as well as the text
                        let output = format!(
                            "{}\n{}",
                            result.text_output,
                            result.error.as_deref().unwrap_or("")
                        );
                        let failures = preload_failures(&output);
                        for failure in &failures {
                            let line = format!(
                                "aximar: preload {} failed: {}",
                                failure.package, failure.message
                            );
                            eprintln!("[session] {line}");
                            p.log_line(&line, "stderr");
                        }
                        ctx.session.set_failed_preloads(failures);
                    }
                    Err(e) => eprintln!("[session] Setup failed: {e}"),
                }
                // Maxima's error messages in the user's language
                let language = ctx.language.read().unwrap().clone();
                p.use_language(language.as_deref()).await.ok();
            }
            drop(guard);

            if let Some(cb) = on_status {
                cb(&ctx.id, SessionStatus::Ready);
            }
            Ok(())
        }
        Err(e) => {
            let msg = e.to_string();
            ctx.session.set_error(msg.clone()).await;
            if let Some(cb) = on_status {
                cb(&ctx.id, SessionStatus::Error(msg));
            }
            Err(e)
        }
    }
}

/// Ensure the Maxima session for a notebook is running.
///
/// - `Ready | Busy` → no-op.
/// - `Stopped | Error` → spawn a new process via [`spawn_and_init_session`].
/// - `Starting` → poll until the session resolves (up to 5 seconds).
///
/// The `build_sink` closure is only called when a new process must be spawned,
/// so callers don't need to pre-allocate an output sink on every call.
pub async fn ensure_session(
    ctx: &NotebookContextRef,
    settings: &SessionSettings,
    build_sink: impl FnOnce(&NotebookContextRef) -> Arc<dyn OutputSink>,
    build_observer: impl FnOnce(&NotebookContextRef) -> Option<Arc<dyn EnvelopeObserver>>,
    catalog: &Catalog,
    on_status: Option<&SessionStatusCallback>,
) -> Result<(), AppError> {
    let status = ctx.session.status();
    match status {
        SessionStatus::Ready | SessionStatus::Busy => Ok(()),
        SessionStatus::Stopped | SessionStatus::Error(_) => {
            ctx.session.begin_start().await;
            if let Some(cb) = on_status {
                cb(&ctx.id, SessionStatus::Starting);
            }
            let output_sink = build_sink(ctx);
            let envelope_observer = build_observer(ctx);
            spawn_and_init_session(
                ctx,
                settings,
                output_sink,
                envelope_observer,
                catalog,
                on_status,
            )
            .await
        }
        SessionStatus::Starting => {
            // Another task is starting the session; poll until it resolves.
            for _ in 0..50 {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                match ctx.session.status() {
                    SessionStatus::Ready | SessionStatus::Busy => return Ok(()),
                    SessionStatus::Error(msg) => {
                        return Err(AppError::CommunicationError(msg));
                    }
                    SessionStatus::Stopped => {
                        return Err(AppError::ProcessNotRunning);
                    }
                    _ => continue,
                }
            }
            Err(AppError::ProcessNotRunning)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A user directory where mxpm installed ax-plots.
    fn userdir_with_ax_plots() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("ax-plots");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(package.join(".mxpm.json"), "{}").unwrap();
        std::fs::write(package.join("ax-plots.mac"), "").unwrap();
        dir
    }

    #[test]
    fn ax_plots_resolves_to_the_installed_package() {
        let dir = userdir_with_ax_plots();
        let installed = ax_plots_installed_in(dir.path());
        assert!(installed);
        let input = setup_input(&[Preload::AxPlots], installed);
        assert!(input.contains("ax__preload(\"ax-plots\")$"), "{input}");
        assert!(!input.contains(plotting_init_code().trim_end()));
    }

    #[test]
    fn ax_plots_falls_back_to_the_bundled_copy() {
        let dir = tempfile::tempdir().unwrap();
        // A folder mxpm didn't install doesn't count
        std::fs::create_dir(dir.path().join("ax-plots")).unwrap();
        let installed = ax_plots_installed_in(dir.path());
        assert!(!installed);
        let input = setup_input(&[Preload::AxPlots], installed);
        assert!(input.contains(plotting_init_code().trim_end()));
        assert!(!input.contains("ax__preload"), "{input}");
    }

    #[test]
    fn setup_loads_preloads_in_order_after_the_options() {
        let preloads = [
            Preload::Package("distrib".into()),
            Preload::AxPlots,
            Preload::Package("numerics".into()),
        ];
        let input = setup_input(&preloads, true);
        let at = |needle: &str| input.find(needle).unwrap_or_else(|| panic!("{needle}"));
        assert!(at("texput(") < at("set_plot_option"));
        assert!(at("set_plot_option") < at("ax__preload(\"distrib\")$"));
        assert!(at("ax__preload(\"distrib\")$") < at("ax__preload(\"ax-plots\")$"));
        assert!(at("ax__preload(\"ax-plots\")$") < at("ax__preload(\"numerics\")$"));
    }

    #[test]
    fn no_preloads_leaves_the_options_only() {
        let input = setup_input(&[], false);
        assert!(input.ends_with("set_plot_option([plot_format, svg])$\n"));
    }

    #[test]
    fn preload_failures_come_from_marker_lines() {
        let output = "loadfile: failed\n\
            aximar-preload-failed: no_such_package file_search1: no_such_package   not found .\n\
            some other line\n\
              aximar-preload-failed: broken\n";
        assert_eq!(
            preload_failures(output),
            vec![
                PreloadFailure {
                    package: "no_such_package".into(),
                    message: "file_search1: no_such_package not found .".into(),
                },
                PreloadFailure {
                    package: "broken".into(),
                    message: String::new(),
                },
            ]
        );
        assert!(preload_failures("all fine\n").is_empty());
    }

    #[test]
    fn preload_list_rejects_names_that_would_break_the_code() {
        assert_eq!(Preload::parse_list(" none "), Ok(vec![]));
        assert_eq!(Preload::parse_list("ax-plots"), Ok(vec![Preload::AxPlots]));
        for bad in ["", "a,,b", "a\"b", "a\\b", "a b", "a\nb"] {
            assert!(Preload::parse_list(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn default_settings_preload_ax_plots() {
        assert_eq!(SessionSettings::default().preload, vec![Preload::AxPlots]);
    }
}
