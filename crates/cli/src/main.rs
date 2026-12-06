//! `file-renamer` command line.

use clap::{Args, Parser, Subcommand, ValueEnum};
use file_renamer_core::checksum::{self, Algo, Verdict};
use file_renamer_core::engine::{self, Group, Item, Mode, Request, Status};
use file_renamer_core::history::{self, Action, OnConflict};
use file_renamer_core::provider::{Source, UreqHttp};
use file_renamer_core::rules::{CaseMode, Position, Rule};
use file_renamer_core::settings;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "file-renamer",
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
    /// List past renames.
    History,
    /// Take back a rename; without an id, the most recent one.
    Undo { id: Option<String> },
    /// Show or change settings.
    #[command(subcommand)]
    Config(ConfigCommand),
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
    /// Set a value: tmdb-key, language, series-source.
    Set { key: String, value: String },
}

fn main() -> ExitCode {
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
        Command::Check(cmd) => check(cmd),
        Command::History => {
            let entries = history::load();
            if entries.is_empty() {
                println!("No renames recorded yet.");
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
                    "already_undone" => "This rename was already undone.".to_string(),
                    other => other.to_string(),
                })?;
            println!("Restored {} files from {}.", report.restored, report.id);
            for f in &report.failed {
                eprintln!("Could not restore {}: {}", f.path.display(), f.reason);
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

fn rename(args: RenameArgs) -> Result<ExitCode, String> {
    let saved = settings::load();
    let mode = match args.mode {
        ModeArg::Movie => Mode::Movie,
        ModeArg::Series => Mode::Series,
        ModeArg::Music => Mode::Music,
        ModeArg::Photo => Mode::Photo,
        ModeArg::General => Mode::General,
    };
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
        Some(SourceArg::Tmdb) => Source::Tmdb,
        Some(SourceArg::Tvmaze) => Source::Tvmaze,
        None if mode == Mode::Series => saved.series_source,
        None => Source::Tmdb,
    };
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
        api_key: std::env::var("TMDB_API_KEY")
            .ok()
            .or(Some(saved.tmdb_key))
            .filter(|k| !k.is_empty()),
        query: args.query,
        id: args.id,
        picks: Default::default(),
        trust: args.accept_unsure,
    };
    let plan = engine::plan(&request, &UreqHttp::default()).map_err(|e| e.to_string())?;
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

    let action = match args.action {
        Some(ActionArg::Move) => Action::Move,
        Some(ActionArg::Copy) => Action::Copy,
        Some(ActionArg::Hardlink) => Action::Hardlink,
        Some(ActionArg::Symlink) => Action::Symlink,
        Some(ActionArg::Test) => Action::Test,
        None => saved.action,
    };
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
    let report = history::apply(&items, action, on_conflict);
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
        println!("Take it back with: file-renamer undo {id}");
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
            "TMDb key missing. Set it with: file-renamer config set tmdb-key <KEY>".into()
        }
        "api_key_rejected" => "TMDb rejected the key".into(),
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
        "no_tags" => "the file has no tags".into(),
        "unreadable" => "the file could not be read".into(),
        "no_date" => "no date found".into(),
        "empty_name" => "the new name would be empty".into(),
        "target_exists" => "a file with the new name already exists".into(),
        "no_trash" => "the drive has no recycle bin, so the existing file was not replaced".into(),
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
            println!("language:      {}", s.language);
            println!("series-source: {:?}", s.series_source);
        }
        ConfigCommand::Set { key, value } => {
            match key.as_str() {
                "tmdb-key" => s.tmdb_key = value.trim().to_string(),
                "language" => s.language = value.trim().to_string(),
                "series-source" => {
                    s.series_source = match value.to_lowercase().as_str() {
                        "tmdb" => Source::Tmdb,
                        "tvmaze" => Source::Tvmaze,
                        _ => return Err("series-source is tmdb or tvmaze.".into()),
                    }
                }
                _ => return Err("Known keys: tmdb-key, language, series-source.".into()),
            }
            settings::save(&s).map_err(|e| e.to_string())?;
            println!("Saved.");
        }
    }
    Ok(ExitCode::SUCCESS)
}
