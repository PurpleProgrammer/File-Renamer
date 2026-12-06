//! File Renamer desktop app: a thin layer between the interface and the core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod shell;

use file_renamer_core::checksum::{self, Algo, Check, Sum};
use file_renamer_core::engine::{self, Item, Mode, Plan, Request};
use file_renamer_core::history::{self, Action, ApplyReport, Entry, OnConflict, UndoReport};
use file_renamer_core::provider::{CachedHttp, UreqHttp};
use file_renamer_core::settings::{self, Settings};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::async_runtime::spawn_blocking;
use tauri::{State, WebviewWindowBuilder};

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

#[tauri::command]
async fn apply(
    items: Vec<Item>,
    action: Action,
    on_conflict: OnConflict,
) -> Result<ApplyReport, String> {
    blocking(move || history::apply(&items, action, on_conflict)).await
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
fn settings_set(settings: Settings, http: State<'_, Http>) -> Result<(), String> {
    // A new key or language changes what the source answers.
    http.clear();
    settings::save(&settings).map_err(|e| e.to_string())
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
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect()
}

#[tauri::command]
fn context_menu_get() -> Option<bool> {
    shell::context_menu()
}

#[tauri::command]
async fn context_menu_set(enabled: bool, label: String) -> Result<(), String> {
    blocking(move || shell::set_context_menu(enabled, &label)).await?
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage::<Http>(Arc::new(CachedHttp::new(UreqHttp::default())))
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
            context_menu_set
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
            window.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("File Renamer could not start");
}
