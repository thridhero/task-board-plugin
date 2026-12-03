"""
Dev tool only — not part of the package.

Prints a coarse character map of a screenshot plus its main colours, so a
reviewer (or a model that cannot view images) can read the layout: where the
cards sit, how wide the columns are, whether the panel fits, where the accent
lands.

    python dev/inspect.py screenshots/*.png
"""

import sys
from collections import Counter

import numpy as np
from PIL import Image

# Theme tokens the dev preview uses (dev/preview.js).
DARK = {
    "bg": (30, 31, 34),
    "card": (43, 45, 48),
    "accent": (53, 116, 240),
    "warning": (216, 163, 60),
    "success": (98, 181, 67),
    "danger": (219, 92, 92),
}
LIGHT = {
    "bg": (247, 248, 250),
    "card": (255, 255, 255),
    "accent": (53, 116, 240),
    "warning": (176, 123, 20),
    "success": (46, 125, 50),
    "danger": (201, 79, 79),
}

RAMP = " .:-=+*#%@"

# Only the colours that carry meaning get a letter; everything else is a tone
# of the neutral ramp.
MARKS = {"accent": "B", "warning": "Y", "success": "G", "danger": "R"}


def luminance(rgb: np.ndarray) -> np.ndarray:
    return (rgb[..., 0] * 0.299 + rgb[..., 1] * 0.587 + rgb[..., 2] * 0.114) / 255.0


def classify(pixel: np.ndarray, palette: dict) -> str:
    for name, mark in MARKS.items():
        colour = palette.get(name)
        if colour is None:
            continue
        if np.abs(pixel - np.array(colour)).sum() <= 70:
            return mark
    return ""


def render(path: str, columns: int = 76) -> None:
    image = Image.open(path).convert("RGB")
    rgb = np.asarray(image, dtype=np.float32)
    height, width = rgb.shape[:2]
    dark = rgb.mean() < 100
    palette = DARK if dark else LIGHT
    background = np.array(palette["bg"], dtype=np.float32)

    cell_w = max(1, width // columns)
    cell_h = cell_w * 2
    solid = Counter()
    for pixel in rgb.reshape(-1, 3)[::17]:
        solid[tuple(int(v // 16 * 16) for v in pixel)] += 1
    total = sum(solid.values())

    print(f"\n=== {path}  {width}x{height}  {'dark' if dark else 'light'} theme ===")
    print("main colours:")
    for colour, count in solid.most_common(6):
        print(f"  rgb{colour}  {count / total * 100:5.1f}%")

    print(f"map ({columns} columns, one character ~ {cell_w}x{cell_h} px; B accent, Y warning, G success):")
    rows = []
    for top in range(0, height, cell_h):
        line = []
        for left in range(0, width, cell_w):
            block = rgb[top : top + cell_h, left : left + cell_w]
            if block.size == 0:
                line.append(" ")
                continue
            mark = ""
            for pixel in block.reshape(-1, 3)[::9]:
                mark = classify(pixel, palette)
                if mark:
                    break
            if mark:
                line.append(mark)
                continue
            delta = np.abs(block - background).sum(axis=2)
            strength = float(delta.max())
            if strength < 18:
                line.append(" ")
            elif strength < 45:
                line.append(".")
            elif strength < 110:
                line.append(":")
            elif strength < 240:
                line.append("-")
            elif strength < 420:
                line.append("=")
            elif strength < 620:
                line.append("+")
            elif strength < 780:
                line.append("*")
            else:
                line.append("#")
        rows.append("".join(line).rstrip())
    for index, row in enumerate(rows):
        print(f"{index * cell_h:4d} |{row}")
    print()


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    for path in sys.argv[1:]:
        render(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
