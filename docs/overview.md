---
title: "MaterialBoard - Overview"
project: MaterialBoard
status: active
type: documentation
date: 2026-12-24
updated: 2026-12-25
tags:
  - web
  - code
  - project/materialboard
---

# How MaterialBoard works

One Rust process creates a virtual PipeWire microphone (`materialboard_mic`) and mixes the real mic with sounds into it.

## Signal path

1. **Real mic** is captured by `src/engine.rs`, only while an app listens to the virtual mic or the app is measuring your level.
2. **Voice chain** (`src/dsp.rs`): 5-band equaliser, boost of 0 to 30 dB, voice effect, limiter, and ducking while a sound plays.
3. **Sounds** are decoded with `ffmpeg` (`src/store.rs`), mixed down to one clip when loaded, and mixed in.
4. **Out**: the virtual mic for other apps, and a separate stream for your own headphones.

If PipeWire goes away, the engine thread ends and `src/main.rs` starts a new one every few seconds until it is back. The settings live in `Shared`, which outlives the engine.

## Threads

| Thread | Work | Rule |
| --- | --- | --- |
| Interface | Slint window, all app state (`App` in `src/main.rs`) | The only one that touches `App`; others send it a `Msg` with `post` |
| Audio | PipeWire callbacks | Never waits: no locks, no allocation, no files |
| Tokio | Portals, tray, downloads, `ffmpeg` | Free to block or wait |

Settings reach the audio thread through atomics, play and stop commands through a lock-free queue. Clips that finished playing are kept in `App.retired` and freed on the interface thread, because freeing memory can block.

## Files

| File | What it does |
| --- | --- |
| `src/main.rs` | App state, command line, connects the interface to the engine |
| `src/engine.rs` | PipeWire streams and the mixer |
| `src/dsp.rs` | Equaliser, boost, limiter, voice effects, ducking |
| `src/store.rs` | Settings, sound library, everything that calls `ffmpeg` |
| `src/system.rs` | Microphones, start at login, check for missing programs |
| `src/prefs.rs` | Settings screen and introduction |
| `src/editor.rs` | Edit dialog: trimming, track volumes, preview |
| `src/online.rs`, `src/web.rs` | "Find sounds online": the dialog, and the requests behind it |
| `src/hotkeys.rs`, `src/tray.rs` | Desktop portal hotkeys, tray icon |
| `src/theme.rs` | Colours |
| `ui/` | The interface: `app.slint` is the window, `widgets.slint` the controls, `theme.slint` the colours |

## Adding and editing sounds

- Adding a file copies its audio tracks, without re-encoding, into `~/.local/share/materialboard/sounds/<id>.mka`. FLAC is the fallback for audio that cannot be copied. A video's picture is not kept.
- Trim points, track volumes and mutes are settings in `config.json`. The `.mka` always keeps everything, so edits can be undone.

## Colours

1. A colour picked in the settings, else the accent colour from the desktop's settings portal, else purple. The Material 3 palette is computed from it.
2. If [kde-material-you-colors](https://github.com/luisbocanegra/kde-material-you-colors) runs and no colour is picked, its palette is used as it is.
3. Light or dark comes from the settings, else from the portal, else from KDE's colour scheme.

## Good to know

- "Use as my default mic" sets the system default source to the virtual mic and pins the real one, so the app never records itself.
- The tray icon is sent as pixels drawn at build time by `build.rs`. Plasma showed a blank gap when only an icon name was sent.
- The Freesound key is in its own file, `~/.config/materialboard/freesound-key`, readable only by the user.
- Slint's window backend does not receive files dropped on the window on Linux (as of 1.19), so there is no drag and drop yet.
