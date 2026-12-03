"""Renders the Vector "Rising V" mark to assets/icon.ico and assets/icon_128.rgba.

Run from the repo root: python assets/make_icon.py
The geometry (POINTS, barbs, stroke) is mirrored by `theme::logo` in src/theme.rs; keep both in sync.
"""
import math
import struct
from pathlib import Path

from PIL import Image, ImageDraw

GRID = 64.0
# Left arm start, valley, arrow tip on the 64-unit grid.
POINTS = [(12.0, 20.0), (27.0, 50.0), (51.0, 11.0)]
STROKE = 7.0
BARB_LEN = 15.0
BARB_ANGLE = 40.0  # degrees either side of the shaft

TILE = (0x15, 0x17, 0x1D)
TILE_BORDER = (0x2B, 0x2F, 0x38)
TOP = (0x9F, 0xA8, 0xF7)
BOTTOM = (0x5E, 0x6A, 0xD2)


def barbs():
    (_, _), (bx, by), (tx, ty) = POINTS
    dx, dy = tx - bx, ty - by
    n = math.hypot(dx, dy)
    back = (-dx / n, -dy / n)
    out = []
    for sign in (1, -1):
        a = math.radians(BARB_ANGLE) * sign
        c, s = math.cos(a), math.sin(a)
        rx, ry = back[0] * c - back[1] * s, back[0] * s + back[1] * c
        out.append((tx + rx * BARB_LEN, ty + ry * BARB_LEN))
    return out


def render(size, ss=8):
    big = size * ss
    k = big / GRID
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    r = 14.0 * k
    d.rounded_rectangle([0, 0, big - 1, big - 1], r, fill=TILE + (255,), outline=TILE_BORDER + (255,), width=max(1, int(1.5 * k)))

    mask = Image.new("L", (big, big), 0)
    m = ImageDraw.Draw(mask)
    w = STROKE * k

    def stroke(path):
        pts = [(x * k, y * k) for x, y in path]
        m.line(pts, fill=255, width=int(w), joint="curve")
        for x, y in pts:
            m.ellipse([x - w / 2, y - w / 2, x + w / 2, y + w / 2], fill=255)

    stroke(POINTS)
    tip = POINTS[2]
    for b in barbs():
        stroke([b, tip])

    t = Image.linear_gradient("L").resize((big, big))  # 0 at the top, 255 at the bottom
    grad = Image.composite(Image.new("RGB", (big, big), BOTTOM), Image.new("RGB", (big, big), TOP), t)
    img.paste(grad, (0, 0), mask)
    return img.resize((size, size), Image.LANCZOS)


def main():
    out = Path(__file__).parent
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames = [render(s) for s in sizes]
    pngs = []
    for im in frames:
        from io import BytesIO

        b = BytesIO()
        im.save(b, "PNG")
        pngs.append(b.getvalue())
    header = struct.pack("<HHH", 0, 1, len(sizes))
    offset = 6 + 16 * len(sizes)
    entries = b""
    for s, data in zip(sizes, pngs):
        entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    (out / "icon.ico").write_bytes(header + entries + b"".join(pngs))
    (out / "icon_128.rgba").write_bytes(frames[sizes.index(128)].tobytes())
    frames[sizes.index(256)].save(out / "icon_256.png")
    print("wrote", out / "icon.ico")


if __name__ == "__main__":
    main()
