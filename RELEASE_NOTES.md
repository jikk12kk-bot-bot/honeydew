# Honeydew 0.0.34: Spectral Ceiling's Clip is a clean per-frequency ceiling again

## Spectral Ceiling
- **Clip no longer dims sounds that stay under it.** Since 0.0.31, Clip also clipped the waveform of eight wide frequency bands. A broad sound such as a hi-hat, whose spectrum sits far under the line, still has waveform peaks above it, so it got turned down and roughened, and the display showed no reduction. That band clipper is gone: anything under the ceiling now passes untouched, bit for bit.
- **Clip is its own ceiling.** Each frequency peak that goes over the line plus Clip is held at that level, as a limiter's ceiling does but for each frequency. It comes in at once and isn't limited by Depth, Ratio, Attack or Release; those only shape the softer ratio reduction.
- **It lands on the ceiling wherever the peak falls.** Clip finds the peak's exact frequency between the analysis bins and shares the cut between the two bells around it, allowing for the bells' real shapes. A tone now ends up within about a dB of the ceiling. Before, it could miss by up to 8 dB when it fell between two bands.
- **Clip looks ahead.** While Clip is on, the audio waits about 27 ms (1280 samples) so the cut is in place when a hit arrives. Delay compensation lines up the rest of the song, and exports are not delayed. With Clip Off there is no wait, unless a negative Attack asks for one.
- **Clip's cut now shows in the display** along with the rest of the reduction.
- **The fast detector (Attack 0 ms and below) no longer reads noisy sounds about 9 dB too hot**, so it doesn't turn hi-hats down early.
