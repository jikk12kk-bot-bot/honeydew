# Honeydew 0.0.25: Lemon Studio update, Note Echo to 64, drum and Randomizer fixes

## Lemon Studio plugins
- **The built-in Lemon Studio plugins are updated** to Lemon Studio's latest version: Citrus can analyze and export a single-cycle waveform, the Parametric EQ shows its phase, Tesla plays from where you click, the Drum Sampler plays each pad's own sample in a reopened kit, and the Sampler's pitch range, loop and reverse are fixed.
- Lemon Studio changed its plugins' IDs. Songs and presets saved before still find their Lemon Studio plugins.

## Note Echo
- **Repetitions go up to 64.** Songs keep working in FL Studio Mobile, which plays up to 32 of them.

## Drums and Randomizer
- **A randomized note no longer cuts off the next note on the same key**: when the Randomizer moves notes so they would overlap, the earlier one now ends where the next one starts, in the piano roll and on drum pads.
- **The first drum hit keeps its full length** with a Randomizer and Note Echo on the pad: each hit's note-off now ends that same hit.
- **Pads Honeydew names are numbered when names repeat** ("Kick", "Kick 2"). Names you type are never changed.

## Displayer
- The window **stays in front of the keyboard at the same size** when the keyboard opens.
- **Minimized / Maximized** shows only for Display: Window, and a maximized window has no border. **Hidden** is gone: songs that used it open with source None.

## Audio
- **Spectral Ducker and Spectral Ceiling: Attack goes down to 0 ms.**
- **Buffer size goes up to 65536 frames**, and the Displayer's video stays in step with what you hear.
