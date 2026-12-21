"""A 20 s stereo test clip for the stem separation check (.github/workflows/stems-model.yml): a kick, a snare and
hi-hats, a bass line and a sung-like vowel melody, at 44.1 kHz, 16-bit.

    python tools/stems/clip.py clip.wav
"""

import sys
import wave

import numpy as np

RATE = 44100
SECONDS = 20
BEAT = 0.5


def resonate(x, hz, bandwidth):
    # A two-pole resonator, a vowel's formant.
    r = np.exp(-np.pi * bandwidth / RATE)
    a1, a2 = -2 * r * np.cos(2 * np.pi * hz / RATE), r * r
    y = np.zeros_like(x)
    y1 = y2 = 0.0
    for i, v in enumerate(x):
        y0 = v - a1 * y1 - a2 * y2
        y[i] = y0
        y2, y1 = y1, y0
    return y * (1 - r)


def main(path):
    rng = np.random.default_rng(7)
    n = RATE * SECONDS
    t = np.arange(n) / RATE
    drums = np.zeros(n)
    for k in range(int(SECONDS / BEAT)):
        at = int(k * BEAT * RATE)
        span = np.arange(min(int(0.25 * RATE), n - at)) / RATE
        # Kick on every beat: a falling sine.
        drums[at : at + len(span)] += 0.8 * np.sin(2 * np.pi * (50 * span + 60 * (1 - np.exp(-span * 30)))) * np.exp(-span * 12)
        if k % 2 == 1:
            drums[at : at + len(span)] += 0.4 * rng.standard_normal(len(span)) * np.exp(-span * 25)
        half = at + int(BEAT * RATE / 2)
        hat = np.arange(min(int(0.05 * RATE), max(n - half, 0))) / RATE
        noise = np.diff(rng.standard_normal(len(hat) + 1))
        drums[half : half + len(hat)] += 0.15 * noise * np.exp(-hat * 80)
    notes = [41, 41, 44, 39, 36, 36, 39, 34]
    bass = np.zeros(n)
    phase = 0.0
    for i in range(n):
        hz = 440 * 2 ** ((notes[int(t[i] / 2.5) % len(notes)] - 69) / 12)
        phase = (phase + hz / RATE) % 1.0
        bass[i] = 0.35 * (2 * phase - 1)
    bass = resonate(bass, 300, 400) * 4
    melody = [69, 72, 74, 72, 76, 74, 72, 69, 67, 69]
    pitch = np.array([melody[int(x / 2) % len(melody)] for x in t], dtype=float)
    hz = 440 * 2 ** ((pitch - 69) / 12) * (1 + 0.01 * np.sin(2 * np.pi * 5.5 * t))
    phase = np.cumsum(hz / RATE) % 1.0
    pulses = (phase < 0.08).astype(float) - 0.08
    voice = sum(resonate(pulses, f, b) for f, b in [(700, 110), (1220, 120), (2600, 160)])
    voice *= 0.5 / max(np.abs(voice).max(), 1e-9)
    left = drums + bass + 0.8 * voice
    right = drums + bass + voice
    mix = np.stack([left, right], axis=1)
    mix *= 0.9 / np.abs(mix).max()
    pcm = (mix * 32767).astype("<i2")
    with wave.open(path, "wb") as f:
        f.setnchannels(2)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes(pcm.tobytes())


if __name__ == "__main__":
    main(sys.argv[1])
