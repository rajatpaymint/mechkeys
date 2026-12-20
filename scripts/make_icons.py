#!/usr/bin/env python3
"""Draw the MechKeys icon (a mechanical keycap) and export every format the builds need.

    python3 scripts/make_icons.py

Writes assets/icon.png (1024 px), assets/windows/mechkeys.ico and, on macOS (needs
`iconutil`), assets/macos/MechKeys.icns. Requires Pillow. The outputs are committed, so
this only needs re-running when the design changes.
"""
import os
import shutil
import subprocess
import sys
import tempfile

from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
S = 1024


def rounded(draw, box, radius, fill):
    draw.rounded_rectangle(box, radius=radius, fill=fill)


def draw_icon(size=S):
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    k = size / 1024

    # Background tile (macOS-style squircle-ish rounded square).
    bg = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(bg)
    rounded(d, (int(64 * k), int(64 * k), int(960 * k), int(960 * k)), int(200 * k), (28, 28, 30, 255))
    # Subtle top highlight.
    hl = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    ImageDraw.Draw(hl).rounded_rectangle((int(64 * k), int(64 * k), int(960 * k), int(520 * k)), radius=int(200 * k), fill=(255, 255, 255, 14))
    bg = Image.alpha_composite(bg, hl)
    img = Image.alpha_composite(img, bg)

    # Keycap shadow.
    shadow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle((int(232 * k), int(300 * k), int(792 * k), int(830 * k)), radius=int(90 * k), fill=(0, 0, 0, 150))
    img = Image.alpha_composite(img, shadow.filter(ImageFilter.GaussianBlur(int(28 * k))))

    d = ImageDraw.Draw(img)
    # Keycap skirt (sides) and top face, warm orange accent.
    rounded(d, (int(232 * k), int(232 * k), int(792 * k), int(792 * k)), int(96 * k), (196, 92, 38, 255))
    rounded(d, (int(296 * k), int(262 * k), int(728 * k), int(668 * k)), int(70 * k), (246, 132, 64, 255))
    # Dish highlight on the top face.
    rounded(d, (int(330 * k), int(292 * k), int(694 * k), int(420 * k)), int(52 * k), (255, 168, 108, 255))
    # Legend: a small bar like a key label.
    rounded(d, (int(452 * k), int(520 * k), int(572 * k), int(548 * k)), int(14 * k), (120, 48, 14, 255))
    return img


def main():
    icon = draw_icon()
    os.makedirs(os.path.join(ROOT, "assets", "windows"), exist_ok=True)
    os.makedirs(os.path.join(ROOT, "assets", "macos"), exist_ok=True)
    icon.save(os.path.join(ROOT, "assets", "icon.png"))
    icon.save(os.path.join(ROOT, "assets", "windows", "mechkeys.ico"), sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)])

    if shutil.which("iconutil"):
        with tempfile.TemporaryDirectory() as tmp:
            iconset = os.path.join(tmp, "MechKeys.iconset")
            os.makedirs(iconset)
            for base in (16, 32, 128, 256, 512):
                for scale in (1, 2):
                    px = base * scale
                    name = f"icon_{base}x{base}{'@2x' if scale == 2 else ''}.png"
                    icon.resize((px, px), Image.LANCZOS).save(os.path.join(iconset, name))
            subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(ROOT, "assets", "macos", "MechKeys.icns")], check=True)
    else:
        print("iconutil not found: skipped .icns (macOS only)", file=sys.stderr)
    print("icons written")


if __name__ == "__main__":
    main()
