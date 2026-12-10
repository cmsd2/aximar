pub use aximar_core::catalog;
mod commands;
pub use aximar_core::error;
mod gui_events;
mod i18n;
pub use aximar_core::maxima;
mod mcp;
/// Public for tests/menu_build.rs, which builds menus on the main thread
pub mod menu;
pub use aximar_core::notebooks;
pub use aximar_core::session;
mod state;
pub use aximar_core::suggestions;
mod tauri_output;

use state::AppState;
use tauri::{Emitter, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // Focus the main window when user tries to launch a second instance
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();

                // Forward file arguments from the second instance to the running app
                let file_args: Vec<String> = argv
                    .iter()
                    .skip(1) // skip program name
                    .filter(|a| !a.starts_with('-'))
                    .cloned()
                    .collect();
                if !file_args.is_empty() {
                    let _ = window.emit("open-files", file_args);
                }
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .manage(commands::translation_preview::TranslationPreview::default())
        .manage(menu::MenuItems::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(true) = event {
                menu::note_focus(window.label());
            }
        })
        .setup(|app| {
            // Who draws the title bar and the menu bar, before either exists
            commands::window::choose_frame(app.handle());
            commands::window::open_main_window(app.handle())?;
            let language = commands::config::read_language(app.handle());
            menu::setup_menu(app, &language)?;
            i18n::set_docs_language(&commands::config::read_docs_language(app.handle()));
            let state = app.state::<AppState>();
            let handle = app.handle().clone();

            // Capture CLI file arguments (skip program name and flags)
            let file_args: Vec<String> = std::env::args()
                .skip(1)
                .filter(|a| !a.starts_with('-'))
                .collect();
            // A first launch opens on the welcome notebook, unless it opens
            // files.  It loads here, before the window can read the
            // notebook, so the window never shows cells the load replaces.
            let welcome = file_args.is_empty() && commands::config::take_first_launch(app.handle());
            // setup runs once, so the handle is never already set
            let _ = state.app_handle.set(handle);
            tauri::async_runtime::block_on(async {
                // Maxima's messages in the user's language
                let maxima_language = (language != i18n::ENGLISH).then(|| language.clone());
                let mut registry = state.registry.lock().await;
                registry.set_language(maxima_language);
                if welcome {
                    if let Err(e) = registry.start_with_template("welcome") {
                        tauri_output::emit_app_log(
                            &state.app_handle,
                            &state.app_log,
                            "error",
                            &format!("Failed to load the welcome notebook: {e}"),
                            "init",
                        );
                    }
                }
                drop(registry);
                if !file_args.is_empty() {
                    *state.initial_file_args.lock().await = Some(file_args);
                }
            });

            // The MCP server's state, for the Settings window
            let status_handle = app.handle().clone();
            state.mcp_controller.on_change(move |s| {
                let _ = status_handle.emit("mcp-server-status", s);
            });

            // Read MCP config in a single pass (persists generated defaults
            // like mcp_token so the server and frontend always agree).
            let mcp_config = commands::config::read_mcp_config(app.handle());

            if mcp_config.enabled {
                let mcp_state = AppState {
                    registry: state.registry.clone(),
                    catalog: state.catalog.clone(),
                    packages: state.packages.clone(),
                    app_handle: state.app_handle.clone(),
                    mcp_controller: state.mcp_controller.clone(),
                    app_log: state.app_log.clone(),
                    initial_file_args: state.initial_file_args.clone(),
                    pending_opens: state.pending_opens.clone(),
                };
                let ct = tokio_util::sync::CancellationToken::new();
                let controller = state.mcp_controller.clone();
                tauri::async_runtime::spawn(async move {
                    let generation = controller
                        .set_running(ct.clone(), &mcp_config.listen_address)
                        .await;
                    mcp::start_mcp_server(
                        mcp_state,
                        mcp_config.listen_address,
                        mcp_config.token,
                        ct,
                        generation,
                    )
                    .await;
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            menu::set_menu,
            menu::set_menu_state,
            menu::print_window,
            commands::evaluate::evaluate_expression,
            commands::evaluate::cancel_evaluation,
            commands::session::start_session,
            commands::session::stop_session,
            commands::session::restart_session,
            commands::session::get_session_status,
            commands::config::get_theme,
            commands::config::set_theme,
            commands::catalog::search_functions,
            commands::catalog::complete_function,
            commands::catalog::get_function,
            commands::catalog::list_categories,
            commands::catalog::get_function_docs,
            commands::catalog::docs_languages,
            commands::catalog::search_packages,
            commands::catalog::complete_packages,
            commands::catalog::get_package,
            commands::catalog::package_for_function,
            commands::catalog::search_package_functions,
            commands::suggestions::get_suggestions,
            commands::notebooks::list_templates,
            commands::notebooks::read_text_file,
            commands::config::get_config,
            commands::config::set_config,
            commands::variables::list_variables,
            commands::variables::kill_variable,
            commands::variables::kill_all_variables,
            commands::plot::write_plot_svg,
            commands::plot::write_binary_file,
            commands::plot::write_text_file,
            commands::plot::ensure_directory,
            commands::reactive::set_signal_and_replot,
            commands::config::list_wsl_distros,
            commands::config::check_wsl_maxima,
            commands::config::get_buffered_logs,
            commands::config::maxima_status,
            commands::config::maxima_version,
            commands::mcp_clients::mcp_clients_status,
            commands::mcp_clients::mcp_server_status,
            commands::mcp_clients::claude_mcp_check,
            commands::mcp_clients::claude_mcp_configure,
            commands::mcp_clients::codex_mcp_configure,
            commands::mcp_clients::gemini_mcp_configure,
            commands::notebook::nb_get_state,
            commands::notebook::nb_add_cell,
            commands::notebook::nb_delete_cell,
            commands::notebook::nb_move_cell,
            commands::notebook::nb_toggle_cell_type,
            commands::notebook::nb_update_cell_input,
            commands::notebook::nb_undo,
            commands::notebook::nb_redo,
            commands::notebook::nb_new_notebook,
            commands::notebook::nb_open,
            commands::notebook::nb_save,
            commands::notebook::nb_load_template,
            commands::notebook::nb_run_cell,
            commands::notebook::nb_run_all,
            commands::notebook::nb_set_path,
            commands::notebook::nb_trust_notebook,
            commands::notebook::nb_create,
            commands::notebook::nb_close,
            commands::notebook::nb_list,
            commands::notebook::nb_set_active,
            commands::window::create_window,
            commands::window::get_initial_file_args,
            commands::window::take_pending_opens,
            commands::window::open_licences,
            commands::system_chrome::get_system_chrome,
            commands::translation_preview::load_translation_preview,
            commands::translation_preview::stop_translation_preview,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // macOS hands Aximar files dropped on the Dock icon, chosen with
            // Open With or double-clicked as URLs, not as arguments
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            if let tauri::RunEvent::Opened { urls } = &event {
                commands::window::queue_opened(app, commands::window::opened_paths(urls));
            }
            let _ = (app, event);
        });
}
