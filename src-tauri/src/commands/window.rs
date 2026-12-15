use aximar_core::msg;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::state::AppState;

static WINDOW_COUNTER: AtomicU32 = AtomicU32::new(1);

#[tauri::command]
pub async fn create_window(app: AppHandle, notebook_id: Option<String>) -> Result<String, String> {
    let n = WINDOW_COUNTER.fetch_add(1, Ordering::Relaxed);
    let label = format!("window-{n}");

    let url = match &notebook_id {
        Some(id) => WebviewUrl::App(format!("index.html?notebook={id}").into()),
        None => WebviewUrl::App("index.html".into()),
    };

    let builder = WebviewWindowBuilder::new(&app, &label, url)
        .title("Aximar")
        .inner_size(1200.0, 800.0)
        .min_inner_size(800.0, 600.0);
    let window = notebook_window(builder)
        .build()
        .map_err(|e| format!("Failed to create window: {e}"))?;
    show_notebook_window(&window).map_err(|e| format!("Failed to show window: {e}"))?;

    Ok(label)
}

/// Whether the page draws the menu bar, and on Linux the title bar, with
/// the tabs in it (`src/lib/window-frame.ts`).  Windows always does.  Linux
/// does unless the user chose the system's title bar; `choose_frame` reads
/// that once, at startup, since the GTK frame is fixed when a window is
/// first shown and the menu is app-wide.  macOS keeps the system's menu
/// bar, though the page draws its title bar (`notebook_window`).
static PAGE_FRAME: AtomicBool = AtomicBool::new(cfg!(windows));

/// Read whether the page draws the frame, before any window or menu exists
pub fn choose_frame(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    PAGE_FRAME.store(
        !crate::commands::config::read_system_title_bar(app),
        Ordering::Release,
    );
    #[cfg(not(target_os = "linux"))]
    let _ = app;
}

/// Whether the page draws the menu bar (see `PAGE_FRAME`), so the window
/// has no native one
pub fn page_draws_frame() -> bool {
    PAGE_FRAME.load(Ordering::Acquire)
}

/// Tells the page it draws the frame, before its scripts run
/// (src/lib/window-frame.ts)
#[cfg(target_os = "linux")]
const PAGE_FRAME_SCRIPT: &str = "window.__AXIMAR_PAGE_FRAME__ = true;";

/// A notebook window in the platform's style (`src/lib/window-frame.ts`).
///
/// On Windows the page draws the title bar, with the tabs in it, and the
/// menu bar (`src/components/TitleBar.tsx`), as Windows 11's own apps do:
/// the system's menu bar can't take the window's fonts or colours.  The
/// page's Edit > Paste reads the clipboard, which WebView2 asks the user
/// about unless the window allows it.
///
/// On macOS the page fills the window up to its top edge and draws the
/// title bar there, with the tabs beside the traffic lights, as Safari and
/// Xcode do.  The system still draws the traffic lights, centred in the
/// page's bar (`--mac-title-bar-height` in `src/styles/tokens.css`).
///
/// On Linux, as Firefox does, the page draws the title bar and the menu
/// bar, unless the user chose the system's.  GTK draws the frame itself,
/// with its shadow and resize edges, but no title bar
/// (`show_notebook_window`).  The window starts hidden, since GTK takes a
/// title bar only before the window is first shown.  Edit > Paste reads
/// the clipboard, as on Windows.
///
/// On every platform the window stays on the app's own pages
/// (`stays_in_the_app`).
pub fn notebook_window<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    let builder = builder.on_navigation(stays_in_the_app);
    #[cfg(windows)]
    {
        builder.decorations(false).enable_clipboard_access()
    }
    #[cfg(target_os = "macos")]
    {
        builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(
                TRAFFIC_LIGHTS_X,
                TRAFFIC_LIGHTS_Y,
            ))
    }
    #[cfg(target_os = "linux")]
    {
        if page_draws_frame() {
            builder
                .visible(false)
                .initialization_script(PAGE_FRAME_SCRIPT)
                .enable_clipboard_access()
        } else {
            builder
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        builder
    }
}

/// Where the traffic lights go on macOS, in points from the window's top
/// left: the close button's left edge, and the middle of the buttons'
/// height, which is the middle of the page's 38px title bar
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_X: f64 = 14.0;
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS_Y: f64 = 21.0;

/// Finish a window `notebook_window` built.  On Linux, where the page
/// draws the frame, give GTK a title bar it never shows, so it draws the
/// window's frame client-side with no title bar, then show the window.
/// Not tauri's `decorations(false)`: on Wayland that leaves no shadow and
/// resizes only from just inside the window.
pub fn show_notebook_window<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    if page_draws_frame() {
        use gtk::prelude::*;
        let gtk_window = window.gtk_window()?;
        // GTK refuses a title bar once the window is realised
        if !gtk_window.is_realized() {
            let titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            // tao shows the window with show_all; this stays hidden
            titlebar.set_no_show_all(true);
            gtk_window.set_titlebar(Some(&titlebar));
        }
        window.show()?;
    }
    crate::commands::system_chrome::watch(window);
    Ok(())
}

/// Open the main window, which tauri.conf.json describes but doesn't create
pub fn open_main_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned();
    if let Some(config) = config {
        let window = notebook_window(WebviewWindowBuilder::from_config(app, &config)?).build()?;
        show_notebook_window(&window)?;
    }
    Ok(())
}

/// Return the file paths passed as CLI arguments on initial launch.
/// Returns a clone each time — the React strict mode double-mount pattern
/// requires the value to survive across mount/cleanup/remount cycles.
#[tauri::command]
pub async fn get_initial_file_args(
    state: tauri::State<'_, AppState>,
) -> Result<Option<Vec<String>>, String> {
    Ok(state.initial_file_args.lock().await.clone())
}

/// The local paths among the URLs the system asked Aximar to open.
/// macOS sends `file://` URLs; anything else is left alone.  Only macOS and
/// iOS send them (`RunEvent::Opened`); elsewhere files come as arguments.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub fn opened_paths(urls: &[tauri::Url]) -> Vec<String> {
    urls.iter()
        .filter(|u| u.scheme() == "file")
        .filter_map(|u| u.to_file_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Queue files the system asked Aximar to open, bring the main window
/// forward, and tell it there are files to take.  If the window hasn't
/// loaded yet, it takes them when it starts.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn queue_opened(app: &AppHandle, paths: Vec<String>) {
    use tauri::Emitter;
    if paths.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    if let Ok(mut pending) = state.pending_opens.lock() {
        pending.extend(paths);
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("files-waiting", ());
    }
}

/// Take the files waiting to be opened (see `queue_opened`), leaving none
#[tauri::command]
pub fn take_pending_opens(state: tauri::State<'_, AppState>) -> Vec<String> {
    state
        .pending_opens
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default()
}

/// The licences window: its label, page and size
pub const LICENCES_LABEL: &str = "licences";
pub const LICENCES_PAGE: &str = "licenses/index.html";
pub const LICENCES_SIZE: (f64, f64) = (720.0, 640.0);

fn licences_url() -> WebviewUrl {
    WebviewUrl::App(LICENCES_PAGE.into())
}

/// Whether a notebook window may load `url`: only the app's own pages.  A
/// link in a notebook opens in the browser, from a button that shows its
/// address first (`src/components/MarkdownLink.tsx`).  Loaded in the window
/// it would replace the notebook with a page the notebook's author chose,
/// with no way back.  So a web page, a file, or a `data:` page the window
/// is sent to some other way is refused.
fn stays_in_the_app(url: &tauri::Url) -> bool {
    match url.scheme() {
        "http" | "https" => !is_outside_the_app(url),
        "tauri" | "about" => true,
        _ => false,
    }
}

/// A web page outside the app, such as a crate's source on docs.rs.  The
/// app's own pages are served from localhost, tauri.localhost or the
/// tauri: scheme.
fn is_outside_the_app(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && !matches!(
            url.host_str(),
            Some("localhost" | "tauri.localhost" | "127.0.0.1")
        )
}

/// Show the open-source licences Aximar ships, in a window of their own:
/// focus it if it is already open.  Every page in it is in the app
/// bundle, so it works offline.  See docs/licences.md.
#[tauri::command]
pub async fn open_licences(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(LICENCES_LABEL) {
        let _ = window.unminimize();
        return window.set_focus().map_err(|e| e.to_string());
    }
    let language = crate::commands::config::read_language(&app);
    let tr = crate::i18n::Translations::for_language(&language);
    // i18n: The title of the window that shows the open-source licences
    let title = tr.translate(&msg!("Licences"));
    let (width, height) = LICENCES_SIZE;
    let opener = app.clone();
    WebviewWindowBuilder::new(&app, LICENCES_LABEL, licences_url())
        .title(title)
        // A link to a crate's source opens in the browser: in this window
        // it would leave the notices with no way back
        .on_navigation(move |url| {
            if is_outside_the_app(url) {
                use tauri_plugin_opener::OpenerExt;
                let _ = opener.opener().open_url(url.as_str(), None::<&str>);
                return false;
            }
            true
        })
        .inner_size(width, height)
        .min_inner_size(480.0, 360.0)
        .build()
        .map_err(|e| format!("Failed to open the licences: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notebook_window_stays_on_the_app_s_own_pages() {
        let url = |s: &str| tauri::Url::parse(s).unwrap();
        for own in [
            "http://localhost:1420/",
            "http://localhost:1420/#section",
            "tauri://localhost/index.html",
            "http://tauri.localhost/",
            "about:blank",
        ] {
            assert!(stays_in_the_app(&url(own)), "{own}");
        }
        for elsewhere in [
            "https://example.com/",
            "http://example.com/localhost",
            "file:///etc/passwd",
            "data:text/html,<p>hi</p>",
            "mailto:someone@example.com",
            "javascript:alert(1)",
        ] {
            assert!(!stays_in_the_app(&url(elsewhere)), "{elsewhere}");
        }
    }

    #[test]
    fn the_licences_window_shows_the_bundled_index() {
        match licences_url() {
            WebviewUrl::App(path) => assert_eq!(path.to_str(), Some("licenses/index.html")),
            other => panic!("expected an app page, got {other:?}"),
        }
        assert_eq!(LICENCES_SIZE, (720.0, 640.0));
        let index = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../public")
            .join(LICENCES_PAGE);
        assert!(index.exists(), "{} is missing", index.display());
    }

    #[test]
    fn opened_files_become_paths() {
        let urls: Vec<tauri::Url> = [
            "file:///Users/ana/Calculus%20notes.macnb",
            "file:///tmp/lab.ipynb",
            "https://example.com/remote.macnb",
        ]
        .iter()
        .map(|s| tauri::Url::parse(s).unwrap())
        .collect();
        assert_eq!(
            opened_paths(&urls),
            vec!["/Users/ana/Calculus notes.macnb", "/tmp/lab.ipynb"]
        );
    }

    #[test]
    fn outside_links_leave_for_the_browser() {
        let url = |s: &str| tauri::Url::parse(s).unwrap();
        assert!(is_outside_the_app(&url(
            "https://docs.rs/crate/serde/1.0.0/source/"
        )));
        assert!(is_outside_the_app(&url(
            "http://github.com/servo/rust-cssparser"
        )));
        assert!(!is_outside_the_app(&url(
            "tauri://localhost/licenses/index.html#rust"
        )));
        assert!(!is_outside_the_app(&url(
            "http://tauri.localhost/licenses/index.html"
        )));
        assert!(!is_outside_the_app(&url(
            "http://localhost:1420/licenses/index.html"
        )));
    }
}
