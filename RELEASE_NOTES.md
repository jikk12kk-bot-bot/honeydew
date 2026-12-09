# Honeydew 0.0.25: the Humanizer, multi-select, floating modules, Lemon Studio update and editing fixes

## Lemon Studio plugins
- **The built-in Lemon Studio plugins are updated** to Lemon Studio's latest version: Citrus can analyze and export a single-cycle waveform, the Parametric EQ shows its phase, Tesla plays from where you click, the Drum Sampler plays each pad's own sample in a reopened kit, and the Sampler's pitch range, loop and reverse are fixed.
- Lemon Studio changed its plugins' IDs. Songs and presets saved before still find their Lemon Studio plugins.

## Note Echo
- **Repetitions go up to 64.** Songs keep working in FL Studio Mobile, which plays up to 32 of them.

## Humanizer
- **The Randomizer is now the Humanizer**, with four tabs in the same card size:
  - **Random**: Pitch, Velocity, Pan, Gate, Time and Shift, plus a new **Length**.
  - **Modulators**: Velocity, Pitch and Pan can lengthen or shorten each note (−100 to +100 %). Pitch is neutral at C5 and reaches its full effect two octaves away.
  - **Base**: Velocity ±50 %, Length ×0.25 to ×4, Timing ±0.25 beat and Pan L100 to R100, applied to every note before the Modulators and the random part.
  - **Seed**: 0 to 99999, with **New seed**. A new Humanizer gets its own random seed, and a cloned one keeps its seed. **Vary each loop** (off by default) draws new values on each loop pass.
- A note's random values now depend on the seed and the note's own position and key, so editing other notes no longer changes them. Older songs sound a little different once.
- Pan and Length also work on drum hits. Notes you play live are never moved earlier than your key press, and live notes only get longer.
- Songs keep working in FL Studio Mobile, which reads the six original knobs.

## Drums
- **A randomized note no longer cuts off the next note on the same key**: when the Humanizer moves notes so they would overlap, the earlier one now ends where the next one starts, in the piano roll and on drum pads.
- **The first drum hit keeps its full length** with a Humanizer and Note Echo on the pad: each hit's note-off now ends that same hit.
- **Pads Honeydew names are numbered when names repeat** ("Kick", "Kick 2"). Names you type are never changed.

## Editing
- **Snap matches the grid lines you see**, at every zoom, in Auto and every fixed grid size: piano roll, drum grid, automation, audio editor and playlist.
- **A drag anywhere inside the selection moves it**, even after a move, in the piano roll and the drum grid.
- **Dragging near the edge scrolls**: moving notes or drum hits, drawing a selection box, and dragging playlist clips.
- **Reordering tracks feels smoother**: the dragged track follows your finger, the others slide aside, and the list scrolls when you drag near its top or bottom.
- **Select several tracks or drum pads at once**: long-press a track header or pad name, let go and tap **Select**, or tap the headers with two fingers to select everything between them. Then tap headers to add or remove them, and drag any selected one to move them all together (pads keep their hits). With a selection, the rack's **Top** and **Bottom** buttons add the effect you pick to every selected track or pad, without touching sends. Tap empty space, press Back or tap ✕ to finish.
- **The selection box stays as you drew it** (snapped to the grid), and **Duplicate places the copy right after the box**, in the piano roll and the drum grid.

## Pickers
- **HONEYDEW and ORIGINAL CONTENT have their own sections** in every picker that lists both, and folders of the same name now show in each.

## Rack
- **Float a module in its own window**: **Float** in a module card's menu opens it in a window you can move by its title bar and scale with the grip at its bottom, over any view. Open as many as you like; ✕ closes one.

## Modulator
- **A Modulator can drive several controls at once**, all at its one Amount: **Modulate recent control** adds a target, and each target has its own **Clear** in the card menu. The card header names them all.

## Mixer
- **The Mute and Solo buttons follow automation while playing**, like the fader and the pan knob.

## Displayer
- The window **stays in front of the keyboard at the same size** when the keyboard opens.
- **Minimized / Maximized** shows only for Display: Window, and a maximized window has no border. **Hidden** is gone: songs that used it open with source None.

## Audio
- **Spectral Ducker and Spectral Ceiling: Attack goes down to 0 ms.**
- **Buffer size goes up to 65536 frames**, and the Displayer's video stays in step with what you hear.
