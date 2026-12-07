# Honeydew live MCP

Honeydew can be driven by a music assistant over MCP (Model Context Protocol). The assistant edits the **open**
song: it reads the song, writes and revises note and drum clips, sets tempo, key, scale and loop, creates, renames
and deletes channels, and designs sound: it adds, removes and reorders rack modules (instruments, note effects,
effects, Lemon Studio's built-in plugins), and dials every module's parameters in by name or index, so it can build
its own synth or effect chain. It can also mix (level, pan, mute, solo), press Undo and Redo, and play, stop and seek.

The app is the MCP server itself, on the desktop and on the phones. It is off until you turn it on.

## Turn it on

In Honeydew: **SETTINGS → MCP**

1. `Enable MCP control`.
2. `Authentication token`: tap `Generate` (or type or paste your own, at least 24 characters; it is saved as you
   type). The token is a bearer secret: anyone who has it can edit your song.
3. `Status` shows `Listening on this device`, or why it is not listening (no token, a short one, a port in use).
4. `Address` shows the URL; `Copy` copies it, `QR` shows it as a code **with the token in it** (for a client on
   another device to scan).

`Allow over Wi-Fi` makes the app listen on every network, not only on this device. MCP is plain HTTP, so anyone on
that network can read the token as it passes: use it on a trusted network only (SETTINGS shows this warning).

## Connect over HTTP (any client that speaks Streamable HTTP)

```json
{
  "mcpServers": {
    "honeydew": {
      "type": "http",
      "url": "http://127.0.0.1:57831/mcp",
      "headers": { "Authorization": "Bearer <token from SETTINGS>" }
    }
  }
}
```

A client that cannot send headers can put the token in the URL instead: `http://127.0.0.1:57831/mcp?token=<token>`
(what the QR code carries). Answers are plain JSON (no event stream); `GET` returns 405. Up to 8 connections are
served at once. A browser page may connect only from this device (its `Origin` is checked).

## Connect over stdio (a client that starts a local command)

`server.py` is a dependency-free adapter that carries stdio MCP to the app as it is: the tools, their schemas, the
protocol version and the version the client sees are always the running app's own. It needs Honeydew 0.0.23 or
later, running with MCP enabled. Configure the client's command as `python3` and its argument as the absolute path to
`tools/honeydew-mcp/server.py`.

The adapter reads the desktop token file SETTINGS saves (`~/.config/honeydew/control-token` on Linux,
`~/Library/Application Support/Honeydew/control-token` on macOS, `%APPDATA%\Honeydew\control-token` on Windows).
`HONEYDEW_CONTROL_TOKEN` overrides it, `HONEYDEW_TOKEN_FILE` names another file, `HONEYDEW_CONTROL_PORT` another port
(default 57831).

From a checkout, `tools/honeydew-mcp/honeydew-mcp.sh app` starts the desktop app with a token file it makes once, and
`tools/honeydew-mcp/honeydew-mcp.sh adapter` is the command for the client.

## Tools

| Tool | What it does |
|---|---|
| `get_song` | Title, file and unsaved changes, tempo, time signature, key, scale, loop, transport; the master and each channel's ID, kind, colour, instruments, drum pads, clips and automation tracks |
| `get_transport` | Playing, position (bar and tick), tempo, loop |
| `set_song` | Title, tempo, time signature (`beats_per_bar`, `steps_per_beat`), key (`C`, `F#`, `Bb` …), scale (`minor`, `dorian`, `harmonic minor`, `off` …), loop bars or `clear_loop` |
| `list_instruments` | Built-in synths, Lemon Studio instruments, installed plugin instruments |
| `list_modules` | Every module a rack can add (`module` key, name, kind, category); with `channel_id`, whether it fits there |
| `get_rack` | A channel's modules in signal order: `module_id`, name, kind, position, on/off, pad |
| `get_module_params` | A module's parameters: index, name, kind, value 0–1, default, display text, menu options; Post Gain, Mix and Wet Pan as −1, −2, −3 |
| `add_module` | Adds a module (by key, type ID or name): an effect at the end, an instrument before the first effect, or at a position, before/after/in place of a module; with `pad`, into a drum pad's own rack; optional first settings |
| `remove_module`, `move_module` | Remove a module, or move it to a position in its chain |
| `set_module_params` | 1–512 changes by `index` or `name`, each a `value` 0–1, an `option` (menu item) or `on` |
| `revert_sound_edit` | Takes back the last sound edit made through MCP (rack, parameters, preset, sidechain, mixer), up to 64, module by module; refuses when you changed the same thing since, unless `force` |
| `list_presets`, `load_preset` | A module's presets, samples, programs and SoundFonts, or a drum channel's kits (100 at a time, `query` filters); load one |
| `set_sidechain` | What keys a Modulator, Ducker or vocoder: another channel, one drum pad, or its own input |
| `get_mixer`, `set_mixer` | Level (0.8531 is 0 dB), pan (0.5 centred), mute, solo, sends; channel 0 is the master |
| `set_routing` | Add, change or remove a channel's sends: to an effect channel (a new one too) or the master |
| `create_channel`, `rename_channel`, `delete_channel` | A built-in synth, `Drums` or `Effect` channel; its name; delete it |
| `get_clip` | A clip's notes (beat, length, key or pad, velocity, pan, slide; a drum hit's pitch and repeat) or automation points |
| `apply_arrangement` | Adds or replaces note and drum clips of up to 256 bars on up to 64 tracks (16384 notes a track, 65536 in all; and the tempo) as one undo step |
| `edit_notes` | One clip's notes: clear, remove, change (move, key, length, velocity, pan, slide, a drum hit's pitch and repeat), add, transpose; up to 16384 edits |
| `edit_clip` | Move a note, drum or automation clip, duplicate it, resize it, change its loop or offset, mute it |
| `split_clip` | Slices a clip in two at a beat |
| `add_automation` | Points on a channel, send, module or drum-pad parameter's automation track, or the tempo (master); made if missing |
| `edit_automation`, `delete_automation_track` | Set, remove or clear an automation clip's points; delete a whole automation track |
| `delete_clip` | Deletes a note, drum or automation clip |
| `edit_channel` | Rename, recolour or move a channel in the list |
| `get_drum_pads`, `list_samples`, `edit_drum_pads` | A kit's pads and their settings; the samples a pad can play; add, clone, remove, move and set pads (sample, name, cut group, MIDI note, parameters) |
| `save_preset` | Saves a module's preset, a channel's rack or a drum kit into your folders; replacing one asks you first |
| `list_songs`, `save_song`, `open_song`, `new_song` | Your song library; quick-save the song (never over another); open one or start a new one (Honeydew always asks you first, then about unsaved changes) |
| `export_song` | WAV, FLAC, OGG, MP3, MP4 video, MIDI (a channel alone too), project ZIP or FLP into your folders, as Quick Render (Honeydew asks before overwriting) |
| `undo`, `redo` | Honeydew's own Undo and Redo |
| `play`, `stop`, `seek` | The transport; `seek` takes a zero-based `bar` (fractions allowed) |

Saving, exporting, opening and new songs (and saving presets) also need **Allow files** on in Honeydew's Settings, MCP. It is off by default.

Song, channel and clip edits are Honeydew undo steps, as the app's own edits are. Racks, module parameters and mixer
moves are not on Honeydew's undo (the app's own rack edits never are): `revert_sound_edit` takes MCP's back. Every
tool validates all it was given before it changes anything: a bad request changes nothing and says why. Each edit
shows a notice in the app ("Assistant: added Reverb to Bass"), is listed under Settings, MCP, Recent activity, and
names its undo step. With Settings, MCP, Allow edits off, only reads and the transport work. While the app is in the
background, exports and drum pad removals wait for the user to open it (on Android, Settings, MCP, Keep running in
background keeps the app answering there). The instructions an assistant gets when it connects start with the user's
own `MCP Instructions.txt` in the user folder (read on every connection; Settings, MCP, Instructions, Restore default
puts the built-in text back), followed by Honeydew's guide to its tools. The older `get_instrument_params` and `set_instrument_params` are still accepted but no longer
listed.

## Example request

Ask the client: "Use the Honeydew tools to inspect my open song. Make a new synth channel, build a warm pad on it
with a chorus and a reverb after the synth, write an eight-bar chord progression in D minor, and ask me to listen
before revising."

The assistant cannot hear the result: it is told not to claim it did, and to ask you to listen.
