#!/usr/bin/env python3
"""Repack the fitted Inter files (drawn for one pixel size each) for SDL2_ttf.

SDL2_ttf reads kerning from a `kern` table only and cannot ask for a font feature, so the pairs in GPOS
move to `kern`, and each clock face is written again with its fixed-width digits in place of the plain
ones ("t" files, reduced to the characters clocks and codes use).

pack-fit-faces.py <folder of {px}-{weight}.ttf> <out folder> <px-weight[t]>..."""
import sys
from pathlib import Path
from fontTools import subset
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0

CLOCK = [*range(0x20, 0x7F), 0xB7, 0xD7, 0x2026, 0x2212]


def pairs(font):
    out = {}
    if "GPOS" not in font:
        return out
    for lookup in font["GPOS"].table.LookupList.Lookup:
        for sub in lookup.SubTable:
            sub = getattr(sub, "ExtSubTable", sub)
            assert sub.Format == 1, "the fitted fonts write glyph pairs"
            for left, group in zip(sub.Coverage.glyphs, sub.PairSet):
                for r in group.PairValueRecord:
                    out.setdefault((left, r.SecondGlyph), r.Value1.XAdvance)
    return out


src, out = Path(sys.argv[1]), Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
for name in sys.argv[3:]:
    tabular = name.endswith("t")
    font = TTFont(src / f"{name.rstrip('t')}.ttf")
    kern = pairs(font)
    if tabular:
        for table in font["cmap"].tables:
            for cp, glyph in list(table.cmap.items()):
                if f"{glyph}.tnum" in font["glyf"].glyphs:
                    table.cmap[cp] = f"{glyph}.tnum"
        # Chrome kerns nothing against a tabular digit: the pairs name the plain ones.
    for tag in ("GPOS", "GSUB", "GDEF"):
        if tag in font:
            del font[tag]
    options = subset.Options()
    options.drop_tables = []
    options.notdef_outline = True
    options.name_IDs = ["*"]
    s = subset.Subsetter(options)
    s.populate(unicodes=CLOCK if tabular else font.getBestCmap().keys())
    s.subset(font)
    alive = set(font.getGlyphOrder())
    kern = {k: v for k, v in kern.items() if v and k[0] in alive and k[1] in alive}
    if kern:
        t = KernTable_format_0(False)
        t.coverage, t.tupleIndex, t.kernTable = 1, None, kern
        font["kern"] = newTable("kern")
        font["kern"].version, font["kern"].kernTables = 0, [t]
    font.save(out / f"{name}.ttf")
    print(name, len(font.getBestCmap()), "characters", len(kern), "pairs", (out / f"{name}.ttf").stat().st_size)
