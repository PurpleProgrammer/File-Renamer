//! Reads values from the files themselves: audio tags and photo metadata.

use crate::template::{Value, Values};
use chrono::{DateTime, Local, NaiveDateTime};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

pub const VIDEO_EXT: &[&str] = &[
    "mkv", "mp4", "avi", "mov", "m4v", "wmv", "mpg", "mpeg", "ts", "m2ts", "webm", "flv", "ogv",
];
pub const SUBTITLE_EXT: &[&str] = &["srt", "sub", "idx", "ass", "ssa", "vtt", "smi"];
pub const AUDIO_EXT: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "aiff", "aif", "wv", "ape", "mpc", "wma",
];
pub const PHOTO_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "tif", "tiff", "webp", "avif", "dng", "cr2", "cr3",
    "nef", "arw", "orf", "rw2", "raf",
];

pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

pub fn modified(path: &Path) -> Option<NaiveDateTime> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Local>::from(time).naive_local())
}

/// Values from audio tags: artist, albumartist, album, title, track, disc, year, genre.
pub fn music_values(path: &Path, values: &mut Values) -> Result<(), String> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::{Accessor, ItemKey};

    let tagged = lofty::read_from_path(path).map_err(|e| e.to_string())?;
    let tag = tagged
        .primary_tag()
        .or_else(|| tagged.first_tag())
        .ok_or_else(|| "no_tags".to_string())?;

    let mut put = |key: &str, text: Option<String>| {
        if let Some(t) = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            values.insert(key.to_string(), Value::Text(t));
        }
    };
    put("artist", tag.artist().map(|s| s.to_string()));
    put("album", tag.album().map(|s| s.to_string()));
    put("title", tag.title().map(|s| s.to_string()));
    put("genre", tag.genre().map(|s| s.to_string()));
    put(
        "albumartist",
        tag.get_string(&ItemKey::AlbumArtist)
            .map(String::from)
            .or_else(|| tag.artist().map(|s| s.to_string())),
    );
    if let Some(n) = tag.track() {
        values.insert("track".into(), Value::Num(n as i64));
    }
    if let Some(n) = tag.disk() {
        values.insert("disc".into(), Value::Num(n as i64));
    }
    if let Some(y) = tag.year() {
        values.insert("year".into(), Value::Num(y as i64));
    }
    Ok(())
}

/// Values from photo metadata: date (capture time), camera, make.
/// Falls back to the file's modification time when there is no capture time.
pub fn photo_values(path: &Path, values: &mut Values) -> Result<(), String> {
    let mut date: Option<NaiveDateTime> = None;
    if let Ok(file) = File::open(path) {
        let mut reader = BufReader::new(file);
        // Many cameras and tools write slightly malformed metadata; keep what is readable.
        let mut exif_reader = exif::Reader::new();
        exif_reader.continue_on_error(true);
        let data = exif_reader
            .read_from_container(&mut reader)
            .or_else(|e| e.distill_partial_result(|_| {}));
        if let Ok(data) = data {
            for tag in [
                exif::Tag::DateTimeOriginal,
                exif::Tag::DateTimeDigitized,
                exif::Tag::DateTime,
            ] {
                if let Some(text) = ascii(&data, tag) {
                    if let Ok(d) = NaiveDateTime::parse_from_str(text.trim(), "%Y:%m:%d %H:%M:%S") {
                        date = Some(d);
                        break;
                    }
                }
            }
            if let Some(model) = ascii(&data, exif::Tag::Model) {
                values.insert("camera".into(), Value::Text(model.trim().to_string()));
            }
            if let Some(make) = ascii(&data, exif::Tag::Make) {
                values.insert("make".into(), Value::Text(make.trim().to_string()));
            }
        }
    }
    let from_exif = date.is_some();
    match date.or_else(|| modified(path)) {
        Some(d) => {
            values.insert("date".into(), Value::Date(d));
            values.insert(
                "datesource".into(),
                Value::text(if from_exif { "exif" } else { "file" }),
            );
            Ok(())
        }
        None => Err("no_date".into()),
    }
}

fn ascii(data: &exif::Exif, tag: exif::Tag) -> Option<String> {
    let field = data.get_field(tag, exif::In::PRIMARY)?;
    match &field.value {
        exif::Value::Ascii(parts) => parts
            .first()
            .map(|bytes| {
                String::from_utf8_lossy(bytes)
                    .trim_matches('\0')
                    .to_string()
            })
            .filter(|s| !s.trim().is_empty()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal JPEG whose metadata ends with a stray "next IFD" pointer,
    /// as written by some tools. The capture time must still be found.
    #[test]
    fn reads_capture_time_from_imperfect_metadata() {
        let mut tiff: Vec<u8> = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0: Model, pointer to the Exif IFD.
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&[0x10, 0x01, 2, 0]);
        tiff.extend_from_slice(&6u32.to_le_bytes());
        tiff.extend_from_slice(&38u32.to_le_bytes());
        tiff.extend_from_slice(&[0x69, 0x87, 4, 0]);
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&44u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), 38);
        tiff.extend_from_slice(b"X100V\0");
        // Exif IFD: DateTimeOriginal, then a next-IFD pointer that should be zero.
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&[0x03, 0x90, 2, 0]);
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&62u32.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        assert_eq!(tiff.len(), 62);
        tiff.extend_from_slice(b"2024:07:14 09:30:05\0");

        let mut jpeg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.jpg");
        std::fs::write(&path, jpeg).unwrap();
        let mut values = Values::new();
        photo_values(&path, &mut values).unwrap();
        assert_eq!(values.get("datesource"), Some(&Value::text("exif")));
        assert_eq!(values.get("camera"), Some(&Value::text("X100V")));
        match values.get("date") {
            Some(Value::Date(d)) => assert_eq!(
                d.format("%Y-%m-%d %H:%M:%S").to_string(),
                "2024-07-14 09:30:05"
            ),
            other => panic!("no date: {other:?}"),
        }
    }
}
