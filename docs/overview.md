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

One Rust process mixes the real mic with sounds into a virtual microphone. On Linux it creates that microphone itself, with PipeWire (`materialboard_mic`). On Windows it plays into the VB-CABLE driver ("CABLE Input"), and other apps record the other end ("CABLE Output").

## Signal path

1. **Real mic** is captured only while an app listens to the virtual mic or the app is measuring your level.
2. **Voice chain** (`src/dsp.rs`): 5-band equaliser, boost of 0 to 30 dB, voice effect, limiter, and ducking while a sound plays.
3. **Sounds** are decoded with `ffmpeg` (`src/store.rs`), mixed down to one clip when loaded, and mixed in.
4. **Out**: the virtual mic for other apps, and a separate stream for your own headphones.

On Linux, if PipeWire goes away, the engine thread ends and `src/main.rs` starts a new one every few seconds until it is back. The settings live in `Shared`, which outlives the engine.

## Threads

| Thread | Work | Rule |
| --- | --- | --- |
| Interface | Slint window, all app state (`App` in `src/main.rs`) | The only one that touches `App`; others send it a `Msg` with `post` |
| Audio | PipeWire callbacks, or one WASAPI thread per device | Never waits: no locks, no allocation, no files |
| Tokio | Portals, tray, downloads, `ffmpeg` | Free to block or wait |
| Shell (Windows) | A hidden window for the icon near the clock, hotkeys and colour changes | Only sends a `Msg` |

Settings reach the audio thread through atomics, play and stop commands through a lock-free queue. Clips that finished playing are kept in `App.retired` and freed on the interface thread, because freeing memory can block.

## Files

| File | What it does |
| --- | --- |
| `src/main.rs` | App state, command line, connects the interface to the engine |
| `src/engine.rs` | The mixer, and what the audio threads share with the interface |
| `src/linux/` | PipeWire streams, portals, hotkeys, tray icon, single instance over a socket |
| `src/windows/` | WASAPI streams, hidden window, hotkeys, single instance over a named pipe |
| `src/dsp.rs` | Equaliser, boost, limiter, voice effects, ducking |
| `src/store.rs` | Settings, sound library, everything that calls `ffmpeg` |
| `src/system.rs`, `src/keys.rs` | What both systems share about microphones, missing programs and hotkeys |
| `src/prefs.rs` | Settings screen and introduction |
| `src/editor.rs` | Edit dialog: trimming, track volumes, preview |
| `src/online.rs`, `src/web.rs` | "Find sounds online": the dialog, and the requests behind it |
| `src/theme.rs` | Colours |
| `ui/` | The interface: `app.slint` is the window, `widgets.slint` the controls, `theme.slint` the colours |

## Adding and editing sounds

- Adding a file copies its audio tracks, without re-encoding, into `~/.local/share/materialboard/sounds/<id>.mka`. FLAC is the fallback for audio that cannot be copied. A video's picture is not kept.
- Trim points, track volumes and mutes are settings in `config.json`. The `.mka` always keeps everything, so edits can be undone.

## Colours

1. A colour picked in the settings, else the accent colour from the desktop's settings portal, else purple. The Material 3 palette is computed from it.
2. If [kde-material-you-colors](https://github.com/luisbocanegra/kde-material-you-colors) runs and no colour is picked, its palette is used as it is.
3. Light or dark comes from the settings, else from the portal, else from KDE's colour scheme.

## Windows

- **Is anyone listening?** An app that records opens an audio session on CABLE Output. The engine looks for active sessions of other programs three times a second, and opens the mic and the cable only while there is one. If Windows gives no answer it assumes yes. "Keep the mic always on" skips the question.
- **Never the cable as headphones.** Installing VB-CABLE often makes it the default output, which would send every sound to the others twice. The engine then takes the first real output.
- **Sleep.** An open stream keeps a computer awake, so the headphones stream closes after three quiet seconds.
- **Closing from outside.** Installers and `taskkill` close every window of a program, also the hidden one that wakes the interface. The shell window therefore quits the app itself, and ends the process if nothing happens for two seconds.
- **Installer.** `packaging/windows.nsi` installs into `%LOCALAPPDATA%\Programs\MaterialBoard`. It finds a running app by the class of its hidden window, `MaterialBoardShell`, so keep that name. If the app doesn't quit within eight seconds, nothing is replaced. An existing entry for starting with Windows is moved to the installed program.
- An app cannot change the default microphone on Windows, so the button opens the sound settings.

## Good to know

- "Use as my default mic" sets the system default source to the virtual mic and pins the real one, so the app never records itself.
- The tray icon is sent as pixels drawn at build time by `build.rs`. Plasma showed a blank gap when only an icon name was sent.
- The Freesound key is in its own file, `~/.config/materialboard/freesound-key`, readable only by the user.
- Slint's window backend does not receive files dropped on the window on Linux (as of 1.19), so there is no drag and drop yet.
