# Honeydew 0.0.36: drum Pitch is plain semitones, one seed per press, a loop settles its saved playback, and the two-finger hold keeps working

## Drum pads and audio clips
- **Pitch is just pitch now.** Each of its 49 steps plays and shows its own semitone, from −24 to +24, while you drag and after you let go. Before, a rounding quirk made 9 steps (−8, −5, −2, +1, +4, +7, +10, +13 and +16) play and read as their neighbour. 0.0.35 only half fixed it, so dragging still showed 0, 0, −1, −1, −3 and jumped to −2 on release.
- A pad or audio clip saved at one of those 9 steps now plays the semitone its knob shows, one semitone away from before.

## Humanizer
- **New seed is a plain button.** One press draws one new seed. Before, holding it drew a new seed every frame until you let go.

## Saved playback
- **A loop's first seconds no longer stay yellow.** The seconds after Play are saved *early* (yellow) because they miss the tails from before. On a loop they stayed yellow at every pass, so they never played from the saved chunks. A loop wrap is not a jump, though: the tails of the loop's end ring on into its start. So the time played now counts on across the wrap, and the second pass saves those chunks green.

## Multi-select
- **The two-finger hold on the track headers (and the step sequencer's pad headers) no longer stops working.** If a finger lifted while another screen was open, such as Settings, an editor or a dialog, the hold never saw it lift. From then on, every two-finger hold read as three fingers and did nothing until the app restarted. Now it forgets fingers whose lift it missed.

# Honeydew 0.0.35: see-through editors at every zoom, a playable Slicer and a Spectral Ceiling that catches hits

## Background video and pictures
- **The editors stay see-through at every zoom.** Zoomed out, the piano roll's rows (and the graph lanes' step columns in the piano roll, the drum grid and the step sequencer) got too thin for the see-through pass to recognise, so they went solid over the background. Each editor now draws its own backgrounds see-through. The automation editor does too.
- New tests check the piano roll and the drum grid for any solid background over the picture at several zoom levels, so this kind of regression gets caught.

## Spectral Ceiling
- **Hits are turned down from their start, not after their peak.** The ratio reduction read a window centred about 21 ms back, so a hi-hat's first 15 ms or so went through untouched and its tail got cut 20 to 45 ms in. The Ceiling now always looks ahead 27 ms (1280 samples), as Clip already did, so the ratio's cut lands on the hit. Delay compensation lines up the rest of the song, and exports are not delayed. A negative Attack adds its own lookahead on top. At 192 kHz the most negative Attack is about -14.6 ms.
- The RANGE page has a short note: an Analyzer placed after the Ceiling averages over its own window and Reactivity, so it can show short hits lower than the Ceiling's display. That isn't extra cutting.
- At the low end of the display, several bands read the same analysis bin, so the line went up in steps. Those runs are now drawn as one point, and the line slopes smoothly.

## Slicer
- **Every key plays a slice.** Before, keys below the first note or past the last slice played nothing and showed greyed out. The slices now repeat up and down the keyboard from the first note: with 8 slices from C5, B4 plays slice 8 and G#5 plays slice 1 again.

## Drum pads
- **Pitch no longer skips values.** At nine of its 49 steps (−8, −5, −2, +1, +4, +7, +10, +13 and +16), the stored value read as the semitone next to it, so dragging went 2 → 0 → 0 → −1 and some values couldn't be picked or typed. Every step now plays its own semitone. Saved kits sound as they did.

## Step sequencer
- **A selection box dragged near the grid's edge scrolls the view**, sideways and up or down, as the piano roll's box does. The box keeps hold of the step it started on.

## Playlist mixer
- The level and pan sliders in the playlist's track column now offer **Fine tune control** in their long-press menu, as the mixer's do. So does a sub-track's module slider.

## Export
- The export screen's waveform is smaller: 10 × 1.6 U instead of 16 × 4 U.

# Honeydew 0.0.34: Spectral Ceiling's Clip is a clean per-frequency ceiling again

## Spectral Ceiling
- **Clip no longer dims sounds that stay under it.** Since 0.0.31, Clip also clipped the waveform of eight wide frequency bands. A broad sound such as a hi-hat, whose spectrum sits far under the line, still has waveform peaks above it, so it got turned down and roughened, and the display showed no reduction. That band clipper is gone: anything under the ceiling now passes untouched, bit for bit.
- **Clip is its own ceiling.** Each frequency peak that goes over the line plus Clip is held at that level, as a limiter's ceiling does but for each frequency. It comes in at once and isn't limited by Depth, Ratio, Attack or Release; those only shape the softer ratio reduction.
- **It lands on the ceiling wherever the peak falls.** Clip finds the peak's exact frequency between the analysis bins and shares the cut between the two bells around it, allowing for the bells' real shapes. A tone now ends up within about a dB of the ceiling. Before, it could miss by up to 8 dB when it fell between two bands.
- **Clip looks ahead.** While Clip is on, the audio waits about 27 ms (1280 samples) so the cut is in place when a hit arrives. Delay compensation lines up the rest of the song, and exports are not delayed. With Clip Off there is no wait, unless a negative Attack asks for one.
- **Clip's cut now shows in the display** along with the rest of the reduction.
- **The fast detector (Attack 0 ms and below) no longer reads noisy sounds about 9 dB too hot**, so it doesn't turn hi-hats down early.
