# Honeydew 0.0.23: the assistant can really make music (MCP)

## What an assistant can do now
- **Design sound:** list every module a rack can take, add modules (instruments, note effects, effects, Lemon Studio plugins) at the end, at a position, before or after a module, or in place of one, remove them and reorder them. So an assistant can build its own synth or effect chain.
- **Dial modules in:** read any module's parameters (name, value, default, display text, menu options) and set them by name or index, as a value, a menu option or on/off. Effects work too, not only the built-in synths.
- **Song settings:** read and set tempo, key, scale and loop. `get_song` now shows the key and scale.
- **Clips:** read a clip's notes (`get_clip`) and delete a clip, besides writing and replacing clips.
- **Channels:** create a synth, Drums or Effect channel, rename one, delete one.
- **Undo and Redo:** an assistant can press Honeydew's own Undo and Redo. Song, channel and clip edits are undo steps as yours are.
- **Take back sound edits:** rack, knob, preset and mixer edits are not on Honeydew's undo (yours never were), so `revert_sound_edit` takes back the last ones an assistant made, up to 64. It only takes back what the assistant changed, module by module, and refuses when you changed the same thing since (it would undo your change) unless told to force it.
- **Mix and route:** sends to effect channels (a new shared reverb channel in one step) and to the master, and each module's Mix (dry/wet), Post Gain and Wet Pan.
- **Presets and kits:** list and load a module's presets, DW Sampler programs and samples, SoundFonts, Slicer loops, and drum kits.
- **Drum pads:** add effects into a single pad's own rack.
- **Automation:** draw automation of a channel's level, pan or pitch bend, a send level, or any module parameter.
- **Sidechain:** key a Modulator, Ducker or vocoder from another channel or one drum pad.
- **Edit in place:** change, move, remove, add or transpose notes of a clip; move, duplicate, resize, loop or mute a clip. Clips can be up to 256 bars, and `set_song` sets the time signature.
- An instrument added goes before the effects, not after them.
- **Automation, all of it:** edit an automation clip's points in place, delete a whole automation track, automate a drum pad's own parameters and the tempo (on the master).
- **Per-note detail:** notes carry pan and slide, drum hits their own pitch and repeat.
- **Drum kits:** read the pads, list the samples, and add, clone, remove, move and set pads (sample, built-in sound, name, cut group, MIDI note, Level, Pan, envelope and the rest).
- **Clips:** split a clip at a beat, set where its content starts (offset), and move, duplicate, resize or delete automation clips too.
- **Channels:** rename, recolour and reorder them.
- **Files:** save the song (a quick save, never over another song), set its title, list your songs, open one or start a new one, export WAV, FLAC, OGG, MP3, MP4, MIDI (one channel too), project ZIP or FLP, and save module presets, racks and drum kits. Honeydew always asks you before an assistant opens a song or starts a new one, before unsaved changes are discarded, and before a file or preset is overwritten. App settings stay yours: an assistant cannot change them.
- **Bigger requests:** up to 64 tracks and 65536 notes in one arrangement (16384 a clip), 512 parameter changes, 8192 automation points and 64 send changes at once.
- 45 tools in all, with read-only and destructive hints, and structured results the assistant reads directly.

## You stay in control
- Every assistant edit shows a notice ("Assistant: added Reverb to Bass"), and **Settings, MCP, Recent activity** lists the last 30.
- Undo and Redo name the assistant's steps ("Undone: Assistant: wrote 2 clips").
- **Allow edits** (Settings, MCP): turn it off to let an assistant only read the song and drive the transport.
- **Allow files** (Settings, MCP), **off by default**: turn it on to let an assistant save, export, open or start songs and save presets.
- While Honeydew is in the background, an assistant can only read and play, stop or seek.
- **Status** shows how many clients are connected and when the last request came.

## Settings (MCP)
- A token you type or paste is now saved and used, like a generated one, once you leave the field (MCP restarts once, not on every key).
- **Status** says why MCP is not listening (no token, a token under 24 characters, the port in use) instead of just "Error".
- With **Allow over Wi-Fi** on, a warning says MCP is plain HTTP: use a trusted network only.
- The **QR** code carries the token too, so a client that scans it connects as is. The address shown and copied does not.

## Fixes
- Several assistants (or one client opening several connections) can be connected at once; before, one connection blocked the rest.
- A browser page can only connect from this device (the `Origin` is checked), against websites reaching the app on your network.
- The token is compared in constant time.
- A request the assistant gave up on (it timed out) is no longer carried out later.
- A connection that sends a request too slowly is closed after 10 seconds, so it cannot hold a slot.
- A channel with no tracks no longer crashes a request.
- The MCP protocol version is answered as asked (newest supported otherwise, not the oldest).
- The desktop's Python adapter now forwards MCP to the app as it is: it lists the app's own tools and reports the app's version (was a fixed list and "0.1.0"). It needs Honeydew 0.0.23 or later.
