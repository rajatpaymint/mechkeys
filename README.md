<p align="center"><img src="assets/icon.png" width="128" alt="MechKeys icon"></p>

# MechKeys

Mechanical keyboard sounds for **macOS** and **Windows**. Type anywhere and hear a real keyboard, from any sound pack you like.

- Plays a sound on every key press (press only, so no second sound when you let go), plus optional mouse click and scroll-wheel sounds
- Works with community keyboard-sound packs: a `.zip` with a `config.json` and audio files (format v1 and v2)
- Lives in the menu bar (macOS) or system tray (Windows), with one small settings window
- Built for running all day: about 16 MB of memory, no CPU use when you're not typing, and memory that doesn't grow over long sessions
- Private: keystrokes are never stored or sent anywhere. The only network request is an optional daily update check against this repo's GitHub releases.

## Install

Download the latest release from the [Releases page](https://github.com/rajatpaymint/mechkeys/releases/latest).

**macOS (11 or later, Apple Silicon and Intel)**
1. Unzip `MechKeys-macos-universal.zip` and move `MechKeys.app` to **Applications**.
2. The first time, right-click the app and choose **Open**. It isn't notarized by Apple, so a normal double-click is blocked once.
3. Allow MechKeys in **System Settings → Privacy & Security → Accessibility**. Sounds start within a few seconds.

**Windows (10 or later, 64-bit)**
1. Unzip `MechKeys-windows-x64.zip` and put `MechKeys.exe` somewhere permanent, for example `C:\Program Files\MechKeys\` or your user folder.
2. Run it. If SmartScreen warns you, click **More info → Run anyway** (the exe isn't code-signed).
3. MechKeys appears in the system tray. Left-click the icon for settings, right-click for the menu.

## Sound packs

The [`packs/`](packs) folder has six ready-to-use packs: four keyboard packs (Apex Pro TKL Blue, Creamy Thock, HyperX Alloy Cherry MX Blue, Logitech G Pro TKL) and two mouse packs (G Pro Mouse, Soft Click). Download one, then choose it in MechKeys with **Choose ZIP** (keyboard) or under **Mouse pack**. Don't unzip it.

**The included packs are for personal, non-commercial use only.** They belong to their original authors and are not covered by the MIT license. See [packs/README.md](packs/README.md).

Any other compatible pack also works: a `.zip` containing a `config.json` and audio files. Check each pack's license, because many are for personal use only.

## Using it

| Setting | What it does |
|---|---|
| Keyboard pack / Mouse pack | The `.zip` used for key and mouse sounds |
| Volume | How loud sounds play (0–100) |
| Mute | Silences sounds without unloading the pack |
| Start at login / Start with Windows | Launches MechKeys when you sign in |
| Check automatically | Checks GitHub once a day for a newer version. **Download** opens the release page; nothing installs by itself. |

Settings are saved in `~/Library/Application Support/MechKeys/` (macOS) or `%APPDATA%\MechKeys\` (Windows).

## Troubleshooting

- **No sound on macOS:** open System Settings → Privacy & Security → Accessibility and make sure MechKeys is switched on. After updating or rebuilding the app, turn it off and on again (or remove it and add it back). Sounds start within a couple of seconds.
- **Still no sound:** check that a keyboard pack is chosen and Mute is off.
- **Logs:** `mechkeys.log` in the settings folder records what the app is doing (never your keystrokes).

## Build from source

You need [Rust](https://rustup.rs) 1.89 or newer. On Windows you also need the MSVC build tools.

```sh
git clone https://github.com/rajatpaymint/mechkeys
cd mechkeys
cargo test
cargo build --release                 # Windows: target/release/mechkeys.exe
scripts/bundle-macos.sh               # macOS:   target/MechKeys.app
```

Check that a pack loads: `cargo run --release -- --check my-pack.zip`

See [IMPLEMENTATION.md](IMPLEMENTATION.md) for the architecture, the threading model, the memory guarantees and the release process.

## License

MIT for the source code. See [LICENSE](LICENSE). The sound packs in `packs/` are excluded: they belong to their authors and are for personal, non-commercial use only.
