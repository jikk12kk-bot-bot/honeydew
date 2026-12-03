# Honeydew 0.0.18: smooth automation, pick menus, compact drum mixer

## Automation
- Every automation lane now moves smoothly, the way Pitch Bend already did, instead of stepping through 128 levels. Filter sweeps and fades no longer step.
- A point on the top row now plays the real top of the range (for example 20171.1 Hz rather than 20168.9 Hz on a filter's cutoff).
- A last point placed exactly at a clip's cut end now plays its value, so a ramp ends on that value (20171.1 Hz, not 18039.9 Hz). Points at the loop end still work as before.

## Menus
- In value and setting menus, one tap picks an item and leaves the menu open so you can try another. A double tap picks it and closes the menu, and tapping outside closes it too. This covers the snap menus, the Sidechain menu, the OUT menu, sort menus, spinner lists, Settings choices, Song Options, and the instrument builder's roles.
- Command menus (≡, the track menu's Delete/Rename/Clone/Paste, and so on) still close after one tap.
- Sidechain: drum rows that have pads show `›`. One tap on a drum uses the whole drum and opens its pads, and a double tap picks it and closes the menu. Pads work the same way.

## Deleting
- Delete Track on a track with clips removes the clips and keeps the empty track. The "Delete empty tracks?" question is gone.
- Deleting clips in the playlist no longer asks whether to delete the tracks or channels it left empty. They stay. `Delete channel?` still asks.

## Mixers
- The drum editor's Mixer page is now compact, like the playlist's mixer when zoomed out: a smaller Mute pill and Solo disc, slimmer bars, and the dB number above the Level bar on the left at the same 8 pt size.
- No slider thumb covers a value number any more: drum dB and pan, the playlist mixer's pan, and automation rows such as the master's Filter (`Hz`, `%`).

## Spectral Ducker
- `Amount` now goes up to 60 dB. The default is still 15 dB. Songs saved with 0.0.17 open with their Amount doubled (a 10 dB setting opens as 20 dB).
