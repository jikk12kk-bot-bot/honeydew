# Honeydew 0.0.21: dropdowns that just open, module dropdown, reset to default, Arp fix

## Dropdowns
- The ^ and v on value controls (PB RANGE, MW DEST and every other list control) no longer step the value. A tap anywhere on the control, arrows included, opens its dropdown. The arrows are still drawn as a hint that it is a list.
- A module card's preset name no longer has ◀ and ▶. A tap on the name opens the preset browser, and the name gets the freed space, so it is cut less often.

## Modules
- New setting **Pick modules from a dropdown** (Settings, off by default). When it is on, Add Module, Insert above, Insert below and Replace open a dropdown grid instead of the Modules browser. The columns are: Paste / Rack Preset / Instrument, Pinned, Recent, Synth, Echo, Level, Filter, Misc, Note effect, Lemon Studio, and your plugins. It only lists what the channel can take, and it scrolls sideways if it is wider than the screen. A pick adds the module and closes the dropdown, and the module goes into Recent.
- A double tap (or Reset) on any knob or slider of any module now returns it to its default value, the one a new module starts with. This includes the Arpeggiator's knobs, which used to go to 0, and the MiniSynth, 3x Osc, Modulator and Waveshaper controls that used to go somewhere else. Rings and fills that grow from the centre still do.

## Arpeggiator
- Fixed notes getting stuck and playing on after rolling quickly across the keys. When a key was pressed and released within the same short audio block, the release was handled first, so the arpeggiator treated the key as held forever. Presses and releases now keep their real order.

## Sidechain
- A double tap only closes the menu when both taps land on the same item. Tapping one item and then another quickly just picks the second one and keeps the menu open.
- With the pads dropdown open, tapping outside both dropdowns, or Back/Escape, closes both. Tapping a channel in the list still picks it.

## Drum editor
- With the Displayer set to Background, the step grid's cells and the drum mixer's row bands are now see-through like the rest of the views, so the picture shows behind the drums.

## Piano roll
- The key column's octave labels now sit on the project's root note, the same as the keyboard: with root D the rows read D3, D4, D5 rather than C3, C4, C5. With root C nothing changes.
