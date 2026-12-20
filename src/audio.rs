//! Audio engine.
//!
//! Threads and ownership:
//! - Input thread (platform hook) owns `InputSink`: turns key events into `Trigger`s and pushes
//!   them into a fixed-size lock-free ring buffer. Full buffer => the event is dropped.
//! - Audio thread (cpal callback) `try_lock`s the `Mixer`, drains triggers into a fixed pool of
//!   voices and mixes. It never allocates, frees, blocks or logs.
//! - Control thread owns the cpal `Stream`. It opens the stream on the first sound, pauses it
//!   after 1.5 s of silence, closes it after 30 s more, and reopens it when the output device
//!   changes or errors. While no stream exists it sleeps on a condvar (no polling, no CPU).
//! - Main thread swaps packs and sets volume/mute.
//!
//! Every buffer is allocated up front, so key presses can't grow memory no matter how long the
//! app runs or how fast anyone types.

use crate::keys::{self, Code};
use crate::pack::{PackAudio, SoundRef};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const MAX_VOICES: usize = 24;
pub const QUEUE_CAPACITY: usize = 128;
const CHUNK_FRAMES: usize = 1024;
const PAUSE_AFTER: Duration = Duration::from_millis(1500);
const CLOSE_AFTER: Duration = Duration::from_secs(30);
const DEVICE_CHECK_EVERY: Duration = Duration::from_secs(2);
/// Mouse wheels fire many events per spin; play at most one click per this interval.
const WHEEL_MIN_GAP: Duration = Duration::from_millis(45);

pub const SLOT_KEYBOARD: usize = 0;
pub const SLOT_MOUSE: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trigger {
    pub code: Code,
    pub up: bool,
}

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    slot: u8,
    clip: u16,
    start: f64,
    pos: f64,
    end: f64,
    step: f64,
    gain: f32,
    age: u64,
}

pub struct Mixer {
    packs: [Option<Box<PackAudio>>; 2],
    voices: [Voice; MAX_VOICES],
    queue: rtrb::Consumer<Trigger>,
    out_rate: f64,
    age: u64,
    scratch: Vec<f32>,
}

fn slot_of(code: Code) -> usize {
    if keys::is_mouse(code) { SLOT_MOUSE } else { SLOT_KEYBOARD }
}

impl Mixer {
    fn new(queue: rtrb::Consumer<Trigger>) -> Self {
        Self {
            packs: [None, None],
            voices: [Voice::default(); MAX_VOICES],
            queue,
            out_rate: 48_000.0,
            age: 0,
            scratch: vec![0.0; CHUNK_FRAMES * 2],
        }
    }

    fn trigger(&mut self, t: Trigger) {
        let slot = slot_of(t.code);
        let Some(pack) = &self.packs[slot] else { return };
        let table = if t.up { &pack.up } else { &pack.down };
        let Some(SoundRef { clip, start, len }) = table[t.code as usize] else { return };
        let rate = pack.clips[clip as usize].rate as f64;
        let gain = pack.gain;
        // A free voice, else steal the oldest. The pool never grows.
        let idx = match self.voices.iter().position(|v| !v.active) {
            Some(i) => i,
            None => (0..MAX_VOICES).min_by_key(|&i| self.voices[i].age).unwrap_or(0),
        };
        self.age += 1;
        self.voices[idx] = Voice {
            active: true,
            slot: slot as u8,
            clip,
            start: start as f64,
            pos: start as f64,
            end: (start + len) as f64,
            step: rate / self.out_rate,
            gain,
            age: self.age,
        };
    }

    fn any_active(&self) -> bool {
        self.voices.iter().any(|v| v.active)
    }

    /// One audio callback: drain triggers, mix in fixed-size chunks, write the device layout.
    /// Returns whether anything is still sounding.
    fn process<T: cpal::SizedSample + cpal::FromSample<f32>>(&mut self, out: &mut [T], channels: usize, volume: f32) -> bool {
        while let Ok(t) = self.queue.pop() {
            self.trigger(t);
        }
        let channels = channels.max(1);
        for block in out.chunks_mut(CHUNK_FRAMES * channels) {
            let frames = block.len() / channels;
            let scratch = &mut self.scratch[..frames * 2];
            mix(&mut self.voices, &self.packs, scratch, volume);
            for (frame, lr) in block.chunks_exact_mut(channels).zip(scratch.as_chunks::<2>().0) {
                if channels == 1 {
                    frame[0] = T::from_sample((lr[0] + lr[1]) * 0.5);
                } else {
                    frame[0] = T::from_sample(lr[0]);
                    frame[1] = T::from_sample(lr[1]);
                    for s in &mut frame[2..] {
                        *s = T::from_sample(0.0f32);
                    }
                }
            }
        }
        self.any_active()
    }
}

/// Mix every active voice into `out` (interleaved stereo), overwriting it.
fn mix(voices: &mut [Voice; MAX_VOICES], packs: &[Option<Box<PackAudio>>; 2], out: &mut [f32], volume: f32) {
    out.fill(0.0);
    for v in voices.iter_mut().filter(|v| v.active) {
        let Some(pack) = &packs[v.slot as usize] else {
            v.active = false;
            continue;
        };
        let clip = &pack.clips[v.clip as usize];
        let data = &clip.data;
        let last = data.len() / 2 - 1;
        // Short fades so slices cut from one long recording don't pop.
        let fade_in = clip.rate as f64 * 0.002;
        let fade_out = clip.rate as f64 * 0.004;
        let gain = v.gain * volume;
        for frame in out.as_chunks_mut::<2>().0 {
            if v.pos >= v.end {
                v.active = false;
                break;
            }
            let i = (v.pos as usize).min(last);
            let j = (i + 1).min(last);
            let f = (v.pos - i as f64) as f32;
            let env = ((v.pos - v.start) / fade_in).min((v.end - v.pos) / fade_out).min(1.0) as f32;
            let g = gain * env;
            frame[0] += (data[2 * i] + (data[2 * j] - data[2 * i]) * f) * g;
            frame[1] += (data[2 * i + 1] + (data[2 * j + 1] - data[2 * i + 1]) * f) * g;
            v.pos += v.step;
        }
    }
    for s in out.iter_mut() {
        *s = s.clamp(-1.0, 1.0);
    }
}

struct Shared {
    mixer: Mutex<Mixer>,
    volume: AtomicU32,
    muted: AtomicBool,
    /// True while a stream is playing; the input thread only wakes the control thread when false.
    playing: AtomicBool,
    wake: Mutex<bool>,
    wake_cv: Condvar,
    stream_error: AtomicBool,
    silent_frames: AtomicU64,
}

impl Shared {
    fn notify(&self) {
        let mut w = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        *w = true;
        self.wake_cv.notify_one();
    }

    fn queue_pending(&self) -> bool {
        self.mixer.lock().map(|m| !m.queue.is_empty()).unwrap_or(false)
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Relaxed))
    }
}

/// Main-thread handle to the engine.
pub struct Engine {
    shared: Arc<Shared>,
}

impl Engine {
    pub fn start() -> (Engine, InputSink) {
        let (producer, consumer) = rtrb::RingBuffer::new(QUEUE_CAPACITY);
        let shared = Arc::new(Shared {
            mixer: Mutex::new(Mixer::new(consumer)),
            volume: AtomicU32::new(0.7f32.to_bits()),
            muted: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            wake: Mutex::new(false),
            wake_cv: Condvar::new(),
            stream_error: AtomicBool::new(false),
            silent_frames: AtomicU64::new(0),
        });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("mechkeys-audio-control".into())
            .spawn(move || control_loop(s))
            .expect("failed to start audio thread");
        let sink = InputSink { shared: shared.clone(), producer, held: [0; 2], last_wheel: None };
        (Engine { shared }, sink)
    }

    /// Replace the pack in a slot. Voices using the old pack stop; the old pack is freed here on
    /// the calling thread, never on the audio thread.
    pub fn set_pack(&self, slot: usize, pack: Option<PackAudio>) {
        let new = pack.map(Box::new);
        let old = {
            let mut m = self.shared.mixer.lock().unwrap_or_else(|e| e.into_inner());
            for v in m.voices.iter_mut().filter(|v| v.slot as usize == slot) {
                v.active = false;
            }
            std::mem::replace(&mut m.packs[slot], new)
        };
        drop(old);
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.clamp(0.0, 1.0).to_bits(), Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Relaxed);
    }
}

/// Owned by the input thread. Every method is O(1), lock-free on the hot path and allocation-free.
pub struct InputSink {
    shared: Arc<Shared>,
    producer: rtrb::Producer<Trigger>,
    held: [u64; 2],
    last_wheel: Option<Instant>,
}

impl InputSink {
    fn is_held(&self, code: Code) -> bool {
        self.held[code as usize / 64] & (1 << (code % 64)) != 0
    }

    fn set_held(&mut self, code: Code, held: bool) {
        let bit = 1u64 << (code % 64);
        if held {
            self.held[code as usize / 64] |= bit;
        } else {
            self.held[code as usize / 64] &= !bit;
        }
    }

    /// Key or button went down. Auto-repeat (already held) is ignored.
    pub fn press(&mut self, code: Code) {
        if self.is_held(code) && code != keys::CAPS_LOCK {
            return;
        }
        self.set_held(code, true);
        self.send(Trigger { code, up: false });
    }

    /// Key or button went down, and the platform has already filtered out auto-repeat
    /// (macOS reports it per event). Always plays, so a missed key-up can't silence a key.
    #[allow(dead_code)]
    pub fn press_fresh(&mut self, code: Code) {
        self.set_held(code, true);
        self.send(Trigger { code, up: false });
    }

    /// Key or button went up. Only clears the held state so the next press plays;
    /// MechKeys plays press sounds only, never a key-up sound.
    pub fn release(&mut self, code: Code) {
        self.set_held(code, false);
    }

    /// Scroll wheel notch: throttled.
    pub fn wheel(&mut self, code: Code) {
        let now = Instant::now();
        if self.last_wheel.is_some_and(|t| now.duration_since(t) < WHEEL_MIN_GAP) {
            return;
        }
        self.last_wheel = Some(now);
        self.send(Trigger { code, up: false });
    }

    fn send(&mut self, t: Trigger) {
        if self.shared.muted.load(Relaxed) {
            return;
        }
        if self.producer.push(t).is_err() {
            return; // queue full: drop rather than pile up
        }
        if !self.shared.playing.load(SeqCst) {
            self.shared.notify();
        }
    }
}

fn control_loop(shared: Arc<Shared>) {
    loop {
        {
            let mut w = shared.wake.lock().unwrap_or_else(|e| e.into_inner());
            while !*w {
                w = shared.wake_cv.wait(w).unwrap_or_else(|e| e.into_inner());
            }
            *w = false;
        }
        match open_stream(&shared) {
            Ok((stream, device_name)) => run_stream(&shared, stream, device_name),
            Err(e) => {
                crate::log::write(&format!("audio: can't open output: {e}"));
                // Throw away what was queued so it can't play late, then back off.
                if let Ok(mut m) = shared.mixer.lock() {
                    while m.queue.pop().is_ok() {}
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn wait_timeout(shared: &Shared, timeout: Duration) -> bool {
    let w = shared.wake.lock().unwrap_or_else(|e| e.into_inner());
    let (mut w, _) = shared.wake_cv.wait_timeout_while(w, timeout, |w| !*w).unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *w, false)
}

fn run_stream(shared: &Arc<Shared>, stream: cpal::Stream, device_name: String) {
    shared.silent_frames.store(0, Relaxed);
    shared.stream_error.store(false, Relaxed);
    if stream.play().is_err() {
        return;
    }
    shared.playing.store(true, SeqCst);
    let rate = shared.mixer.lock().map(|m| m.out_rate).unwrap_or(48_000.0);
    let mut paused_at: Option<Instant> = None;
    let mut last_device_check = Instant::now();
    let mut reopen = false;

    loop {
        let timeout = match paused_at {
            Some(t) => CLOSE_AFTER.saturating_sub(t.elapsed()),
            None => Duration::from_millis(250),
        };
        let woke = wait_timeout(shared, timeout);
        if shared.stream_error.load(Relaxed) {
            reopen = true;
            break;
        }
        match paused_at {
            Some(t) => {
                if woke {
                    shared.silent_frames.store(0, Relaxed);
                    if stream.play().is_err() {
                        reopen = true;
                        break;
                    }
                    shared.playing.store(true, SeqCst);
                    paused_at = None;
                } else if t.elapsed() >= CLOSE_AFTER {
                    break;
                }
            }
            None => {
                let silent = shared.silent_frames.load(Relaxed) as f64 / rate;
                if silent >= PAUSE_AFTER.as_secs_f64() {
                    let _ = stream.pause();
                    shared.playing.store(false, SeqCst);
                    paused_at = Some(Instant::now());
                    // A key pressed right as we paused would otherwise wait for the next key.
                    if shared.queue_pending() {
                        shared.notify();
                    }
                } else if last_device_check.elapsed() >= DEVICE_CHECK_EVERY {
                    last_device_check = Instant::now();
                    if default_device_name().is_some_and(|n| n != device_name) {
                        crate::log::write("audio: default output changed, reopening");
                        reopen = true;
                        break;
                    }
                }
            }
        }
    }
    shared.playing.store(false, SeqCst);
    drop(stream);
    if reopen || shared.queue_pending() {
        shared.notify();
    }
}

fn default_device_name() -> Option<String> {
    cpal::default_host().default_output_device().and_then(|d| d.name().ok())
}

fn open_stream(shared: &Arc<Shared>) -> Result<(cpal::Stream, String), String> {
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let name = device.name().unwrap_or_default();
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    if let Ok(mut m) = shared.mixer.lock() {
        let new_rate = config.sample_rate.0 as f64;
        if m.out_rate != new_rate {
            m.out_rate = new_rate;
            for v in m.voices.iter_mut() {
                v.active = false;
            }
        }
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, &config, shared),
        cpal::SampleFormat::I16 => build::<i16>(&device, &config, shared),
        cpal::SampleFormat::U16 => build::<u16>(&device, &config, shared),
        cpal::SampleFormat::I32 => build::<i32>(&device, &config, shared),
        other => return Err(format!("unsupported sample format {other:?}")),
    }?;
    crate::log::write(&format!("audio: opened '{name}' {} Hz, {} ch, {format:?}", config.sample_rate.0, config.channels));
    Ok((stream, name))
}

fn build<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, String> {
    let channels = config.channels as usize;
    let s = shared.clone();
    let e = shared.clone();
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                let frames = (out.len() / channels.max(1)) as u64;
                let sounding = match s.mixer.try_lock() {
                    Ok(mut m) => m.process(out, channels, s.volume()),
                    Err(_) => {
                        out.fill(T::EQUILIBRIUM);
                        true
                    }
                };
                if sounding {
                    s.silent_frames.store(0, Relaxed);
                } else {
                    s.silent_frames.fetch_add(frames, Relaxed);
                }
            },
            move |_err| {
                e.stream_error.store(true, Relaxed);
                e.notify();
            },
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Clip;

    fn pack(frames: usize, len: u32) -> PackAudio {
        let mut down = [None; keys::COUNT];
        let up = [None; keys::COUNT];
        for (i, d) in down.iter_mut().enumerate() {
            if !keys::is_mouse(i as Code) {
                *d = Some(SoundRef { clip: 0, start: 0, len });
            }
        }
        PackAudio { clips: vec![Clip { data: vec![0.5; frames * 2], rate: 48_000 }], down, up, gain: 1.0 }
    }

    fn mixer() -> (Mixer, rtrb::Producer<Trigger>) {
        let (p, c) = rtrb::RingBuffer::new(QUEUE_CAPACITY);
        let mut m = Mixer::new(c);
        m.out_rate = 48_000.0;
        (m, p)
    }

    #[test]
    fn voices_are_capped_and_queue_overflow_drops() {
        let (mut m, mut p) = mixer();
        m.packs[0] = Some(Box::new(pack(48_000, 48_000)));
        let mut accepted = 0;
        for i in 0..10_000 {
            if p.push(Trigger { code: (i % 60) as Code, up: false }).is_ok() {
                accepted += 1;
            }
        }
        assert_eq!(accepted, QUEUE_CAPACITY);
        let mut out = vec![0.0f32; 512 * 2];
        assert!(m.process(&mut out, 2, 1.0));
        assert_eq!(m.voices.iter().filter(|v| v.active).count(), MAX_VOICES);
        assert!(out.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn sounds_finish_and_go_silent() {
        let (mut m, mut p) = mixer();
        m.packs[0] = Some(Box::new(pack(4_800, 4_800)));
        p.push(Trigger { code: 0, up: false }).unwrap();
        let mut out = vec![0.0f32; 1024 * 2];
        assert!(m.process(&mut out, 2, 1.0));
        assert!(out.iter().any(|s| *s != 0.0));
        for _ in 0..10 {
            m.process(&mut out, 2, 1.0);
        }
        assert!(!m.any_active());
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn soak_million_presses_stays_bounded() {
        let (mut m, mut p) = mixer();
        m.packs[0] = Some(Box::new(pack(48_000, 2_400)));
        let mut out = vec![0i16; 256 * 6];
        let cap_before = m.scratch.capacity();
        for i in 0..1_000_000u32 {
            let _ = p.push(Trigger { code: (i % 100) as Code, up: i % 2 == 1 });
            if i % 8 == 0 {
                m.process(&mut out, 6, 0.7);
            }
            assert!(m.voices.iter().filter(|v| v.active).count() <= MAX_VOICES);
        }
        assert_eq!(m.scratch.capacity(), cap_before);
    }

    #[test]
    fn input_sink_ignores_autorepeat_and_mute() {
        let (_engine, mut sink) = Engine::start();
        // Pretend a stream is running so the control thread isn't woken to open real audio.
        sink.shared.playing.store(true, SeqCst);
        sink.press(5);
        sink.press(5);
        sink.press(5);
        sink.release(5);
        sink.release(5);
        assert_eq!(QUEUE_CAPACITY - sink.producer.slots(), 1);
        sink.press(5);
        assert_eq!(QUEUE_CAPACITY - sink.producer.slots(), 2);
        sink.shared.muted.store(true, Relaxed);
        sink.press(6);
        assert_eq!(QUEUE_CAPACITY - sink.producer.slots(), 2);
    }
}
