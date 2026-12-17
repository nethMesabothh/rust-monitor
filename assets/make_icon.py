"""Draws assets/icon.ico (dark rounded square with a green pulse line). Run: python assets/make_icon.py
Pure Python, no packages. Only needed when you want to change the icon: the .ico is committed."""
import math, struct, zlib, os

def render(size):
    ss = 4                      # supersampling for smooth edges
    n = size * ss
    # pulse line, in 0..1 coordinates
    pts = [(0.14, 0.58), (0.34, 0.58), (0.43, 0.30), (0.55, 0.76), (0.64, 0.46), (0.70, 0.58), (0.86, 0.58)]
    pts = [(x * n, y * n) for x, y in pts]
    half_w = 0.055 * n
    r = 0.22 * n                # corner radius

    def seg_dist(px, py, a, b):
        (ax, ay), (bx, by) = a, b
        dx, dy = bx - ax, by - ay
        t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
        return math.hypot(px - (ax + t * dx), py - (ay + t * dy))

    hi = []
    for y in range(n):
        row = []
        for x in range(n):
            px, py = x + 0.5, y + 0.5
            # rounded square mask
            qx, qy = abs(px - n / 2) - (n / 2 - r), abs(py - n / 2) - (n / 2 - r)
            inside = math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r <= 0
            if not inside:
                row.append((0, 0, 0, 0)); continue
            g = py / n                                  # background: slate gradient
            bg = (int(15 + 20 * g), int(23 + 25 * g), int(42 + 30 * g))
            d = min(seg_dist(px, py, pts[i], pts[i + 1]) for i in range(len(pts) - 1))
            if d <= half_w:
                row.append((34, 197, 94, 255))          # green line
            else:
                row.append(bg + (255,))
        hi.append(row)
    out = []
    for y in range(size):
        for x in range(size):
            cells = [hi[y * ss + j][x * ss + i] for j in range(ss) for i in range(ss)]
            a = sum(c[3] for c in cells)
            if a == 0:
                out.append((0, 0, 0, 0)); continue
            out.append(tuple(int(sum(c[k] * c[3] for c in cells) / a) for k in range(3)) + (a // len(cells),))
    return out

def png(size, px):
    raw = b"".join(b"\x00" + b"".join(bytes(p) for p in px[y * size:(y + 1) * size]) for y in range(size))
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")

sizes = [16, 32, 48, 64, 256]
images = [png(s, render(s)) for s in sizes]
head = struct.pack("<HHH", 0, 1, len(sizes))
offset = 6 + 16 * len(sizes)
entries = b""
for s, data in zip(sizes, images):
    entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "icon.ico")
open(path, "wb").write(head + entries + b"".join(images))
print("wrote", path, offset, "bytes")
