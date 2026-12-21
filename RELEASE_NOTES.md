# Honeydew 0.0.39: FX Chain you drag effects into, stems from just the clip, tighter Freeze, Use this take

## FX Chain
- **Drag effects into the chain.** The 1 to 8 effects count is gone: a chain now holds exactly the effects you put in it, up to 32. Hold an effect's card and drag it onto the chain's card to put it in at the top. Drag it up from just under the chain's last effect and it steps in at the bottom; drag the last one down and it steps out (the card stays where it is, and its bar in the chain's colour comes or goes). Drag the top effect up past the chain's card to take it out over the chain. Move up and Move down in the card menu do the same, one step at a time.
- **Add effect** in the chain's card menu opens the Modules browser and adds your pick into the chain, after its last effect. **Insert below** on the chain's card, or Insert above or below an effect inside it, also puts the new effect in the chain.
- **The chain moves with its effects.** Drag the chain's card and everything in it comes along. Delete an effect and the others stay in. Delete the chain and its effects stay in the rack, no longer chained.
- A new chain starts empty, and its card tells you how many effects it holds. Chains inside chains work as before. Copy and paste, and rack presets, keep what each chain holds. Songs from 0.0.38 keep their chains as they were.

## Stems
- **Separate stems works on the part of the sample the clip plays**, plus a second either side, not the whole file. A 5-second clip of a 1-minute song separates about twelve times faster, and long files no longer hit the 6-minute limit when the clip is short. The stems' clips start where the clip starts and sound as it did. A clip that loops its audio, plays it reversed or warped, or is cut by the sample's Length still separates the whole sample.

## Freeze Channel
- **Freeze renders only where the channel plays**: from its first clip to the end of its last clip, plus the tail that rings past it (cut once it goes quiet, 10 seconds at most). The frozen clip starts where the channel's first clip started, not at the song start, so there is no long silent lead-in or a song-long trail. Muted clips don't count.

## Comping
- **Use this take** is greyed out when it would change nothing. It is for takes recorded on top of each other (loop recording puts each pass on a track of its own): it unmutes the clip you picked and mutes every clip of the same channel on another track that overlaps it, so only that take plays there. Slice the takes first to pick a part of each.

# Honeydew 0.0.38: Wavetable, MIDI Out and MIDI clock, Beat Gate, Frequency Shifter, Convolution Reverb, FX Chain, audio warping and pitch editing, stem separation, Performance mode, Flam, Python scripts and time-signature changes

## New instrument
- **Wavetable** (SYNTH): a synth with two wavetable oscillators. Pick a table (Basic, Pulse, Harmonics, Sync, Formant, Fold, Comb, Digital) and sweep Position to morph through its shapes. Each oscillator has octave, semitone and fine tuning and up to 8 detuned unison voices, spread across the stereo field. Add a sub oscillator and noise, shape it with a low, band or high pass filter, and move the position, filter and pitch with a mod envelope and an LFO that can follow the song's tempo. Plays as Poly, Mono or Legato, with glide, pitch bend and the mod wheel.

## MIDI out and MIDI clock (desktop)
- **MIDI Out** (SYNTH): put it on a channel and the channel plays a hardware synth or another app instead of a sound. Its notes, after the channel's note effects, go to the MIDI output device on the MIDI channel you pick (1 to 16), with pitch bend, the sustain pedal and the channel's MIDI CCs. They go out in time with the song, delay compensation included.
- **Send Clock** on MIDI Out: drum machines and arpeggiators follow the song's tempo and start, stop and jump with it.
- **Settings: Output device** picks where MIDI Out sends. **Sync to MIDI clock** lets another device or app lead: its clock sets the tempo, and its start, stop and song position move the transport.

## New effects
- **Beat Gate** (MISC): chops and stutters in time with the song. Draw a 16-step volume pattern (gates and chops) and a 16-step time pattern (repeat a step or part of it, half speed, reverse, tape stop), over 1/2 to 4 bars. Pick a preset, and switch patterns per bar with automation. Smooth softens the edges, Mix blends it with the dry sound.
- **Frequency Shifter** (MISC): shifts every frequency up or down by the same number of Hz (up to 5000 Hz), for metallic, detuned or barber-pole sounds. Feedback (each pass shifts again, for a rising or falling spiral), Stereo (widens by offsetting the right side's shift) and Mix.
- **Convolution Reverb** (ECHO): a reverb built from a recorded-style room response. Pick the space (Room, Chamber, Hall, Plate, Cathedral, Spring) and set Decay, Pre-delay, Low Cut, High Cut, Width and Mix. It adds under 3 ms of delay. **LOAD IR** plays your own impulse response instead: any audio file from My Files (up to 4 seconds of it), at the same loudness as the built-in spaces. Decay shortens it, and **SPACE** goes back to the built-in spaces.
- **FX Chain** (MISC): holds the 1 to 8 effects under it in the rack, marked by a bar down their left edge, and runs them as one. Its Enable bypasses them all, and its Mix, Post Gain and Wet Pan blend the whole group with the dry sound, for parallel compression or a reverb-and-delay send in one rack. Save the rack as a preset to reuse the chain.

## Piano roll
- **Flam** in the note menu: adds 1 to 4 softer hits just before each selected note. Set the gap in milliseconds and how loud the first hit is.
- **Python scripts** (desktop): **Script...** in the note menu opens a code panel. Write a few lines of Python that change the selected notes (or all of them), or make new ones, then **Run** to see the result in the roll and **Apply** to keep it as one undo step. Each note has a key, start, length, velocity, pan and slide; the script also gets the tempo and time signature, `print`, `math`, `random` and scale helpers. Four examples to start from: Strum, Arpeggio, Melody and Reverse. A script that runs longer than 5 seconds is stopped, and **Stop** ends one sooner. Your code is kept for next time.

## Delay compensation
Modules that look ahead (Spectral Ceiling and Ducker, the limiters, Denoise, Pitcher) delay their sound, and the rest of the song already waited for them. Now everything else waits too, so what you see and hear lines up:
- **The playhead follows the sound.** On Play it waits at the start until the first sound comes, and after a loop wrap or a jump it moves when you hear the jump.
- **Meters, the Analyzer and every module's display move with the sound**, not ahead of it. The Analyzer also allows for its own window, so its spectrum shows the moment you are hearing.
- **The metronome and the count-in click in time with the delayed song.**
- **Recorded audio lands where you played it**, as recorded notes already did.
- **Plugin effects that report a delay are compensated too.**

## Playlist
- **Time-signature changes.** In the ruler's range menu, the new Time signature column sets the beats per bar from the bar nearest the range's start (for example 3/4 from bar 9). Remove change takes it out again. The playlist's grid, ruler and bar numbers, the metronome's accent and MIDI export follow the changes. FL Studio Mobile opens the song in the song's own time signature.
- **Insert space and Delete space move everything.** Sections and time-signature changes now move with the clips, automation and tempo.
- **Free playlist** (Settings, under Application): drag or paste a clip onto any track, of any kind, and it keeps its own sound, as in FL Studio on the desktop. Arrange your drums, bass and melody on whichever tracks you like. FL Studio Mobile and older songs open as before: there each clip shows on its own track.
- **Audio to MIDI** in an audio clip's More menu: the clip's melody becomes notes on a new MiniSynth track, placed so every note plays where its sound did. Works best on one voice or instrument at a time, such as singing, a bass line or a lead.
- **Separate stems** in an audio clip's More menu (desktop and Android): splits the clip's sound into vocals, drums, bass and the rest. Each part is saved in My Recordings and plays from its own new Audio track right below, placed and trimmed like the clip, and the clip itself is muted, so the song sounds the same until you change a part. Undo brings everything back. The separation model (SCNet, MIT License) comes with the app, about 20 MB, so it works offline. A song of a few minutes takes a minute or two to separate on a computer, longer on a phone; the X stops it. Songs up to 6 minutes long.
- **Linked clips.** In a clip's More menu, **Duplicate linked** puts a linked copy right after it. Copy and paste a linked clip anywhere, on any track of the same kind, and the copies stay linked: change the notes, hits, automation or sample of one and all of them change. Each copy keeps its own place, length and mute, so you can reuse a pattern across the whole song. Linked clips show a dot in the corner. **Make unique** unlinks a clip again. FL Studio Mobile opens the song with each clip as its own copy.

## Performance mode
- **Performance mode** (CTRL menu): play your song's clips live. Each track gets a row of pads, one for each different clip on it. Tap a pad and that clip starts looping on its track at the next bar line, in place of what the track was playing; the square at the start of a row stops its track at the next bar, and **Stop all** stops everything. A pad waiting for its bar pulses, and the one playing lights up in its channel's colour. When the song is stopped, tapping a pad starts it. The transport bar and the keyboard stay below the pads, so you can play and record along. Your arrangement is never changed; **Close** goes back to it.

## Audio editor
- **Audio warping.** The audio clip editor has a new **WARP** lane. Tap the waveform to pin the sound under your finger with a marker, then drag the marker: the audio before and after it plays faster or slower to fit, without changing pitch, so you can line a drum hit or a sung word up with the beat. Each part can go up to 4 times faster or slower. Double-tap a marker to remove it. The markers stay when you stretch the whole sample with its length handle; editing that changes the sample's length (insert, delete, trim, duplicate) clears them. FL Studio Mobile plays the sample unwarped.
- **Pitch editing.** Select part of an audio clip and use the region menu's new pitch items: **Pitch +1** and **Pitch -1** move it a semitone, **Octave up** and **Octave down** a whole octave, without changing its length or timing. **Tune to scale** listens for each sung or played note in the selection and moves the ones off the song's scale (set in the keyboard settings) to the nearest note that is on it. The edges blend in, so there is no click. Like the other region edits, the result is saved as a new sample.

## Recording
- **Punch in/out.** Select a range on the playlist ruler and pick **Punch in/out**: the range shows in red on the ruler, and recording keeps only what you play inside it. Start playback before the range to hear the run-up, and audio, notes and recorded control moves start at punch in and stop at punch out (the audio file keeps the whole take). **Remove punch** in the same menu takes it out.
- **Comping takes.** Recording audio over a loop puts each pass on a track of its own. Pick the best one with **Use this take** in an audio clip's More menu: that clip plays and the other takes under it are muted. Slice the takes first to build one performance from the best parts of each.

## Getting started
- **A short tour** on the first start shows what is where: the playlist, the transport, racks, the keyboard and the menu. See it again any time from Settings, **Show tour**.

## Settings
- **Low-end phone mode** (under Audio): one switch for slower phones. It turns animations off, refreshes the Analyzers and other displays at most 20 times a second, and plays the song from its saved copy where it can. Turn it off and your earlier settings come back.

# Honeydew 0.0.37: a Spectral Ceiling that holds the line, finer spectral resolution, a smoother Analyzer and one-press Delete Track

## Spectral Ceiling
- **Peaks stay at the line.** The Ceiling now works on each frequency point separately, not on wide bands. A peak that crosses the line is pulled down to it (with Clip on) and its neighbours are left alone, so a 7 kHz peak on a −20 dB line reads −20 dB on an Analyzer, not a few dB over. With Clip off, Ratio and Depth still decide how much it is turned down.
- The note under the graph on the RANGE page is gone.

## Spectral Ducker
- **Ducks only what the key plays.** The Ducker also works on each frequency point now, so a kick in the key turns down the kick's own frequencies in the track and leaves the rest as it was.

## Spectral Ceiling and Ducker
- **Attack reaches 0.1 to 0.9 ms.** The knob used to jump from 0 ms straight to 1 ms. Songs saved at 0 ms stay at 0 ms.
- **New Resolution setting** (RANGE page on the Ceiling, beside the knobs on the Ducker): how many Hz apart the frequency points are, from 94 Hz down to 2.9 Hz. **Default** follows the app setting below. Finer resolution separates close notes and deep bass better, but reacts more slowly and delays the sound more. The rest of the song, sends included, is delayed to match, during playback and in exports.

## Settings
- **Spectral resolution** (under Analyzer refresh limit): the resolution of every Analyzer and of each Spectral Ceiling and Ducker set to Default. 23 Hz, as before, unless you change it.

## Analyzer
- **Time replaces Reactivity:** Fastest, Fast, Medium, Slow, Slower, Slowest (the default) and Hold set how fast the spectrum falls. Peaks show at once, and the fall takes the same time whatever the refresh rate. Saved Analyzers keep their feel: Slow becomes Hold, Medium becomes Slowest, Fast becomes Medium.
- **Average:** the spectrum rises at the Time's pace too, instead of jumping up to each peak.
- **Channel Side** shows what differs between left and right.
- **Range:** the spectrum's floor at −60 dB (the default), −90 dB or −120 dB.
- The curve is sharper. Where several points share a column of the screen, the column shows the loudest, so narrow peaks are never lost. Between points the curve draws a straight line.

## Playlist
- **Delete Track deletes in one press.** An empty track goes at once. A track with clips asks first, then goes with its clips. One undo brings it back.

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
