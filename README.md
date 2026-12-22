# Renovo

*Give your files a new name.*

**English** · [Deutsch](README.de.md)

Renames movies, series, music, photos and any other files. Renovo first shows what each file would be called; nothing changes until you confirm, and every rename can be taken back.

Version 1.0, written in Rust. Desktop app (Tauri) for Windows, macOS and Linux, plus the command line tool `renovo`. Interface in English and German. All changes: [CHANGELOG.md](CHANGELOG.md).

Up to version 0.8 the app was called File Renamer. Settings folder, history and update source stay the same, and an installed copy updates itself. The command line tool was called `file-renamer`; that name still works for now and points to `renovo`.

## What version 1.0 does

| Area | Where the names come from |
| --- | --- |
| Movies | Title and year from TMDb (needs your own free key) |
| Series | Season, episode and episode title from TVmaze (no key), TMDb or TheTVDB (key and subscription) |
| Music | Tags in MP3, FLAC, M4A, OGG, Opus, WAV and more; without tags by their sound (AcoustID) |
| Photos | Date taken and camera from the EXIF data, otherwise the file date |
| All files | Rules: replace text (also with regular expressions), change case, insert, remove, number |
| Checksums | Compute SFV (CRC32), MD5, SHA-1, SHA-256, save them as a file and verify |

In all areas:

- Preview that marks the words a rename adds to the name
- Rename, copy, hard link or symbolic link, or only test
- Target folder and subfolders through the template (`/` starts a folder)
- Names that are taken or used twice are detected: skip, number or replace. A replaced file goes to the recycle bin. On drives without a recycle bin (network drive, memory stick) nothing is replaced unless a setting (`--no-trash` in the terminal) allows it; the existing file is then deleted for good
- History with undo of every rename and every track change, also after a restart. A file that a rename replaced, or that “Tracks” wrote anew, comes back from the recycle bin (Windows and Linux)
- Subtitles keep language and kind (`Movie.de.srt`, `Movie.de.forced.srt`)
- Title, season and year from the folder name when the file name lacks them (`Inception (2010)/movie.mkv`, `Dark/Season 2/E05.mkv`)
- Series without `S01E02` in the name: running number (`One Piece - 1071`), season and episode written together (`Game of Thrones - 301`) or broadcast date (`The.Daily.Show.2024.03.14`)
- Series are also found by their other titles (`Money Heist` is “La Casa de Papel”)
- Choice between several matches: under each new name stands what was found. A click on it shows the other matches and, if you like, searches for another title. The choice applies to all files with the same title.
- Episode list: “Change episode” under a series file shows all seasons and episodes of the series. An episode can be assigned by hand when the file name gives none or the wrong one; subtitles beside the video follow.
- Missing episodes: under the list, each series names the broadcast episodes of a season that are not among the files (in the terminal after the preview)
- Uncertain matches are renamed only after you confirm them, for example `Dune.mkv` without a year (1984 or 2021) or “One Piece” (anime or live action)
- Entry in the context menu of Windows Explorer (switch it on in the settings): a right click on a folder opens it in Renovo. On Windows 11 it is under “Show more options”.
- Templates can name what the video file holds: resolution, codecs, audio channels and audio languages, for example `Dune (2021) 1080p H265 DE+EN.mkv`
- Watched folders (set up in the settings): what arrives there is renamed by itself and, if you like, moved, copied or linked into a target folder, as long as Renovo is open. A file is touched only once it is completely written. Uncertain matches wait until you confirm them.
- If you like, Renovo keeps running as an icon beside the clock after the window is closed and starts with Windows, so that the watched folders are looked after without you (both in the settings)
- Music without tags: files that lack title or artist in their tags are recognised by their sound (acoustic fingerprint, looked up at AcoustID.org) and named like tagged ones. Needs your own free AcoustID key, entered in the settings; tags that exist are never overruled.
- Subtitles: the view “Subtitles” (in the terminal: `renovo subtitles`) looks for fitting subtitles at OpenSubtitles.com and saves them beside the video as `Film.en.srt`. You choose the languages and their order; existing files are never overwritten. Needs your own free API key from opensubtitles.com, entered in the settings.
- Episode lists: the whole list of a series, or the episodes missing from your files, can be saved as CSV, JSON, Markdown or text (in the terminal: `renovo episodes`).
- Unpack archives: the view “Unpack” (`renovo extract` in the terminal) unpacks ZIP, 7z and RAR, also RAR in several volumes and archives with a password. Existing files are never overwritten; if you like, the unpacked archive goes to the recycle bin. Watched folders can unpack what arrives and then rename it.
- Audio and subtitle tracks: the view “Tracks” (`renovo tracks` in the terminal) reorders the tracks of many MKV files at once, removes tracks and sets default, forced, language and name. You arrange the first file; all files with the same tracks follow, others are left alone. Or you save a preset with rules by language (“German first, then English; German subtitles forced”) and apply it to whole seasons, even when single episodes hold other tracks. When only marks, language or name change, the files are adjusted in place. When the order changes, each file is written anew and the original goes to the recycle bin (or stays, when a target folder is chosen). Needs [MKVToolNix](https://mkvtoolnix.download/); it is found by itself, otherwise enter its folder in the settings.
- Placeholders explain themselves: rest the pointer on a placeholder under the name template and it says what it stands for
- Updates in the settings: “Check for updates” asks the release page; one click downloads the new version, checks its signature and starts again. Beta versions on request (see [Updates](#updates))
- If a run breaks off, what was already renamed stays in the history and can be undone
- A short introduction at the first start asks for the keys and checks for MKVToolNix; everything is in the settings too
- Crash reports: after a crash the app shows the report on the next start, to copy or to open as a GitHub issue. Nothing is sent by itself. Settings → System → “Report a problem”

## Name templates

| Notation | Meaning |
| --- | --- |
| `{n}` | Insert a value |
| `{s:02}` | Number with leading zeros |
| `{date:%Y-%m-%d}` | Format a date |
| `{n\|upper}` | Filters: `upper`, `lower`, `title`, `trim`, `ascii`, `dots`, `underscores`, `replace(a,b)`, `first(n)`, `pad(n)` |
| `{n\|replace(:,)}` | Leave out the colon: “Mission Impossible” instead of “Mission - Impossible” |
| `[ ({y})]` | The group is left out when a value in it is missing |
| `/` | New folder |

Values per area:

- Movies: `n` title, `y` year, `original` original title
- Series: `n` series, `s` season, `e` episode, `t` episode title, `S00E00` (gives `S01E03`) or `s00e00` (gives `s01e03`), `sxe`, `y`, `airdate`
- Music: `artist`, `albumartist`, `album`, `title`, `track`, `disc`, `year`, `genre`
- Photos: `date`, `camera`, `make`
- Videos: `vf` picture format (`1080p`), `resolution` (`1920x800`), `vc` video codec (`H265`), `ac` audio format (`EAC3`), `channels` (`5.1`), `lang` audio languages (`de+en`). Read from MKV, WebM, MP4, M4V and MOV; for other files, what the file name says counts. Subtitles take the values of their video.
- Everywhere: `fn` current name, `ext`, `folder`, `i` running number, `modified` date of last change

Examples: `{n} ({y})`, `{n} ({y})[ {vf}][ {vc}][ {lang|upper}]`, `{n}/Season {s:02}/{n} - {S00E00} - {t}`, `{albumartist}/{album}/{track:02} {title}`, `{date:%Y}/{date:%Y-%m-%d %H.%M.%S}`.

## Command line

```bash
renovo rename "D:\Movies" --mode movie --action test
```

```bash
renovo rename "D:\Series\Dark" --mode series --format "{n}/Season {s:02}/{n} - {S00E00} - {t}"
```

```bash
renovo rename "D:\Music" --mode music --recursive --format "{albumartist}/{album}/{track:02} {title}"
```

```bash
renovo rename "D:\Scans" --replace "scan_=Receipt " --number
```

```bash
renovo rename "D:\Movies\Dune.mkv" --mode movie --id 841
```

For an uncertain match the preview lists the possibilities with their number. `--id` fixes the match, `--accept-unsure` takes the first one each time.

```bash
renovo watch "D:\Downloads\Series" --mode series --output "E:\Series" --action hardlink
```

`watch` runs until you stop it with Ctrl+C and looks every 30 seconds. Without a folder it watches the folders from the app's settings. Only one program watches at a time: either the app or the command line.

```bash
renovo subtitles "D:\Movies" --recursive --lang en,de
```

Fetches a subtitle for every video that has none yet, in the first of the languages that is on offer. `--list` only shows what is on offer. Set the key once with `renovo config set opensubtitles-key <KEY>`.

```bash
renovo episodes "Dark" --season 1 --output dark.csv
```

Saves the episode list of a series; the file ending chooses the format (`.csv`, `.json`, `.md`, `.txt`). Without `--output` the list is printed.

```bash
renovo extract "D:\Downloads" --recursive --delete
```

Unpacks every archive in the folder beside itself and moves each archive to the recycle bin once it is completely unpacked. `--password` opens protected archives, `--output` sets another target folder.

```bash
renovo tracks "D:\Series\Dark\Season 1"
```

Shows the tracks of the first file with their numbers, and how many files hold the same tracks.

```bash
renovo tracks "D:\Series\Dark\Season 1" --order 2,1,4,3 --default 2,4 --forced none --drop 5
```

Swaps the two audio tracks and the two subtitles, makes tracks 2 and 4 the default, clears “forced” on all subtitles and removes track 5, in every file with the same tracks. The tracks named only swap the places they already had; the video stays in front. `--lang 2=de` and `--name 2=German` set language and name, `--output` writes the changed files into another folder and leaves the originals.

```bash
renovo presets save "German first" --audio de+default,en --subtitles de~forced+forced,de --other-subtitles drop
renovo tracks "D:\Series" --recursive --preset "German first"
```

A preset arranges by language instead of position, so it also fits files whose tracks differ a little. Each rule is `LANG[~NAME]` with `+default`, `+forced` or `+drop`: `de` also takes `de-CH` and `ger`, `~forced` only tracks whose name contains “forced”, `*~Commentary+drop` removes every commentary track. Tracks come in the order of the rules; `--other-audio` and `--other-subtitles` (`keep` or `drop`) decide about the rest. A rule that finds nothing is skipped and shown. `presets list` shows the saved presets, `presets remove NAME` deletes one. The app uses the same presets (view “Tracks”, “By preset”).

```bash
renovo undo
```

```bash
renovo check create "D:\Movies" --algo sha256
```

```bash
renovo config set tmdb-key YOUR_KEY
```

`renovo --help` shows all commands.

## TMDb key

For movies Renovo needs your own key: create an account at themoviedb.org, then Settings, API. The key is stored only locally in the settings. This product uses the TMDb API but is not endorsed or certified by TMDb.

## TheTVDB

Series can also come from TheTVDB. That needs an API key (thetvdb.com, Dashboard, API Keys) and, for most keys, the PIN of a paid subscription there. Enter both in the settings and choose TheTVDB as the source for series, or on the command line:

```bash
renovo config set tvdb-key YOUR_KEY
```

```bash
renovo config set tvdb-pin YOUR_PIN
```

```bash
renovo config set series-source tvdb
```

Metadata provided by [TheTVDB](https://thetvdb.com). Please consider adding missing information or subscribing.

## Portable version

For Windows there is a ZIP beside the installers (`File.Renamer_…_x64-portable.zip`). Unpack it, start `File Renamer.exe` (the program keeps this file name), done; nothing is installed. The folder also holds the command line tool `renovo.exe` (and `file-renamer.exe` under its old name).

The file `portable.txt` beside the program switches on portable use: settings, history and the interface's data are then in the subfolder `data`. The folder must therefore be writable, so not under `C:\Program Files`. It needs Microsoft's WebView2 runtime, which comes with Windows 11 and current Windows 10.

On Linux the AppImage runs without installation, on macOS the app from the `.app.tar.gz`.

## Updates

In the settings, “Check for updates” looks for a newer version. If there is one, “Install version …” downloads it from the release page on GitHub, checks its signature and starts Renovo again. If you like, the app checks at every start and shows a note when there is a new version; a click on the note starts the update. Nothing is installed until you start it.

- Windows (installed with `setup.exe` or `.msi`), macOS and the AppImage on Linux update themselves.
- The portable version and Linux packages (`.deb`, `.rpm`) only say that a new version exists and open the release page. Portable: unpack the new ZIP and take over the folder `data`.
- Versions before 0.6 do not have the update function; switch to 0.6 or newer by hand once.
- “Offer beta versions” also offers test versions (pre-releases on GitHub). When the finished version with the same number comes out, it replaces the beta. Switched off again, you keep the beta until a newer finished version appears.

## Build it yourself

You need [Rust](https://rustup.rs) and Node.js. On Linux also the [Tauri libraries](https://tauri.app/start/prerequisites/).

```bash
cargo test -p file-renamer-core -p file-renamer-cli
```

```bash
cargo build --release -p file-renamer-cli
```

```bash
npx @tauri-apps/cli@2 build
```

The installers are then under `target/release/bundle`. Because the app can update itself, this step asks for the signing key in `TAURI_SIGNING_PRIVATE_KEY`; without it, `npx @tauri-apps/cli@2 build --no-bundle` builds the program without installers. On GitHub the workflow “Installers” builds them for Windows, macOS and Linux as soon as a tag such as `v0.1.0` is pushed. Started by hand on a branch with a beta number such as `0.8.0-beta.1`, it publishes that branch as a beta (pre-release) instead.

## Layout

- `crates/core`: name recognition, templates, rules, sources, history, checksums
- `crates/cli`: command line
- `src-tauri`: desktop app, a thin layer over the core
- `ui`: interface (HTML, CSS, JavaScript without a build step)

## Install with winget

```powershell
winget install PurpleProgrammer.Renovo
```

Available once the 1.0 package has been accepted into the Windows Package Manager.

## Planned

- Signed Windows installers (SignPath Foundation), so that SmartScreen no longer warns
- Anime (AniDB)

## License

Renovo is released under the [MIT License](LICENSE). The fonts in `ui/fonts` keep their own license (SIL Open Font License).

## Origin

Renovo is an independent new development. Its range of functions follows common renaming tools; code, graphics and texts of other programs are not included. Fonts: Instrument Sans and IBM Plex Mono (SIL Open Font License, see `ui/fonts`). RAR archives are read with the UnRAR source by Alexander Roshal, which may be used to unpack RAR archives but not to build a RAR compatible archiver.
