# Honeydew 0.0.24: screen, background and import fixes

## Original content import
- **Importing `assets.obb` (or the APK) into the Original Content folder works on Android again.** It failed with "Operation not permitted (os error 1)" and 0 files, because Android's shared storage does not allow the hard links the importer used. Where links are refused, each file is now placed with a rename instead, and it still never overwrites a file of yours. Put the archive back in the folder (or open Settings) to import it.

## Screen and background (Android)
- **Keep screen on** (Settings, User interface): **Always**, **While playing** (the default) or **Off**. While playing, the screen does not dim or lock while the song plays, records or exports.
- **Play in background** (Settings, Audio), on by default: turn it off and leaving the app stops the song.
- The **"Running in the background" notification has a Stop button**: it stops the song at once, and the notification goes away unless an export or MCP still needs the app.

## MCP
- **Keep running in background** (Settings, MCP), off by default: with MCP on, Honeydew keeps running off the screen (with the background notification), so an assistant in another app can go on working.
- **An assistant can edit while Honeydew is in the background.** Only exporting and removing drum pads wait for you to open the app; opening or starting a song and overwriting a preset still ask you first, and you answer when you come back. Edits made in the background are kept at once, as unsaved changes.
- **Producer instructions you can edit:** an assistant that connects is told how to work like a producer in Honeydew: plan, build in passes (drums, bass, chords, lead, effects, sounds, mix, automation), write varied 4- or 8-bar phrases, keep the mix tidy with a shared reverb, never delete or replace things unasked, and be honest that it cannot hear the result.
  - The text is saved as **`MCP Instructions.txt` in your user folder** (beside My Songs) once MCP is on. Edit it with any text editor; the assistant reads it each time it connects, no restart needed. Lines starting with `#` are notes for you and are not sent.
  - Honeydew always adds its own guide to its tools after your text, so it stays correct after updates.
  - An empty or missing file uses the built-in text, and **Settings, MCP, Instructions, Restore default** writes it back.
