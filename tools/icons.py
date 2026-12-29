#!/usr/bin/env python3
"""Write src/icons.rs: SVG paths of the few Material Symbols (Rounded, Apache-2.0) NuxApps shows.

usage: tools/icons.py Rounded.ttf        (needs fonttools; the font is in the md3-icons-rounded crate)
The whole font is 15 MB; the paths are a few KB.
"""
import re
import sys
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent


def used():
    """The names the interface mentions: icons::HOME, icons::HOME_FILL."""
    text = "".join(p.read_text() for p in (ROOT / "src/view").glob("*.rs"))
    return sorted(set(re.findall(r"icons::([A-Z0-9_]+)", text)))


def path(font, axes, name):
    glyphs = font.getGlyphSet(location=axes)
    pen = DecomposingRecordingPen(glyphs)
    glyphs[name].draw(TransformPen(pen, (24 / 960, 0, 0, -24 / 960, 0, 24)))
    num = lambda v: ("%.2f" % v).rstrip("0").rstrip(".")
    point = lambda p: f"{num(p[0])} {num(p[1])}"
    out, here = [], None
    for command, args in pen.value:
        if command == "moveTo":
            here = point(args[0])
            out.append("M" + here)
        elif command == "lineTo":
            if point(args[0]) != here:
                here = point(args[0])
                out.append("L" + here)
        elif command == "qCurveTo":
            # Implied on-curve points lie halfway between two control points.
            if args[-1] is None:  # a contour of control points only
                start = tuple((a + b) / 2 for a, b in zip(args[-2], args[0]))
                here = point(start)
                out.append("M" + here)
                args = (*args[:-1], start)
            for i, control in enumerate(args[:-1]):
                last = i == len(args) - 2
                end = args[-1] if last else tuple((a + b) / 2 for a, b in zip(control, args[i + 1]))
                if point(control) != here or point(end) != here:
                    here = point(end)
                    out.append(f"Q{point(control)} {here}")
        elif command == "closePath":
            out.append("Z")
    return "".join(out)


def main():
    font = TTFont(sys.argv[1])
    out = ["//! Icon outlines from Material Symbols Rounded (Google, Apache-2.0).",
           "//! Written by tools/icons.py; do not edit by hand.", ""]
    for const in used():
        fill = const.endswith("_FILL")
        name = const.removesuffix("_FILL").lower()
        axes = {"FILL": int(fill), "GRAD": 0, "opsz": 24, "wght": 500}
        out.append(f'pub const {const}: &str = "{path(font, axes, name)}";')
    target = ROOT / "src/icons.rs"
    target.write_text("\n".join(out) + "\n")
    print(f"{target}: {len(out) - 3} icons, {target.stat().st_size} bytes")


main()
