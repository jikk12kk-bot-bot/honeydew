# Honeydew 0.0.31: saved playback, delay compensation and negative attack, Freeze Channel, export Cancel and live wave, MCP audio analysis

## Saved playback (anti-crackle)
- **What plays is saved as it plays.** When a part plays again, it comes from what was saved and the effects rest, so a heavy song plays saved parts without crackles. An edit forgets only the parts it changes: a clip edit forgets that clip's beats, and a module, mixer or tempo change forgets everything.
- **The ruler shows it**: saved parts are green and the part being saved is red. Both are theme colours ("Saved playback" and "Saving playback" in the theme editor).
- **New setting "Saved playback memory:"**, right under "Sample memory limit", with its own budget: Auto (the default), Off, 128 MB, 256 MB, 512 MB, 1 GB. Auto uses up to a quarter of the free memory and is rechecked, so it uses less when memory runs low. When it's full, the parts farthest from the playhead go first.
- **Freeze Channel** in a channel's long-press menu: the channel is rendered once into a new Audio channel named "<name> (Frozen)", and the original is muted. The render's ✕ cancels it, and one undo brings the channel back.

## Real 0 ms and negative attack
- **App-wide delay compensation**: modules that look ahead (Spectral Ceiling, Spectral Ducker, Lookahead Limiter, Gate, Pitcher, Pitcher 2, Lemon Limiter, Denoise) delay everything else to match, so all channels stay in time. Drum pads are compensated too. Exports trim the delay, and live-recorded notes are moved back by it.
- **Spectral Ceiling and Spectral Ducker attack goes down to −20 ms** (a lookahead). 0 ms really reacts within about 1 ms.
- **Real hard Clip** on Spectral Ceiling: 8 bands are each clipped at the ceiling line, with no lookahead needed.

## Export
- **✕ Cancel on every export page.** A cancelled stems export deletes the files it already wrote.
- **The song's volume wave fills in from left to right** while it renders. MP4 export also shows the page being rendered, with its wave under it.

## Editing
- **Drum reorder scrolls at the edges**: drag a pad's row (one or a selected group) near the top or bottom and the rows scroll.
- **The selected playback range is see-through** in background mode at every zoom.

## MCP
- **New analyze_audio tool**: a spectrogram as an image and as numbers, per-bar LUFS/RMS, 30–80 vs 80–200 Hz, tilt, 200–500 Hz and 2–5 kHz, gap energy between hits, stereo correlation per section and onset density per bar. It can analyse the song, a section, a channel, a note or a pad.
- **Exports and pad removals run in the background**, and on Android the export is written without coming back to the app.
- **Better knowledge**: what MultiFX X/Y mean for each kind, how slide notes glide notes that are already sounding, and the newer features (multi-select, Modulator Clear, Humanizer, Spectral modules).
