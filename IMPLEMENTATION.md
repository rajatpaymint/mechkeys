# MechKeys — Implementation Guide

This document explains how MechKeys works, for people and for AI coding assistants. Read it before changing code. It describes what each file does, which thread runs what, the rules that keep memory flat over long sessions, and how to build, test and release.

---

## 1. What the app does

MechKeys plays a mechanical-keyboard sound whenever a key is pressed (and, optionally, a mouse sound on clicks and wheel notches), anywhere on the system. Sounds come from **sound packs**: `.zip` files containing a `config.json` and audio files, in the common community format for keyboard-sound packs (versions 1 and 2, see section 6).

**Press only.** A sound plays when a key or mouse button goes down. Releasing it is silent, even when a pack includes key-up recordings. `InputSink::release` only clears the held-key bit so the next press can play; it never queues a sound.

It runs as a menu-bar app on macOS and a tray app on Windows, with one settings window:

| Setting | Stored as | Notes |
|---|---|---|
| Keyboard pack | path to MechKeys' own copy of the `.zip` (in `packs/`) | loaded at startup |
| Mouse pack | same | optional |
| Volume | 0–100 (default 70) | multiplied by the pack's `recommended_volume` |
| Mute | bool | input events are dropped before they reach audio |
| Start at login | bool | LaunchAgent (macOS) / HKCU Run key (Windows) |
| Check for updates automatically | bool (default on) | once a day, GitHub releases API |

Settings live in `settings.json` in the data folder:
- macOS: `~/Library/Application Support/MechKeys/`
- Windows: `%APPDATA%\MechKeys\`

When a pack is chosen it is copied into `packs/` inside this folder (`app.rs::import_pack`), and copies no slot uses are deleted (`prune_library`), so the folder never holds more than two packs. Startup therefore never reads from Documents/Downloads, which would trigger a macOS privacy prompt and block the main thread in `open()`, and deleting the original download doesn't break sounds.

The same folder holds `mechkeys.log` (capped at 256 KB, replaced on each launch, **never contains keystrokes**) and `instance.lock` (single-instance lock).

### Privacy guarantees (keep these true)
- Key events are reduced to an index into a fixed key table (`src/keys.rs`). No characters, text, timing logs or key history are stored or sent anywhere.
- The only network request is the optional update check: `GET https://api.github.com/repos/rajatpaymint/mechkeys/releases/latest`, made with the system `curl`. It sends nothing about the user. "Download" opens a `github.com` URL in the browser; the app never downloads or runs code itself.

---

## 2. Source map

```
src/
  main.rs              Entry point, single-instance lock, CLI tools (--check, --soak, --version)
  app.rs               Platform-neutral state + actions (App), update checker thread
  audio.rs             Audio engine: mixer, voice pool, ring buffer, stream lifecycle, InputSink
  pack.rs              Sound pack loader: zip -> config.json -> decoded PCM + per-key table
  keys.rs              The key table: pack names <-> macOS keycodes <-> Windows VKs <-> v1 codes
  settings.rs          Settings struct, data folder, atomic save
  log.rs               Size-capped log file
  platform/
    mod.rs             Platform contract + shared http_get (system curl)
    macos.rs           CGEventTap listener, permission check, LaunchAgent, main-queue dispatch
    macos_ui.rs        AppKit: status-bar menu + settings window
    windows.rs         Low-level hooks listener, HKCU Run key, PostMessage dispatch
    windows_ui.rs      Win32: tray icon + menu + settings window
assets/
  icon.png, macos/MechKeys.icns, macos/Info.plist, windows/{mechkeys.ico,.rc,.manifest}
scripts/
  bundle-macos.sh      Builds target/MechKeys.app (optionally universal)
  make_icons.py        Regenerates every icon file from code
.github/workflows/
  ci.yml               clippy + tests + release build on macOS and Windows
  release.yml          On tag vX.Y.Z: build both platforms, publish GitHub release
```

### The platform contract (`src/platform/mod.rs`)
Each platform module exports the same functions; `main.rs` and `app.rs` only use these:

| Function | Purpose |
|---|---|
| `run(app: App)` | Run the native event loop and UI on the main thread. Returns when the user quits. |
| `start_input(sink: InputSink)` | Start the global key/mouse listener on its own thread. |
| `post(f: MainTask)` | Run `f(&mut App)` on the main thread, then refresh the UI. Callable from any thread. |
| `set_open_at_login(bool) -> Result` | Add/remove the login item. |
| `open_url(&str)` | Open a URL in the default browser. |
| `show_existing_instance()` | Called by a second launch before it exits. |
| `http_get(&str)` | Shared: system `curl`, 10 s timeout. |

---

## 3. Threads and data flow

```
 ┌───────────────┐  Trigger{code, up}   ┌────────────────────┐   try_lock    ┌─────────────┐
 │ Input thread  │ ───────────────────▶ │ rtrb ring buffer   │ ────────────▶ │ Audio thread│
 │ (OS hook)     │  lock-free push,     │ capacity 128       │   drain +     │ (cpal       │
 │ owns          │  drop if full        └────────────────────┘   mix         │  callback)  │
 │ InputSink     │                                                           └──────┬──────┘
 └──────┬────────┘                                                                  │ silent_frames
        │ notify (only when no stream is playing)                                   ▼
        ▼                                                                    ┌─────────────┐
 ┌────────────────┐  opens / pauses / closes / reopens the cpal Stream       │ Mixer       │
 │ Control thread │ ───────────────────────────────────────────────────────▶ │ (Mutex)     │
 └────────────────┘                                                          └─────────────┘
        ▲                                                                           ▲
        │                                     set_pack / set_volume / set_muted     │
 ┌────────────────┐ ────────────────────────────────────────────────────────────────┘
 │ Main/UI thread │ ◀── post(task) ── Update thread (sleeps on a channel; 1 request max)
 └────────────────┘
```

| Thread | Owns | Must never |
|---|---|---|
| **Input** (`mechkeys-input`) | `InputSink` (ring buffer producer, held-key bitset) | block, allocate, lock (except the rare wake-up when no stream is playing), call layout/character APIs |
| **Audio** (cpal callback) | nothing; borrows `Mixer` via `try_lock` | allocate, free, block, log, do I/O |
| **Control** (`mechkeys-audio-control`) | the cpal `Stream` | busy-poll when idle (it sleeps on a condvar) |
| **Main/UI** | `App`, all UI objects | run long work (pack decoding is small and synchronous) |
| **Updates** (`mechkeys-updates`) | nothing | run more than one request at a time |

### Audio stream lifecycle (`audio.rs::control_loop`, `run_stream`)
1. No stream exists at startup. The control thread sleeps.
2. First key press → `InputSink::send` sees `playing == false` → notifies the condvar.
3. Control thread opens the default output device and plays. `playing = true`, so later presses don't touch the condvar at all.
4. The audio callback counts consecutive silent frames. After **1.5 s** of silence the stream is **paused**; after **30 s** more it is **closed** (frees the device and CoreAudio/WASAPI threads).
5. A press while paused resumes it. A stream error or a change of default output device (checked every 2 s while playing) closes it and reopens on the new device.
6. Race guard: right after pausing, the control thread checks whether a trigger slipped into the queue and resumes if so.

---

## 4. Memory and pile-up rules (most important)

These rules are why MechKeys can run for weeks without growing. **Do not break them.**

1. **Fixed voice pool.** `MAX_VOICES = 24`. A new sound takes a free voice or steals the oldest one. Nothing is pushed to a growable list per key press.
2. **Bounded queue, drop on overflow.** The input→audio ring buffer holds 128 triggers. When full, new events are dropped instead of queued. This means a burst can't build a backlog that plays late.
3. **Press only, auto-repeat ignored.** Key and button releases never produce a sound, so each keystroke queues at most one trigger. Holding a key plays one sound. macOS uses the event's autorepeat field (`press_fresh`); Windows uses the held-key bitset (`press`).
4. **Wheel throttle.** At most one wheel click per 45 ms, and continuous (trackpad / Magic Mouse) scrolling is ignored on macOS.
5. **No allocation on the audio thread.** The mixing scratch buffer (`CHUNK_FRAMES`) is allocated once. The callback processes any device buffer size in fixed chunks.
6. **No frees on the audio thread.** Voices refer to packs by slot index, not by `Arc`. `Engine::set_pack` swaps the pack under the mutex, stops that slot's voices, and drops the old pack **on the calling (main) thread** after unlocking.
7. **Packs are decoded once** into an immutable `PackAudio`, with size caps: zip ≤ 256 MB, entry ≤ 64 MB, audio ≤ 10 minutes per file.
8. **Idle means idle.** No stream, no timers on the audio path, no polling. The updater wakes hourly to compare a timestamp. That's the only periodic work, besides a 5-minute hook refresh on Windows.
9. **UI objects are not recreated in loops.** macOS keeps one window for the process lifetime (`setReleasedWhenClosed(false)` — this also fixes "window won't reopen"). Windows destroys the window on close and frees its fonts in `WM_DESTROY`. Tray menus are created per right-click and destroyed right after.
10. **Re-entrancy is queued, not retried.** Modal dialogs (file picker, alerts) run nested event loops. Tasks that arrive while `App` is borrowed go into a `DEFERRED` queue that drains when the borrow ends. Re-posting them would spin the CPU.
11. **One process.** `instance.lock` (`File::try_lock`) prevents duplicate copies from stacking up, for example a login item plus a manual launch.

### How memory was verified
- `cargo test` includes `soak_million_presses_stays_bounded`: 1,000,000 triggers through the mixer; asserts voices ≤ 24 and that no buffer grew.
- `mechkeys --soak <pack.zip> <seconds> [presses/sec] [volume]` drives the **real** engine and audio device with synthetic presses (no permissions needed), pausing every 10 s so the stream pause/resume path runs too. On macOS (Apple Silicon), 120 s at about 200 presses/s gave a steady RSS of **15.6–18.8 MB**, with no upward trend.

Check memory yourself:
```sh
# macOS: resident memory in KB
ps -o rss= -p $(pgrep -x MechKeys)
# Windows (PowerShell): working set in MB
(Get-Process MechKeys).WorkingSet64 / 1MB
```

---

## 5. Key handling (`keys.rs`)

`KEYS` is a single table. Each row has the v2 pack name (W3C `KeyboardEvent.code`, e.g. `KeyA`, `ShiftLeft`), the v1 numeric code (PC set-1 scancode, `0xE000 |` for extended keys), the macOS virtual keycode, and the Windows virtual-key code. Lookup tables for macOS (128 entries) and Windows (256 entries) are built at compile time. Mouse "keys" (`MouseLeft`… `MouseWheelDown`) sit at the end, and `is_mouse(code)` is `code >= MOUSE_LEFT`.

Platform specifics:
- **macOS.** A listen-only `CGEventTap` at session level. Modifier keys arrive as `flagsChanged`; down/up is decided by the device-dependent flag bit for that exact key, so left and right are distinguished. Caps Lock plays on every press. If the system disables the tap (timeout or user input), the callback re-enables it.
- **Do not call TSM/TIS or `UCKeyTranslate` from the tap thread.** Character lookup must run on the main thread on recent macOS. Calling it from a listener thread crashes the app with `dispatch_assert_queue_fail`. MechKeys only needs keycodes.
- **Windows.** `WH_KEYBOARD_LL` + `WH_MOUSE_LL` on a dedicated thread. Enter vs Numpad Enter is decided by `LLKHF_EXTENDED`. With NumLock off, numpad keys arrive as non-extended navigation keys and are mapped back to `Numpad*`. Hooks are re-installed every 5 minutes because Windows can silently drop a slow low-level hook.

Missing sounds (`pack.rs::fill_fallbacks`): a key the pack doesn't define borrows its sibling's sound (Right→Left, Numpad digit→Digit, NumpadEnter→Enter, and so on). Otherwise it borrows a letter key's sound, chosen deterministically, so every key clicks and different keys still vary.

---

## 6. Sound pack format (`pack.rs`)

The loader finds the shallowest `config.json` in the zip (packs are often zipped inside a folder, and `__MACOSX` is ignored). File names are matched case-insensitively as a fallback.

**v2** (`definitions`):
```json
{
  "audio_file": "sound.ogg",
  "definition_method": "single",          // or "multi": each key has its own audio_file
  "soundpack_type": "Keyboard",            // or "Mouse" (inferred if absent)
  "options": { "recommended_volume": 1 },
  "definitions": {
    "KeyA": { "timing": [[0, 120], [120, 210]] }   // [startMs, endMs] for key-down, then an optional key-up slice
  }
}
```

The optional key-up slice is parsed into `PackAudio::up` so packs load without errors, but it is never played (see "Press only" in section 1).

**v1** (`defines`, keyed by legacy numeric code):
```json
{ "sound": "sound.ogg", "key_define_type": "single", "defines": { "30": [startMs, durationMs] } }
{ "key_define_type": "multi", "defines": { "30": "a.wav" } }
```

Decoding uses symphonia (WAV/PCM/ADPCM, OGG Vorbis, MP3, FLAC). All audio is converted to interleaved stereo f32 at the file's own sample rate. The mixer resamples to the device rate on the fly with linear interpolation, so a device rate change never requires re-decoding. Each slice gets a 2 ms fade-in and a 4 ms fade-out, so cuts from one long recording don't pop.

Choosing a mouse pack under "Keyboard pack" (or the other way round) is rejected with a clear message, and the previous pack keeps playing.

Validate packs from the command line:
```sh
cargo run --release -- --check path/to/*.zip
```

---

## 7. UI

Both UIs show the same rows, top to bottom:

| Section | Rows |
|---|---|
| Sounds | Keyboard pack [Choose ZIP] + hint (file name or error), Mouse pack [Choose ZIP] + hint, Volume slider (0–100, live), Mute |
| General | Start at login / Start with Windows |
| Updates | Check automatically, Update status [Check again / Checking… / Download] |
| About | Version and description. On macOS, the permission status with an [Open Settings] button |

Menu (status bar / tray right-click): Open MechKeys · Open keyboard pack (.zip)… · Open mouse pack (.zip)… · Mute ✓ · Start at login ✓ · Quit MechKeys. On Windows, left-clicking the tray icon opens the window.

The window opens automatically on first run (no keyboard pack set). The UI never holds the `App` borrow while a modal panel is open; see rule 10.

### macOS permission
The listen-only tap needs **Input Monitoring or Accessibility**. If neither is granted, MechKeys shows an alert linking to System Settings and retries every 2 s, so sounds start without a restart once permission is granted. Because local builds are ad-hoc signed, **every rebuild counts as a new app to macOS**. Remove the old MechKeys entry in Privacy & Security → Accessibility, add the new one, or run:
```sh
tccutil reset Accessibility io.github.rajatpaymint.mechkeys
```

---

## 8. Build, test, release

Requirements: Rust 1.89 or newer (stable). On Windows, the MSVC toolchain (it provides `rc.exe` for the icon and manifest).

```sh
cargo test                      # unit tests, including the million-press soak test
cargo clippy --all-targets -- -D warnings
cargo build --release           # target/release/mechkeys(.exe)
scripts/bundle-macos.sh         # target/MechKeys.app (host architecture)
scripts/bundle-macos.sh --universal   # arm64 + x86_64
```

Type-check Windows code from a Mac: `rustup target add x86_64-pc-windows-msvc && cargo check --target x86_64-pc-windows-msvc`. The build script skips resource embedding when cross-checking.

Install locally on macOS:
```sh
scripts/bundle-macos.sh && rm -rf /Applications/MechKeys.app && cp -R target/MechKeys.app /Applications/
open /Applications/MechKeys.app
```

**Releasing:** bump `version` in `Cargo.toml`, commit, then `git tag vX.Y.Z && git push --tags`. `release.yml` checks that the tag matches `Cargo.toml`, runs tests, builds `MechKeys-macos-universal.zip` (ad-hoc signed `.app`) and `MechKeys-windows-x64.zip` (`MechKeys.exe`), and publishes a release. The in-app update check compares the latest release tag with `CARGO_PKG_VERSION` and links to the asset for the user's platform. **Keep those asset names unchanged**: `app.rs` looks them up by name.

Release builds are not notarized (macOS) or code-signed (Windows). macOS Gatekeeper requires right-click → Open the first time, and Windows SmartScreen shows "More info → Run anyway".

---

## 9. Troubleshooting

| Symptom | Cause and fix |
|---|---|
| No sound at all on macOS; log ends with `input: waiting for Accessibility permission` | Permission is missing or belongs to an older build. Turn MechKeys on in System Settings → Privacy & Security → Accessibility (or run the `tccutil reset` command in section 7 and grant it again). Sounds start within about 2 s, without restarting. |
| No sound; log shows `input: listening` but no `audio: opened …` line | No keyboard pack is set, or the app is muted. Open the window and choose a pack, or untick Mute. |
| Sound stops after changing headphones/speakers | It should come back within 2 s (default-device check). If not, look for `audio: can't open output` in the log, then quit and reopen. |
| Two sounds per keystroke | Fixed in 1.0.1: key-release sounds are no longer played. Update to the latest release. |
| Launching the app seems to do nothing | A copy is already running (single-instance lock): the second launch exits. On Windows it opens the existing window; on macOS use the menu-bar icon. |
| Windows: no sound in some apps | Low-level hooks don't see input to windows running as administrator unless MechKeys also runs elevated. |

The log is at `mechkeys.log` in the data folder (section 1). It records startup, pack loads, permission state and audio device changes, never keystrokes.

---

## 10. Changing things safely (checklist for contributors and AI agents)

- Adding a key: add one row to `KEYS` in `keys.rs` **before** the mouse rows. Keep raw codes unique (a test enforces it). `COUNT` must stay ≤ 128 (held-key bitset).
- Anything in `Mixer::process` / `mix` runs on the audio thread: no `Vec::push`, `Box::new`, `format!`, `println!`, locks or I/O.
- Anything in `tap_callback` / `keyboard_proc` / `mouse_proc` runs inside an OS hook: O(1) only, and always return or forward the event.
- New background work: one long-lived thread that sleeps on a channel or condvar. Never a thread per event, and never a polling loop with short sleeps.
- New UI state: add it to `App`, mutate it in an `App` method, and render it in each platform's `refresh()`. Don't keep state in widgets.
- After changes, run `cargo test`, clippy on both targets, and a `--soak` run while watching RSS.
