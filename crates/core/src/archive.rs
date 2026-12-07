//! Unpacks ZIP, 7z and RAR archives.
//!
//! Nothing that exists is overwritten, and no entry can leave the target
//! folder, whatever path the archive gives it.

use crate::history::Failure;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub const ARCHIVE_EXT: &[&str] = &["zip", "7z", "rar"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub archive: PathBuf,
    /// The folder the files went to.
    pub folder: PathBuf,
    /// The files that were written.
    pub files: Vec<PathBuf>,
    /// Entries that were left out, e.g. because a file of that name exists.
    pub skipped: Vec<Failure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Zip,
    SevenZ,
    Rar,
}

fn kind(path: &Path) -> Option<Kind> {
    match crate::media::extension(path).as_str() {
        "zip" => Some(Kind::Zip),
        "7z" => Some(Kind::SevenZ),
        "rar" => Some(Kind::Rar),
        _ => None,
    }
}

/// Whether the file is an archive to unpack. Of a RAR in several volumes only
/// the first counts: "name.part1.rar", or "name.rar" beside "name.r00".
pub fn is_archive(path: &Path) -> bool {
    match kind(path) {
        Some(Kind::Rar) => rar_volume(path).is_none_or(|n| n <= 1),
        Some(_) => true,
        None => false,
    }
}

/// The number in "name.part03.rar"; `None` for a RAR that is not numbered this way.
fn rar_volume(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_str()?.to_lowercase();
    let (_, part) = stem.rsplit_once(".part")?;
    part.parse().ok()
}

/// The name without ".zip", and without ".part1" for a RAR in volumes.
fn base_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    if kind(path) == Some(Kind::Rar) && rar_volume(path).is_some() {
        if let Some((name, _)) = stem.rsplit_once('.') {
            return name.to_string();
        }
    }
    stem.to_string()
}

/// Every file the archive consists of: itself and, for a RAR in volumes, the
/// other volumes beside it ("name.part2.rar", or "name.r00", "name.r01").
pub fn volumes(archive: &Path) -> Vec<PathBuf> {
    let mut all = vec![archive.to_path_buf()];
    if kind(archive) != Some(Kind::Rar) {
        return all;
    }
    let (Some(dir), Some(stem)) = (
        archive.parent(),
        archive.file_stem().and_then(|s| s.to_str()),
    ) else {
        return all;
    };
    let numbered = rar_volume(archive).is_some();
    let base = base_name(archive).to_lowercase();
    let old_style = stem.to_lowercase();
    let Ok(entries) = fs::read_dir(dir) else {
        return all;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == archive || !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let name = name.to_lowercase();
        let belongs = if numbered {
            kind(&path) == Some(Kind::Rar)
                && rar_volume(&path).is_some()
                && base_name(&path).to_lowercase() == base
        } else {
            // name.r00, name.r01, ... name.s00
            name.strip_prefix(&format!("{old_style}."))
                .is_some_and(|ext| {
                    ext.len() == 3
                        && ext.starts_with(|c: char| ('r'..='z').contains(&c))
                        && ext[1..].chars().all(|c| c.is_ascii_digit())
                })
        };
        if belongs {
            all.push(path);
        }
    }
    all.sort();
    all
}

/// Puts an unpacked archive, with all its volumes, into the recycle bin.
/// On a drive without one the archive stays (`no_trash`).
pub fn remove(archive: &Path) -> Result<(), String> {
    for volume in volumes(archive) {
        crate::history::discard(&volume, false)?;
    }
    Ok(())
}

/// The archives among `paths`; folders are searched, with `recursive` also
/// their subfolders. Later volumes of a RAR are left out.
pub fn find(paths: &[PathBuf], recursive: bool) -> Vec<PathBuf> {
    crate::engine::expand_paths(paths, recursive, crate::engine::Mode::General)
        .into_iter()
        .filter(|path| is_archive(path))
        .collect()
}

/// One entry as the archive names it.
struct Entry {
    name: String,
    dir: bool,
}

/// The path inside the target folder for an entry, or `None` when the name
/// would lead out of it or is empty.
fn safe_path(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            _ => {}
        }
        if part.contains(':') {
            return None;
        }
        let clean: String = part
            .chars()
            .map(|c| {
                if matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let clean = clean.trim_end_matches([' ', '.']);
        if clean.is_empty() {
            return None;
        }
        path.push(clean);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// Decides where entries go and keeps the report.
struct Target {
    folder: PathBuf,
    files: Vec<PathBuf>,
    skipped: Vec<Failure>,
}

impl Target {
    /// With a single file or folder at the top, the archive unpacks straight
    /// into `into`; otherwise into a folder named after the archive, so that
    /// its files stay together.
    fn new(archive: &Path, into: &Path, entries: &[Entry]) -> Target {
        let tops: BTreeSet<String> = entries
            .iter()
            .filter_map(|e| safe_path(&e.name))
            .filter_map(|p| {
                p.components()
                    .next()
                    .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            })
            .collect();
        let folder = if tops.len() <= 1 {
            into.to_path_buf()
        } else {
            into.join(safe_path(&base_name(archive)).unwrap_or_else(|| "archive".into()))
        };
        Target {
            folder,
            files: Vec::new(),
            skipped: Vec::new(),
        }
    }

    fn skip(&mut self, name: &str, reason: &str) {
        self.skipped.push(Failure {
            path: PathBuf::from(name),
            reason: reason.into(),
        });
    }

    /// Where the entry is to be written, with its folder created. `None` when
    /// it is left out; the reason is noted.
    fn place(&mut self, entry: &Entry) -> Option<PathBuf> {
        let Some(inner) = safe_path(&entry.name) else {
            self.skip(&entry.name, "unsafe_path");
            return None;
        };
        let to = self.folder.join(inner);
        if entry.dir {
            let _ = fs::create_dir_all(&to);
            return None;
        }
        if to.exists() {
            self.skip(&entry.name, "target_exists");
            return None;
        }
        if let Some(parent) = to.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                self.skip(&entry.name, &e.to_string());
                return None;
            }
        }
        Some(to)
    }

    /// Writes the entry through a temporary name, so that a file that breaks
    /// off half way is not mistaken for the whole.
    fn write(&mut self, to: PathBuf, from: &mut dyn Read) -> io::Result<()> {
        let part = part_name(&to);
        let result = File::create(&part).and_then(|mut out| io::copy(from, &mut out).map(|_| ()));
        match result.and_then(|()| fs::rename(&part, &to)) {
            Ok(()) => {
                self.files.push(to);
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                Err(e)
            }
        }
    }

    fn finish(self, archive: &Path) -> Outcome {
        Outcome {
            archive: archive.to_path_buf(),
            folder: self.folder,
            files: self.files,
            skipped: self.skipped,
        }
    }
}

fn part_name(to: &Path) -> PathBuf {
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    to.with_file_name(name)
}

/// Unpacks `archive` into `into`; without it, into the folder the archive is in.
///
/// Fails with a code: `not_an_archive`, `needs_password`, `wrong_password`,
/// `missing_volume`, `damaged`, or the message of the system.
pub fn extract(
    archive: &Path,
    into: Option<&Path>,
    password: Option<&str>,
) -> Result<Outcome, String> {
    let into = into
        .map(Path::to_path_buf)
        .or_else(|| archive.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let password = password.filter(|p| !p.is_empty());
    match kind(archive) {
        Some(Kind::Zip) => extract_zip(archive, &into, password),
        Some(Kind::SevenZ) => extract_7z(archive, &into, password),
        Some(Kind::Rar) if is_archive(archive) => extract_rar(archive, &into, password),
        Some(Kind::Rar) => Err("later_volume".into()),
        None => Err("not_an_archive".into()),
    }
}

fn zip_error(e: zip::result::ZipError) -> String {
    use zip::result::ZipError;
    match e {
        ZipError::InvalidPassword => "wrong_password".into(),
        ZipError::UnsupportedArchive(why) if why.to_lowercase().contains("password") => {
            "needs_password".into()
        }
        ZipError::InvalidArchive(_) => "damaged".into(),
        ZipError::Io(e) => e.to_string(),
        other => other.to_string(),
    }
}

fn extract_zip(archive: &Path, into: &Path, password: Option<&str>) -> Result<Outcome, String> {
    let file = File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(zip_error)?;
    let mut entries = Vec::with_capacity(zip.len());
    let mut encrypted = false;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(zip_error)?;
        encrypted |= entry.encrypted();
        entries.push(Entry {
            name: entry.name().map_err(zip_error)?.into_owned(),
            dir: entry.is_dir(),
        });
    }
    if encrypted && password.is_none() {
        return Err("needs_password".into());
    }
    let mut target = Target::new(archive, into, &entries);
    for (i, entry) in entries.iter().enumerate() {
        let Some(to) = target.place(entry) else {
            continue;
        };
        let mut data = match password {
            Some(password) => zip.by_index_decrypt(i, password.as_bytes()),
            None => zip.by_index(i),
        }
        .map_err(zip_error)?;
        target.write(to, &mut data).map_err(|e| {
            // A wrong password often shows only as broken data.
            if password.is_some() {
                "wrong_password".to_string()
            } else {
                e.to_string()
            }
        })?;
    }
    Ok(target.finish(archive))
}

fn sevenz_error(e: sevenz_rust2::Error) -> String {
    use sevenz_rust2::Error;
    match e {
        Error::PasswordRequired => "needs_password".into(),
        Error::MaybeBadPassword(_) => "wrong_password".into(),
        Error::BadSignature(_)
        | Error::ChecksumVerificationFailed
        | Error::NextHeaderCrcMismatch => "damaged".into(),
        other => other.to_string(),
    }
}

fn extract_7z(archive: &Path, into: &Path, password: Option<&str>) -> Result<Outcome, String> {
    let password = match password {
        Some(password) => sevenz_rust2::Password::from(password),
        None => sevenz_rust2::Password::empty(),
    };
    let mut reader = sevenz_rust2::ArchiveReader::open(archive, password).map_err(sevenz_error)?;
    let entries: Vec<Entry> = reader
        .archive()
        .files
        .iter()
        .map(|e| Entry {
            name: e.name().to_string(),
            dir: e.is_directory(),
        })
        .collect();
    let mut target = Target::new(archive, into, &entries);
    reader
        .for_each_entries(|found, data| {
            let entry = Entry {
                name: found.name().to_string(),
                dir: found.is_directory(),
            };
            match target.place(&entry) {
                Some(to) => target.write(to, data)?,
                // The data of a skipped entry still has to be read past.
                None => {
                    io::copy(data, &mut io::sink())?;
                }
            }
            Ok(true)
        })
        .map_err(sevenz_error)?;
    Ok(target.finish(archive))
}

fn rar_error(e: unrar::error::UnrarError) -> String {
    use unrar::error::Code;
    match e.code {
        Code::MissingPassword => "needs_password".into(),
        Code::BadPassword => "wrong_password".into(),
        Code::BadData | Code::BadArchive | Code::UnknownFormat => "damaged".into(),
        Code::EOpen => "missing_volume".into(),
        _ => e.to_string(),
    }
}

fn extract_rar(archive: &Path, into: &Path, password: Option<&str>) -> Result<Outcome, String> {
    let open = || match password {
        Some(password) => unrar::Archive::with_password(archive, password),
        None => unrar::Archive::new(archive),
    };
    let mut entries = Vec::new();
    let mut encrypted = false;
    for header in open().open_for_listing().map_err(rar_error)? {
        let header = header.map_err(rar_error)?;
        encrypted |= header.is_encrypted();
        entries.push(Entry {
            name: header.filename.to_string_lossy().into_owned(),
            dir: header.is_directory(),
        });
    }
    if encrypted && password.is_none() {
        return Err("needs_password".into());
    }
    let mut target = Target::new(archive, into, &entries);
    let mut rar = open().open_for_processing().map_err(rar_error)?;
    while let Some(header) = rar.read_header().map_err(rar_error)? {
        let entry = Entry {
            name: header.entry().filename.to_string_lossy().into_owned(),
            dir: header.entry().is_directory(),
        };
        rar = match target.place(&entry) {
            Some(to) => {
                let part = part_name(&to);
                match header.extract_to(&part) {
                    Ok(next) => {
                        fs::rename(&part, &to).map_err(|e| e.to_string())?;
                        target.files.push(to);
                        next
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&part);
                        // With a wrong password the data only looks broken.
                        let bad_data = e.code == unrar::error::Code::BadData;
                        return Err(if bad_data && password.is_some() {
                            "wrong_password".into()
                        } else {
                            rar_error(e)
                        });
                    }
                }
            }
            None => header.skip().map_err(rar_error)?,
        };
    }
    Ok(target.finish(archive))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_single_file_unpacks_beside_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Dark.S01E01.zip");
        zip_with(&archive, &[("Dark.S01E01.mkv", b"video")]);
        let out = extract(&archive, None, None).unwrap();
        assert_eq!(out.folder, dir.path());
        assert_eq!(out.files, vec![dir.path().join("Dark.S01E01.mkv")]);
        assert_eq!(fs::read(&out.files[0]).unwrap(), b"video");
    }

    #[test]
    fn several_files_get_a_folder_named_after_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Album.zip");
        zip_with(
            &archive,
            &[
                ("01.mp3", b"a"),
                ("02.mp3", b"b"),
                ("cover/front.jpg", b"c"),
            ],
        );
        let into = dir.path().join("out");
        let out = extract(&archive, Some(&into), None).unwrap();
        assert_eq!(out.folder, into.join("Album"));
        assert_eq!(out.files.len(), 3);
        assert!(into.join("Album/cover/front.jpg").is_file());
    }

    #[test]
    fn nothing_is_overwritten_and_nothing_leaves_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        fs::create_dir(&inner).unwrap();
        let archive = inner.join("mixed.zip");
        zip_with(
            &archive,
            &[
                ("keep.txt", b"new"),
                ("../escaped.txt", b"x"),
                ("C:/Windows/evil.txt", b"x"),
                ("fresh.txt", b"ok"),
            ],
        );
        fs::create_dir(inner.join("mixed")).unwrap();
        fs::write(inner.join("mixed/keep.txt"), b"old").unwrap();
        let out = extract(&archive, None, None).unwrap();
        assert_eq!(fs::read(inner.join("mixed/keep.txt")).unwrap(), b"old");
        assert_eq!(out.files, vec![inner.join("mixed/fresh.txt")]);
        let reasons: Vec<&str> = out.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(reasons, vec!["target_exists", "unsafe_path", "unsafe_path"]);
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[test]
    fn a_7z_archive_is_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("Heat (1995).mkv"), b"film").unwrap();
        let archive = dir.path().join("Heat.7z");
        sevenz_rust2::compress_to_path(&source, &archive).unwrap();
        let into = dir.path().join("out");
        let out = extract(&archive, Some(&into), None).unwrap();
        assert_eq!(out.files.len(), 1);
        assert_eq!(fs::read(&out.files[0]).unwrap(), b"film");
    }

    #[test]
    fn what_is_no_archive_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.txt");
        fs::write(&text, b"x").unwrap();
        assert_eq!(extract(&text, None, None), Err("not_an_archive".into()));
        let broken = dir.path().join("broken.zip");
        fs::write(&broken, b"this is not a zip file").unwrap();
        assert_eq!(extract(&broken, None, None), Err("damaged".into()));
    }

    #[test]
    fn only_the_first_volume_of_a_rar_counts() {
        let dir = tempfile::tempdir().unwrap();
        let names = [
            "Film.part1.rar",
            "Film.part2.rar",
            "Film.part10.rar",
            "Other.part1.rar",
            "Old.rar",
            "Old.r00",
            "Old.r01",
            "Old.nfo",
        ];
        for name in names {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let at = |name: &str| dir.path().join(name);
        assert!(is_archive(&at("Film.part1.rar")));
        assert!(!is_archive(&at("Film.part2.rar")));
        assert!(is_archive(&at("Old.rar")));
        assert!(!is_archive(&at("Old.r00")));
        assert_eq!(
            volumes(&at("Film.part1.rar")),
            vec![
                at("Film.part1.rar"),
                at("Film.part10.rar"),
                at("Film.part2.rar")
            ]
        );
        assert_eq!(
            volumes(&at("Old.rar")),
            vec![at("Old.r00"), at("Old.r01"), at("Old.rar")]
        );
        assert_eq!(base_name(&at("Film.part1.rar")), "Film");
    }
}
