# Honeydew 0.0.30: master in multi-select, modules found again, fitting floating windows, MultiFX X/Y sliders, Modulator Clear menu

## Multi-select
- **The group rack takes the current channel's colour**, the same as the "n selected" pill and the Displayer sliders.
- **Master can be selected too**: with Select in its long-press menu, a two-finger long-press range, or a tap while selecting. While master is in the group, Add Module lists effects only (master has no notes). Dragging a group never moves master off the top.
- **Added modules come back**: when you select tracks, modules that every track has in the same place, with the same settings, show as shared cards again. They're read from the top down and from the bottom up, stopping at the first difference.

## Floating windows
- **Every module fits its window**: resizing a floating window scales the whole card down to fit, keeping its shape, for built-in modules as well as Lemon plugins. No more cut-off cards or scrolling.
- **No more flickering preset names** ("default" ↔ "defa…") on Lemon plugins at some window sizes.
- **Float is dimmed again** in the side rack while that module already has a floating window.

## MultiFX
- **X and Y sliders**: X is a horizontal slider under the pad and Y a vertical slider beside it, named after the FX Kind's axes. Long-press them for automation clips, MIDI CC and the Modulator's "Modulate recent control". The card is 1.5 U taller.

## Modulator
- **"Clear" in the ≡ menu** opens a dropdown, like Sidechain: "Clear all", then one Clear per linked control. Each asks to confirm first: Clear clears it and closes the menu; Cancel goes back to the dropdown.
