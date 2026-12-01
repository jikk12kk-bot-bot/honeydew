# Honeydew 0.0.16: Input value, Tape Delay Sync, drum pad pitching, step Release and Timing, pad sidechains

## Knobs and sliders
- New `Input value…` in every knob's and slider's menu, right under `Reset`. Type a value in the control's own units (`440 Hz`, `-6 dB`, `3 steps`). A plain number uses the unit the control shows now, so `3` on a knob showing `2.5 kHz` sets 3 kHz.

## Drums
- Note effects in a pad's own FX rack (Transposer, Chord, Arpeggiator, Randomizer pitch…) now pitch that pad's sample, like notes in a piano roll: one semitone per semitone away from the pad's own note. Before, they played other pads. Note effects in the drum's main rack still move notes to other pads.
- Release now works in the step sequencer. Each step hit holds for one step (a 1/16 at the default grid), then fades out with the pad's Release. A Repeat hit holds until the next repeat.
- New `Timing` slider in the step sequencer's Swing popup: it moves each hit a little early or late at random, like the piano roll's Humanize Timing. Each hit keeps the pad's envelope, and the stored hits don't move.
- `Add Notes Track` is gone from the drum track menu. Drum notes tracks in existing songs still play.

## Sidechain
- The Sidechain menu (Modulator, Compressor, Gate and the others that take a key) now lists every drum pad too, as `<drum> › <pad>`. Pick one so only that pad drives it, for example a Modulator's Envelope following only the kick. Picking the drum channel itself still uses the whole drum.

## Tape Delay
- New `Sync` toggle. When it's on, `Time` becomes `Steps`: 1 to 16 steps of a 1/16 note, locked to the tempo.

## Automation
- Automation clips now reach the very top of a parameter's range (for example the Filter's full 20171 Hz instead of 20168.9 Hz).
- A last point snapped onto the clip's end now plays at the end of every loop pass, so a fade to 0% ends at 0% instead of a step above.
- An automation clip's miniature no longer fills in the area before its first point.
- Zoomed out: clip miniatures no longer flip upside down, and clip names no longer overlap them on short rows.

## Mixer
- On short rows, the value text over pan and level sliders shrinks to fit so the sliders don't cover it.

## Modules browser
- RECENT now shows the last 12 modules you added.

## Settings
- New `Show Displayer button` toggle hides the Displayer button in the transport bar.
