# MaterialBoard

Soundboard and voice effects with its own virtual microphone, for Linux with PipeWire.

- Pick **MaterialBoard Mic** as the input device in Discord, a game, OBS or a browser.
- **Find the right boost** listens to you talk for five seconds and sets the mic volume; the equaliser shapes it.
- **Use as my default mic** sends the same voice to apps that record the system default, such as clip recorders.
- Closing the window keeps the mic available; quit from the tray icon.
- `./install.sh` tests, builds and installs it for your user.
- From a terminal: `materialboard play NAME`, `add FILE...`, `stop`, `mute`, `show`, `quit`.

| File | What it does |
| --- | --- |
| `src/engine.rs` | PipeWire streams: real mic in, virtual mic out, your headphones |
| `src/dsp.rs` | Equaliser, boost, limiter, voice effects, voice ducking |
| `src/main.rs` | App state, command line, connects the interface to the engine |
| `src/hotkeys.rs` | Global hotkeys through the desktop portal |
| `src/store.rs` | Settings, sound library, decoding through ffmpeg |
| `src/theme.rs` | Colours from kde-material-you-colors |
| `ui/app.slint` | The interface |

Needs `ffmpeg` and `pactl`.
