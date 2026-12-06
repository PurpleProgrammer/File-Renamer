//! Reads from a video file what it holds: picture size, codecs, audio
//! channels and languages. Matroska (mkv, webm) and MP4 (mp4, m4v, mov) are
//! read from the file itself; for the rest the file name is asked.

use crate::template::{Value, Values};
use regex::Regex;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

/// The template keys this module fills.
pub const KEYS: &[&str] = &["vf", "vc", "ac", "channels", "resolution", "lang"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Audio {
    pub codec: String,
    /// Number of channels, the bass channel included.
    pub channels: u32,
    /// Two letters where the language has them ("de"), else three.
    pub language: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio: Vec<Audio>,
}

/// More than this is not read into memory for one file's track list.
const MAX_HEADER: u64 = 64 * 1024 * 1024;

type Cache = HashMap<PathBuf, (u64, Option<SystemTime>, Option<Info>)>;

/// What the file says about itself; `None` when it cannot be read or is of
/// a kind this module does not know. Answers are remembered until the file
/// changes, so that a preview does not read every file again.
pub fn read(path: &Path) -> Option<Info> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (meta.len(), meta.modified().ok());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((len, time, info)) = cache.lock().ok()?.get(path) {
        if (*len, *time) == stamp {
            return info.clone();
        }
    }
    let info = read_file(path);
    if let Ok(mut cache) = cache.lock() {
        cache.insert(path.to_path_buf(), (stamp.0, stamp.1, info.clone()));
    }
    info
}

fn read_file(path: &Path) -> Option<Info> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let info = if magic[..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        matroska(&mut file)
    } else if matches!(
        &magic[4..8],
        b"ftyp" | b"moov" | b"mdat" | b"free" | b"wide" | b"skip"
    ) {
        mp4(&mut file)
    } else {
        None
    }?;
    (info.width > 0 || !info.audio.is_empty()).then_some(info)
}

/// Puts the values into `values`. What the file does not say is taken from
/// `stem`, the file name without extension, as far as it says anything.
pub fn fill(info: Option<&Info>, stem: &str, values: &mut Values) {
    let named = from_name(stem);
    let mut put = |key: &str, text: String| {
        if !text.is_empty() {
            values.insert(key.to_string(), Value::Text(text));
        }
    };
    let Some(info) = info else {
        put("vf", named.0);
        put("vc", named.1);
        put("ac", named.2);
        return;
    };
    if info.width > 0 && info.height > 0 {
        put("resolution", format!("{}x{}", info.width, info.height));
        put("vf", format(info.width, info.height));
    } else {
        put("vf", named.0);
    }
    put(
        "vc",
        Some(info.video_codec.clone())
            .filter(|c| !c.is_empty())
            .unwrap_or(named.1),
    );
    match info.audio.first() {
        Some(first) => {
            put(
                "ac",
                Some(first.codec.clone())
                    .filter(|c| !c.is_empty())
                    .unwrap_or(named.2),
            );
            put("channels", layout(first.channels));
        }
        None => put("ac", named.2),
    }
    let mut languages: Vec<&str> = Vec::new();
    for track in &info.audio {
        if !track.language.is_empty() && !languages.contains(&track.language.as_str()) {
            languages.push(&track.language);
        }
    }
    put("lang", languages.join("+"));
}

/// "1080p" and its kind. Wide films are lower than their class says
/// (1920x800), so the width counts as well.
fn format(width: u32, height: u32) -> String {
    let class = if width >= 3800 || height >= 2000 {
        2160
    } else if width >= 2500 || height >= 1400 {
        1440
    } else if width >= 1900 || height >= 1000 {
        1080
    } else if width >= 1260 || height >= 700 {
        720
    } else if height >= 560 {
        576
    } else if height >= 520 {
        540
    } else if width >= 840 || height >= 460 {
        480
    } else {
        height
    };
    format!("{class}p")
}

fn layout(channels: u32) -> String {
    match channels {
        0 => String::new(),
        6..=8 => format!("{}.1", channels - 1),
        n => format!("{n}.0"),
    }
}

/// Picture format, video codec and audio codec as the file name tells them.
fn from_name(stem: &str) -> (String, String, String) {
    static TAGS: OnceLock<[Regex; 3]> = OnceLock::new();
    let [vf, vc, ac] = TAGS.get_or_init(|| {
        [
            r"(?i)\b(2160p|1440p|1080p|720p|576p|480p|4k|uhd)\b",
            r"(?i)\b(x264|h\.?264|avc|x265|h\.?265|hevc|av1|xvid|divx|vp9)\b",
            r"(?i)\b(e-?ac-?3|ddp|dd\+|ac-?3|dd|aac|dts|truehd|flac|opus|mp3)(?:\d\.\d)?\b",
        ]
        .map(|p| Regex::new(p).unwrap())
    });
    let find = |re: &Regex| {
        re.captures(stem)
            .map(|c| c[1].to_lowercase())
            .unwrap_or_default()
    };
    let vf = match find(vf).as_str() {
        "4k" | "uhd" => "2160p".to_string(),
        other => other.to_string(),
    };
    let vc = match find(vc).replace('.', "").as_str() {
        "x264" | "h264" | "avc" => "H264",
        "x265" | "h265" | "hevc" => "H265",
        "av1" => "AV1",
        "vp9" => "VP9",
        "xvid" => "XviD",
        "divx" => "DivX",
        _ => "",
    };
    let ac = match find(ac).replace('-', "").as_str() {
        "eac3" | "ddp" | "dd+" => "EAC3",
        "ac3" | "dd" => "AC3",
        "aac" => "AAC",
        "dts" => "DTS",
        "truehd" => "TrueHD",
        "flac" => "FLAC",
        "opus" => "Opus",
        "mp3" => "MP3",
        _ => "",
    };
    (vf, vc.to_string(), ac.to_string())
}

/// "ger", "deu" and "de-CH" all become "de"; unknown codes stay as they are,
/// "undetermined" and its kind become nothing.
fn language(code: &str) -> String {
    let code = code.trim().to_lowercase();
    let code = code.split(['-', '_']).next().unwrap_or("");
    let short = match code {
        "ger" | "deu" => "de",
        "eng" => "en",
        "fre" | "fra" => "fr",
        "ita" => "it",
        "spa" => "es",
        "por" => "pt",
        "dut" | "nld" => "nl",
        "jpn" => "ja",
        "kor" => "ko",
        "chi" | "zho" => "zh",
        "rus" => "ru",
        "pol" => "pl",
        "tur" => "tr",
        "swe" => "sv",
        "nor" | "nob" => "no",
        "dan" => "da",
        "fin" => "fi",
        "cze" | "ces" => "cs",
        "hun" => "hu",
        "gre" | "ell" => "el",
        "heb" => "he",
        "ara" => "ar",
        "hin" => "hi",
        "tha" => "th",
        "ukr" => "uk",
        "und" | "mis" | "mul" | "zxx" | "qaa" | "" => "",
        other => other,
    };
    short.to_string()
}

// ---------------------------------------------------------------- Matroska

const EBML_HEADER: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const LANGUAGE: u32 = 0x22_B59C;
const LANGUAGE_BCP47: u32 = 0x22_B59D;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
const AUDIO: u32 = 0xE1;
const CHANNELS: u32 = 0x9F;

/// Reads an element's id and size. The size is `None` when the file leaves
/// it open, as live recordings do.
fn element(read: &mut impl Read) -> Option<(u32, Option<u64>)> {
    let mut first = [0u8; 1];
    read.read_exact(&mut first).ok()?;
    let id_len = first[0].leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let mut id = first[0] as u32;
    for _ in 1..id_len {
        read.read_exact(&mut first).ok()?;
        id = id << 8 | first[0] as u32;
    }
    read.read_exact(&mut first).ok()?;
    let size_len = first[0].leading_zeros() as usize + 1;
    if size_len > 8 {
        return None;
    }
    let mut size = (first[0] as u64) & (0xFF >> size_len);
    let mut open = size == (0xFF >> size_len) as u64;
    for _ in 1..size_len {
        read.read_exact(&mut first).ok()?;
        open &= first[0] == 0xFF;
        size = size << 8 | first[0] as u64;
    }
    Some((id, (!open).then_some(size)))
}

/// The elements directly inside `data`, each with its content.
fn children(mut data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut found = Vec::new();
    while !data.is_empty() {
        let Some((id, Some(size))) = element(&mut data) else {
            break;
        };
        let size = (size as usize).min(data.len());
        found.push((id, &data[..size]));
        data = &data[size..];
    }
    found
}

fn number(data: &[u8]) -> u32 {
    data.iter()
        .fold(0u64, |n, &b| n << 8 | b as u64)
        .min(u32::MAX as u64) as u32
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data)
        .trim_matches('\0')
        .trim()
        .to_string()
}

fn matroska(file: &mut (impl Read + Seek)) -> Option<Info> {
    let (id, size) = element(file)?;
    if id != EBML_HEADER {
        return None;
    }
    skip(file, size?)?;
    let (id, _) = element(file)?;
    if id != SEGMENT {
        return None;
    }
    // The track list stands before the picture and sound data.
    for _ in 0..64 {
        let (id, size) = element(file)?;
        match id {
            TRACKS => {
                let size = size?;
                if size > MAX_HEADER {
                    return None;
                }
                let mut data = Vec::new();
                file.take(size).read_to_end(&mut data).ok()?;
                return Some(matroska_tracks(&data));
            }
            CLUSTER => return None,
            _ => skip(file, size?)?,
        }
    }
    None
}

fn skip(file: &mut impl Seek, bytes: u64) -> Option<()> {
    file.seek(SeekFrom::Current(i64::try_from(bytes).ok()?))
        .ok()
        .map(|_| ())
}

fn matroska_tracks(data: &[u8]) -> Info {
    let mut info = Info::default();
    for (id, entry) in children(data) {
        if id != TRACK_ENTRY {
            continue;
        }
        let mut kind = 0;
        let mut codec = String::new();
        let mut four = String::new();
        // A track that names no language is English, says the format.
        let mut lang = "eng".to_string();
        let mut tagged = None;
        let (mut width, mut height, mut channels) = (0, 0, 1);
        for (id, value) in children(entry) {
            match id {
                TRACK_TYPE => kind = number(value),
                CODEC_ID => codec = text(value),
                // Video in the old Windows manner: the codec is four
                // letters inside a header.
                CODEC_PRIVATE => {
                    if let Some(letters) = value.get(16..20) {
                        four = String::from_utf8_lossy(letters).to_uppercase();
                    }
                }
                LANGUAGE => lang = text(value),
                LANGUAGE_BCP47 => tagged = Some(text(value)),
                VIDEO => {
                    for (id, value) in children(value) {
                        match id {
                            PIXEL_WIDTH => width = number(value),
                            PIXEL_HEIGHT => height = number(value),
                            _ => {}
                        }
                    }
                }
                AUDIO => {
                    for (id, value) in children(value) {
                        if id == CHANNELS {
                            channels = number(value);
                        }
                    }
                }
                _ => {}
            }
        }
        match kind {
            1 if info.width == 0 => {
                info.width = width;
                info.height = height;
                info.video_codec = if codec == "V_MS/VFW/FOURCC" {
                    windows_codec(&four).to_string()
                } else {
                    matroska_codec(&codec).to_string()
                };
            }
            2 => info.audio.push(Audio {
                codec: matroska_codec(&codec).to_string(),
                channels,
                language: language(&tagged.unwrap_or(lang)),
            }),
            _ => {}
        }
    }
    info
}

fn matroska_codec(id: &str) -> &'static str {
    const NAMES: &[(&str, &str)] = &[
        ("V_MPEG4/ISO/AVC", "H264"),
        ("V_MPEGH/ISO/HEVC", "H265"),
        ("V_AV1", "AV1"),
        ("V_VP9", "VP9"),
        ("V_VP8", "VP8"),
        ("V_MPEG2", "MPEG2"),
        ("V_MPEG1", "MPEG1"),
        ("V_MPEG4/", "MPEG4"),
        ("V_THEORA", "Theora"),
        ("A_AAC", "AAC"),
        ("A_AC3", "AC3"),
        ("A_EAC3", "EAC3"),
        ("A_DTS", "DTS"),
        ("A_TRUEHD", "TrueHD"),
        ("A_MLP", "TrueHD"),
        ("A_FLAC", "FLAC"),
        ("A_OPUS", "Opus"),
        ("A_VORBIS", "Vorbis"),
        ("A_MPEG/L3", "MP3"),
        ("A_MPEG/L2", "MP2"),
        ("A_PCM", "PCM"),
        ("A_ALAC", "ALAC"),
    ];
    NAMES
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .map(|(_, name)| *name)
        .unwrap_or("")
}

fn windows_codec(four: &str) -> &'static str {
    match four {
        "XVID" => "XviD",
        "DIVX" | "DX50" | "DIV3" | "DIV4" | "DIV5" => "DivX",
        "H264" | "X264" | "AVC1" => "H264",
        "HEVC" | "H265" | "X265" | "HVC1" => "H265",
        "MP42" | "MP43" | "MP4V" | "FMP4" | "MPG4" => "MPEG4",
        "WVC1" | "WMV3" => "VC1",
        _ => "",
    }
}

// --------------------------------------------------------------------- MP4

/// The boxes directly inside `data`: type and content.
fn boxes(mut data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    while data.len() >= 8 {
        let mut size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let kind = [data[4], data[5], data[6], data[7]];
        let mut header = 8;
        if size == 1 && data.len() >= 16 {
            size =
                u64::from_be_bytes(data[8..16].try_into().unwrap()).min(usize::MAX as u64) as usize;
            header = 16;
        } else if size == 0 {
            size = data.len();
        }
        if size < header || size > data.len() {
            break;
        }
        found.push((kind, &data[header..size]));
        data = &data[size..];
    }
    found
}

fn inside<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data)
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, content)| content)
}

fn mp4(file: &mut (impl Read + Seek)) -> Option<Info> {
    // The list of tracks is in "moov", before or after the data itself.
    let mut moov = None;
    for _ in 0..256 {
        let mut head = [0u8; 16];
        file.read_exact(&mut head[..8]).ok()?;
        let mut size = u32::from_be_bytes(head[..4].try_into().unwrap()) as u64;
        let mut header = 8;
        if size == 1 {
            file.read_exact(&mut head[8..]).ok()?;
            size = u64::from_be_bytes(head[8..].try_into().unwrap());
            header = 16;
        }
        if &head[4..8] == b"moov" {
            let size = match size {
                0 => MAX_HEADER,
                size => size.checked_sub(header)?,
            };
            if size > MAX_HEADER {
                return None;
            }
            let mut data = Vec::new();
            file.take(size).read_to_end(&mut data).ok()?;
            moov = Some(data);
            break;
        }
        // Size 0: the box runs to the end of the file, nothing follows.
        skip(file, size.checked_sub(header)?)?;
    }
    let moov = moov?;

    let mut info = Info::default();
    for (kind, trak) in boxes(&moov) {
        if &kind != b"trak" {
            continue;
        }
        let Some(mdia) = inside(trak, b"mdia") else {
            continue;
        };
        let handler = inside(mdia, b"hdlr").and_then(|h| h.get(8..12));
        let entry = inside(mdia, b"minf")
            .and_then(|minf| inside(minf, b"stbl"))
            .and_then(|stbl| inside(stbl, b"stsd"))
            .and_then(|stsd| stsd.get(8..))
            .and_then(|entries| boxes(entries).into_iter().next());
        let Some((codec, body)) = entry else {
            continue;
        };
        let word = |at: usize| {
            body.get(at..at + 2)
                .map(|b| u16::from_be_bytes([b[0], b[1]]) as u32)
                .unwrap_or(0)
        };
        match handler {
            Some(b"vide") if info.width == 0 => {
                info.width = word(24);
                info.height = word(26);
                info.video_codec = mp4_codec(&codec).to_string();
            }
            Some(b"soun") => {
                // The sound entry is 28 bytes long, then its own boxes follow.
                let extra = body.get(28..).unwrap_or(&[]);
                let channels = inside(extra, b"dac3")
                    .and_then(|d| Some(dolby(*d.get(1)? >> 3, *d.get(1)? >> 2)))
                    .or_else(|| {
                        inside(extra, b"dec3")
                            .and_then(|d| Some(dolby(*d.get(3)? >> 1, *d.get(3)?)))
                    })
                    .unwrap_or_else(|| word(16));
                info.audio.push(Audio {
                    codec: mp4_codec(&codec).to_string(),
                    channels,
                    language: inside(mdia, b"mdhd").map(mdhd_language).unwrap_or_default(),
                });
            }
            _ => {}
        }
    }
    Some(info)
}

/// Channels of a Dolby Digital track from its channel mode and bass flag.
fn dolby(mode: u8, bass: u8) -> u32 {
    const FULL: [u32; 8] = [2, 1, 2, 3, 3, 4, 4, 5];
    FULL[(mode & 7) as usize] + (bass & 1) as u32
}

/// The language is three letters of five bits each.
fn mdhd_language(mdhd: &[u8]) -> String {
    let at = if mdhd.first() == Some(&1) { 32 } else { 20 };
    let Some(bytes) = mdhd.get(at..at + 2) else {
        return String::new();
    };
    let packed = u16::from_be_bytes([bytes[0], bytes[1]]);
    let letters: String = [10, 5, 0]
        .iter()
        .map(|shift| (((packed >> shift) & 0x1F) as u8 + 0x60) as char)
        .collect();
    if letters.chars().all(|c| c.is_ascii_lowercase()) {
        language(&letters)
    } else {
        String::new()
    }
}

fn mp4_codec(kind: &[u8; 4]) -> &'static str {
    match kind {
        b"avc1" | b"avc3" => "H264",
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => "H265",
        b"av01" => "AV1",
        b"vp09" => "VP9",
        b"vp08" => "VP8",
        b"mp4v" => "MPEG4",
        b"mp4a" => "AAC",
        b"ac-3" => "AC3",
        b"ec-3" => "EAC3",
        b"dtsc" | b"dtsh" | b"dtsl" | b"dtse" | b"dtsx" => "DTS",
        b"mlpa" => "TrueHD",
        b"fLaC" => "FLAC",
        b"Opus" => "Opus",
        b"alac" => "ALAC",
        b".mp3" => "MP3",
        _ => "",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn el(id: &[u8], content: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.push(0x01);
        out.extend_from_slice(&(content.len() as u64).to_be_bytes()[1..]);
        out.extend_from_slice(content);
        out
    }

    /// A Matroska file with a wide HEVC picture, German Dolby sound with six
    /// channels and a second sound track that names no language.
    pub(crate) fn sample_mkv() -> Vec<u8> {
        let video = [
            el(&[0x83], &[1]),
            el(&[0x86], b"V_MPEGH/ISO/HEVC"),
            el(
                &[0xE0],
                &[el(&[0xB0], &[0x07, 0x80]), el(&[0xBA], &[0x03, 0x20])].concat(),
            ),
        ]
        .concat();
        let german = [
            el(&[0x83], &[2]),
            el(&[0x86], b"A_EAC3"),
            el(&[0x22, 0xB5, 0x9C], b"ger"),
            el(&[0xE1], &el(&[0x9F], &[6])),
        ]
        .concat();
        let other = [
            el(&[0x83], &[2]),
            el(&[0x86], b"A_AAC"),
            el(&[0xE1], &el(&[0x9F], &[2])),
        ]
        .concat();
        let tracks = [
            el(&[0xAE], &video),
            el(&[0xAE], &german),
            el(&[0xAE], &other),
        ]
        .concat();
        let mut file = el(&[0x1A, 0x45, 0xDF, 0xA3], &[]);
        // The segment leaves its size open.
        file.extend_from_slice(&[
            0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        ]);
        file.extend(el(&[0x15, 0x49, 0xA9, 0x66], b"general information"));
        file.extend(el(&[0x16, 0x54, 0xAE, 0x6B], &tracks));
        file.extend(el(&[0x1F, 0x43, 0xB6, 0x75], &[0; 32]));
        file
    }

    fn bx(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut out = ((content.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(content);
        out
    }

    fn trak(handler: &[u8; 4], lang: [u8; 3], codec: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let packed = lang
            .iter()
            .fold(0u16, |n, letter| n << 5 | (letter - 0x60) as u16);
        let mut mdhd = vec![0u8; 20];
        mdhd.extend_from_slice(&packed.to_be_bytes());
        mdhd.extend_from_slice(&[0, 0]);
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(&[0; 13]);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(bx(codec, body));
        let minf = bx(b"minf", &bx(b"stbl", &bx(b"stsd", &stsd)));
        let mdia = [bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr), minf].concat();
        bx(
            b"trak",
            &[bx(b"tkhd", &[0; 84]), bx(b"mdia", &mdia)].concat(),
        )
    }

    /// An MP4 file whose track list follows the data: H.264 in 1280x720 and
    /// English Dolby Digital Plus with six channels.
    fn sample_mp4() -> Vec<u8> {
        let mut picture = vec![0u8; 78];
        picture[24..26].copy_from_slice(&1280u16.to_be_bytes());
        picture[26..28].copy_from_slice(&720u16.to_be_bytes());
        let mut sound = vec![0u8; 28];
        sound[16..18].copy_from_slice(&2u16.to_be_bytes());
        sound.extend(bx(b"dec3", &[0x07, 0xC0, 0x20, 0x0F, 0x00]));
        let moov = [
            bx(b"mvhd", &[0; 100]),
            trak(b"vide", *b"und", b"avc1", &picture),
            trak(b"soun", *b"eng", b"ec-3", &sound),
        ]
        .concat();
        [
            bx(b"ftyp", b"isom\0\0\0\0isom"),
            bx(b"mdat", &[0; 64]),
            bx(b"moov", &moov),
        ]
        .concat()
    }

    fn info_of(name: &str, bytes: &[u8]) -> Option<Info> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        read(&path)
    }

    fn value(values: &Values, key: &str) -> String {
        match values.get(key) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        }
    }

    #[test]
    fn a_matroska_file_tells_picture_sound_and_languages() {
        let info = info_of("a.mkv", &sample_mkv()).unwrap();
        assert_eq!((info.width, info.height), (1920, 800));
        let mut values = Values::new();
        fill(Some(&info), "a", &mut values);
        assert_eq!(value(&values, "resolution"), "1920x800");
        // A wide picture: 800 lines, still the 1080p class.
        assert_eq!(value(&values, "vf"), "1080p");
        assert_eq!(value(&values, "vc"), "H265");
        assert_eq!(value(&values, "ac"), "EAC3");
        assert_eq!(value(&values, "channels"), "5.1");
        assert_eq!(value(&values, "lang"), "de+en");
    }

    #[test]
    fn an_mp4_file_tells_picture_sound_and_languages() {
        let info = info_of("a.mp4", &sample_mp4()).unwrap();
        let mut values = Values::new();
        fill(Some(&info), "a", &mut values);
        assert_eq!(value(&values, "resolution"), "1280x720");
        assert_eq!(value(&values, "vf"), "720p");
        assert_eq!(format(960, 540), "540p");
        assert_eq!(format(1024, 576), "576p");
        assert_eq!(format(854, 360), "480p");
        assert_eq!(format(3840, 1600), "2160p");
        assert_eq!(value(&values, "vc"), "H264");
        assert_eq!(value(&values, "ac"), "EAC3");
        assert_eq!(value(&values, "channels"), "5.1");
        assert_eq!(value(&values, "lang"), "en");
    }

    #[test]
    fn a_file_that_cannot_be_read_falls_back_on_its_name() {
        assert_eq!(info_of("a.mkv", b"not a video at all"), None);
        assert_eq!(info_of("cut.mkv", &sample_mkv()[..40]), None);
        assert_eq!(info_of("cut.mp4", &sample_mp4()[..150]), None);

        let mut values = Values::new();
        fill(
            None,
            "The.Matrix.1999.1080p.BluRay.x264.DTS-GRP",
            &mut values,
        );
        assert_eq!(value(&values, "vf"), "1080p");
        assert_eq!(value(&values, "vc"), "H264");
        assert_eq!(value(&values, "ac"), "DTS");
        assert_eq!(value(&values, "lang"), "");

        let mut values = Values::new();
        fill(
            None,
            "Knives.Out.2019.UHD.WEB-DL.DDP5.1.HEVC-FGT",
            &mut values,
        );
        assert_eq!(value(&values, "vf"), "2160p");
        assert_eq!(value(&values, "vc"), "H265");
        assert_eq!(value(&values, "ac"), "EAC3");

        let mut values = Values::new();
        fill(None, "Holiday 2019", &mut values);
        assert!(values.is_empty());
    }

    #[test]
    fn damaged_files_are_read_without_harm() {
        let mut seed = 0x2545_F491u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for sample in [sample_mkv(), sample_mp4()] {
            for _ in 0..3000 {
                let mut bytes = sample.clone();
                for _ in 0..1 + next() % 4 {
                    let at = next() % bytes.len();
                    bytes[at] = next() as u8;
                }
                bytes.truncate(1 + next() % bytes.len());
                let mut file = std::io::Cursor::new(bytes);
                let _ = matroska(&mut file);
                file.set_position(0);
                let _ = mp4(&mut file);
            }
        }
    }

    #[test]
    fn a_changed_file_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mkv");
        std::fs::write(&path, b"still downloading").unwrap();
        assert_eq!(read(&path), None);
        std::fs::write(&path, sample_mkv()).unwrap();
        assert!(read(&path).is_some());
    }
}
