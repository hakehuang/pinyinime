# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.

"""Generate the PinyinIME app icon (multi-resolution .ico).

Design: a "candidate window" bubble — rounded rectangle with a down-left tail,
warm orange-to-coral diagonal gradient, and a bold white "拼" (pīn) centered in
the bubble. Outputs `source/PinyinIME.ico` (16/24/32/48/64/128/256, PNG-compressed
ICO entries, which Windows Vista+ reads fine).

Usage (dev tool, not part of the build):
    python source/icon/make_icon.py

Requires: pillow, numpy. The glyph is drawn with a local Chinese font
(Microsoft YaHei Bold, or SimHei as fallback).
"""
import io
import os
import struct

import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.normpath(os.path.join(HERE, "..", "PinyinIME.ico"))

FONT_CANDIDATES = [
    r"C:\Windows\Fonts\msyhbd.ttc",  # Microsoft YaHei Bold
    r"C:\Windows\Fonts\simhei.ttf",  # SimHei
]


def find_font() -> str:
    for f in FONT_CANDIDATES:
        if os.path.exists(f):
            return f
    raise RuntimeError("no suitable Chinese font found")


def render(size: int, font: ImageFont.FreeTypeFont) -> Image.Image:
    k = size / 256.0
    # diagonal gradient: warm orange (top-left) -> coral red (bottom-right)
    c0 = np.array([0xFF, 0xA2, 0x4D], dtype=np.float64)
    c1 = np.array([0xF0, 0x40, 0x5A], dtype=np.float64)
    yy, xx = np.mgrid[0:size, 0:size]
    t = (xx + yy) / float(2 * max(1, size - 1))
    grad = (c0[None, None, :] * (1.0 - t[..., None]) + c1[None, None, :] * t[..., None]).astype(np.uint8)
    grad_img = Image.fromarray(grad, "RGB")

    # bubble shape = rounded rectangle + down-left tail (like a candidate popup)
    mask = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(mask)

    def sc(v: float) -> int:
        return int(round(v * k))

    d.rounded_rectangle([sc(14), sc(22), sc(242), sc(196)], radius=max(1, sc(46)), fill=255)
    d.polygon([(sc(52), sc(190)), (sc(52), sc(236)), (sc(98), sc(190))], fill=255)

    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    img.paste(grad_img, (0, 0), mask)

    # white "拼", centered in the bubble
    draw = ImageDraw.Draw(img)
    cx = size * 0.5
    cy = ((22 + 196) / 2.0) * k
    draw.text((cx, cy), "\u62fc", font=font, fill=(255, 255, 255, 255), anchor="mm")
    return img


def main() -> None:
    font_path = find_font()
    sizes = [16, 24, 32, 48, 64, 128, 256]
    imgs = {s: render(s, ImageFont.truetype(font_path, max(8, int(round(s * 0.52))))) for s in sizes}

    header = struct.pack("<HHH", 0, 1, len(sizes))
    entries = []
    payload = b""
    offset = 6 + 16 * len(sizes)
    for s in sizes:
        buf = io.BytesIO()
        imgs[s].save(buf, format="PNG")
        data = buf.getvalue()
        w = 0 if s >= 256 else s
        h = 0 if s >= 256 else s
        entries.append(struct.pack("<BBBBHHII", w, h, 0, 0, 1, 32, len(data), offset))
        payload += data
        offset += len(data)

    with open(OUT, "wb") as f:
        f.write(header)
        f.write(b"".join(entries))
        f.write(payload)
    print(f"wrote {OUT} ({offset} bytes)")


if __name__ == "__main__":
    main()
