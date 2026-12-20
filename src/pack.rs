//! Sound pack loading: zip -> config.json -> decoded PCM + a per-key lookup table.
//!
//! Packs are decoded once, on a background thread, into one immutable `PackAudio` that the
//! audio thread shares through an `Arc`. Nothing here runs on the audio thread.

use crate::keys::{self, Code};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;

/// Refuse zip entries / decoded audio beyond these sizes (zip bombs, hour-long files).
const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DECODED_SECONDS: u64 = 10 * 60;
const MAX_ZIP_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PackKind {
    Keyboard,
    Mouse,
}

/// Stereo, interleaved f32 at the file's own sample rate. The mixer resamples on the fly.
pub struct Clip {
    pub data: Vec<f32>,
    pub rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundRef {
    pub clip: u16,
    pub start: u32,
    pub len: u32,
}

pub struct PackAudio {
    pub clips: Vec<Clip>,
    pub down: [Option<SoundRef>; keys::COUNT],
    pub up: [Option<SoundRef>; keys::COUNT],
    pub gain: f32,
}

pub struct PackInfo {
    pub kind: PackKind,
}

pub fn read_info(path: &Path) -> Result<PackInfo, String> {
    let (config, _) = open(path)?;
    Ok(PackInfo { kind: detect_kind(&config) })
}

pub fn load(path: &Path) -> Result<PackAudio, String> {
    let (config, mut files) = open(path)?;
    build(&config, &mut files)
}

/// Unzips into memory and returns the parsed config plus a lazy file reader rooted at the
/// directory that holds config.json (packs are often zipped inside a folder).
fn open(path: &Path) -> Result<(Value, PackFiles), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    if meta.len() > MAX_ZIP_BYTES {
        return Err("pack is larger than 256 MB".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a valid zip: {e}"))?;
    let config_name = (0..zip.len())
        .filter_map(|i| zip.name_for_index(i).map(str::to_owned))
        .filter(|n| n.rsplit('/').next() == Some("config.json") && !n.contains("__MACOSX"))
        .min_by_key(|n| n.matches('/').count())
        .ok_or("pack has no config.json")?;
    let root = config_name.strip_suffix("config.json").unwrap_or("").to_owned();
    let mut files = PackFiles { zip, root };
    let raw = files.read("config.json")?;
    let config: Value = serde_json::from_slice(strip_bom(&raw)).map_err(|e| format!("config.json is invalid: {e}"))?;
    if !config.is_object() {
        return Err("config.json is not an object".into());
    }
    Ok((config, files))
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

struct PackFiles {
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
    root: String,
}

impl PackFiles {
    fn read(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let full = format!("{}{}", self.root, name.trim_start_matches("./"));
        let idx = match self.zip.index_for_name(&full) {
            Some(i) => i,
            None => {
                // Some packs disagree with their own file name casing.
                let lower = full.to_lowercase();
                (0..self.zip.len())
                    .find(|&i| self.zip.name_for_index(i).is_some_and(|n| n.to_lowercase() == lower))
                    .ok_or_else(|| format!("pack is missing {name}"))?
            }
        };
        let mut entry = self.zip.by_index(idx).map_err(|e| e.to_string())?;
        if entry.size() > MAX_ENTRY_BYTES {
            return Err(format!("{name} is too large"));
        }
        let mut out = Vec::with_capacity(entry.size() as usize);
        entry
            .by_ref()
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut out)
            .map_err(|e| format!("can't unzip {name}: {e}"))?;
        if out.len() as u64 > MAX_ENTRY_BYTES {
            return Err(format!("{name} is too large"));
        }
        Ok(out)
    }
}

fn detect_kind(config: &Value) -> PackKind {
    match config.get("soundpack_type").and_then(Value::as_str) {
        Some(t) if t.eq_ignore_ascii_case("mouse") => return PackKind::Mouse,
        Some(t) if t.eq_ignore_ascii_case("keyboard") => return PackKind::Keyboard,
        _ => {}
    }
    match config.get("definitions").and_then(Value::as_object) {
        Some(defs) if !defs.is_empty() && defs.keys().all(|k| k.starts_with("Mouse")) => PackKind::Mouse,
        _ => PackKind::Keyboard,
    }
}

/// One playable slice before decoding: file name + millisecond range (end None = to EOF).
struct Slice {
    file: String,
    start_ms: f64,
    end_ms: Option<f64>,
}

fn build(config: &Value, files: &mut PackFiles) -> Result<PackAudio, String> {
    let mut down: Vec<(Code, Slice)> = Vec::new();
    let mut up: Vec<(Code, Slice)> = Vec::new();

    if let Some(defs) = config.get("definitions").and_then(Value::as_object) {
        // v2: keys are KeyboardEvent.code names; timing is [[start, end], [upStart, upEnd]?].
        let multi = config.get("definition_method").and_then(Value::as_str) == Some("multi");
        let default_file = config.get("audio_file").and_then(Value::as_str);
        for (name, def) in defs {
            let Some(code) = keys::by_name(name) else { continue };
            let file = def
                .get("audio_file")
                .and_then(Value::as_str)
                .filter(|_| multi)
                .or(default_file)
                .or_else(|| def.get("audio_file").and_then(Value::as_str));
            let Some(file) = file else { continue };
            let timing: Vec<(f64, f64)> = def
                .get("timing")
                .and_then(Value::as_array)
                .map(|t| t.iter().filter_map(pair).collect())
                .unwrap_or_default();
            let slice = |r: Option<&(f64, f64)>| Slice {
                file: file.to_owned(),
                start_ms: r.map_or(0.0, |r| r.0),
                end_ms: r.map(|r| r.1),
            };
            if timing.is_empty() {
                down.push((code, slice(None)));
            } else {
                down.push((code, slice(timing.first())));
                if let Some(r) = timing.get(1) {
                    up.push((code, slice(Some(r))));
                }
            }
        }
    } else if let Some(defs) = config.get("defines").and_then(Value::as_object) {
        // v1: keys are legacy scancodes; single = [start, duration], multi = "file".
        let single_file = config.get("sound").and_then(Value::as_str);
        let multi = config.get("key_define_type").and_then(Value::as_str) == Some("multi");
        for (raw, def) in defs {
            let Some(code) = raw.parse::<u16>().ok().and_then(keys::from_legacy) else { continue };
            if multi {
                if let Some(file) = def.as_str() {
                    down.push((code, Slice { file: file.to_owned(), start_ms: 0.0, end_ms: None }));
                }
            } else if let (Some(file), Some((start, dur))) = (single_file, pair(def)) {
                down.push((code, Slice { file: file.to_owned(), start_ms: start, end_ms: Some(start + dur) }));
            }
        }
    } else {
        return Err("config.json has no key definitions".into());
    }

    if down.is_empty() {
        return Err("this pack defines no sounds for keys MechKeys knows".into());
    }

    let mut clips: Vec<Clip> = Vec::new();
    let mut by_file: HashMap<String, u16> = HashMap::new();
    let mut resolve = |slice: &Slice, clips: &mut Vec<Clip>| -> Result<Option<SoundRef>, String> {
        let idx = match by_file.get(&slice.file) {
            Some(&i) => i,
            None => {
                let bytes = files.read(&slice.file)?;
                let clip = decode(&bytes, &slice.file)?;
                clips.push(clip);
                let i = (clips.len() - 1) as u16;
                by_file.insert(slice.file.clone(), i);
                i
            }
        };
        let clip = &clips[idx as usize];
        let frames = (clip.data.len() / 2) as f64;
        let ms_to_frame = |ms: f64| (ms.max(0.0) * clip.rate as f64 / 1000.0).min(frames);
        let start = ms_to_frame(slice.start_ms);
        let end = slice.end_ms.map_or(frames, ms_to_frame);
        if end - start < 1.0 {
            return Ok(None);
        }
        Ok(Some(SoundRef { clip: idx, start: start as u32, len: (end - start) as u32 }))
    };

    let mut table_down = [None; keys::COUNT];
    let mut table_up = [None; keys::COUNT];
    for (code, slice) in &down {
        table_down[*code as usize] = resolve(slice, &mut clips)?;
    }
    for (code, slice) in &up {
        table_up[*code as usize] = resolve(slice, &mut clips)?;
    }
    fill_fallbacks(&mut table_down);
    fill_fallbacks(&mut table_up);

    let gain = config
        .get("options")
        .and_then(|o| o.get("recommended_volume"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map_or(1.0, |v| v.min(2.0) as f32);

    Ok(PackAudio { clips, down: table_down, up: table_up, gain })
}

fn pair(v: &Value) -> Option<(f64, f64)> {
    let a = v.as_array()?;
    Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
}

/// Give undefined keys a sensible sound so every key clicks: same-family key first,
/// otherwise a letter key picked deterministically so different keys sound varied.
fn fill_fallbacks(table: &mut [Option<SoundRef>; keys::COUNT]) {
    let letters: Vec<SoundRef> = (0..keys::COUNT)
        .filter(|&i| keys::KEYS[i].name.starts_with("Key"))
        .filter_map(|i| table[i])
        .collect();
    let any: Vec<SoundRef> = (0..keys::COUNT).filter(|&i| !keys::is_mouse(i as Code)).filter_map(|i| table[i]).collect();
    let pool = if letters.is_empty() { &any } else { &letters };
    for i in 0..keys::COUNT {
        if table[i].is_some() {
            continue;
        }
        let code = i as Code;
        if let Some(found) = keys::fallback_chain(code).into_iter().flatten().find_map(|c| table[c as usize]) {
            table[i] = Some(found);
        } else if !keys::is_mouse(code) && !pool.is_empty() {
            table[i] = Some(pool[i % pool.len()]);
        }
    }
}

fn decode(bytes: &[u8], name: &str) -> Result<Clip, String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let fail = |e: &dyn std::fmt::Display| format!("can't decode {name}: {e}");
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| fail(&e))?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| fail(&"no audio track"))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| fail(&e))?;
    let mut rate = track.codec_params.sample_rate.unwrap_or(44_100);

    let mut data: Vec<f32> = Vec::new();
    let mut buf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(fail(&e)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(_)) => continue, // skip a corrupt frame, keep the rest
            Err(e) => return Err(fail(&e)),
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let sb = match &mut buf {
            Some(b) if b.capacity() >= decoded.capacity() * channels => b,
            _ => buf.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
        };
        sb.copy_interleaved_ref(decoded);
        for frame in sb.samples().chunks_exact(channels) {
            let (l, r) = if channels == 1 { (frame[0], frame[0]) } else { (frame[0], frame[1]) };
            data.push(l);
            data.push(r);
        }
        if data.len() as u64 / 2 > MAX_DECODED_SECONDS * rate as u64 {
            return Err(format!("{name} is longer than 10 minutes"));
        }
    }
    if data.is_empty() || rate == 0 {
        return Err(fail(&"no audio"));
    }
    data.shrink_to_fit();
    Ok(Clip { data, rate })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A 1-second 16-bit mono WAV of a ramp, so slice positions are easy to check.
    pub fn wav_bytes(rate: u32, frames: u32) -> Vec<u8> {
        let mut w = Vec::new();
        let data_len = frames * 2;
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            w.extend_from_slice(&((i % 1000) as i16 * 20).to_le_bytes());
        }
        w
    }

    pub fn zip_with(files: &[(&str, &[u8])]) -> tempfile_path::TempPath {
        let path = tempfile_path::TempPath::new("zip");
        let f = std::fs::File::create(&path.0).unwrap();
        let mut z = zip::ZipWriter::new(f);
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
        path
    }

    pub mod tempfile_path {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        pub struct TempPath(pub std::path::PathBuf);
        impl TempPath {
            pub fn new(ext: &str) -> Self {
                let n = N.fetch_add(1, Ordering::Relaxed);
                Self(std::env::temp_dir().join(format!("mechkeys-test-{}-{n}.{ext}", std::process::id())))
            }
        }
        impl Drop for TempPath {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
    }

    #[test]
    fn v2_single_pack_with_keyup_and_fallbacks() {
        let wav = wav_bytes(10_000, 10_000);
        let config = br#"{"audio_file":"a.wav","definition_method":"single","options":{"recommended_volume":0.5},
            "definitions":{"KeyA":{"timing":[[0,100],[100,250]]},"ShiftLeft":{"timing":[[500,600]]}}}"#;
        let z = zip_with(&[("pack/config.json", config), ("pack/a.wav", &wav)]);
        assert_eq!(read_info(&z.0).unwrap().kind, PackKind::Keyboard);
        let p = load(&z.0).unwrap();
        let a = keys::by_name("KeyA").unwrap() as usize;
        assert_eq!(p.down[a], Some(SoundRef { clip: 0, start: 0, len: 1000 }));
        assert_eq!(p.up[a], Some(SoundRef { clip: 0, start: 1000, len: 1500 }));
        let sr = keys::by_name("ShiftRight").unwrap() as usize;
        assert_eq!(p.down[sr].unwrap().start, 5000);
        // Unknown keys fall back to a letter sound, mouse buttons stay silent.
        assert!(p.down[keys::by_name("F5").unwrap() as usize].is_some());
        assert!(p.down[keys::MOUSE_LEFT as usize].is_none());
        assert_eq!(p.gain, 0.5);
    }

    #[test]
    fn v1_and_mouse_detection() {
        let wav = wav_bytes(8_000, 8_000);
        let v1 = br#"{"sound":"s.wav","key_define_type":"single","defines":{"30":[100,50],"57416":[0,10]}}"#;
        let z = zip_with(&[("config.json", v1), ("s.wav", &wav)]);
        let p = load(&z.0).unwrap();
        assert_eq!(p.down[keys::by_name("KeyA").unwrap() as usize], Some(SoundRef { clip: 0, start: 800, len: 400 }));

        let mouse = br#"{"audio_file":"s.wav","definitions":{"MouseLeft":{"timing":[[0,10]]}}}"#;
        let z = zip_with(&[("config.json", mouse), ("s.wav", &wav)]);
        assert_eq!(read_info(&z.0).unwrap().kind, PackKind::Mouse);
    }

    #[test]
    fn rejects_bad_packs() {
        let z = zip_with(&[("readme.txt", b"hi")]);
        assert!(load(&z.0).is_err());
        let z = zip_with(&[("config.json", br#"{"audio_file":"missing.wav","definitions":{"KeyA":{}}}"#)]);
        assert!(load(&z.0).is_err());
    }
}
