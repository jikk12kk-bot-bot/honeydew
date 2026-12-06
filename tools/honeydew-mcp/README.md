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
| `get_song` | Title, tempo, time signature, key, scale, loop, transport; each channel's ID, kind, instruments, drum pads and clips |
| `get_transport` | Playing, position (bar and tick), tempo, loop |
| `set_song` | Tempo, key (`C`, `F#`, `Bb` …), scale (`minor`, `dorian`, `harmonic minor`, `off` …), loop bars or `clear_loop` |
| `list_instruments` | Built-in synths, Lemon Studio instruments, installed plugin instruments |
| `list_modules` | Every module a rack can add (`module` key, name, kind, category); with `channel_id`, whether it fits there |
| `get_rack` | A channel's modules in signal order: `module_id`, name, kind, position, on/off, pad |
| `get_module_params` | A module's parameters: index, name, kind, value 0–1, default, display text, menu options |
| `add_module` | Adds a module (by key, type ID or name) at the end, a position, before/after/in place of a module, with optional first settings |
| `remove_module`, `move_module` | Remove a module, or move it to a position in its chain |
| `set_module_params` | 1–64 changes by `index` or `name`, each a `value` 0–1, an `option` (menu item) or `on` |
| `get_instrument_params`, `set_instrument_params` | The built-in synths' parameters (the older tools; the module tools do the same and more) |
| `revert_sound_edit` | Takes back the last sound edit made through MCP (rack, parameters, mixer), up to 64 |
| `get_mixer`, `set_mixer` | Level (0.8531 is 0 dB), pan (0.5 centred), mute, solo; channel 0 is the master |
| `create_channel`, `rename_channel`, `delete_channel` | A built-in synth, `Drums` or `Effect` channel; its name; delete it |
| `get_clip` | A clip's notes (beat, length, key or pad, velocity) |
| `apply_arrangement` | Adds or replaces 1–16 note and drum clips (and the tempo) as one undo step |
| `delete_clip` | Deletes a clip |
| `undo`, `redo` | Honeydew's own Undo and Redo |
| `play`, `stop`, `seek` | The transport; `seek` takes a zero-based `bar` (fractions allowed) |

Song, channel and clip edits are Honeydew undo steps, as the app's own edits are. Racks, module parameters and mixer
moves are not on Honeydew's undo (the app's own rack edits never are): `revert_sound_edit` takes MCP's back. Every
tool validates all it was given before it changes anything: a bad request changes nothing and says why.

## Example request

Ask the client: "Use the Honeydew tools to inspect my open song. Make a new synth channel, build a warm pad on it
with a chorus and a reverb after the synth, write an eight-bar chord progression in D minor, and ask me to listen
before revising."

The assistant cannot hear the result: it is told not to claim it did, and to ask you to listen.
