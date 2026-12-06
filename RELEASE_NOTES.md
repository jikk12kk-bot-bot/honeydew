# Honeydew 0.0.23: the assistant can really make music (MCP)

## What an assistant can do now
- **Design sound:** list every module a rack can take, add modules (instruments, note effects, effects, Lemon Studio plugins) at the end, at a position, before or after a module, or in place of one, remove them and reorder them. So an assistant can build its own synth or effect chain.
- **Dial modules in:** read any module's parameters (name, value, default, display text, menu options) and set them by name or index, as a value, a menu option or on/off. Effects work too, not only the built-in synths.
- **Song settings:** read and set tempo, key, scale and loop. `get_song` now shows the key and scale.
- **Clips:** read a clip's notes (`get_clip`) and delete a clip, besides writing and replacing clips.
- **Channels:** create a synth, Drums or Effect channel, rename one, delete one.
- **Undo and Redo:** an assistant can press Honeydew's own Undo and Redo. Song, channel and clip edits are undo steps as yours are.
- **Take back sound edits:** rack, knob and mixer edits are not on Honeydew's undo (yours never were), so `revert_sound_edit` takes back the last ones an assistant made, up to 64.
- 27 tools in all, with read-only and destructive hints, and structured results the assistant reads directly.

## Settings (MCP)
- A token you type or paste is now saved and used, like a generated one.
- **Status** says why MCP is not listening (no token, a token under 24 characters, the port in use) instead of just "Error".
- With **Allow over Wi-Fi** on, a warning says MCP is plain HTTP: use a trusted network only.
- The **QR** code carries the token too, so a client that scans it connects as is. The address shown and copied does not.

## Fixes
- Several assistants (or one client opening several connections) can be connected at once; before, one connection blocked the rest.
- A browser page can only connect from this device (the `Origin` is checked), against websites reaching the app on your network.
- The token is compared in constant time.
- A channel with no tracks no longer crashes a request.
- The MCP protocol version is answered as asked (newest supported otherwise, not the oldest).
- The desktop's Python adapter now forwards MCP to the app as it is: it lists the app's own tools and reports the app's version (was a fixed list and "0.1.0"). It needs Honeydew 0.0.23 or later.
