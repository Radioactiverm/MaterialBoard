# Changelog

## Unreleased

- Windows version, for testing: built and tested on Linux with Wine, not yet confirmed on a real Windows computer. It plays into the VB-CABLE driver, and has its own hotkey screen and an icon near the clock
- Installer for Windows, which needs no administrator, closes a running MaterialBoard before an update, and keeps your sounds and settings when you uninstall

## 1.0.0 (2026-12-25)

First public version, built in Rust.

- Virtual microphone that carries your voice and your sounds, made with PipeWire
- Boost with automatic measuring, 5-band equaliser, voice effects, limiter
- Sounds from audio and video files, with trimming and a volume for every track
- Freesound search and MyInstants links
- Global hotkeys through the desktop portal, tray icon, command line
- Settings: look, colours, playback, lowering your voice while a sound plays, start at login
- Introduction on the first start, with a check for missing programs
- Reconnects by itself when PipeWire restarts
