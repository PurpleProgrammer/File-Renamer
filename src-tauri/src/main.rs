//! File Renamer desktop app: a thin layer between the interface and the core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod shell;

use file_renamer_core::archive;
use file_renamer_core::checksum::{self, Algo, Check, Sum};
use file_renamer_core::crash;
use file_renamer_core::engine::{self, Item, Mode, Plan, Request};
use file_renamer_core::history::{self, Action, ApplyReport, Entry, OnConflict, UndoReport};
use file_renamer_core::provider::{CachedHttp, Episode, Http as _, Source, UreqHttp};
use file_renamer_core::releases;
use file_renamer_core::settings::{self, Settings};
use file_renamer_core::subtitles;
use file_renamer_core::track_presets::{self, Preset};
use file_renamer_core::tracks::{self, Outcome, Tools, Track, Wanted};
use file_renamer_core::watch::{self, Pass, Watcher};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::async_runtime::spawn_blocking;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindowBuilder, WindowEvent, Wry};
use tauri_plugin_updater::UpdaterExt;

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
        let saved = settings::load();
        if request.api_key.as_deref().is_none_or(str::is_empty) {
            request.api_key = saved.source_key(request.source);
            request.tvdb_pin = saved.subscriber_pin();
        }
        let key = saved.acoustid_key;
        request.acoustid_key = (!key.is_empty()).then_some(key);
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
        let saved = settings::load();
        let (key, pin) = (saved.source_key(source), saved.subscriber_pin());
        engine::episode_list(source, &language, key, pin, id, http.as_ref())
            .map_err(|e| e.to_string())
    })
    .await?
}

/// Saves an episode list; the ending of the file name chooses the format.
#[tauri::command]
async fn episodes_export(
    path: PathBuf,
    series: String,
    episodes: Vec<Episode>,
) -> Result<(), String> {
    blocking(move || file_renamer_core::episodes::export(&path, &series, &episodes)).await?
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

/// The login at OpenSubtitles, kept while the access data stay the same.
#[derive(Default)]
struct SubtitleSession(Mutex<(String, subtitles::Session)>);

/// The account from the settings and a session that is logged in where it can be.
fn subtitle_access(
    net: &dyn subtitles::Net,
    kept: &SubtitleSession,
) -> Result<(subtitles::Account, subtitles::Session), String> {
    let account = settings::load().subtitle_account();
    let mark = format!("{}\n{}\n{}", account.key, account.user, account.password);
    let mut kept = kept.0.lock().map_err(|e| e.to_string())?;
    if kept.0 != mark {
        *kept = (mark, subtitles::Session::default());
    }
    kept.1.open(net, &account)?;
    Ok((account, kept.1.clone()))
}

/// The videos among the given files and folders.
#[tauri::command]
async fn subtitles_find(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    blocking(move || subtitles::videos(&paths, true)).await
}

/// What OpenSubtitles offers for a video in the wanted languages, best first.
#[tauri::command]
async fn subtitle_search(
    path: PathBuf,
    kept: State<'_, Arc<SubtitleSession>>,
) -> Result<Vec<subtitles::Found>, String> {
    let kept = kept.inner().clone();
    blocking(move || {
        let net = subtitles::UreqNet::default();
        let (account, session) = subtitle_access(&net, &kept)?;
        let wanted = settings::load().wanted_subtitles();
        subtitles::search(&net, &account, &session, &path, &wanted)
    })
    .await?
}

/// Fetches one subtitle and saves it beside the video.
#[tauri::command]
async fn subtitle_download(
    path: PathBuf,
    found: subtitles::Found,
    kept: State<'_, Arc<SubtitleSession>>,
) -> Result<subtitles::Saved, String> {
    let kept = kept.inner().clone();
    blocking(move || {
        let net = subtitles::UreqNet::default();
        let (account, session) = subtitle_access(&net, &kept)?;
        subtitles::download(&net, &account, &session, &path, &found)
    })
    .await?
}

/// The archives among the given files and folders.
#[tauri::command]
async fn archives_find(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    blocking(move || archive::find(&paths, true)).await
}

/// Unpacks one archive. With `remove`, a completely unpacked archive goes to
/// the recycle bin; the second value says whether that happened.
#[tauri::command]
async fn archive_extract(
    path: PathBuf,
    output: Option<PathBuf>,
    password: Option<String>,
    remove: bool,
) -> Result<(archive::Outcome, bool), String> {
    blocking(move || {
        let outcome = archive::extract(&path, output.as_deref(), password.as_deref())?;
        let removed = remove && outcome.skipped.is_empty() && archive::remove(&path).is_ok();
        Ok((outcome, removed))
    })
    .await?
}

fn track_tools() -> Result<Tools, String> {
    Tools::find(&settings::load().mkvtoolnix_path).ok_or_else(|| "no_mkvtoolnix".to_string())
}

/// Where MKVToolNix was found and its version; `None` when it is missing.
#[tauri::command]
async fn tracks_tools() -> Result<Option<(PathBuf, String)>, String> {
    blocking(|| {
        track_tools().ok().map(|tools| {
            let folder = tools
                .mkvmerge
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default();
            (folder, tools.version().unwrap_or_default())
        })
    })
    .await
}

/// The MKV files among the given files and folders.
#[tauri::command]
async fn tracks_find(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    blocking(move || tracks::find(&paths, true)).await
}

#[tauri::command]
async fn tracks_read(path: PathBuf) -> Result<Vec<Track>, String> {
    blocking(move || tracks::read(&track_tools()?, &path)).await?
}

/// What changing the tracks of one file did. `run` is the history entry of
/// the batch: the UI passes it back with the next file of the same batch.
#[derive(Serialize)]
struct TrackDone {
    outcome: Outcome,
    run: Option<String>,
}

fn note_tracks(run: Option<String>, applied: tracks::Applied) -> TrackDone {
    let run = match applied.change {
        Some(change) => history::note_tracks(run.as_deref(), change).ok().or(run),
        None => run,
    };
    TrackDone {
        outcome: applied.outcome,
        run,
    }
}

#[derive(Clone, Serialize)]
struct TrackProgress {
    path: PathBuf,
    percent: u8,
}

/// Brings one file to the layout; reports the percentage as `tracks-progress`
/// while a file is written anew.
#[tauri::command]
async fn tracks_apply(
    app: AppHandle,
    path: PathBuf,
    model: Vec<Track>,
    layout: Vec<Wanted>,
    output: Option<PathBuf>,
    run: Option<String>,
) -> Result<TrackDone, String> {
    blocking(move || {
        let tools = track_tools()?;
        let without_trash = settings::load().replace_without_trash;
        let mut last = None;
        let applied = tracks::apply(
            &tools,
            &path,
            &model,
            &layout,
            output.as_deref(),
            without_trash,
            |percent| {
                if last != Some(percent) {
                    last = Some(percent);
                    let _ = app.emit(
                        "tracks-progress",
                        TrackProgress {
                            path: path.clone(),
                            percent,
                        },
                    );
                }
            },
        )?;
        Ok(note_tracks(run, applied))
    })
    .await?
}

/// How a preset would arrange a file with these tracks, and whether that
/// changes anything and needs the file written anew.
#[derive(Serialize)]
struct PresetPlan {
    #[serde(flatten)]
    plan: track_presets::Plan,
    changes: bool,
    remux: bool,
}

#[tauri::command]
fn tracks_plan(tracks: Vec<Track>, preset: Preset) -> Result<PresetPlan, String> {
    let plan = preset.plan(&tracks)?;
    Ok(PresetPlan {
        changes: tracks::changes(&tracks, &plan.layout),
        remux: tracks::needs_remux(&tracks, &plan.layout),
        plan,
    })
}

/// A preset that does to other files what the layout does to the model.
#[tauri::command]
fn tracks_preset_from(name: String, model: Vec<Track>, layout: Vec<Wanted>) -> Preset {
    Preset::from_layout(&name, &model, &layout)
}

/// Brings one file to the arrangement of a preset; reports progress like `tracks_apply`.
#[tauri::command]
async fn tracks_apply_preset(
    app: AppHandle,
    path: PathBuf,
    preset: Preset,
    output: Option<PathBuf>,
    run: Option<String>,
) -> Result<TrackDone, String> {
    blocking(move || {
        let tools = track_tools()?;
        let without_trash = settings::load().replace_without_trash;
        let mut last = None;
        let applied = tracks::apply_preset(
            &tools,
            &path,
            &preset,
            output.as_deref(),
            without_trash,
            |percent| {
                if last != Some(percent) {
                    last = Some(percent);
                    let _ = app.emit(
                        "tracks-progress",
                        TrackProgress {
                            path: path.clone(),
                            percent,
                        },
                    );
                }
            },
        )?;
        Ok(note_tracks(run, applied))
    })
    .await?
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
    let open = MenuItem::with_id(app, "open", "Open Renovo", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("Renovo")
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

/// The newer version that the last search found, kept until it is installed.
type Pending = Mutex<Option<tauri_plugin_updater::Update>>;

#[derive(Serialize)]
struct UpdateInfo {
    current: String,
    /// The newer version; `None` when this one is the latest.
    version: Option<String>,
    notes: String,
    /// This copy cannot replace itself: a portable folder, or a Linux package
    /// that the system's package manager owns. The user downloads it instead.
    manual: bool,
    /// The newer version is a test version.
    beta: bool,
}

/// The page of the release that the last search with test versions found.
type ReleasePage = Mutex<Option<String>>;

/// Whether the updater can replace the running program.
fn updates_itself() -> bool {
    if history::portable_home().is_some() {
        return false;
    }
    // On Linux only an AppImage is a single file that can be swapped.
    !cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some()
}

/// Asks the release page whether a newer version exists. Nothing is downloaded yet.
/// With test versions switched on in the settings, pre-releases count too.
#[tauri::command]
async fn update_check(
    app: AppHandle,
    pending: State<'_, Pending>,
    page: State<'_, ReleasePage>,
) -> Result<UpdateInfo, String> {
    let mut builder = app.updater_builder();
    let mut release_page = None;
    // For trying an update before it is published. The download is still only
    // accepted with the signature of the key built into the app.
    if let Some(url) = std::env::var("FILE_RENAMER_UPDATE_URL")
        .ok()
        .and_then(|url| url.parse().ok())
    {
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    } else if settings::load().beta_updates {
        let list = blocking(|| UreqHttp::default().get(releases::LIST, None))
            .await?
            .map_err(|e| e.to_string())?;
        let newest = releases::newest(&list, true).ok_or("update_no_release")?;
        let url: tauri::Url = newest.updater_url.parse().map_err(|e| format!("{e}"))?;
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
        release_page = Some(newest.page);
    }
    // A test version is replaced by the full release of the same number, and
    // whoever switches test versions off again keeps theirs until a newer
    // full release comes: the updater only ever goes up.
    let updater = builder.build().map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    let info = UpdateInfo {
        current: file_renamer_core::VERSION.to_string(),
        version: found.as_ref().map(|update| update.version.clone()),
        notes: found
            .as_ref()
            .and_then(|update| update.body.clone())
            .unwrap_or_default(),
        manual: !updates_itself(),
        beta: found
            .as_ref()
            .is_some_and(|update| releases::is_beta(&update.version)),
    };
    if let Ok(mut pending) = pending.lock() {
        *pending = found;
    }
    if let Ok(mut page) = page.lock() {
        *page = release_page;
    }
    Ok(info)
}

#[derive(Clone, Serialize)]
struct UpdateProgress {
    done: u64,
    total: Option<u64>,
}

/// Downloads the version found by [`update_check`], checks its signature,
/// installs it and starts the app again. On Windows the installer ends the app.
#[tauri::command]
async fn update_install(app: AppHandle, pending: State<'_, Pending>) -> Result<(), String> {
    if !updates_itself() {
        return Err("update_manual".into());
    }
    let update = pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.take())
        .ok_or("update_none")?;
    let mut done = 0u64;
    let progress = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress.emit("update-progress", UpdateProgress { done, total });
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

/// Opens the page with the downloads in the browser: the release that the
/// last search found, or else the latest full release.
#[tauri::command]
fn open_releases(page: State<'_, ReleasePage>) -> Result<(), String> {
    let found = page.lock().ok().and_then(|page| page.clone());
    shell::open_url(found.as_deref().unwrap_or(RELEASES))
}

/// The newest crash report the user has not seen yet.
#[tauri::command]
fn crash_pending() -> Option<crash::Report> {
    crash::pending()
}

#[tauri::command]
fn crash_seen(id: String) -> Result<(), String> {
    crash::seen(&id).map_err(|e| e.to_string())
}

/// Opens a new issue on GitHub with the report filled in; the user sends it there.
#[tauri::command]
fn crash_send(title: String, text: String) -> Result<(), String> {
    shell::open_url(&crash::issue_url(&title, &text))
}

/// Version, system and the latest errors of the interface, for reporting a
/// problem when nothing crashed.
#[tauri::command]
fn crash_about() -> String {
    let mut text = crash::about("Renovo app");
    if let Ok(tools) = track_tools() {
        text.push_str(&format!(
            "MKVToolNix: {}\n",
            tools.version().unwrap_or_default()
        ));
    }
    text
}

/// A script error in the window: noted for the next report.
#[tauri::command]
fn ui_error(line: String) {
    let _ = crash::note_ui_error(&line);
}

/// Opens one of the pages the interface points to. Only these, so that the
/// window cannot open anything else.
#[tauri::command]
fn open_link(name: String) -> Result<(), String> {
    let url = match name.as_str() {
        "tmdb" => "https://www.themoviedb.org/settings/api",
        "tvdb" => "https://thetvdb.com",
        "tvdb_key" => "https://www.thetvdb.com/dashboard/account/apikey",
        "acoustid" => "https://acoustid.org/new-application",
        "opensubtitles" => "https://www.opensubtitles.com/en/consumers",
        "mkvtoolnix" => "https://mkvtoolnix.download/downloads.html",
        "project" => "https://github.com/PurpleProgrammer/Renovo",
        _ => return Err("unknown_link".into()),
    };
    shell::open_url(url)
}

const RELEASES: &str = "https://github.com/PurpleProgrammer/Renovo/releases/latest";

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
    crash::install("Renovo app");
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
            autostart_set,
            episodes_export,
            subtitles_find,
            subtitle_search,
            subtitle_download,
            archives_find,
            archive_extract,
            tracks_tools,
            tracks_find,
            tracks_read,
            tracks_apply,
            tracks_plan,
            tracks_preset_from,
            tracks_apply_preset,
            update_check,
            update_install,
            open_releases,
            crash_pending,
            crash_seen,
            crash_send,
            crash_about,
            ui_error,
            open_link
        ])
        .manage(Pending::default())
        .manage(ReleasePage::default())
        .manage(Arc::new(SubtitleSession::default()))
        .plugin(tauri_plugin_updater::Builder::new().build())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_paths_count_as_started_with() {
        let dir = std::env::temp_dir();
        let args = [
            "renovo.exe",
            dir.to_str().unwrap(),
            "--hidden",
            "no/such/file.mkv",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(paths_among(args.into_iter()), vec![dir]);
    }

    #[test]
    fn a_file_that_stayed_as_it_was_keeps_the_batch() {
        let applied = tracks::Applied {
            outcome: Outcome::Unchanged,
            target: PathBuf::from("a.mkv"),
            change: None,
        };
        let done = note_tracks(Some("20261220-1".into()), applied);
        assert_eq!(done.outcome, Outcome::Unchanged);
        assert_eq!(done.run.as_deref(), Some("20261220-1"));
    }

    #[test]
    fn every_command_the_interface_calls_exists() {
        let script = include_str!("../../ui/app.js");
        let source = include_str!("main.rs");
        let handler = source
            .split("generate_handler![")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .unwrap();
        let commands: Vec<&str> = handler.split(',').map(str::trim).collect();
        let mut missing = Vec::new();
        for call in script.split("invoke('").skip(1) {
            let name = call.split('\'').next().unwrap();
            if !commands.contains(&name) && !missing.contains(&name) {
                missing.push(name);
            }
        }
        assert!(missing.is_empty(), "not in generate_handler: {missing:?}");
    }
}
