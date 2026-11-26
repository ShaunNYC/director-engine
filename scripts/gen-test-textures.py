#!/usr/bin/env python3
"""Generate the tiny procedural test images under assets/textures/.

Pure-Python PNG writer (zlib + struct), no third-party modules, so the
committed bytes are reproducible: re-running this script rewrites the
same files. These images exist only to exercise the texture-input
mechanism in example scenes; they are test patterns, not art.

    python3 scripts/gen-test-textures.py
"""
import math
import os
import struct
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "assets", "textures")


def write_png(path, w, h, pixels, channels):
    """pixels: function (x, y) -> tuple of `channels` ints 0..255."""
    color_type = {1: 0, 3: 2, 4: 6}[channels]
    raw = bytearray()
    for y in range(h):
        raw.append(0)  # filter: none
        for x in range(w):
            raw.extend(pixels(x, y))

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, color_type, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def tiles(x, y):
    # 4x4 tiles of 16 px, four colours in a fixed order.
    palette = [(220, 80, 60), (240, 200, 70), (70, 150, 220), (90, 190, 110)]
    i = ((x // 16) + 2 * (y // 16)) % 4
    return palette[i]


def bumps(x, y):
    # 4x4 round bumps per 64 px tile: height = cosine dome per cell.
    cx = (x % 16) - 7.5
    cy = (y % 16) - 7.5
    r = math.sqrt(cx * cx + cy * cy) / 7.5
    v = 0.0 if r >= 1.0 else 0.5 * (1.0 + math.cos(math.pi * r))
    return (int(round(v * 255)),)


def stripes(x, y):
    # Vertical roughness stripes: 8 px smooth (40) / 8 px rough (230).
    return (40,) if (x // 8) % 2 == 0 else (230,)


def irradiance_volume(x, y):
    # One voxel (resolution [1, 1, 1]) of Bevy's ambient-cube layout,
    # image 1 x 6 (docs/mechanisms.md, "Light probes"): rows are
    # +X, -X, +Y, -Y, +Z, -Z, one distinct colour each.
    rows = [(255, 40, 40), (40, 255, 40), (230, 230, 230), (30, 30, 30), (40, 80, 255), (255, 230, 40)]
    return rows[y]


def main():
    os.makedirs(OUT, exist_ok=True)
    write_png(os.path.join(OUT, "test-tiles.png"), 64, 64, tiles, 3)
    write_png(os.path.join(OUT, "test-bumps.png"), 64, 64, bumps, 1)
    write_png(os.path.join(OUT, "test-stripes.png"), 32, 32, stripes, 1)
    write_png(os.path.join(OUT, "test-irradiance-volume.png"), 1, 6, irradiance_volume, 3)


if __name__ == "__main__":
    main()
