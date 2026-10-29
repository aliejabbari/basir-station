#!/usr/bin/env python3
"""The BASIR Station app icon (a sight on a dark tile), drawn at 4x and scaled down.
   make_icon.py OUT.png   then:  npx tauri icon OUT.png   (writes every size into src-tauri/icons)"""
import sys

from PIL import Image, ImageDraw, ImageFilter

S = 4096
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# tile: rounded square with a vertical gradient
tile = Image.new("RGBA", (S, S), (0, 0, 0, 0))
grad = Image.new("RGBA", (S, S))
top, bottom = (16, 26, 38), (8, 40, 50)
for y in range(S):
    t = y / (S - 1)
    c = tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3)) + (255,)
    ImageDraw.Draw(grad).line([(0, y), (S, y)], fill=c)
mask = Image.new("L", (S, S), 0)
m = int(S * 0.06)
ImageDraw.Draw(mask).rounded_rectangle([m, m, S - m, S - m], radius=int(S * 0.2), fill=255)
tile.paste(grad, (0, 0), mask)

# glow under the sight
glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
gd = ImageDraw.Draw(glow)
c = S / 2
gd.ellipse([c - S * 0.3, c - S * 0.3, c + S * 0.3, c + S * 0.3], fill=(34, 211, 238, 70))
glow = glow.filter(ImageFilter.GaussianBlur(S * 0.06))
tile = Image.alpha_composite(tile, Image.composite(glow, Image.new("RGBA", (S, S)), mask))

d = ImageDraw.Draw(tile)
cyan = (34, 211, 238, 255)
r = S * 0.215
w = int(S * 0.055)
d.ellipse([c - r, c - r, c + r, c + r], outline=cyan, width=w)
dot = S * 0.06
d.ellipse([c - dot, c - dot, c + dot, c + dot], fill=cyan)
L0, L1 = S * 0.285, S * 0.385
tw = S * 0.05
for a in range(4):
    if a % 2 == 0:   # horizontal ticks
        x0, x1 = (c + L0, c + L1) if a == 0 else (c - L1, c - L0)
        box = [x0, c - tw / 2, x1, c + tw / 2]
    else:
        y0, y1 = (c + L0, c + L1) if a == 1 else (c - L1, c - L0)
        box = [c - tw / 2, y0, c + tw / 2, y1]
    d.rounded_rectangle(box, radius=tw / 2, fill=cyan)

# a thin edge so the tile reads on light and dark docks
edge = Image.new("L", (S, S), 0)
ImageDraw.Draw(edge).rounded_rectangle([m, m, S - m, S - m], radius=int(S * 0.2), outline=255, width=int(S * 0.006))
tile.paste((34, 211, 238, 40), (0, 0), edge)

out = tile.resize((1024, 1024), Image.LANCZOS)
out.save(sys.argv[1] if len(sys.argv) > 1 else "app-icon.png")
print("icon written")
