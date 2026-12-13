# Honeydew 0.0.33: Play-from-saved moves right, new icons, saved bar opacity and editors, SOLO CLIP pauses saved playback

## Saved playback
- **The Play-from-saved button moved to the right**, between Redo and the CPU/RAM readout. It now has the same ring and size as the other bar buttons, no "SAVED" text, and a **new icon**: a play triangle over a row of saved blocks. Its ring and icon turn green when it is on.
- **Saved bar opacity**: a new "Bar opacity" slider (default 70%) under "Saved playback" in the theme editor applies to the green, yellow and red bar.
- **The saved bar shows in every editor's ruler** (piano roll, drum grid, step sequencer, automation and audio editors), lined up with where the clip sits in the song.
- **SOLO CLIP pauses saved playback**: while it is on, nothing is played from or saved into the buffer and the bar hides, so the soloed clip is never mixed with saved song audio. The song's saved parts come back when SOLO CLIP goes off.
- **Edits now clear a clip's whole length**: a clip drawn at its loop length used to clear only its start, leaving the end and tail of the buffer stale.

## Interface
- **New Displayer icon**: a framed picture.
- **Multi-select outlines each channel once**: a channel's instrument and automation rows share one box.
- **The "n selected" pill no longer covers the main menu button.**
