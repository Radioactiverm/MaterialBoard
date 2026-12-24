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
3. **Sounds** are decoded with `ffmpeg` (`src/store.rs`) and mixed in.
4. **Out**: the virtual mic for other apps, and a separate monitor stream for your own headphones.

## Good to know

- The interface (`ui/app.slint`, Slint) and the audio engine run apart and share settings through atomics, so the audio never waits for the window.
- "Use as my default mic" sets the system default source to the virtual mic and pins the real one, so the app never records itself.
- The tray icon is sent as pixels drawn at build time by `build.rs`. Plasma showed a blank gap when only an icon name was sent.
- It starts at login, hidden, from `~/.config/autostart/net.local.materialboard.desktop`.
- Settings and the sound list: `~/.config/materialboard/config.json`.

## Open idea

`duck_gain` in `src/dsp.rs` has a `TODO(human)`: decide how much your voice drops while a sound plays.


