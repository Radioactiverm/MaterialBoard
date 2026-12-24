# MaterialBoard

Soundboard and voice effects with its own virtual microphone, for Linux with PipeWire.

- Pick **MaterialBoard Mic** as the input device in Discord, a game, OBS or a browser.
- **Add sounds** takes audio and video files. Only the sound of a video is kept, with all of its audio tracks.
- **Find online** searches [Freesound](https://freesound.org): listen to a result in your headphones, then **Add** it. This needs a free key from <https://freesound.org/apiv2/apply>, which the app asks for once.
- For [MyInstants](https://www.myinstants.com), copy the link of a sound and press **Paste MyInstants link**. No key needed.
- The pencil on a tile opens the editor: trim the start and end, set the volume of each track, or press **Only this** to hear one alone. Previews play in your headphones only, and nothing is cut from the file, so every edit can be undone.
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
| `src/editor.rs` | The edit dialog: trimming, track volumes, preview |
| `src/online.rs` | The "Find sounds online" dialog |
| `src/web.rs` | Freesound search, MyInstants links, downloads |
| `src/hotkeys.rs` | Global hotkeys through the desktop portal |
| `src/store.rs` | Settings, sound library, taking audio out of videos and decoding it through ffmpeg |
| `src/theme.rs` | Colours from kde-material-you-colors |
| `ui/app.slint` | The interface |

Needs `ffmpeg` (with `ffprobe`) and `pactl`.
