"""Generate the creative Rec.709 display transform supplied with the reel."""

from pathlib import Path


def snow_cube(path: Path):
    with path.open("w", encoding="ascii") as out:
        out.write('TITLE "StageCut Alpine"\nLUT_3D_SIZE 17\n')
        for b in range(17):
            for g in range(17):
                for r in range(17):
                    rgb = [r / 16, g / 16, b / 16]
                    luma = sum(c * w for c, w in zip(rgb, (0.2126, 0.7152, 0.0722)))
                    high = min(1, max(0, (luma - 0.19) / 0.61))
                    high = high * high * (3 - 2 * high)
                    shadow = 1 - high
                    y = 0.025 + 0.94 * high
                    delta = (
                        -0.035 * shadow + 0.106 * high,
                        0.035 * shadow + 0.036 * high,
                        0.093 * shadow - 0.069 * high,
                    )
                    result = [y + (c - luma) * 1.23 + d for c, d in zip(rgb, delta)]
                    out.write(" ".join(f"{min(1, max(0, c)):.6f}" for c in result) + "\n")
