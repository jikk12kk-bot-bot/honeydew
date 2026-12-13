# Honeydew 0.0.32: saved playback that keeps more and reacts, a Play-from-saved button, stereo export wave, MCP activity log and alerts

## Saved playback
- **Play-from-saved button in the transport bar**, next to the Displayer button. It is off by default, so everything plays live. Saving goes on while it is off, and turning it on plays from the saved parts straight away.
- **Meters, pad glows and Analyzers react while saved parts play**, using what was saved with them. Other module displays may stay still.
- **Changes that make no sound keep what was saved**: names, colours, Analyzer settings, a disabled module's knobs, or a value set back to what it was.
- **Other module and mixer changes hold the saved parts instead of erasing them.** The first 2 seconds rendered after the change decide: if they sound the same, the parts come back; if not, they go.
- **Saving starts at the next chunk after Play or a seek.** Parts saved in the first 2 seconds after a jump are **yellow** on the ruler and are not played until a later pass saves them again. This replaces the old "unsettled" label.
- **A thicker saved-playback bar on the ruler**, with its own **"Saved playback bar"** thickness slider (×0–×4) in the theme editor, and a new **"Early saved playback"** theme colour (yellow by default).

## Export and Freeze
- **The volume wave is the progress**, in stereo in one lane (left up, right down), with a small % beside it.
- **✕ asks first**: "Cancel this render?" with Keep rendering / Cancel render, for exports and Freeze Channel.

## MCP
- **Every call is logged** to "MCP activity.log" in the user folder, with date and time, what was asked, how it ended and how long it took. Settings shows the 20 most recent calls.
- **Alerts no longer cover the screen**: a thin strip under the transport bar shows what the agent is doing. New setting **"Agent activity alerts"** in the MCP section (on by default) turns it off.
- **analyze_audio no longer freezes the app**: it renders a slice each frame, so the app keeps drawing and playing. A long analysis may take up to 3 minutes.
- **Automation the agent creates is smooth** right away, like hand-drawn automation. Songs opened with blocky automation are repaired on open.
