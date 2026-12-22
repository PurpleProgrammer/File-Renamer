//! `renovo` command line. Also built as `file-renamer`, its name up to
//! version 0.9, so that scripts keep working for now.

use clap::{Args, Parser, Subcommand, ValueEnum};
use file_renamer_core::archive;
use file_renamer_core::checksum::{self, Algo, Verdict};
use file_renamer_core::engine::{self, Group, Item, Mode, Request, Status};
use file_renamer_core::episodes::{self, ListFormat};
use file_renamer_core::history::{self, Action, OnConflict};
use file_renamer_core::provider::{CachedHttp, Lookup, Source, UreqHttp};
use file_renamer_core::rules::{CaseMode, Position, Rule};
use file_renamer_core::settings;
use file_renamer_core::subtitles::{self, Session, UreqNet};
use file_renamer_core::track_presets::{self, Others, Preset, Rule as TrackRule};
use file_renamer_core::tracks::{self, Kind, Outcome, Tools, Track, Wanted};
use file_renamer_core::watch::{self, Watch, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "renovo",
    version,
    about = "Rename movies, series, music, photos and any other files."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Rename files. Shows a preview and asks before changing anything.
    Rename(RenameArgs),
    /// Create or verify checksum files (SFV, MD5, SHA-1, SHA-256).
    #[command(subcommand)]
    Check(CheckCommand),
    /// Watch folders and rename what arrives there. Runs until it is stopped (Ctrl+C).
    Watch(WatchArgs),
    /// Unpack ZIP, 7z and RAR archives. Existing files are never overwritten.
    Extract(ExtractArgs),
    /// Show the episode list of a series, or save it as CSV, JSON, Markdown or text.
    Episodes(EpisodesArgs),
    /// Fetch missing subtitles from OpenSubtitles.com and put them beside the videos.
    Subtitles(SubtitlesArgs),
    /// Reorder, remove or mark the audio and subtitle tracks of many MKV files
    /// at once (needs MKVToolNix). Without changes, lists the tracks.
    Tracks(TracksArgs),
    /// List, save or remove presets for tracks: arrangements by language that
    /// `tracks --preset` applies to files whose tracks may differ.
    #[command(subcommand)]
    Presets(PresetsCommand),
    /// List past renames.
    History,
    /// Take back a rename; without an id, the most recent one.
    Undo { id: Option<String> },
    /// Show or change settings.
    #[command(subcommand)]
    Config(ConfigCommand),
}

#[derive(clap::Args)]
struct SubtitlesArgs {
    /// Videos, or folders that hold videos.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Languages in order of preference, e.g. de,en. Default: the configured ones.
    #[arg(short, long)]
    lang: Option<String>,
    /// Look for videos in subfolders too.
    #[arg(short, long)]
    recursive: bool,
    /// Only show what is on offer; fetch nothing.
    #[arg(long)]
    list: bool,
}

#[derive(clap::Args)]
struct EpisodesArgs {
    /// Name of the series.
    title: String,
    /// Year the series began, to tell namesakes apart.
    #[arg(short, long)]
    year: Option<i32>,
    /// Only this season; 0 means the specials.
    #[arg(short, long)]
    season: Option<u32>,
    /// File to write. Its ending chooses the format: .csv, .json, .md or .txt.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Format when no file is given.
    #[arg(short, long, value_enum, default_value = "text")]
    format: ListArg,
    /// Online source. Default: the configured source for series.
    #[arg(long, value_enum)]
    source: Option<SourceArg>,
    /// Language for titles, e.g. de or en.
    #[arg(long)]
    lang: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ListArg {
    Text,
    Csv,
    Json,
    Markdown,
}

#[derive(clap::Args)]
struct ExtractArgs {
    /// Archives, or folders that hold archives.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Folder to unpack into. Default: the folder each archive is in.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Password for protected archives.
    #[arg(short, long)]
    password: Option<String>,
    /// Look for archives in subfolders too.
    #[arg(short, long)]
    recursive: bool,
    /// Move each archive to the recycle bin once it is completely unpacked.
    #[arg(long)]
    delete: bool,
}

#[derive(clap::Args)]
struct TracksArgs {
    /// MKV files, or folders that hold them. All are to hold the same tracks
    /// as the first; files with other tracks are left alone. With a preset or
    /// rules each file is arranged on its own.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Arrange each file by this saved preset (see `presets list`).
    #[arg(long, value_name = "NAME")]
    preset: Option<String>,
    #[command(flatten)]
    rules: RuleArgs,
    /// New order, as track ids (see the list): the tracks named take the
    /// places they had among themselves, in this order. "2,1" swaps tracks 1 and 2.
    #[arg(long, value_delimiter = ',', value_name = "IDS")]
    order: Vec<u32>,
    /// Remove these tracks.
    #[arg(long, value_delimiter = ',', value_name = "IDS")]
    drop: Vec<u32>,
    /// Mark these tracks as default; other tracks of the same kind lose the mark.
    #[arg(long, value_delimiter = ',', value_name = "IDS")]
    default: Vec<u32>,
    /// Mark these subtitle tracks as forced; the others lose the mark. "none" clears it.
    #[arg(long, value_name = "IDS")]
    forced: Option<String>,
    /// Set a track's language, e.g. 2=de. Can be given several times.
    #[arg(long, value_name = "ID=LANG")]
    lang: Vec<String>,
    /// Set a track's name, e.g. 2=Deutsch; 2= removes it. Can be given several times.
    #[arg(long, value_name = "ID=NAME")]
    name: Vec<String>,
    /// Write the changed files into this folder and keep the originals.
    /// Default: the originals are replaced; the old file goes to the recycle bin.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// On drives without a recycle bin, delete the old file for good.
    #[arg(long)]
    no_trash: bool,
    /// Look in subfolders too.
    #[arg(short, long)]
    recursive: bool,
    /// Do not ask for confirmation.
    #[arg(short, long)]
    yes: bool,
}

/// Rules that arrange tracks by language instead of by position.
#[derive(clap::Args, Default)]
struct RuleArgs {
    /// Audio rules in order, e.g. de+default,en. A rule is LANG[~NAME] with
    /// +default, +forced or +drop; * stands for every language, ~NAME for
    /// part of the track name: *~Kommentar+drop.
    #[arg(long, value_name = "RULES")]
    audio: Option<String>,
    /// Subtitle rules in order, e.g. de~forced+forced,de.
    #[arg(long, value_name = "RULES")]
    subtitles: Option<String>,
    /// What becomes of audio tracks no rule names.
    #[arg(long, value_enum, value_name = "WHAT")]
    other_audio: Option<OthersArg>,
    /// What becomes of subtitle tracks no rule names.
    #[arg(long, value_enum, value_name = "WHAT")]
    other_subtitles: Option<OthersArg>,
}

impl RuleArgs {
    fn given(&self) -> bool {
        self.audio.is_some()
            || self.subtitles.is_some()
            || self.other_audio.is_some()
            || self.other_subtitles.is_some()
    }

    /// `preset` with what these arguments change.
    fn apply_to(&self, mut preset: Preset) -> Result<Preset, String> {
        if let Some(text) = &self.audio {
            preset.audio = TrackRule::parse_list(text)?;
        }
        if let Some(text) = &self.subtitles {
            preset.subtitles = TrackRule::parse_list(text)?;
        }
        if let Some(others) = self.other_audio {
            preset.other_audio = others.into();
        }
        if let Some(others) = self.other_subtitles {
            preset.other_subtitles = others.into();
        }
        Ok(preset)
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum OthersArg {
    Keep,
    Drop,
}

impl From<OthersArg> for Others {
    fn from(arg: OthersArg) -> Others {
        match arg {
            OthersArg::Keep => Others::Keep,
            OthersArg::Drop => Others::Drop,
        }
    }
}

#[derive(Subcommand)]
enum PresetsCommand {
    /// Show the saved presets.
    List,
    /// Save a preset, or change the rules of one that exists, e.g.
    /// `presets save "Deutsch zuerst" --audio de+default,en --subtitles de~forced+forced,de --other-subtitles drop`.
    Save {
        name: String,
        #[command(flatten)]
        rules: RuleArgs,
    },
    /// Remove a preset.
    Remove { name: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Movie,
    Series,
    Music,
    Photo,
    General,
}

#[derive(Clone, Copy, ValueEnum)]
enum SourceArg {
    Tmdb,
    Tvmaze,
    Tvdb,
}

impl From<SourceArg> for Source {
    fn from(arg: SourceArg) -> Self {
        match arg {
            SourceArg::Tmdb => Source::Tmdb,
            SourceArg::Tvmaze => Source::Tvmaze,
            SourceArg::Tvdb => Source::Tvdb,
        }
    }
}

/// The key for a source and the PIN for TheTVDB: from the environment, then
/// from the settings.
fn access(source: Source, saved: &settings::Settings) -> (Option<String>, Option<String>) {
    let given = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let key = match source {
        Source::Tmdb => given("TMDB_API_KEY"),
        Source::Tvdb => given("TVDB_API_KEY"),
        Source::Tvmaze => None,
    };
    (
        key.or_else(|| saved.source_key(source)),
        given("TVDB_PIN").or_else(|| saved.subscriber_pin()),
    )
}

#[derive(Clone, Copy, ValueEnum)]
enum ActionArg {
    Move,
    Copy,
    Hardlink,
    Symlink,
    Test,
}

#[derive(Clone, Copy, ValueEnum)]
enum ConflictArg {
    Skip,
    Overwrite,
    Index,
}

#[derive(Clone, Copy, ValueEnum)]
enum CaseArg {
    Lower,
    Upper,
    Title,
    Sentence,
}

#[derive(Clone, Copy, ValueEnum)]
enum AlgoArg {
    Sfv,
    Md5,
    Sha1,
    Sha256,
}

#[derive(Args)]
struct WatchArgs {
    /// Folder to watch. Without one: the folders set up in the app.
    folder: Option<PathBuf>,
    /// What kind of files arrive there.
    #[arg(short, long, value_enum, default_value = "movie")]
    mode: ModeArg,
    /// Target folder. Default: files stay where they are.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// What to do with the files.
    #[arg(short, long, value_enum, default_value = "move")]
    action: ActionArg,
    /// Seconds between two looks at the folder. A file is taken up once it
    /// has not changed from one look to the next.
    #[arg(long, default_value_t = 30)]
    interval: u64,
    /// Unpack archives (ZIP, 7z, RAR) that arrive in the folder.
    #[arg(long)]
    unpack: bool,
}

#[derive(Args)]
struct RenameArgs {
    /// Files or folders.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// What kind of files these are.
    #[arg(short, long, value_enum, default_value = "general")]
    mode: ModeArg,
    // The example avoids the placeholder for the title: clap turns its
    // spelling into a line break wherever it occurs in a help text.
    /// Name template, e.g. "{artist}/{album}/{track:02} {title}". The README lists all placeholders.
    #[arg(short, long)]
    format: Option<String>,
    /// Online source. Default: TMDb for movies, the configured source for series.
    #[arg(long, value_enum)]
    source: Option<SourceArg>,
    /// Language for titles, e.g. de or en.
    #[arg(long)]
    lang: Option<String>,
    /// Search for this title instead of the one in the file names.
    #[arg(short, long)]
    query: Option<String>,
    /// Take the film or series with this id at the source, for all files.
    /// The preview lists the ids when a match is uncertain.
    #[arg(long)]
    id: Option<u64>,
    /// Rename uncertain matches too, with the best guess.
    #[arg(long)]
    accept_unsure: bool,
    /// Target folder. Default: files stay where they are.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// What to do with the files.
    #[arg(short, long, value_enum)]
    action: Option<ActionArg>,
    /// What to do when the new name is taken.
    #[arg(long, value_enum)]
    conflict: Option<ConflictArg>,
    /// With `--conflict overwrite`: replace files on drives without a recycle
    /// bin too (network shares, memory sticks). They are deleted for good.
    #[arg(long)]
    no_trash: bool,
    /// Include subfolders.
    #[arg(short, long)]
    recursive: bool,
    /// Do not ask for confirmation.
    #[arg(short, long)]
    yes: bool,
    /// Print the preview as JSON and change nothing.
    #[arg(long)]
    json: bool,
    /// Replace text: FIND=WITH. Can be given several times.
    #[arg(long, value_name = "FIND=WITH")]
    replace: Vec<String>,
    /// Replace with a regular expression: PATTERN=WITH ($1 refers to groups).
    #[arg(long, value_name = "PATTERN=WITH")]
    regex: Vec<String>,
    /// Change upper and lower case.
    #[arg(long, value_enum)]
    case: Option<CaseArg>,
    /// Add a running number; optionally START (default 1).
    #[arg(long, value_name = "START", num_args = 0..=1, default_missing_value = "1")]
    number: Option<i64>,
    /// Put the running number in front instead of at the end.
    #[arg(long)]
    number_first: bool,
    /// Rules as a JSON file (same format the app uses).
    #[arg(long)]
    rules: Option<PathBuf>,
}

#[derive(Subcommand)]
enum CheckCommand {
    /// Write a checksum file for files or folders.
    Create {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(short, long, value_enum, default_value = "sfv")]
        algo: AlgoArg,
        /// Checksum file to write. Default: checksums.<format> in the current folder.
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(short, long)]
        recursive: bool,
    },
    /// Verify the files listed in a checksum file.
    Verify { file: PathBuf },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Show settings and where they are stored.
    Show,
    /// Set a value: tmdb-key, language, series-source, acoustid-key, opensubtitles-key,
    /// opensubtitles-user, opensubtitles-password, subtitle-languages, mkvtoolnix-path.
    Set { key: String, value: String },
}

/// Started under the old name: say once per call that it changed.
fn old_name_note() {
    let called = std::env::args_os()
        .next()
        .map(PathBuf::from)
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()));
    if called.as_deref() == Some("file-renamer") {
        eprintln!(
            "Note: file-renamer is now called renovo. The old name still works for now, \
             but will go away in a later version."
        );
    }
}

fn main() -> ExitCode {
    file_renamer_core::crash::install("Renovo command line");
    old_name_note();
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("Error: {message}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Command::Rename(args) => rename(args),
        Command::Watch(args) => watch(args),
        Command::Check(cmd) => check(cmd),
        Command::Extract(args) => extract(args),
        Command::Episodes(args) => episode_list(args),
        Command::Subtitles(args) => fetch_subtitles(args),
        Command::Tracks(args) => change_tracks(args),
        Command::Presets(cmd) => presets(cmd),
        Command::History => {
            let entries = history::load();
            if entries.is_empty() {
                println!("Nothing recorded yet.");
            }
            for e in entries.iter().rev() {
                let state = if e.undone { "undone" } else { "active" };
                println!(
                    "{}  {}  {:?}  {} files  {}",
                    e.id,
                    e.time,
                    e.action,
                    e.changes.len(),
                    state
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Undo { id } => {
            let report =
                history::undo(id.as_deref()).map_err(|e| match e.to_string().as_str() {
                    "nothing_to_undo" => "There is nothing to undo.".to_string(),
                    "already_undone" => "This was already undone.".to_string(),
                    other => other.to_string(),
                })?;
            println!("Restored {} files from {}.", report.restored, report.id);
            for f in &report.failed {
                eprintln!("Could not restore {}: {}", f.path.display(), f.reason);
            }
            for path in &report.lost {
                println!(
                    "The file that was replaced was deleted for good: {}",
                    path.display()
                );
            }
            for path in &report.in_trash {
                println!(
                    "The file that was replaced is in the recycle bin: {}",
                    path.display()
                );
            }
            Ok(if report.failed.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        Command::Config(cmd) => config(cmd),
    }
}

fn split_pair(text: &str) -> Result<(String, String), String> {
    text.split_once('=')
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .ok_or_else(|| format!("'{text}' needs the form FIND=WITH"))
}

fn mode_of(arg: ModeArg) -> Mode {
    match arg {
        ModeArg::Movie => Mode::Movie,
        ModeArg::Series => Mode::Series,
        ModeArg::Music => Mode::Music,
        ModeArg::Photo => Mode::Photo,
        ModeArg::General => Mode::General,
    }
}

fn action_of(arg: ActionArg) -> Action {
    match arg {
        ActionArg::Move => Action::Move,
        ActionArg::Copy => Action::Copy,
        ActionArg::Hardlink => Action::Hardlink,
        ActionArg::Symlink => Action::Symlink,
        ActionArg::Test => Action::Test,
    }
}

fn watch(args: WatchArgs) -> Result<ExitCode, String> {
    let given = match args.folder {
        Some(folder) => {
            let mode = mode_of(args.mode);
            if mode == Mode::General {
                return Err("Watching needs a mode: movie, series, music or photo.".into());
            }
            let action = action_of(args.action);
            if action == Action::Test {
                return Err("A watched folder cannot be a test run.".into());
            }
            let folder = absolute(&[folder]).remove(0);
            if !folder.is_dir() {
                return Err(format!("{} is not a folder.", folder.display()));
            }
            Some(Watch {
                folder,
                mode,
                output: args.output.map(|o| absolute(&[o]).remove(0)),
                action,
                enabled: true,
                unpack: args.unpack,
            })
        }
        None => None,
    };
    let Some(_claim) = watch::claim() else {
        return Err(
            "The folders are being watched already, by the app or another command line.".into(),
        );
    };
    let http = UreqHttp::default();
    let mut watcher = Watcher::load();
    // What was said already, so that each look does not repeat it.
    let mut said: HashSet<(PathBuf, String)> = HashSet::new();
    let mut started = false;
    loop {
        let mut saved = settings::load();
        if let Ok(key) = std::env::var("TMDB_API_KEY") {
            if !key.is_empty() {
                saved.tmdb_key = key;
            }
        }
        let watches: Vec<Watch> = match &given {
            Some(watch) => vec![watch.clone()],
            None => saved
                .watches
                .iter()
                .filter(|w| w.enabled)
                .cloned()
                .collect(),
        };
        if watches.is_empty() {
            return Err(
                "No folders to watch. Name one, or set them up in the app's settings.".into(),
            );
        }
        if !started {
            for watch in &watches {
                println!("Watching {}", watch.folder.display());
            }
            started = true;
        }
        for watch in &watches {
            let pass = watcher.pass(watch, &saved, &http);
            if pass.unpacked > 0 {
                println!("  Unpacked {} files from archives.", pass.unpacked);
            }
            for waiting in &pass.archives {
                if said.insert((waiting.path.clone(), waiting.reason.clone())) {
                    println!(
                        "  Not unpacked: {} ({})",
                        name(&waiting.path),
                        explain_archive(&waiting.reason)
                    );
                }
            }
            for change in &pass.done {
                println!(
                    "  {}
    -> {}",
                    name(&change.from),
                    change.to.display()
                );
            }
            if let Some(id) = &pass.history_id {
                println!("  Take it back with: renovo undo {id}");
            }
            for waiting in &pass.waiting {
                if said.insert((waiting.path.clone(), waiting.reason.clone())) {
                    let reason = match waiting.reason.as_str() {
                        "unsure" => "uncertain match; choose it in the app or with `renovo rename`"
                            .to_string(),
                        other => explain(other),
                    };
                    println!(
                        "  {}
    left as it is: {reason}",
                        waiting.path.display()
                    );
                }
            }
            let trouble = (watch.folder.clone(), pass.error.clone());
            if !pass.error.is_empty() && said.insert(trouble) {
                let reason = match pass.error.as_str() {
                    "folder_missing" => "the folder is not there".to_string(),
                    other => explain(other),
                };
                eprintln!("  {}: {reason}", watch.folder.display());
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(args.interval.max(1)));
    }
}

fn rename(args: RenameArgs) -> Result<ExitCode, String> {
    let saved = settings::load();
    let mode = mode_of(args.mode);
    let mode_key = format!("{mode:?}").to_lowercase();

    let mut rules: Vec<Rule> = match &args.rules {
        Some(path) => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
        }
        None => Vec::new(),
    };
    for pair in &args.replace {
        let (find, with) = split_pair(pair)?;
        rules.push(Rule::Replace {
            find,
            with,
            regex: false,
            case_sensitive: false,
        });
    }
    for pair in &args.regex {
        let (find, with) = split_pair(pair)?;
        rules.push(Rule::Replace {
            find,
            with,
            regex: true,
            case_sensitive: false,
        });
    }
    if let Some(case) = args.case {
        rules.push(Rule::Case {
            mode: match case {
                CaseArg::Lower => CaseMode::Lower,
                CaseArg::Upper => CaseMode::Upper,
                CaseArg::Title => CaseMode::Title,
                CaseArg::Sentence => CaseMode::Sentence,
            },
        });
    }
    if let Some(start) = args.number {
        rules.push(Rule::Number {
            start,
            step: 1,
            pad: 2,
            position: if args.number_first {
                Position::Start
            } else {
                Position::End
            },
            separator: " ".into(),
        });
    }

    let files = engine::expand_paths(&absolute(&args.paths), args.recursive, mode);
    if files.is_empty() {
        return Err("No matching files found.".into());
    }
    let source = match args.source {
        Some(arg) => arg.into(),
        None if mode == Mode::Series => saved.series_source,
        None => Source::Tmdb,
    };
    let (api_key, tvdb_pin) = access(source, &saved);
    let request = Request {
        mode,
        files,
        template: args
            .format
            .or_else(|| saved.templates.get(&mode_key).cloned()),
        rules,
        output: args.output.map(|o| absolute(&[o]).remove(0)),
        source,
        language: args.lang.unwrap_or(saved.language),
        api_key,
        tvdb_pin,
        query: args.query,
        id: args.id,
        picks: Default::default(),
        trust: args.accept_unsure,
        episodes: Default::default(),
        acoustid_key: Some(saved.acoustid_key).filter(|k| !k.is_empty()),
    };
    let plan =
        engine::plan(&request, &CachedHttp::new(UreqHttp::default())).map_err(|e| e.to_string())?;
    let items = plan.items;

    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
        return Ok(ExitCode::SUCCESS);
    }
    print_preview(&items);
    print_unsure(&plan.groups, &items);
    print_missing(&plan.groups);

    let action = args.action.map_or(saved.action, action_of);
    let on_conflict = match args.conflict {
        Some(ConflictArg::Skip) => OnConflict::Skip,
        Some(ConflictArg::Overwrite) => OnConflict::Overwrite,
        Some(ConflictArg::Index) => OnConflict::Index,
        None => saved.on_conflict,
    };
    let ready = items
        .iter()
        .filter(|i| {
            i.status == Status::Ok
                || (i.status == Status::Conflict && on_conflict != OnConflict::Skip)
        })
        .count();
    if ready == 0 {
        println!("\nNothing to rename.");
        return Ok(ExitCode::from(1));
    }
    if action == Action::Test {
        println!("\nTest run: nothing was changed.");
        return Ok(ExitCode::SUCCESS);
    }
    if !args.yes {
        eprint!("\n{action:?} {ready} files? [y/N] ");
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "j" | "ja"
        ) {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let without_trash = args.no_trash || saved.replace_without_trash;
    let report = history::apply(&items, action, on_conflict, without_trash);
    println!(
        "\nDone: {} renamed, {} skipped, {} failed.",
        report.done.len(),
        report.skipped.len(),
        report.failed.len()
    );
    for f in &report.failed {
        let reason = match f.reason.as_str() {
            "no_trash" => explain("no_trash"),
            other => other.to_string(),
        };
        eprintln!("Failed {}: {reason}", f.path.display());
    }
    if let Some(id) = &report.history_id {
        println!("Take it back with: renovo undo {id}");
    }
    Ok(if report.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn absolute(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
        .collect()
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn explain(detail: &str) -> String {
    let (code, rest) = detail.split_once(':').unwrap_or((detail, ""));
    match code {
        "missing_api_key" => {
            "TMDb key missing. Set it with: renovo config set tmdb-key <KEY>".into()
        }
        "api_key_rejected" => "TMDb rejected the key".into(),
        "missing_tvdb_key" => {
            "TheTVDB key missing. Set it with: renovo config set tvdb-key <KEY>".into()
        }
        "tvdb_key_rejected" => {
            "TheTVDB rejected the key or the PIN. Set the PIN with: renovo config set tvdb-pin <PIN>"
                .into()
        }
        "offline" => "the online source could not be reached".into(),
        "rate_limited" => "the online source asks to slow down; try again in a minute".into(),
        "no_match" => "no match found; try --query".into(),
        "no_episode" => "the series has no such episode".into(),
        "specials_need_tmdb" => {
            "TVmaze does not number specials (season 0); try --source tmdb".into()
        }
        "no_episode_number" => "no season and episode in the file name".into(),
        "movies_need_tmdb" => "movies need --source tmdb".into(),
        "missing_values" => format!("no value for: {rest}"),
        "no_tags" => "the file has no tags; with an AcoustID key it is recognised by its sound (renovo config set acoustid-key <KEY>)".into(),
        "not_recognised" => "the file has no tags, and AcoustID does not know its sound".into(),
        "acoustid_key_rejected" => "AcoustID rejected the request; check the key".into(),
        "unreadable" => "the file could not be read".into(),
        "no_date" => "no date found".into(),
        "empty_name" => "the new name would be empty".into(),
        "target_exists" => "a file with the new name already exists".into(),
        "no_trash" => "the drive has no recycle bin, so the existing file was not replaced (--no-trash replaces it for good)".into(),
        "duplicate_target" => "several files would get this name".into(),
        "video_conflict" => "the new name of its video is taken".into(),
        "unsure" => "uncertain match, see below".into(),
        "not_found" => "the source has nothing with this id".into(),
        other => other.to_string(),
    }
}

fn print_preview(items: &[Item]) {
    for item in items {
        let old = name(&item.source);
        match (item.status, &item.target) {
            (Status::Ok, Some(t)) => println!("  {old}\n    -> {}", shown(item, t)),
            (Status::Unchanged, _) => println!("  {old}\n    =  already has this name"),
            (Status::Unsure, Some(t)) => {
                println!(
                    "  {old}
    ?  {} ({})",
                    shown(item, t),
                    explain(&item.detail)
                )
            }
            (Status::Conflict, Some(t)) => {
                println!(
                    "  {old}\n    !  {} ({})",
                    shown(item, t),
                    explain(&item.detail)
                )
            }
            _ => println!("  {old}\n    ?  {}", explain(&item.detail)),
        }
    }
}

/// Lists what else an uncertain match could be, with the ids to choose by.
/// Names the broadcast episodes that the files of a season leave out.
fn print_missing(groups: &[Group]) {
    const SHOWN: usize = 30;
    for group in groups.iter().filter(|g| !g.missing.is_empty()) {
        let name = group
            .choices
            .iter()
            .find(|c| Some(c.id) == group.chosen)
            .map_or(group.title.as_str(), |c| c.title.as_str());
        let mut codes: Vec<String> = group
            .missing
            .iter()
            .take(SHOWN)
            .map(|e| format!("S{:02}E{:02}", e.season, e.number))
            .collect();
        if group.missing.len() > SHOWN {
            codes.push(format!("and {} more", group.missing.len() - SHOWN));
        }
        println!(
            "
Not among the files of \"{name}\", although broadcast: {}",
            codes.join(", ")
        );
    }
}

fn print_unsure(groups: &[Group], items: &[Item]) {
    for group in groups.iter().filter(|g| g.unsure) {
        let files = items
            .iter()
            .filter(|i| i.group == group.key && i.status == Status::Unsure)
            .count();
        if files == 0 {
            continue;
        }
        println!(
            "
Uncertain match for \"{}\" ({files} files). Choose with --id, or take the first with --accept-unsure:",
            group.title
        );
        for choice in &group.choices {
            let mark = if group.chosen == Some(choice.id) {
                "*"
            } else {
                " "
            };
            let year = choice.year.map(|y| format!(" ({y})")).unwrap_or_default();
            let more: Vec<&str> = [choice.other.as_str(), choice.note.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            let more = if more.is_empty() {
                String::new()
            } else {
                format!(" - {}", more.join(", "))
            };
            println!("  {mark} {:>8}  {}{year}{more}", choice.id, choice.title);
        }
    }
}

/// The target relative to the source folder when possible, so new folders are visible.
fn shown(item: &Item, target: &Path) -> String {
    item.source
        .parent()
        .and_then(|p| target.strip_prefix(p).ok())
        .unwrap_or(target)
        .display()
        .to_string()
}

fn explain_subtitles(reason: &str) -> String {
    let code = reason.split(':').next().unwrap_or(reason);
    match code {
        "subtitle_key_missing" => {
            "OpenSubtitles key missing. Set it with: renovo config set opensubtitles-key <KEY>"
                .into()
        }
        "subtitle_key_rejected" => {
            "OpenSubtitles rejected the request; check the key, or set opensubtitles-user and opensubtitles-password".into()
        }
        "subtitle_login_rejected" => "OpenSubtitles rejected the user name or password".into(),
        "subtitle_quota" => "today's downloads at OpenSubtitles are used up".into(),
        "rate_limited" => "OpenSubtitles asks to slow down; try again in a minute".into(),
        "offline" => "OpenSubtitles could not be reached".into(),
        "target_exists" => "a subtitle of this name already exists".into(),
        _ => reason.to_string(),
    }
}

fn fetch_subtitles(args: SubtitlesArgs) -> Result<ExitCode, String> {
    let saved = settings::load();
    let wanted = match &args.lang {
        Some(text) => subtitles::languages(text),
        None => saved.wanted_subtitles(),
    };
    if wanted.is_empty() {
        return Err("No language given. Use --lang de,en".into());
    }
    let videos = subtitles::videos(&absolute(&args.paths), args.recursive);
    if videos.is_empty() {
        return Err("No videos found.".into());
    }
    let account = saved.subtitle_account();
    let net = UreqNet::default();
    let mut session = Session::default();
    session
        .open(&net, &account)
        .map_err(|e| explain_subtitles(&e))?;
    let mut failed = false;
    let mut remaining = None;
    for (index, video) in videos.iter().enumerate() {
        if !args.list && wanted.iter().any(|l| subtitles::has_subtitle(video, l)) {
            println!("{}: has a subtitle already", name(video));
            continue;
        }
        if index > 0 {
            // The service allows only a few requests per second.
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let found = match subtitles::search(&net, &account, &session, video, &wanted) {
            Ok(found) => found,
            Err(reason) => {
                failed = true;
                eprintln!("{}: {}", name(video), explain_subtitles(&reason));
                // Without access or allowance the other files fare no better.
                if reason.starts_with("subtitle_") || reason == "rate_limited" {
                    break;
                }
                continue;
            }
        };
        if args.list {
            println!("{}: {} on offer", name(video), found.len());
            for f in found.iter().take(8) {
                let marks = [
                    (!f.fits, "another title"),
                    (f.exact, "made for this file"),
                    (f.trusted, "trusted"),
                    (f.hearing_impaired, "for the hearing impaired"),
                    (f.machine, "machine translation"),
                ];
                let marks: Vec<&str> = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
                println!(
                    "    {}  {}  {}  ({} downloads{}{})",
                    f.language,
                    f.title,
                    f.release,
                    f.downloads,
                    if marks.is_empty() { "" } else { ", " },
                    marks.join(", ")
                );
            }
            continue;
        }
        let Some(best) = found.first() else {
            println!("{}: nothing found", name(video));
            continue;
        };
        if !best.fits {
            println!(
                "{}: nothing found for this title ({} offers for other titles, see --list)",
                name(video),
                found.len()
            );
            continue;
        }
        match subtitles::download(&net, &account, &session, video, best) {
            Ok(done) => {
                println!("{}\n    -> {}", name(video), name(&done.path));
                remaining = done.remaining.or(remaining);
            }
            Err(reason) => {
                failed = true;
                eprintln!("{}: {}", name(video), explain_subtitles(&reason));
                if reason == "subtitle_quota" || reason == "subtitle_key_rejected" {
                    break;
                }
            }
        }
    }
    if let Some(left) = remaining {
        println!("Downloads left today: {left}");
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn episode_list(args: EpisodesArgs) -> Result<ExitCode, String> {
    let saved = settings::load();
    let source = match args.source {
        Some(arg) => arg.into(),
        None => saved.series_source,
    };
    let (api_key, tvdb_pin) = access(source, &saved);
    // Keeps the token of TheTVDB from one request to the next.
    let http = CachedHttp::new(UreqHttp::default());
    let lookup = Lookup {
        http: &http,
        source,
        api_key,
        tvdb_pin,
        language: args.lang.unwrap_or(saved.language),
    };
    let found = lookup
        .search_series(&args.title, args.year)
        .map_err(|e| explain(&e.to_string()))?;
    let Some(series) = found.first() else {
        return Err(format!("No series found for \"{}\".", args.title));
    };
    let mut list = lookup
        .all_episodes(series.id)
        .map_err(|e| explain(&e.to_string()))?;
    list.sort_by_key(|e| (e.season, e.number));
    if let Some(season) = args.season {
        list.retain(|e| e.season == season);
    }
    if list.is_empty() {
        return Err(format!("No episodes found for {}.", series.name));
    }
    // What was matched goes to the error stream, so that the list can be piped on.
    let year = series.year.map(|y| format!(" ({y})")).unwrap_or_default();
    eprintln!("{}{year}: {} episodes", series.name, list.len());
    match args.output {
        Some(path) => {
            let path = absolute(&[path]).remove(0);
            episodes::export(&path, &series.name, &list)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            eprintln!("Saved to {}", path.display());
        }
        None => {
            let format = match args.format {
                ListArg::Text => ListFormat::Text,
                ListArg::Csv => ListFormat::Csv,
                ListArg::Json => ListFormat::Json,
                ListArg::Markdown => ListFormat::Markdown,
            };
            print!("{}", episodes::render(&series.name, &list, format));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn extract(args: ExtractArgs) -> Result<ExitCode, String> {
    let archives = archive::find(&absolute(&args.paths), args.recursive);
    if archives.is_empty() {
        return Err("No archives found (ZIP, 7z, RAR).".into());
    }
    let output = args.output.map(|o| absolute(&[o]).remove(0));
    let mut failed = false;
    for path in &archives {
        match archive::extract(path, output.as_deref(), args.password.as_deref()) {
            Ok(outcome) => {
                println!(
                    "{}: {} files to {}",
                    name(path),
                    outcome.files.len(),
                    outcome.folder.display()
                );
                for skipped in &outcome.skipped {
                    println!(
                        "    !  {} ({})",
                        skipped.path.display(),
                        explain_archive(&skipped.reason)
                    );
                }
                if args.delete && outcome.skipped.is_empty() {
                    if let Err(reason) = archive::remove(path) {
                        eprintln!("    The archive stays: {}", explain_archive(&reason));
                    }
                } else if args.delete {
                    println!("    The archive stays because not everything was unpacked.");
                }
            }
            Err(reason) => {
                failed = true;
                eprintln!("{}: {}", name(path), explain_archive(&reason));
            }
        }
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn describe_track(track: &Track) -> String {
    let kind = match track.kind {
        Kind::Video => "video",
        Kind::Audio => "audio",
        Kind::Subtitles => "subtitles",
    };
    let mut text = format!("{kind:<9} {:<6} {}", track.language, track.codec);
    if track.channels > 0 {
        text.push_str(&format!(", {} ch", track.channels));
    }
    if !track.name.is_empty() {
        text.push_str(&format!(" \"{}\"", track.name));
    }
    if track.default {
        text.push_str("  [default]");
    }
    if track.forced {
        text.push_str("  [forced]");
    }
    text
}

fn id_value(text: &str) -> Result<(u32, String), String> {
    let (id, value) = text
        .split_once('=')
        .ok_or_else(|| format!("\"{text}\" is not ID=VALUE."))?;
    let id = id
        .trim()
        .parse()
        .map_err(|_| format!("\"{id}\" is not a track id."))?;
    Ok((id, value.trim().to_string()))
}

/// The layout the arguments ask for, starting from the model's tracks as they are.
fn tracks_layout(model: &[Track], args: &TracksArgs) -> Result<Vec<Wanted>, String> {
    let known = |id: &u32| model.iter().any(|t| t.id == *id);
    let forced: Option<Vec<u32>> = match args.forced.as_deref() {
        None => None,
        Some("none") => Some(Vec::new()),
        Some(list) => Some(
            list.split(',')
                .map(|id| {
                    id.trim()
                        .parse()
                        .map_err(|_| format!("\"{id}\" is not a track id."))
                })
                .collect::<Result<_, _>>()?,
        ),
    };
    let named = args.order.iter().chain(&args.drop).chain(&args.default);
    if let Some(id) = named.chain(forced.iter().flatten()).find(|id| !known(id)) {
        return Err(format!("The first file has no track {id}."));
    }
    let mut layout: Vec<Wanted> = model.iter().map(Wanted::from_track).collect();
    // The tracks named in --order take the places they had among themselves.
    let mut seen = HashSet::new();
    if !args.order.iter().all(|id| seen.insert(*id)) {
        return Err("--order names a track twice.".into());
    }
    let slots: Vec<usize> = layout
        .iter()
        .enumerate()
        .filter(|(_, w)| args.order.contains(&w.id))
        .map(|(i, _)| i)
        .collect();
    let moved: Vec<Wanted> = args
        .order
        .iter()
        .map(|id| layout.iter().find(|w| w.id == *id).cloned().unwrap())
        .collect();
    for (slot, wanted) in slots.into_iter().zip(moved) {
        layout[slot] = wanted;
    }
    let kind = |id: u32| model.iter().find(|t| t.id == id).map(|t| t.kind);
    for wanted in &mut layout {
        if args.drop.contains(&wanted.id) {
            wanted.keep = false;
        }
        let k = kind(wanted.id);
        if args.default.iter().any(|id| kind(*id) == k) {
            wanted.default = args.default.contains(&wanted.id);
        }
        if let Some(forced) = &forced {
            if k == Some(Kind::Subtitles) {
                wanted.forced = forced.contains(&wanted.id);
            }
        }
    }
    for text in &args.lang {
        let (id, value) = id_value(text)?;
        let wanted = layout
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or_else(|| format!("The first file has no track {id}."))?;
        wanted.language = value;
    }
    for text in &args.name {
        let (id, value) = id_value(text)?;
        let wanted = layout
            .iter_mut()
            .find(|w| w.id == id)
            .ok_or_else(|| format!("The first file has no track {id}."))?;
        wanted.name = value;
    }
    tracks::check_layout(model, &layout).map_err(|e| explain_tracks(&e))?;
    Ok(layout)
}

fn change_tracks(args: TracksArgs) -> Result<ExitCode, String> {
    let saved = settings::load();
    let tools =
        Tools::find(&saved.mkvtoolnix_path).ok_or_else(|| explain_tracks("no_mkvtoolnix"))?;
    let files = tracks::find(&absolute(&args.paths), args.recursive);
    if files.is_empty() {
        return Err("No MKV files found.".into());
    }
    if args.preset.is_some() || args.rules.given() {
        let base = match &args.preset {
            Some(name) => track_presets::find(&saved.track_presets, name)
                .cloned()
                .ok_or_else(|| {
                    format!("There is no preset \"{name}\". See: renovo presets list")
                })?,
            None => Preset::default(),
        };
        let preset = args.rules.apply_to(base)?;
        let changes = !args.order.is_empty()
            || !args.drop.is_empty()
            || !args.default.is_empty()
            || args.forced.is_some()
            || !args.lang.is_empty()
            || !args.name.is_empty();
        if changes {
            return Err("A preset or rules cannot be combined with --order, --drop, --default, --forced, --lang or --name.".into());
        }
        return arrange_by_preset(&tools, &files, &preset, &args, saved.replace_without_trash);
    }
    let first = &files[0];
    let model = tracks::read(&tools, first)
        .map_err(|e| format!("{}: {}", name(first), explain_tracks(&e)))?;
    println!("Tracks of {}:", name(first));
    for track in &model {
        println!("  {:>2}  {}", track.id, describe_track(track));
    }
    let changes = !args.order.is_empty()
        || !args.drop.is_empty()
        || !args.default.is_empty()
        || args.forced.is_some()
        || !args.lang.is_empty()
        || !args.name.is_empty();
    if !changes {
        let mut other = 0;
        for path in &files[1..] {
            match tracks::read(&tools, path) {
                Ok(t) if tracks::same_tracks(&model, &t) => {}
                Ok(_) => {
                    other += 1;
                    println!("  other tracks: {}", name(path));
                }
                Err(e) => {
                    other += 1;
                    println!("  {}: {}", name(path), explain_tracks(&e));
                }
            }
        }
        println!(
            "\n{} of {} files hold these tracks. Change them with --order, --drop, --default, --forced, --lang, --name.",
            files.len() - other,
            files.len()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let layout = tracks_layout(&model, &args)?;
    println!("\nNew tracks:");
    for wanted in layout.iter().filter(|w| w.keep) {
        let old = model.iter().find(|t| t.id == wanted.id).unwrap();
        let new = Track {
            default: wanted.default,
            forced: wanted.forced,
            language: wanted.language.clone(),
            name: wanted.name.clone(),
            ..old.clone()
        };
        println!("  {:>2}  {}", wanted.id, describe_track(&new));
    }
    for wanted in layout.iter().filter(|w| !w.keep) {
        println!("  {:>2}  removed", wanted.id);
    }
    let rewrite = tracks::needs_remux(&model, &layout);
    if rewrite {
        println!(
            "\nThe track order changes: each file is written anew (needs free space of its size)."
        );
    }
    let output = args.output.map(|o| absolute(&[o]).remove(0));
    if !args.yes {
        eprint!("\nChange {} files? [y/N] ", files.len());
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "j" | "ja"
        ) {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let without_trash = args.no_trash || saved.replace_without_trash;
    let (mut done, mut failed) = (0, 0);
    let mut run: Option<String> = None;
    for path in &files {
        let result = tracks::apply(
            &tools,
            path,
            &model,
            &layout,
            output.as_deref(),
            without_trash,
            |n| {
                eprint!("\r{}: {n}%   ", name(path));
            },
        );
        if rewrite {
            eprint!("\r");
        }
        match result {
            Ok(applied) => {
                done += 1;
                if let Some(change) = applied.change {
                    match history::note_tracks(run.as_deref(), change) {
                        Ok(id) => run = Some(id),
                        Err(e) => eprintln!("Not written to the history: {e}"),
                    }
                }
                let what = match applied.outcome {
                    Outcome::Unchanged => "already so",
                    Outcome::Edited => "changed",
                    Outcome::Remuxed => "written anew",
                };
                println!("{}: {what}          ", name(path));
            }
            Err(e) => {
                failed += 1;
                eprintln!("{}: {}          ", name(path), explain_tracks(&e));
            }
        }
    }
    println!("\nDone: {done} files, {failed} failed.");
    if let Some(id) = &run {
        println!("Take it back with: renovo undo {id}");
    }
    Ok(if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

/// Shows how the preset arranges each file, asks, and arranges them.
fn arrange_by_preset(
    tools: &Tools,
    files: &[PathBuf],
    preset: &Preset,
    args: &TracksArgs,
    replace_without_trash: bool,
) -> Result<ExitCode, String> {
    println!("{}", describe_preset(preset));
    let mut open: Vec<(&PathBuf, bool)> = Vec::new();
    for path in files {
        let plan = tracks::read(tools, path).and_then(|t| {
            let plan = preset.plan(&t)?;
            Ok((
                tracks::changes(&t, &plan.layout),
                tracks::needs_remux(&t, &plan.layout),
                plan,
                t,
            ))
        });
        match plan {
            Ok((false, _, _, _)) => println!("{}: already so", name(path)),
            Ok((true, rewrite, plan, tracks)) => {
                let kept: Vec<String> = plan
                    .layout
                    .iter()
                    .filter(|w| w.keep)
                    .filter_map(|w| tracks.iter().find(|t| t.id == w.id).map(|t| (w, t)))
                    .filter(|(_, t)| t.kind != Kind::Video)
                    .map(|(w, t)| {
                        let kind = if t.kind == Kind::Audio { "a" } else { "s" };
                        let mut text = format!("{kind}:{}", w.language);
                        if w.default {
                            text.push('*');
                        }
                        if w.forced {
                            text.push('!');
                        }
                        text
                    })
                    .collect();
                let dropped = plan.layout.iter().filter(|w| !w.keep).count();
                let mut line = format!("{}: {}", name(path), kept.join(" "));
                if dropped > 0 {
                    line.push_str(&format!(", {dropped} removed"));
                }
                if rewrite {
                    line.push_str(", written anew");
                }
                if !plan.missing.is_empty() {
                    let missing: Vec<&str> = plan.missing.iter().map(|m| m.rule.as_str()).collect();
                    line.push_str(&format!(" (not there: {})", missing.join(", ")));
                }
                println!("{line}");
                open.push((path, rewrite));
            }
            Err(e) => eprintln!("{}: {}", name(path), explain_tracks(&e)),
        }
    }
    if open.is_empty() {
        println!("\nNothing to change.");
        return Ok(ExitCode::SUCCESS);
    }
    println!("\n* default, ! forced. a: audio, s: subtitles.");
    let output = args.output.clone().map(|o| absolute(&[o]).remove(0));
    if !args.yes {
        eprint!("\nChange {} files? [y/N] ", open.len());
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "j" | "ja"
        ) {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let without_trash = args.no_trash || replace_without_trash;
    let (mut done, mut failed) = (0, 0);
    let mut run: Option<String> = None;
    for (path, rewrite) in open {
        let result =
            tracks::apply_preset(tools, path, preset, output.as_deref(), without_trash, |n| {
                eprint!("\r{}: {n}%   ", name(path));
            });
        if rewrite {
            eprint!("\r");
        }
        match result {
            Ok(applied) => {
                done += 1;
                if let Some(change) = applied.change {
                    match history::note_tracks(run.as_deref(), change) {
                        Ok(id) => run = Some(id),
                        Err(e) => eprintln!("Not written to the history: {e}"),
                    }
                }
                let what = match applied.outcome {
                    Outcome::Unchanged => "already so",
                    Outcome::Edited => "changed",
                    Outcome::Remuxed => "written anew",
                };
                println!("{}: {what}          ", name(path));
            }
            Err(e) => {
                failed += 1;
                eprintln!("{}: {}          ", name(path), explain_tracks(&e));
            }
        }
    }
    println!("\nDone: {done} files, {failed} failed.");
    if let Some(id) = &run {
        println!("Take it back with: renovo undo {id}");
    }
    Ok(if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn describe_preset(preset: &Preset) -> String {
    let list = |rules: &[TrackRule]| {
        if rules.is_empty() {
            "-".to_string()
        } else {
            rules
                .iter()
                .map(TrackRule::to_string)
                .collect::<Vec<_>>()
                .join(",")
        }
    };
    let others = |o: Others| match o {
        Others::Keep => "keep",
        Others::Drop => "drop",
    };
    let title = if preset.name.is_empty() {
        "Rules"
    } else {
        &preset.name
    };
    format!(
        "{title}\n  audio:     {}  (others: {})\n  subtitles: {}  (others: {})",
        list(&preset.audio),
        others(preset.other_audio),
        list(&preset.subtitles),
        others(preset.other_subtitles)
    )
}

fn presets(cmd: PresetsCommand) -> Result<ExitCode, String> {
    let mut s = settings::load();
    match cmd {
        PresetsCommand::List => {
            if s.track_presets.is_empty() {
                println!("No presets saved yet. Save one with: renovo presets save NAME --audio de+default,en");
            }
            for preset in &s.track_presets {
                println!("{}", describe_preset(preset));
            }
        }
        PresetsCommand::Save { name, rules } => {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err("A preset needs a name.".into());
            }
            let index = s
                .track_presets
                .iter()
                .position(|p| p.name.trim().eq_ignore_ascii_case(&name));
            let base = match index {
                Some(i) => s.track_presets[i].clone(),
                None => Preset::default(),
            };
            let preset = Preset {
                name,
                ..rules.apply_to(base)?
            };
            println!("{}", describe_preset(&preset));
            match index {
                Some(i) => s.track_presets[i] = preset,
                None => s.track_presets.push(preset),
            }
            settings::save(&s).map_err(|e| e.to_string())?;
            println!("Saved.");
        }
        PresetsCommand::Remove { name } => {
            let before = s.track_presets.len();
            s.track_presets
                .retain(|p| !p.name.trim().eq_ignore_ascii_case(name.trim()));
            if s.track_presets.len() == before {
                return Err(format!("There is no preset \"{name}\"."));
            }
            settings::save(&s).map_err(|e| e.to_string())?;
            println!("Removed.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn explain_tracks(reason: &str) -> String {
    match reason {
        "no_mkvtoolnix" => "MKVToolNix is not installed (mkvtoolnix.download), or set its folder: renovo config set mkvtoolnix-path <folder>".into(),
        "different_tracks" => "holds other tracks than the first file, left alone".into(),
        "not_matroska" => "not a Matroska file".into(),
        "nothing_kept" => "at least one track has to stay".into(),
        "no_audio_left" => "the preset would remove all sound, left alone".into(),
        "target_exists" => "a file of this name already exists in the target folder".into(),
        "no_trash" => "the drive has no recycle bin, the original stays (allow with --no-trash)".into(),
        other => other.to_string(),
    }
}

fn explain_archive(reason: &str) -> String {
    match reason {
        "needs_password" => {
            "protected by a password; unpack it with: renovo extract --password".into()
        }
        "wrong_password" => "the password is wrong".into(),
        "missing_volume" => "a volume of the archive is missing or cannot be opened".into(),
        "damaged" => "the archive is damaged or not an archive".into(),
        "target_exists" => "a file of this name already exists".into(),
        "unsafe_path" => "its path would lead out of the target folder".into(),
        "no_trash" => "the drive has no recycle bin".into(),
        other => other.to_string(),
    }
}

fn check(cmd: CheckCommand) -> Result<ExitCode, String> {
    match cmd {
        CheckCommand::Create {
            paths,
            algo,
            output,
            recursive,
        } => {
            let algo = match algo {
                AlgoArg::Sfv => Algo::Sfv,
                AlgoArg::Md5 => Algo::Md5,
                AlgoArg::Sha1 => Algo::Sha1,
                AlgoArg::Sha256 => Algo::Sha256,
            };
            let output =
                absolute(&[output
                    .unwrap_or_else(|| PathBuf::from(format!("checksums.{}", algo.extension())))])
                .remove(0);
            let files: Vec<PathBuf> =
                engine::expand_paths(&absolute(&paths), recursive, Mode::General)
                    .into_iter()
                    .filter(|f| f != &output)
                    .collect();
            if files.is_empty() {
                return Err("No files found.".into());
            }
            let sums = checksum::create(&files, algo, &output).map_err(|e| e.to_string())?;
            for s in &sums {
                if s.error.is_empty() {
                    println!("{}  {}", s.hash, name(&s.path));
                } else {
                    eprintln!("Could not read {}: {}", s.path.display(), s.error);
                }
            }
            println!("Wrote {}", output.display());
            Ok(ExitCode::SUCCESS)
        }
        CheckCommand::Verify { file } => {
            let checks = checksum::verify(&file).map_err(|e| match e.to_string().as_str() {
                "unknown_checksum_format" => "Use a .sfv, .md5, .sha1 or .sha256 file.".to_string(),
                other => other.to_string(),
            })?;
            let mut bad = 0;
            for c in &checks {
                let label = match c.verdict {
                    Verdict::Ok => "ok      ",
                    Verdict::Mismatch => "CHANGED ",
                    Verdict::Missing => "MISSING ",
                };
                if c.verdict != Verdict::Ok {
                    bad += 1;
                }
                println!("{label} {}", name(&c.path));
            }
            println!(
                "{} files, {} intact, {} with problems.",
                checks.len(),
                checks.len() - bad,
                bad
            );
            Ok(if bad == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
    }
}

fn config(cmd: ConfigCommand) -> Result<ExitCode, String> {
    let mut s = settings::load();
    match cmd {
        ConfigCommand::Show => {
            println!("Folder:        {}", history::home().display());
            println!(
                "tmdb-key:      {}",
                if s.tmdb_key.is_empty() {
                    "not set"
                } else {
                    "set"
                }
            );
            let state = |text: &str| if text.is_empty() { "not set" } else { "set" };
            println!("tvdb-key:      {}", state(&s.tvdb_key));
            println!("tvdb-pin:      {}", state(&s.tvdb_pin));
            println!("language:      {}", s.language);
            println!("acoustid-key:           {}", state(&s.acoustid_key));
            println!("opensubtitles-key:      {}", state(&s.opensubtitles_key));
            println!("opensubtitles-user:     {}", state(&s.opensubtitles_user));
            println!(
                "opensubtitles-password: {}",
                state(&s.opensubtitles_password)
            );
            println!("subtitle-languages:     {}", s.wanted_subtitles().join(","));
            println!("series-source: {:?}", s.series_source);
            println!(
                "mkvtoolnix-path:        {}",
                if s.mkvtoolnix_path.is_empty() {
                    "searched"
                } else {
                    &s.mkvtoolnix_path
                }
            );
        }
        ConfigCommand::Set { key, value } => {
            match key.as_str() {
                "tmdb-key" => s.tmdb_key = value.trim().to_string(),
                "tvdb-key" => s.tvdb_key = value.trim().to_string(),
                "tvdb-pin" => s.tvdb_pin = value.trim().to_string(),
                "language" => s.language = value.trim().to_string(),
                "acoustid-key" => s.acoustid_key = value.trim().to_string(),
                "opensubtitles-key" => s.opensubtitles_key = value.trim().to_string(),
                "opensubtitles-user" => s.opensubtitles_user = value.trim().to_string(),
                "opensubtitles-password" => s.opensubtitles_password = value,
                "mkvtoolnix-path" => s.mkvtoolnix_path = value.trim().to_string(),
                "subtitle-languages" => {
                    s.subtitle_languages = subtitles::languages(&value).join(",")
                }
                "series-source" => {
                    s.series_source = match value.to_lowercase().as_str() {
                        "tmdb" => Source::Tmdb,
                        "tvmaze" => Source::Tvmaze,
                        "tvdb" => Source::Tvdb,
                        _ => return Err("series-source is tmdb, tvmaze or tvdb.".into()),
                    }
                }
                _ => return Err("Known keys: tmdb-key, tvdb-key, tvdb-pin, language, series-source, acoustid-key, opensubtitles-key, opensubtitles-user, opensubtitles-password, subtitle-languages, mkvtoolnix-path.".into()),
            }
            settings::save(&s).map_err(|e| e.to_string())?;
            println!("Saved.");
        }
    }
    Ok(ExitCode::SUCCESS)
}
