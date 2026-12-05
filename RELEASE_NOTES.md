# Honeydew 0.0.21: dropdowns that just open, Sidechain double tap, drums over the Displayer

## Dropdowns
- The ^ and v on value controls (PB RANGE, MW DEST and every other list control) no longer step the value. A tap anywhere on the control, arrows included, opens its dropdown. The arrows are still drawn as a hint that it is a list.
- A module card's preset name no longer has ◀ and ▶. A tap on the name opens the preset browser, and the name gets the freed space, so it is cut less often.

## Sidechain
- A double tap only closes the menu when both taps land on the same item. Tapping one item and then another quickly just picks the second one and keeps the menu open.
- With the pads dropdown open, tapping outside both dropdowns, or Back/Escape, closes both. Tapping a channel in the list still picks it.

## Drum editor
- With the Displayer set to Background, the step grid's cells and the drum mixer's row bands are now see-through like the rest of the views, so the picture shows behind the drums.

## Piano roll
- The key column's octave labels now sit on the project's root note, the same as the keyboard: with root D the rows read D3, D4, D5 rather than C3, C4, C5. With root C nothing changes.
