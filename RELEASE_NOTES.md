# Honeydew 0.0.26: multi-select group view, floating windows and Displayer fixes

## Multi-select
- **Hold two fingers on the track headers or pad names to select a range**: both rows and everything between them are selected. A quick two-finger tap no longer does it.
- **While you are selecting, no track or pad is current**, so it is clear that you are editing the selection.
- **The rack shows a group view**:
  - The header bar uses the colour of the topmost selected track and shows how many are selected.
  - One line stands for every existing effect on every selected track. Its ≡ menu has **Move up**, **Move down**, **Insert above** and **Insert below**. You can also drag the line.
  - **Add Module** adds the effect you pick to the bottom of every selected track or pad. A note effect goes to the top. **Insert above** and **Insert below** put the effect before or after every track's existing effects.
  - Each added effect gets its own line. Moving the big line past an added effect reorders it on every track. Added lines can also be moved or deleted from their ≡ menu.
  - Sends are never changed, and every action is one undo step.
- **Selected tracks and pads move together**: when you drag a selected row, all selected rows follow your finger, and the other rows slide aside.
- **Reordering drum pads slides smoothly**: the dragged pad follows your finger, the other pad names slide aside, and the pads settle into place when you let go.
- **Selection colours match the theme**: each selected row is outlined in its own channel colour, and the "selected" pill uses the theme's normal colours.

## Floating windows
- **Lemon Studio plugins work in a floating window**: taps, drags and the mouse reach the plugin. While a plugin is open in a floating window, its rack card shows "In a floating window".
- **Resize windows freely**: drag the left or right edge to change the width, the bottom edge to change the height, or a bottom corner to change both. A window shorter than its card scrolls with the wheel or the bar on its right.
- **The ✕ is now at the left of the title bar**, away from the card's ≡ menu.
- **New Minimize and Maximize buttons**: Minimize collapses the window to its title bar, and Maximize brings a minimized window back.
- **Floating windows stay behind the keyboard**, the browsers, dialogs and popups. Tapping a window brings it in front of the other windows.
- **Float is greyed out** when the module already has a floating window.

## Displayer
- **Window mode stays on top of everything**, including the browsers, so it no longer disappears when a browser opens.
- **The keyboard no longer cuts off the Displayer window.**
- **Background mode covers the whole screen** at a fixed size, so opening or resizing the keyboard no longer changes it.
- **The background also shows in the gaps** when both side panels are open: between the track headers and the grid, and around the rack.
- **The opacity and volume sliders use the theme's normal colour** instead of orange.
