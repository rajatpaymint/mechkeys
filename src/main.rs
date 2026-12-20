#![cfg_attr(windows, windows_subsystem = "windows")]
//! MechKeys: mechanical keyboard sounds for macOS and Windows. See IMPLEMENTATION.md.

mod app;
mod audio;
mod keys;
mod log;
mod pack;
mod platform;
mod settings;

use std::path::Path;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--check") => return check(&args[2..]),
        Some("--soak") => return soak(&args[2..]),
        Some("--version") => return println!("MechKeys {}", app::VERSION),
        _ => {}
    }

    let dir = settings::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    // Held for the life of the process; a second copy exits (and on Windows shows the first).
    let Some(_instance) = single_instance(&dir) else {
        platform::show_existing_instance();
        return;
    };
    log::init(&dir.join("mechkeys.log"));
    log::write(&format!("MechKeys {} starting", app::VERSION));

    let settings = settings::Settings::load();
    let (engine, sink) = audio::Engine::start();
    let app = app::App::new(settings, engine);
    platform::start_input(sink);
    platform::run(app);
}

fn single_instance(dir: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("instance.lock")).ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(_) => Some(file), // locking unsupported: don't block startup
    }
}

/// `mechkeys --check pack.zip...`: validate packs and print a summary.
fn check(paths: &[String]) {
    let mut failed = false;
    for p in paths {
        match pack::load(Path::new(p)) {
            Ok(pack) => {
                let defined = |t: &[Option<pack::SoundRef>]| t.iter().filter(|s| s.is_some()).count();
                let bytes: usize = pack.clips.iter().map(|c| c.data.len() * 4).sum();
                let kind = pack::read_info(Path::new(p)).map(|i| i.kind);
                println!(
                    "ok   {p}: {kind:?}, {} key-down / {} key-up sounds, {} clip(s), {:.1} MB decoded",
                    defined(&pack.down),
                    defined(&pack.up),
                    pack.clips.len(),
                    bytes as f64 / 1_048_576.0
                );
            }
            Err(e) => {
                failed = true;
                println!("FAIL {p}: {e}");
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}

/// `mechkeys --soak pack.zip SECONDS [PRESSES_PER_SEC] [VOLUME_0_TO_100]`: hammer the real
/// audio engine with synthetic key presses (no keyboard permission needed) to verify memory
/// stays flat. Volume defaults to 0, so it is silent but still mixes every sound.
fn soak(args: &[String]) {
    let (Some(path), Some(secs)) = (args.first(), args.get(1).and_then(|s| s.parse::<u64>().ok())) else {
        eprintln!("usage: mechkeys --soak pack.zip SECONDS [PRESSES_PER_SEC] [VOLUME]");
        std::process::exit(2);
    };
    let rate: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(200).max(1);
    let volume: f32 = args.get(3).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0) / 100.0;
    let pack = pack::load(Path::new(path)).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    let (engine, mut sink) = audio::Engine::start();
    engine.set_volume(volume);
    engine.set_pack(audio::SLOT_KEYBOARD, Some(pack));
    let start = Instant::now();
    let gap = Duration::from_nanos(1_000_000_000 / rate);
    let mut n: u64 = 0;
    while start.elapsed() < Duration::from_secs(secs) {
        let code = (n % 100) as keys::Code;
        sink.press(code);
        sink.release(code);
        n += 1;
        // Every 10 s pause long enough for the engine to pause and close the stream too.
        if n.is_multiple_of(rate * 10) {
            println!("{:>5}s  presses={n}", start.elapsed().as_secs());
            std::thread::sleep(Duration::from_secs(2));
        } else {
            std::thread::sleep(gap);
        }
    }
    println!("done: {n} presses in {}s", start.elapsed().as_secs());
}
