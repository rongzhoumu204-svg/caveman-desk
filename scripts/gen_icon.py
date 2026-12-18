"""Generate the source app icon (1024x1024 RGBA PNG) with only the stdlib."""
import math
import struct
import sys
import zlib


def clamp(v, lo, hi):
    return lo if v < lo else hi if v > hi else v


def smooth(e0, e1, x):
    t = clamp((x - e0) / (e1 - e0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def rounded_rect_sdf(x, y, cx, cy, hw, hh, r):
    dx = abs(x - cx) - (hw - r)
    dy = abs(y - cy) - (hh - r)
    ax = max(dx, 0.0)
    ay = max(dy, 0.0)
    return math.hypot(ax, ay) + min(max(dx, dy), 0.0) - r


def blend(base, color, t):
    return (
        int(round(base[0] + (color[0] - base[0]) * t)),
        int(round(base[1] + (color[1] - base[1]) * t)),
        int(round(base[2] + (color[2] - base[2]) * t)),
    )


def make_icon(size=1024):
    rows = []
    for j in range(size):
        row = bytearray([0])
        y = (j + 0.5) * 1024.0 / size
        for i in range(size):
            x = (i + 0.5) * 1024.0 / size
            d_tile = rounded_rect_sdf(x, y, 512.0, 512.0, 486.0, 486.0, 224.0)
            a_tile = 1.0 - smooth(-1.2, 1.2, d_tile)
            if a_tile <= 0.001:
                row += b"\x00\x00\x00\x00"
                continue
            g = y / 1024.0
            col = (int(40 - 18 * g), int(42 - 19 * g), int(48 - 21 * g))
            # "C" ring
            cx, cy = 500.0, 512.0
            dist = math.hypot(x - cx, y - cy)
            ring = 1.0 - smooth(-1.4, 1.4, abs(dist - 245.0) - 56.0)
            ang = math.atan2(y - cy, x - cx)
            gap = 1.0 - smooth(0.60, 0.68, abs(ang))
            ring *= 1.0 - gap
            if ring > 0.001:
                col = blend(col, (246, 246, 248), ring)
            # amber core dot
            dot = 1.0 - smooth(-1.4, 1.4, math.hypot(x - 500.0, y - 512.0) - 88.0)
            if dot > 0.001:
                col = blend(col, (255, 159, 10), dot)
            row += bytes((col[0], col[1], col[2], int(round(a_tile * 255))))
        rows.append(bytes(row))
    return b"".join(rows)


def chunk(tag, data):
    return (
        struct.pack(">I", len(data))
        + tag
        + data
        + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    )


def write_png(path, size, raw):
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", ihdr))
        f.write(chunk(b"IDAT", zlib.compress(raw, 9)))
        f.write(chunk(b"IEND", b""))


if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else "icons-source.png"
    write_png(out, 1024, make_icon(1024))
    print("written", out)
