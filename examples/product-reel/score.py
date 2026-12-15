"""Electronic arrangement of J.S. Bach, BWV 846 Prelude, opening bars.
Source: F. Kroll, Bach-Gesellschaft Ausgabe XIV, Leipzig 1866.
Uses the opening eight measures, reprises and a closing tonic hold.
No external samples or recordings.
"""

import wave

import numpy as np

SR = 48000
BARS = [
    (48, 52, 55, 60, 64),
    (48, 50, 57, 62, 65),
    (47, 50, 55, 62, 65),
    (48, 52, 55, 60, 64),
    (48, 52, 57, 64, 69),
    (48, 50, 54, 57, 62),
    (47, 50, 55, 62, 67),
    (47, 48, 52, 55, 60),
]


def render(path):
    rng = np.random.default_rng(846)
    audio = np.zeros((62 * SR, 2))
    t = np.arange(SR) / SR

    def add(at, data, pan=0):
        pos = int(at * SR)
        audio[pos : pos + len(data)] += data[:, None] * np.sqrt([1 - pan, 1 + pan])

    # A second, bowed-string register doubles the written arpeggio.
    form = [0, 1, 2, 3] + list(range(8)) * 2 + [0, 1, 2, 3, 0, 1, 2, 3, 0, 0]
    for bar, index in enumerate(form):
        notes = BARS[index]
        for i in range(16):
            at = bar * 2 + i / 8
            if bar == 29:
                break
            degree = (0, 1, 2, 3, 4, 2, 3, 4)[i % 8]
            phase = 2 * np.pi * 440 * 2 ** ((notes[degree] - 69) / 12) * t
            env = (1 - np.exp(-800 * t)) * np.exp(-t * (6 if degree < 2 else 11))
            tone = np.sin(phase) + 0.35 * np.sin(2.002 * phase) + 0.17 * np.sin(3 * phase)
            add(at, env * tone * (0.13 if i % 4 == 0 else 0.089), (degree - 2) * 0.27)
            if bar not in (3, 7, 19, 25):
                bowed = sum(
                    np.sin(phase * k * (1 + 0.0008 * np.sin(31 * t))) / k**1.15 for k in range(1, 9)
                )
                velocity = 0.15 if i % 4 == 0 else 0.078
                add(
                    at,
                    bowed * velocity * (1 - np.exp(-210 * t)) * np.exp(-14 * t),
                    (2 - degree) * 0.24,
                )
                if i % 4 == 0:
                    strings = sum(np.sin(phase * k * 0.5) / k**1.35 for k in range(1, 7))
                    add(at, strings * 0.145 * (1 - np.exp(-100 * t)) * np.exp(-7 * t), -0.22)
            if i % 8 == 0:
                add(at, 0.32 * np.sin(phase / 2) * np.exp(-3.7 * t) * (1 - np.exp(-75 * t)))
            if bar in (3, 19, 28):
                continue
            if i % 4 == 0:
                add(
                    at,
                    0.65
                    * np.sin(2 * np.pi * (48 * t + 1.9 * (1 - np.exp(-43 * t))))
                    * np.exp(-13 * t),
                )
            if bar in (0, 4, 8, 12, 16, 20, 24, 26) and i == 0:
                wash = np.diff(rng.normal(size=SR), prepend=0)
                add(at, 0.047 * wash * np.exp(-5 * t), -0.12)
            if i % 8 == 4:
                noise = rng.normal(size=SR)
                add(at, 0.119 * np.diff(noise, prepend=0) * np.exp(-23 * t))
            if i % 4 == 2 or (i % 2 == 1 and 24 <= bar < 28):
                add(at, 0.051 * np.diff(rng.normal(size=SR), prepend=0) * np.exp(-68 * t), 0.32)
    for pitch in BARS[0]:
        time = np.arange(2 * SR) / SR
        add(
            58, 0.12 * np.sin(2 * np.pi * 440 * 2 ** ((pitch - 69) / 12) * time) * np.exp(-2 * time)
        )
    dry = audio[: 60 * SR].copy()
    for delay, gain in ((0.1875, 0.13), (0.375, 0.09), (0.5625, 0.06)):
        n = int(delay * SR)
        audio[n : len(dry) + n] += dry[:, ::-1] * gain
    master = np.tanh(audio[: len(dry)] * 1.78)
    master[-SR:] *= np.linspace(1, 0, SR)[:, None]
    with wave.open(str(path), "wb") as out:
        out.setparams((2, 2, SR, 0, "NONE", "not compressed"))
        out.writeframes((master * 30000).astype("<i2").tobytes())


if __name__ == "__main__":
    render("bach.wav")
