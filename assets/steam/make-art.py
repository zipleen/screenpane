# SPDX-License-Identifier: AGPL-3.0-or-later
"""Makes the Steam library pictures from assets/icon.svg: python3 make-art.py (needs rsvg-convert).

The names are Steam's suffixes for custom artwork: <app id>p.png is the tall cover, <app id>.png the wide one (wide.png here), then
_hero (the banner) and _logo (the name on the banner).
"""
import pathlib
import re
import subprocess

here = pathlib.Path(__file__).resolve().parent
icon = (here.parent / "icon.svg").read_text()
defs = re.search(r"<defs>.*?</defs>", icon, re.S).group()
face = icon[icon.index('<rect width="512"'):icon.rindex("</svg>")].split("\n", 1)[1]  # without the rounded square


def text(x, y, size, anchor="middle"):
    return (f'<text x="{x}" y="{y}" font-family="Noto Sans, sans-serif" font-weight="800" font-size="{size}" '
            f'text-anchor="{anchor}" fill="#fff">ScreenPane</text>')


def picture(name, w, h, body, background=True):
    rect = f'<rect width="{w}" height="{h}" fill="url(#bg)"/>' if background else ""
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">{defs}{rect}{body}</svg>'
    subprocess.run(["rsvg-convert", "-o", here / name], input=svg.encode(), check=True)


picture("p.png", 600, 900, f'<g transform="translate(36 150) scale(1.03)">{face}</g>' + text(300, 775, 82))
picture("wide.png", 920, 430, f'<g transform="translate(10 42) scale(.68)">{face}</g>' + text(372, 238, 78, "start"))
picture("_hero.png", 1920, 620, f'<g transform="translate(1200 40) scale(1.05)">{face}</g>')
picture("_logo.png", 640, 160, text(320, 112, 104), background=False)
