# Honeydew 0.0.17: piano roll clips menu, two-level Sidechain menu, Spectral Ducker

## Piano roll
- Tap the channel name at the top-left of the grid to open a clips menu. It lists only the clips whose ghost notes you can see right now, each by its channel name (plus `· bar N` when a channel has more than one there). Pick one to switch to that clip at the same zoom and position. Drum channels are not listed.
- Long-pressing a ghost note no longer switches clips. It now selects with a box, the same as anywhere else on the grid.

## Sidechain
- The Sidechain menu now has two levels. The first row is `Off`, then each channel is listed once.
- Tapping a drum channel uses the whole drum straight away and opens a second list beside it with that drum's pads. Pick a pad to use only that pad, which closes both lists. Tapping `Off` or another channel closes the pad list, and tapping another drum switches the pad list to its pads.

## Drums
- The `Timing` slider (random early/late hits) is removed from the step sequencer's Swing popup, along with its effect on playback. Songs that used it open fine and play their hits exactly on the grid.

## New module: Spectral Ducker
- Frequency-selective sidechain ducking (like Trackspacer). Put it on a channel (say a piano) and set its Sidechain to another channel (say the bass). The piano is turned down only at the frequencies the bass is playing at that moment, in many narrow bands: low bass notes duck the lows, higher notes duck higher, and low plus mid content ducks both. No bands are fixed.
- Controls: `Amount` (the deepest cut, up to 30 dB), `Attack`, `Release`, and `Low`/`High` to limit the range it works in (the whole range by default). Mix is the rack's.
- It adds no latency. With no sidechain set, it passes the audio through unchanged.
- It is listed under FILTER in the Modules browser. Its display shows the sidechain's spectrum and how much each band is cut.
