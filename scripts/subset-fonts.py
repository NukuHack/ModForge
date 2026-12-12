#!/usr/bin/env python3
"""Regenerate the embedded fallback-font subsets in assets/fonts/.

egui's bundled font lacks CJK, Cyrillic-ext and most symbols (arrows etc.),
which showed as boxes on systems without a CJK font installed. We embed
subsets covering every character used by the UI translations + source,
plus broad Latin/Cyrillic/Greek/symbol ranges for user text (mod names).

Sources (system fonts, not vendored): DejaVu Sans, Noto Sans CJK JP.
Licenses: assets/fonts/LICENSE-DejaVu.txt, assets/fonts/LICENSE-Noto-OFL.txt
"""
import pathlib
from fontTools import subset
from fontTools.ttLib import TTCollection, TTFont

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "assets/fonts"
OUT.mkdir(parents=True, exist_ok=True)

chars = set()
for f in (ROOT / "assets/localization").glob("*.xml"):
    chars |= set(f.read_text(encoding="utf-8", errors="ignore"))
for f in (ROOT / "crates").rglob("*.rs"):
    chars |= set(f.read_text(errors="ignore"))
needed = {ord(c) for c in chars}

def ranges(*rs):
    out = set()
    for a, b in rs:
        out |= set(range(a, b + 1))
    return out

def make(font, unicodes, dest):
    opts = subset.Options()
    opts.layout_features = ["*"]
    opts.name_IDs = ["*"]
    opts.notdef_outline = True
    opts.recalc_bounds = True
    ss = subset.Subsetter(options=opts)
    ss.populate(unicodes=sorted(unicodes))
    ss.subset(font)
    font.save(dest)
    print(dest, dest.stat().st_size)

# DejaVu: Latin, Latin Ext, Greek, Cyrillic, punctuation, arrows, symbols
dejavu = TTFont("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
uni = needed | ranges(
    (0x20, 0x24F), (0x370, 0x52F), (0x1E00, 0x1EFF),
    (0x2000, 0x27BF), (0x2190, 0x21FF), (0x2500, 0x259F),
    (0x2900, 0x297F), (0x2B00, 0x2BFF),
)
make(dejavu, uni, OUT / "ModForgeSymbols.ttf")

# Noto Sans CJK JP: every CJK char the UI uses + CJK/fullwidth punctuation
ttc = TTCollection("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc")
cjk = ttc.fonts[0]
uni = {c for c in needed if c > 0x2FFF} | ranges((0x3000, 0x30FF), (0xFF00, 0xFF65))
make(cjk, uni, OUT / "ModForgeCJK.otf")
