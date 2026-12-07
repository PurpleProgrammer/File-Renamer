//! File Renamer desktop app: a thin layer between the interface and the core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod shell;

use file_renamer_core::checksum::{self, Algo, Check, Sum};
use file_renamer_core::engine::{self, Item, Mode, Plan, Request};
use file_renamer_core::history::{self, Action, ApplyReport, Entry, OnConflict, UndoReport};
use file_renamer_core::provider::{CachedHttp, Episode, Source, UreqHttp};
use file_renamer_core::settings::{self, Settings};
use file_renamer_core::watch::{self, Pass, Watcher};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::async_runtime::spawn_blocking;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindowBuilder, WindowEvent, Wry};

type Http = Arc<CachedHttp<UreqHttp>>;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn expand(paths: Vec<PathBuf>, recursive: bool, mode: Mode) -> Result<Vec<PathBuf>, String> {
    blocking(move || engine::expand_paths(&paths, recursive, mode)).await
}

#[tauri::command]
async fn preview(mut request: Request, http: State<'_, Http>) -> Result<Plan, String> {
    let http = http.inner().clone();
    blocking(move || {
        if request.api_key.as_deref().is_none_or(str::is_empty) {
            let key = settings::load().tmdb_key;
            request.api_key = (!key.is_empty()).then_some(key);
        }
        engine::plan(&request, http.as_ref()).map_err(|e| e.to_string())
    })
    .await?
}

/// Every episode of a series, for assigning one to a file by hand.
#[tauri::command]
async fn episodes(
    source: Source,
    language: String,
    id: u64,
    http: State<'_, Http>,
) -> Result<Vec<Episode>, String> {
    let http = http.inner().clone();
    blocking(move || {
        let key = Some(settings::load().tmdb_key).filter(|key| !key.is_empty());
        engine::episode_list(source, &language, key, id, http.as_ref()).map_err(|e| e.to_string())
    })
    .await?
}

#[tauri::command]
async fn apply(
    items: Vec<Item>,
    action: Action,
    on_conflict: OnConflict,
    handled: State<'_, Handled>,
) -> Result<ApplyReport, String> {
    let report = blocking(move || {
        let without_trash = settings::load().replace_without_trash;
        history::apply(&items, action, on_conflict, without_trash)
    })
    .await?;
    // A copy or link leaves the original where it is. In a watched folder it
    // would go on waiting for the user, who has just dealt with it.
    if let Ok(mut handled) = handled.lock() {
        handled.extend(report.done.iter().map(|change| change.from.clone()));
    }
    Ok(report)
}

#[tauri::command]
fn history_list() -> Vec<Entry> {
    let mut entries = history::load();
    entries.reverse();
    entries
}

#[tauri::command]
async fn history_undo(id: Option<String>) -> Result<UndoReport, String> {
    blocking(move || history::undo(id.as_deref()).map_err(|e| e.to_string())).await?
}

#[tauri::command]
async fn checksum_compute(files: Vec<PathBuf>, algo: Algo) -> Result<Vec<Sum>, String> {
    blocking(move || checksum::compute_all(&files, algo)).await
}

#[tauri::command]
async fn checksum_create(
    files: Vec<PathBuf>,
    algo: Algo,
    output: PathBuf,
) -> Result<Vec<Sum>, String> {
    blocking(move || checksum::create(&files, algo, &output).map_err(|e| e.to_string())).await?
}

#[tauri::command]
async fn checksum_verify(file: PathBuf) -> Result<Vec<Check>, String> {
    blocking(move || checksum::verify(&file).map_err(|e| e.to_string())).await?
}

#[tauri::command]
fn settings_get() -> Settings {
    settings::load()
}

#[tauri::command]
fn settings_set(settings: Settings, http: State<'_, Http>, app: AppHandle) -> Result<(), String> {
    // A new key or language changes what the source answers.
    http.clear();
    settings::save(&settings).map_err(|e| e.to_string())?;
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_visible(settings.background);
    }
    Ok(())
}

const TRAY: &str = "main";

/// The entries of the menu at the icon beside the clock.
struct TrayItems {
    open: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

/// The interface knows the user's language; it names the entries.
#[tauri::command]
fn tray_labels(open: String, quit: String, items: State<'_, TrayItems>) {
    let _ = items.open.set_text(open);
    let _ = items.quit.set_text(quit);
}

/// Brings the window back from beside the clock.
fn reveal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn build_tray(app: &AppHandle, visible: bool) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open File Renamer", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("File Renamer")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => reveal(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                reveal(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?.set_visible(visible)?;
    app.manage(TrayItems { open, quit });
    Ok(())
}

#[tauri::command]
fn autostart_get() -> Option<bool> {
    shell::autostart()
}

#[tauri::command]
async fn autostart_set(enabled: bool) -> Result<(), String> {
    blocking(move || shell::set_autostart(enabled)).await?
}

/// The files and folders among the arguments a program was started with.
fn paths_among(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<PathBuf> {
    args.skip(1)
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    home: PathBuf,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: file_renamer_core::VERSION,
        home: history::home(),
    }
}

/// Files and folders the app was started with, as the Explorer menu does.
#[tauri::command]
fn startup_paths() -> Vec<PathBuf> {
    paths_among(std::env::args_os())
}

#[tauri::command]
fn context_menu_get() -> Option<bool> {
    shell::context_menu()
}

#[tauri::command]
async fn context_menu_set(enabled: bool, label: String) -> Result<(), String> {
    blocking(move || shell::set_context_menu(enabled, &label)).await?
}

/// What the last look at each watched folder did.
type Watching = Arc<Mutex<Vec<Pass>>>;

/// Files the user has renamed, copied or linked by hand since the last look.
type Handled = Arc<Mutex<Vec<PathBuf>>>;

/// Seconds between two looks at the watched folders. A file is taken up once
/// it has not changed from one look to the next.
const WATCH_SECONDS: u64 = 30;

#[tauri::command]
fn watch_status(watching: State<'_, Watching>) -> Vec<Pass> {
    watching.lock().map(|w| w.clone()).unwrap_or_default()
}

/// Looks through the watched folders for as long as the app runs.
fn watch_folders(app: AppHandle, watching: Watching, handled: Handled) {
    std::thread::spawn(move || {
        // Not the remembering one: a series gets new episodes over the days.
        let http = UreqHttp::default();
        let mut claim = None;
        let mut watcher: Option<Watcher> = None;
        let mut pause = Duration::from_secs(3);
        loop {
            std::thread::sleep(pause);
            pause = Duration::from_secs(WATCH_SECONDS);
            let settings = settings::load();
            let watches: Vec<_> = settings.watches.iter().filter(|w| w.enabled).collect();
            if watches.is_empty() {
                claim = None;
                if let Ok(mut handled) = handled.lock() {
                    handled.clear();
                }
                continue;
            }
            if claim.is_none() {
                // Another File Renamer is watching; it may end, so ask again.
                claim = watch::claim();
                if claim.is_none() {
                    continue;
                }
            }
            let watcher = watcher.get_or_insert_with(Watcher::load);
            let by_hand = handled.lock().map(|mut h| std::mem::take(&mut *h));
            for path in by_hand.unwrap_or_default() {
                watcher.handled(&path);
            }
            let passes: Vec<Pass> = watches
                .iter()
                .map(|watch| watcher.pass(watch, &settings, &http))
                .collect();
            if let Ok(mut last) = watching.lock() {
                *last = passes.clone();
            }
            let _ = app.emit("watch", &passes);
        }
    });
}

fn main() {
    let watching = Watching::default();
    let watching_thread = watching.clone();
    let handled = Handled::default();
    let handled_thread = handled.clone();
    tauri::Builder::default()
        // Started a second time, the app that runs already comes to the
        // front and takes over what the second one was given.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            reveal(app);
            let paths = paths_among(args.into_iter().map(Into::into));
            if !paths.is_empty() {
                let _ = app.emit("open-paths", paths);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if settings::load().background {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .manage::<Http>(Arc::new(CachedHttp::new(UreqHttp::default())))
        .manage::<Watching>(watching)
        .manage::<Handled>(handled)
        .invoke_handler(tauri::generate_handler![
            expand,
            preview,
            apply,
            history_list,
            history_undo,
            checksum_compute,
            checksum_create,
            checksum_verify,
            settings_get,
            settings_set,
            app_info,
            startup_paths,
            context_menu_get,
            context_menu_set,
            watch_status,
            episodes,
            tray_labels,
            autostart_get,
            autostart_set
        ])
        .setup(|app| {
            // The window is built here so that a portable copy can keep the
            // browser data in its own folder as well.
            let config = app
                .config()
                .app
                .windows
                .first()
                .cloned()
                .ok_or("no window in tauri.conf.json")?;
            let mut window = WebviewWindowBuilder::from_config(app.handle(), &config)?;
            if let Some(data) = history::portable_home() {
                window = window.data_directory(data.join("webview"));
            }
            let background = settings::load().background;
            let hidden = background && std::env::args().any(|arg| arg == shell::HIDDEN);
            window.visible(!hidden).build()?;
            build_tray(app.handle(), background)?;
            watch_folders(app.handle().clone(), watching_thread, handled_thread);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("File Renamer could not start");
}
