---
title: "MaterialBoard - Overview"
project: MaterialBoard
status: active
type: documentation
date: 2026-12-24
updated: 2026-12-24
tags:
  - project/materialboard
  - code
---

# MaterialBoard: Architecture & Overview


One Rust process that creates a virtual PipeWire microphone (`materialboard_mic`) and mixes the real mic with sounds into it.

## Signal path

1. **Real mic** is captured by `src/engine.rs`.
2. **Voice chain** (`src/dsp.rs`): 5-band equaliser (Bass, Warmth, Body, Clarity, Air), boost of 0 to 30 dB, voice effect, limiter.
3. **Sounds** are decoded with `ffmpeg` (`src/store.rs`), mixed down to one clip when loaded, and mixed in.
4. **Out**: the virtual mic for other apps, and a separate monitor stream for your own headphones.

## Adding and editing sounds

- Adding a file copies its audio tracks, without re-encoding, into `~/.local/share/materialboard/sounds/<id>.mka`. FLAC is the fallback for audio that cannot be copied. The video itself is not kept.
- Trim points, track volumes and mutes are settings in `config.json`. The `.mka` always keeps everything, so edits can be undone.
- One sound can be up to 5 minutes, from any part of a longer file.
- While the editor (`src/editor.rs`) is open, the tracks play side by side so volumes change live. This preview goes only to the headphones, never to the virtual mic.

## Sounds from the internet

- **Freesound** (`src/web.rs`) is searched through its official API. The app shows author, length and licence, and saves the credit line with the sound; the editor shows it. The free limit is 60 requests a minute and 2000 a day.
- The API key is in `~/.config/materialboard/freesound-key`, readable only by the user. It is never in `config.json` or in this repo.
- With a key, Freesound only gives out previews (Ogg, about 192 kbit/s). The original files would need a login.
- **MyInstants** forbids automated searches in its terms, so the app never searches it. **Open MyInstants** opens the site in the browser, and a pasted link fetches that one sound.
- Results played in the dialog go only to the headphones, never to the virtual mic, and their files are deleted when the dialog closes.

## Good to know

- The interface (`ui/app.slint`, Slint) and the audio engine run apart and share settings through atomics, so the audio never waits for the window.
- "Use as my default mic" sets the system default source to the virtual mic and pins the real one, so the app never records itself.
- The tray icon is sent as pixels drawn at build time by `build.rs`. Plasma showed a blank gap when only an icon name was sent.
- It starts at login, hidden, from `~/.config/autostart/net.local.materialboard.desktop`.
- Settings and the sound list: `~/.config/materialboard/config.json`.

## Open ideas

- `starts_muted` in `src/store.rs` has a `TODO(human)`: decide which tracks of a new video start switched off.
- `duck_gain` in `src/dsp.rs` keeps your voice at full volume while a sound plays. It could lower it.


