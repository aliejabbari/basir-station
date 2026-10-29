#!/usr/bin/env python3
"""Convert an X11 window dump (xwd -id <win> -out a.xwd) to PNG, for screenshots of the app
running under XWayland (GDK_BACKEND=x11):   xwd2png.py a.xwd a.png [max_width]"""
import struct
import sys

from PIL import Image

src, dst = sys.argv[1], sys.argv[2]
max_w = int(sys.argv[3]) if len(sys.argv) > 3 else 0
data = open(src, "rb").read()
h = struct.unpack(">25I", data[:100])
header_size, version, fmt, depth, width, height = h[0], h[1], h[2], h[3], h[4], h[5]
byte_order, bpp, bpl, ncolors = h[7], h[11], h[12], h[19]
if version != 7 or fmt != 2 or bpp != 32:
    sys.exit("unsupported xwd: version %d format %d bpp %d" % (version, fmt, bpp))
off = header_size + ncolors * 12
raw = data[off:off + bpl * height]
mode = "BGRX" if byte_order == 0 else "XRGB"
img = Image.frombuffer("RGB", (width, height), raw, "raw", mode, bpl, 1)
if max_w and width > max_w:
    img = img.resize((max_w, round(height * max_w / width)), Image.LANCZOS)
img.save(dst)
print("%s: %dx%d" % (dst, img.width, img.height))
