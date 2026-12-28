"""make.py : every picture of the brand from mark.svg and the word in `name`; run it with make.sh after changing either.
icon.svg (tile, mark and word, the word as outlines), launcher.svg (tile and mark), out of those the PNGs the television takes."""
import os, re, sys
if sys.platform == "darwin":
    os.environ.setdefault("DYLD_LIBRARY_PATH", "/opt/homebrew/lib:/usr/local/lib")
from cairosvg import svg2png
from pathlib import Path
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
B = Path(__file__).resolve().parent; NAME = (B / "name").read_text().strip(); GROUND = "#0B0C10"
mark = re.sub(r"^\s*<svg[^>]*>|</svg>\s*$", "", (B / "mark.svg").read_text().strip())
TILE = '<defs><linearGradient id="tile" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#28623a"/><stop offset="0.5" stop-color="#1a4b2c"/><stop offset="1" stop-color="#0b2f1e"/></linearGradient></defs>'

def word(size, middle, base, ink="#fff"):
    font = TTFont(B.parent / "plyn/pkg/appfont-bold.ttf"); glyphs, k = font.getGlyphSet(), size / font["head"].unitsPerEm
    names = [font.getBestCmap()[ord(c)] for c in NAME]; track = -0.015 * size
    x = middle - (sum(glyphs[n].width * k + track for n in names) - track) / 2; pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    for n in names: glyphs[n].draw(TransformPen(pen, (k, 0, 0, -k, x, base))); x += glyphs[n].width * k + track
    return f'<path fill="{ink}" d="{pen.getCommands()}"/>'
def svg(w, h, inside): return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}">\n{inside}\n</svg>\n'
def put(x, y, side): return f'<svg x="{x}" y="{y}" width="{side}" height="{side}" viewBox="0 0 512 512">{mark}</svg>'
def tile(r): return f'{TILE}<rect width="512" height="512" rx="{r}" fill="url(#tile)"/><rect x="3" y="3" width="506" height="506" rx="{r - 3}" fill="none" stroke="#7fb08c" stroke-opacity="0.4" stroke-width="2"/>'

(B / "icon.svg").write_text(svg(512, 512, tile(116) + put(107, 68, 298) + word(88, 256, 459)))
(B / "launcher.svg").write_text(svg(512, 512, tile(116) + put(56, 56, 400)))
(B / "splash.svg").write_text(svg(1920, 1080, f'<rect width="1920" height="1080" fill="{GROUND}"/>' + put(820, 350, 280) + word(76, 960, 725)))

def png(source, name, w, h):
    svg2png(bytestring=(B / source).read_bytes(), output_width=w, output_height=h,
            write_to=str(B / "png" / (name + ".png")))
(B / "png").mkdir(exist_ok=True)
png("launcher.svg", "icon", 80, 80); png("launcher.svg", "largeIcon", 130, 130); png("splash.svg", "splash", 1920, 1080); png("icon.svg", "icon512", 512, 512)
