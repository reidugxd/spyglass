"""Real-pixel WCAG contrast of the glass UI (M8 glass).
Reads a PNG made by bench/glass-rig.ps1 (a Spyglass window over a test wallpaper, blur on) and, for each
text region, finds the WORST background luminance behind the text (the 99th percentile of the pixels
that are not text) and the contrast of Spyglass' text colours against it.
    python bench/glass-contrast.py shot.png [shot2.png ...]
Exit code 1 when any pair is below 4.5:1."""
import sys
from PIL import Image, ImageFilter

TEXT = {"text": (0xDC, 0xE3, 0xF0), "dim": (0xB4, 0xBF, 0xD4)}
# (name, box in picture pixels (the 8 px invisible window border is cropped by the rig), which colours are drawn there). The window is 1296x799 at 100 % scale.
REGIONS = [
    ("toolbar card", (30, 40, 1270, 68), ("text", "dim")),
    ("filter card", (30, 168, 1270, 198), ("text", "dim")),
    ("table rows", (30, 245, 1270, 745), ("text", "dim")),
    ("table header", (30, 212, 1270, 236), ("text",)),
    ("status card", (30, 760, 700, 786), ("text",)),
]

def lin(c):
    c /= 255.0
    return c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4

def lum(rgb):
    r, g, b = rgb
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)

def contrast(a, b):
    hi, lo = max(a, b), min(a, b)
    return (hi + 0.05) / (lo + 0.05)

def worst_bg(img, box, text_lum):
    # A per-channel minimum filter wider than a glyph stroke removes the (thin, light) text and keeps
    # the surface it sits on; buttons' fills stay, so they count as background.
    crop = img.crop(box).convert("RGB").filter(ImageFilter.MinFilter(9))
    ls = sorted(lum(p) for p in crop.getdata())
    return ls[min(len(ls) - 1, int(len(ls) * 0.99))]

bad = 0
for path in sys.argv[1:]:
    img = Image.open(path)
    print(path)
    for name, box, colours in REGIONS:
        for c in colours:
            tl = lum(TEXT[c])
            b = worst_bg(img, box, tl)
            if b is None:
                continue
            cr = contrast(tl, b)
            flag = "ok " if cr >= 4.5 else "LOW"
            bad += cr < 4.5
            print(f"  {flag} {name:13s} {c:5s} worst-bg luminance {b:.3f}  contrast {cr:.2f}")
sys.exit(1 if bad else 0)
