//! When the subtitles of a Matroska file appear.
//!
//! Only the times are wanted, so the picture subtitles of a Blu-ray need no
//! text recognition. The file is not read as a whole: where its index lists
//! the subtitles they are looked up directly, otherwise the headers of the
//! blocks are read and the pictures and sound between them skipped.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CUES: u32 = 0x1C53_BB6B;
const CLUSTER: u32 = 0x1F43_B675;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const SIMPLE_BLOCK: u32 = 0xA3;
const CLUSTER_TIME: u32 = 0xE7;

/// Tracks, index and the like are held in memory; anything larger is damaged.
const MAX_ELEMENT: u64 = 256 * 1024 * 1024;
/// A subtitle picture is far smaller than this, even unpacked.
const MAX_SUBTITLE: u64 = 16 * 1024 * 1024;
/// With fewer entries the index does not list the subtitles one by one.
const MIN_INDEXED: usize = 100;
/// Two pictures closer than this are one line that is redrawn (seconds).
const REDRAWN: f64 = 0.3;

/// A subtitle track and the seconds at which its lines appear.
#[derive(Debug, Clone, PartialEq)]
pub struct Times {
    /// The track number in the file.
    pub track: u64,
    /// Language as the file says it, `en` or `eng`.
    pub language: String,
    pub name: String,
    pub starts: Vec<f64>,
}

struct Track {
    number: u64,
    language: String,
    name: String,
    pgs: bool,
    packing: Packing,
}

enum Packing {
    None,
    Zlib,
    /// These bytes were taken off the front of every block.
    Stripped(Vec<u8>),
    Unknown,
}

fn bad<E>(_: E) -> String {
    "unreadable".into()
}

/// Length of a variable-size number from its first byte, 1 to 8.
fn width(first: u8) -> Option<usize> {
    (first != 0).then(|| first.leading_zeros() as usize + 1)
}

/// A size, `None` when the file leaves it open.
fn number(bytes: &[u8]) -> Option<(Option<u64>, usize)> {
    let width = width(*bytes.first()?)?;
    let mut value = u64::from(bytes[0]) & ((1u64 << (8 - width)) - 1);
    for byte in bytes.get(1..width)? {
        value = value << 8 | u64::from(*byte);
    }
    let open = value == (1u64 << (7 * width)) - 1;
    Some(((!open).then_some(value), width))
}

/// The elements directly inside `data`; stops where it is damaged.
fn children(mut data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut list = Vec::new();
    while let Some(id_width) = data.first().and_then(|b| width(*b)).filter(|w| *w <= 4) {
        let Some(id) = data.get(..id_width) else {
            break;
        };
        let id = id.iter().fold(0u32, |v, b| v << 8 | u32::from(*b));
        let Some((Some(size), size_width)) = number(&data[id_width..]) else {
            break;
        };
        let start = id_width + size_width;
        let Some(end) = usize::try_from(size)
            .ok()
            .and_then(|s| s.checked_add(start))
            .filter(|end| *end <= data.len())
        else {
            break;
        };
        list.push((id, &data[start..end]));
        data = &data[end..];
    }
    list
}

fn child(data: &[u8], id: u32) -> Option<&[u8]> {
    children(data)
        .into_iter()
        .find(|(found, _)| *found == id)
        .map(|(_, body)| body)
}

fn uint(data: &[u8]) -> u64 {
    data.iter()
        .take(8)
        .fold(0, |value, byte| value << 8 | u64::from(*byte))
}

fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data)
        .trim_end_matches('\0')
        .to_string()
}

struct Reader {
    file: BufReader<File>,
    at: u64,
    size: u64,
}

impl Reader {
    fn open(path: &Path) -> Result<Reader, String> {
        let file = File::open(path).map_err(bad)?;
        let size = file.metadata().map_err(bad)?.len();
        Ok(Reader {
            // Small, because most of what follows a header is skipped.
            file: BufReader::with_capacity(16 * 1024, file),
            at: 0,
            size,
        })
    }

    fn go(&mut self, to: u64) -> Result<(), String> {
        let step = i64::try_from(to)
            .and_then(|to| i64::try_from(self.at).map(|at| to - at))
            .map_err(bad)?;
        self.file.seek_relative(step).map_err(bad)?;
        self.at = to;
        Ok(())
    }

    fn take(&mut self, length: u64) -> Result<Vec<u8>, String> {
        if length > self.size.saturating_sub(self.at) || length > MAX_ELEMENT {
            return Err("unreadable".into());
        }
        let mut data = vec![0; length as usize];
        self.file.read_exact(&mut data).map_err(bad)?;
        self.at += length;
        Ok(data)
    }

    /// The next element: its id and its size, if that is given. `None` at the end.
    fn header(&mut self) -> Result<Option<(u32, Option<u64>)>, String> {
        if self.at >= self.size {
            return Ok(None);
        }
        let mut id = self.take(1)?;
        let id_width = width(id[0]).filter(|w| *w <= 4).ok_or("unreadable")?;
        id.extend(self.take(id_width as u64 - 1)?);
        let mut size = self.take(1)?;
        let size_width = width(size[0]).ok_or("unreadable")?;
        size.extend(self.take(size_width as u64 - 1)?);
        let (size, _) = number(&size).ok_or("unreadable")?;
        Ok(Some((uint(&id) as u32, size)))
    }
}

fn read_tracks(data: &[u8]) -> Vec<Track> {
    children(data)
        .into_iter()
        .filter(|(id, _)| *id == 0xAE)
        .filter_map(|(_, entry)| {
            let get = |id| child(entry, id);
            // Type 17 is a subtitle track.
            if get(0x83).map(uint) != Some(17) {
                return None;
            }
            let packing = match get(0x6D80).map(children) {
                None => Packing::None,
                Some(steps) => match steps.as_slice() {
                    [(0x6240, step)] => match child(step, 0x5034) {
                        Some(how) => match child(how, 0x4254).map_or(0, uint) {
                            0 => Packing::Zlib,
                            3 => Packing::Stripped(child(how, 0x4255).unwrap_or(&[]).to_vec()),
                            _ => Packing::Unknown,
                        },
                        None => Packing::Unknown,
                    },
                    _ => Packing::Unknown,
                },
            };
            Some(Track {
                number: uint(get(0xD7)?),
                language: get(0x22B59D)
                    .or_else(|| get(0x22B59C))
                    // What the format says a missing language means.
                    .map_or_else(|| "eng".into(), text),
                name: get(0x536E).map(text).unwrap_or_default(),
                pgs: get(0x86).map(text).as_deref() == Some("S_HDMV/PGS"),
                packing,
            })
        })
        .collect()
}

/// Whether a block of a Blu-ray subtitle track puts something on the screen.
/// Every line is followed by a second block that only clears it.
fn shows(track: &Track, data: &[u8]) -> bool {
    if !track.pgs {
        return true;
    }
    let mut head = Vec::new();
    match &track.packing {
        Packing::None => head.extend(data.iter().take(14)),
        Packing::Zlib => {
            // The head is all that counts; an error leaves it short.
            let _ = flate2::read::ZlibDecoder::new(data)
                .take(14)
                .read_to_end(&mut head);
        }
        Packing::Stripped(front) => head.extend(front.iter().chain(data).take(14)),
        Packing::Unknown => return true,
    }
    // Segment type, two bytes of length, then the composition; its eleventh
    // byte is the number of pictures.
    match head.as_slice() {
        [0x16, ..] if head.len() == 14 => head[13] > 0,
        _ => false,
    }
}

struct Scan {
    tracks: Vec<Track>,
    found: BTreeMap<u64, Vec<f64>>,
    /// Seconds per tick of the file's clock.
    tick: f64,
}

impl Scan {
    /// Reads a block whose body begins here and notes its time if it is a subtitle.
    fn block(&mut self, reader: &mut Reader, size: u64, cluster: u64) -> Result<(), String> {
        let first = reader.take(1)?;
        let more = width(first[0]).ok_or("unreadable")? as u64 - 1;
        let mut head = first;
        head.extend(reader.take(more)?);
        let track = number(&head).and_then(|(n, _)| n).ok_or("unreadable")?;
        let Some(track) = self.tracks.iter().find(|t| t.number == track) else {
            return Ok(());
        };
        let time = reader.take(3)?;
        let body = size.checked_sub(4 + more).ok_or("unreadable")?;
        if body > MAX_SUBTITLE {
            return Ok(());
        }
        let data = reader.take(body)?;
        if shows(track, &data) {
            let offset = i16::from_be_bytes([time[0], time[1]]);
            let seconds = (cluster as f64 + f64::from(offset)) * self.tick;
            self.found.entry(track.number).or_default().push(seconds);
        }
        Ok(())
    }

    /// Looks the subtitles up by the index. `false` if it does not list them.
    fn by_index(&mut self, reader: &mut Reader, segment: u64, cues: &[u8]) -> Result<bool, String> {
        let mut places: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
        for (_, point) in children(cues).into_iter().filter(|(id, _)| *id == 0xBB) {
            for (_, place) in children(point).into_iter().filter(|(id, _)| *id == 0xB7) {
                let track = child(place, 0xF7).map_or(0, uint);
                if !self.tracks.iter().any(|t| t.number == track) {
                    continue;
                }
                let (Some(cluster), Some(inside)) = (child(place, 0xF1), child(place, 0xF0)) else {
                    return Ok(false);
                };
                places
                    .entry(track)
                    .or_default()
                    .push((uint(cluster), uint(inside)));
            }
        }
        if !places.values().any(|p| p.len() >= MIN_INDEXED) {
            return Ok(false);
        }
        let mut all: Vec<(u64, u64)> = places.into_values().flatten().collect();
        all.sort_unstable();
        let mut open: Option<(u64, u64, u64)> = None;
        for (cluster, inside) in all {
            let (start, time) = match open {
                Some((place, start, time)) if place == cluster => (start, time),
                _ => {
                    reader.go(segment.checked_add(cluster).ok_or("unreadable")?)?;
                    if reader.header()?.map(|(id, _)| id) != Some(CLUSTER) {
                        return Ok(false);
                    }
                    let start = reader.at;
                    let time = loop {
                        match reader.header()? {
                            Some((CLUSTER_TIME, Some(size))) => break uint(&reader.take(size)?),
                            Some((BLOCK_GROUP | SIMPLE_BLOCK, _)) | None => return Ok(false),
                            Some((_, Some(size))) => reader.go(reader.at + size)?,
                            Some((_, None)) => return Ok(false),
                        }
                    };
                    open = Some((cluster, start, time));
                    (start, time)
                }
            };
            reader.go(start.checked_add(inside).ok_or("unreadable")?)?;
            match reader.header()? {
                Some((SIMPLE_BLOCK, Some(size))) => self.block(reader, size, time)?,
                Some((BLOCK_GROUP, Some(_))) => loop {
                    match reader.header()? {
                        Some((BLOCK, Some(size))) => {
                            self.block(reader, size, time)?;
                            break;
                        }
                        Some((id, Some(size))) if id != CLUSTER && id != BLOCK_GROUP => {
                            reader.go(reader.at + size)?
                        }
                        _ => return Ok(false),
                    }
                },
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Goes through the file from here, header by header.
    fn walk(&mut self, reader: &mut Reader) -> Result<(), String> {
        let mut cluster = 0;
        // A file that breaks off still gives the times up to there.
        while let Ok(Some((id, size))) = reader.header() {
            let end = match (id, size) {
                (CLUSTER | BLOCK_GROUP, _) => continue,
                (_, Some(size)) => reader.at.saturating_add(size),
                (_, None) => break,
            };
            match id {
                CLUSTER_TIME => {
                    let Ok(time) = reader.take(end - reader.at) else {
                        break;
                    };
                    cluster = uint(&time);
                }
                BLOCK | SIMPLE_BLOCK if self.block(reader, end - reader.at, cluster).is_err() => {
                    break
                }
                _ => {}
            }
            if end >= reader.size || reader.go(end).is_err() {
                break;
            }
        }
        Ok(())
    }
}

/// The subtitle tracks of a Matroska file and when their lines appear.
/// Fails with `not_matroska` or `unreadable`.
pub fn read(path: &Path) -> Result<Vec<Times>, String> {
    let mut reader = Reader::open(path)?;
    match reader.header() {
        Ok(Some((0x1A45_DFA3, Some(size)))) => reader.go(reader.at + size)?,
        _ => return Err("not_matroska".into()),
    }
    loop {
        match reader.header()?.ok_or("unreadable")? {
            (SEGMENT, _) => break,
            (_, Some(size)) => reader.go(reader.at + size)?,
            _ => return Err("unreadable".into()),
        }
    }
    let segment = reader.at;
    let mut scan = Scan {
        tracks: Vec::new(),
        found: BTreeMap::new(),
        tick: 0.001,
    };
    let mut cues_at = None;
    let mut cues = None;
    // What describes the file comes before the first cluster.
    let first = loop {
        let at = reader.at;
        let Some((id, size)) = reader.header()? else {
            break at;
        };
        if id == CLUSTER {
            break at;
        }
        let size = size.ok_or("unreadable")?;
        match id {
            SEEK_HEAD => {
                let body = reader.take(size)?;
                for (_, seek) in children(&body) {
                    if child(seek, 0x53AB).map(uint) == Some(u64::from(CUES)) {
                        cues_at = child(seek, 0x53AC).map(uint);
                    }
                }
            }
            INFO => {
                let body = reader.take(size)?;
                if let Some(scale) = child(&body, 0x2A_D7B1).map(uint).filter(|s| *s > 0) {
                    scan.tick = scale as f64 / 1e9;
                }
            }
            TRACKS => scan.tracks = read_tracks(&reader.take(size)?),
            CUES => cues = Some(reader.take(size)?),
            _ => reader.go(reader.at + size)?,
        }
    };
    if scan.tracks.is_empty() {
        return Ok(Vec::new());
    }
    if let (None, Some(place)) = (&cues, cues_at.and_then(|at| segment.checked_add(at))) {
        if place < reader.size {
            reader.go(place)?;
            if let Ok(Some((CUES, Some(size)))) = reader.header() {
                cues = reader.take(size).ok();
            }
        }
    }
    let indexed = match &cues {
        Some(cues) => matches!(scan.by_index(&mut reader, segment, cues), Ok(true)),
        None => false,
    };
    if !indexed {
        scan.found.clear();
        reader.go(first)?;
        scan.walk(&mut reader)?;
    }
    let mut found = scan.found;
    Ok(scan
        .tracks
        .into_iter()
        .map(|track| Times {
            starts: tidy(found.remove(&track.number).unwrap_or_default()),
            track: track.number,
            language: track.language,
            name: track.name,
        })
        .collect())
}

/// Sorted, and each line once even if it is redrawn.
fn tidy(mut starts: Vec<f64>) -> Vec<f64> {
    starts.sort_by(f64::total_cmp);
    let mut last = f64::NEG_INFINITY;
    starts.retain(|start| {
        let new = start - last >= REDRAWN;
        last = *start;
        new
    });
    starts
}

/// The seconds at which the lines of an SRT file appear.
pub fn of_srt(data: &[u8]) -> Vec<f64> {
    let text = String::from_utf8_lossy(data);
    let starts = text
        .lines()
        .filter_map(|line| {
            let (from, _) = line.split_once("-->")?;
            let mut parts = from.trim().trim_start_matches('\u{feff}').rsplit(':');
            let seconds: f64 = parts.next()?.trim().replace(',', ".").parse().ok()?;
            let minutes: f64 = parts.next()?.trim().parse().ok()?;
            let hours: f64 = match parts.next() {
                Some(hours) => hours.trim().parse().ok()?,
                None => 0.0,
            };
            let total = hours * 3600.0 + minutes * 60.0 + seconds;
            total.is_finite().then_some(total)
        })
        .collect();
    tidy(starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(id: u32, body: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = id
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        out.extend(((body.len() as u64) | 1 << 56).to_be_bytes());
        out.extend(body);
        out
    }

    fn block(track: u8, time: i16, body: &[u8]) -> Vec<u8> {
        let mut data = vec![0x80 | track];
        data.extend(time.to_be_bytes());
        data.push(0);
        data.extend(body);
        data
    }

    /// The start of a Blu-ray picture with this many objects.
    fn picture(objects: u8) -> Vec<u8> {
        vec![0x16, 0, 11, 7, 128, 4, 56, 16, 0, 0, 0x80, 0, 0, objects]
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(data).unwrap();
        out.finish().unwrap()
    }

    /// Video in track 1, packed Blu-ray subtitles in track 2; a line every
    /// four seconds that is cleared two seconds later.
    fn sample(lines: u64, index: bool) -> Vec<u8> {
        let packed = element(0x6D80, &element(0x6240, &element(0x5034, &[])));
        let tracks = [
            element(0xAE, &[element(0xD7, &[1]), element(0x83, &[1])].concat()),
            element(
                0xAE,
                &[
                    element(0xD7, &[2]),
                    element(0x83, &[17]),
                    element(0x86, b"S_HDMV/PGS"),
                    element(0x22B59C, b"ger"),
                    packed,
                ]
                .concat(),
            ),
        ]
        .concat();
        // An empty element (Void) keeps room for the table of contents.
        let mut body = element(0xEC, &[0; 45]);
        body.extend(element(TRACKS, &tracks));
        let mut cues = Vec::new();
        for line in 0..lines {
            let mut inner = element(CLUSTER_TIME, &(line * 4000).to_be_bytes());
            inner.extend(element(SIMPLE_BLOCK, &block(1, 0, &[7; 40000])));
            let place = body.len() as u64;
            for (time, objects) in [(500, 1), (2500, 0)] {
                let inside = inner.len() as u64;
                let data = block(2, time, &zlib(&picture(objects)));
                inner.extend(element(BLOCK_GROUP, &element(BLOCK, &data)));
                let spot = [
                    element(0xF7, &[2]),
                    element(0xF1, &place.to_be_bytes()),
                    element(0xF0, &inside.to_be_bytes()),
                ]
                .concat();
                cues.extend(element(0xBB, &element(0xB7, &spot)));
            }
            body.extend(element(CLUSTER, &inner));
        }
        if index {
            // Fills the room kept for the table that says where the index is.
            let seek = [
                element(0x53AB, &CUES.to_be_bytes()),
                element(0x53AC, &(body.len() as u64).to_be_bytes()),
            ]
            .concat();
            let table = element(SEEK_HEAD, &element(0x4DBB, &seek));
            body[..table.len()].copy_from_slice(&table);
            body.extend(element(CUES, &cues));
        }
        [element(0x1A45_DFA3, &[]), element(SEGMENT, &body)].concat()
    }

    fn times(data: &[u8]) -> Result<Vec<Times>, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mkv");
        std::fs::write(&path, data).unwrap();
        read(&path)
    }

    #[test]
    fn picture_subtitles_are_read_without_the_blocks_that_clear_them() {
        let found = times(&sample(5, false)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].track, found[0].language.as_str()), (2, "ger"));
        assert_eq!(found[0].starts, [0.5, 4.5, 8.5, 12.5, 16.5]);
    }

    #[test]
    fn the_index_leads_to_the_same_times() {
        let plain = times(&sample(120, false)).unwrap();
        let mut data = sample(120, true);
        assert_eq!(times(&data).unwrap(), plain);
        // Without clusters' ids to walk by, only the index finds the lines:
        // the first picture block gets a size that leads nowhere.
        let video = data
            .windows(9)
            .position(|w| w[0] == 0xA3 && w[1..] == (40_004u64 | 1 << 56).to_be_bytes())
            .unwrap();
        data[video + 5] = 0xff;
        assert_eq!(times(&data).unwrap(), plain);
        assert_eq!(plain[0].starts.len(), 120);
    }

    #[test]
    fn a_file_that_breaks_off_gives_what_it_has() {
        let mut data = sample(5, false);
        data.truncate(data.len() - 60_000);
        let found = times(&data).unwrap();
        assert_eq!(found[0].starts, [0.5, 4.5, 8.5]);
        assert_eq!(times(b"RIFF, not Matroska").unwrap_err(), "not_matroska");
    }

    #[test]
    fn srt_times_are_read_in_order_and_once() {
        let srt = b"\xef\xbb\xbf1\r\n00:00:05,500 --> 00:00:06,000\r\nB\r\n\r\n\
            2\r\n00:00:01,250 --> 00:00:02,000\r\nA --> B\r\n\r\n\
            3\r\n01:00:05.600 --> 01:00:07.000\r\nC\r\n\r\n4\r\n00:00:05,600 --> x\r\n";
        assert_eq!(of_srt(srt), [1.25, 5.5, 3605.6]);
    }
}
