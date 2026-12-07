//! Recognising music by its sound, for files without tags.
//!
//! The first two minutes of a file are turned into an acoustic fingerprint
//! (Chromaprint), which AcoustID.org looks up among the recordings it knows.

use crate::provider::Http;
use crate::Error;
use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// As much of a file as AcoustID looks at.
const LISTEN_SECONDS: u64 = 120;
/// Below this likeness the sound is not taken for the recording.
const SURE: f64 = 0.8;

/// What a file sounds like: the fingerprint as AcoustID takes it, and the
/// length of the whole file in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub fingerprint: String,
    pub seconds: u64,
}

/// A recording that AcoustID knows.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
}

fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 3);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The fingerprint of samples that lie interleaved, as Chromaprint's default makes it.
fn print_of(samples: &[i16], rate: u32, channels: u32) -> Option<String> {
    let config = Configuration::preset_test2();
    let mut printer = Fingerprinter::new(&config);
    printer.start(rate, channels).ok()?;
    printer.consume(samples);
    printer.finish();
    let raw = printer.fingerprint();
    if raw.is_empty() {
        return None;
    }
    Some(base64_url(
        &FingerprintCompressor::from(&config).compress(raw),
    ))
}

/// Listens to the beginning of an audio file. Errors: `unreadable`, `too_short`.
fn listen(path: &Path) -> Result<Sound, String> {
    let unreadable = |_| "unreadable".to_string();
    let file = fs::File::open(path).map_err(unreadable)?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| "unreadable".to_string())?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("unreadable")?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|_| "unreadable".to_string())?;

    let mut samples: Vec<i16> = Vec::new();
    let mut rate = params.sample_rate.unwrap_or(0);
    let mut channels = params.channels.map_or(0, |c| c.count() as u32);
    let mut buffer: Option<SampleBuffer<i16>> = None;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // A damaged stretch is skipped; the rest still tells the song.
            Err(DecodeError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        channels = spec.channels.count() as u32;
        let wanted = decoded.capacity() as u64;
        let fits = buffer
            .as_ref()
            .is_some_and(|b| b.capacity() >= decoded.capacity() * spec.channels.count());
        if !fits {
            buffer = Some(SampleBuffer::<i16>::new(wanted, spec));
        }
        if let Some(buffer) = buffer.as_mut() {
            buffer.copy_interleaved_ref(decoded);
            samples.extend_from_slice(buffer.samples());
        }
        if samples.len() as u64 >= LISTEN_SECONDS * u64::from(rate) * u64::from(channels) {
            break;
        }
    }
    if rate == 0 || channels == 0 {
        return Err("unreadable".into());
    }
    let heard = samples.len() as u64 / u64::from(rate) / u64::from(channels);
    // The length of the whole file, where its header tells it.
    let seconds = params
        .n_frames
        .map(|frames| frames / u64::from(rate))
        .filter(|s| *s > 0)
        .unwrap_or(heard);
    if heard < 10 {
        return Err("too_short".into());
    }
    let fingerprint = print_of(&samples, rate, channels).ok_or("too_short")?;
    Ok(Sound {
        fingerprint,
        seconds,
    })
}

type Stamp = (PathBuf, u64, u64);

/// Fingerprints that were made, so that editing a template does not decode
/// every file again.
static HEARD: Mutex<Option<HashMap<Stamp, Sound>>> = Mutex::new(None);

/// What the file sounds like. Remembered until the file changes.
pub fn sound(path: &Path) -> Result<Sound, String> {
    let meta = fs::metadata(path).map_err(|_| "unreadable".to_string())?;
    let time = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let key = (path.to_path_buf(), meta.len(), time);
    if let Ok(heard) = HEARD.lock() {
        if let Some(sound) = heard.as_ref().and_then(|map| map.get(&key)) {
            return Ok(sound.clone());
        }
    }
    let sound = listen(path)?;
    if let Ok(mut heard) = HEARD.lock() {
        heard
            .get_or_insert_with(HashMap::new)
            .insert(key, sound.clone());
    }
    Ok(sound)
}

fn text(json: &Json, key: &str) -> Option<String> {
    json.get(key)
        .and_then(Json::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn list<'a>(json: &'a Json, key: &str) -> &'a [Json] {
    json.get(key)
        .and_then(Json::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

/// The album a recording is best known from: a plain album before singles,
/// compilations, soundtracks and live recordings.
fn album_of(recording: &Json) -> Option<String> {
    let groups = list(recording, "releasegroups");
    let plain = |group: &&Json| {
        group.get("type").and_then(Json::as_str) == Some("Album")
            && list(group, "secondarytypes").is_empty()
    };
    groups
        .iter()
        .find(plain)
        .or_else(|| {
            groups
                .iter()
                .find(|g| g.get("type").and_then(Json::as_str) == Some("Album"))
        })
        .or(groups.first())
        .and_then(|group| text(group, "title"))
}

/// Asks AcoustID which recording a sound is. `None`: it knows none that is
/// sure enough. Errors as [`Http`] gives them; a key that is refused is
/// `acoustid_key_rejected`.
pub fn recognise(http: &dyn Http, key: &str, sound: &Sound) -> Result<Option<Song>, Error> {
    let url = format!(
        "https://api.acoustid.org/v2/lookup?client={}&duration={}&meta=recordings+releasegroups+sources+compress&fingerprint={}",
        crate::provider::encode(key.trim()),
        sound.seconds,
        sound.fingerprint
    );
    let answer = http.get(&url, None).map_err(|e| match e {
        Error::Http(code) if code == "http_400" || code == "api_key_rejected" => {
            Error::Http("acoustid_key_rejected".into())
        }
        other => other,
    })?;
    // Results come best first; within one, the recording most people sent in is the usual one.
    for result in list(&answer, "results") {
        if result.get("score").and_then(Json::as_f64).unwrap_or(0.0) < SURE {
            continue;
        }
        let best = list(result, "recordings")
            .iter()
            .filter_map(|recording| {
                let title = text(recording, "title")?;
                let artist: String = list(recording, "artists")
                    .iter()
                    .map(|a| {
                        format!(
                            "{}{}",
                            text(a, "name").unwrap_or_default(),
                            a.get("joinphrase").and_then(Json::as_str).unwrap_or("")
                        )
                    })
                    .collect();
                let artist = artist.trim().to_string();
                if artist.is_empty() {
                    return None;
                }
                let sources = recording.get("sources").and_then(Json::as_u64).unwrap_or(0);
                Some((sources, title, artist, recording))
            })
            .max_by_key(|(sources, ..)| *sources);
        if let Some((_, title, artist, recording)) = best {
            return Ok(Some(Song {
                title,
                artist,
                album: album_of(recording),
            }));
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::provider::testing::FakeHttp;
    use serde_json::json;

    /// A WAV file with a tune that changes, so that it has a fingerprint.
    pub(crate) fn tune(path: &Path, seconds: u32) {
        let rate = 22050u32;
        let mut data = Vec::new();
        for i in 0..rate * seconds {
            let t = f64::from(i) / f64::from(rate);
            let pitch = 220.0 * (1.0 + (t as u32 % 7) as f64 / 4.0);
            let sample = ((t * pitch * std::f64::consts::TAU).sin() * 12000.0) as i16;
            data.extend_from_slice(&sample.to_le_bytes());
        }
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        fs::write(path, wav).unwrap();
    }

    #[test]
    fn base64_is_the_url_kind_without_padding() {
        assert_eq!(base64_url(b""), "");
        assert_eq!(base64_url(b"f"), "Zg");
        assert_eq!(base64_url(b"fo"), "Zm8");
        assert_eq!(base64_url(b"foo"), "Zm9v");
        assert_eq!(base64_url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn a_file_is_listened_to_and_too_little_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("song.wav");
        tune(&song, 30);
        let heard = sound(&song).unwrap();
        assert_eq!(heard.seconds, 30);
        // Chromaprint's default algorithm marks its fingerprints with "AQ".
        assert!(heard.fingerprint.starts_with("AQ"), "{}", heard.fingerprint);
        assert!(heard.fingerprint.len() > 50);
        assert_eq!(sound(&song).unwrap(), heard);

        let short = dir.path().join("short.wav");
        tune(&short, 3);
        assert_eq!(sound(&short).unwrap_err(), "too_short");
        let text = dir.path().join("notes.mp3");
        fs::write(&text, b"not music").unwrap();
        assert_eq!(sound(&text).unwrap_err(), "unreadable");
    }

    #[test]
    fn the_usual_recording_and_a_plain_album_are_taken() {
        let http = FakeHttp::new(vec![(
            "api.acoustid.org/v2/lookup",
            json!({ "status": "ok", "results": [
                { "score": 0.4, "recordings": [{ "title": "Wrong", "artists": [{ "name": "Nobody" }] }] },
                { "score": 0.93, "recordings": [
                    { "title": "Heroes (live)", "sources": 3, "artists": [{ "name": "David Bowie" }] },
                    { "title": "\"Heroes\"", "sources": 800,
                      "artists": [{ "name": "David Bowie", "joinphrase": " & " }, { "name": "Brian Eno" }],
                      "releasegroups": [
                        { "title": "Best of Bowie", "type": "Album", "secondarytypes": ["Compilation"] },
                        { "title": "\"Heroes\"", "type": "Album" }
                      ] },
                    { "sources": 5000 }
                ] }
            ]}),
        )]);
        let sound = Sound {
            fingerprint: "AQAAfp".into(),
            seconds: 371,
        };
        let song = recognise(&http, "k e y", &sound).unwrap().unwrap();
        assert_eq!(song.title, "\"Heroes\"");
        assert_eq!(song.artist, "David Bowie & Brian Eno");
        assert_eq!(song.album.as_deref(), Some("\"Heroes\""));
        let url = http.calls.lock().unwrap()[0].clone();
        assert!(
            url.contains("client=k%20e%20y&duration=371&") && url.ends_with("fingerprint=AQAAfp")
        );
    }

    #[test]
    fn an_unsure_sound_is_no_song() {
        let http = FakeHttp::new(vec![(
            "lookup",
            json!({ "status": "ok", "results": [
                { "score": 0.5, "recordings": [{ "title": "Maybe", "artists": [{ "name": "X" }] }] }
            ]}),
        )]);
        let sound = Sound {
            fingerprint: "AQ".into(),
            seconds: 100,
        };
        assert_eq!(recognise(&http, "key", &sound).unwrap(), None);
    }
}
