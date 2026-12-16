"""Cut the white outside of the rounded tile to transparency and export 256/100 px icons.
Usage: python3 scripts/fit_icon.py packaging/icon-source.jpg packaging   (needs Pillow)"""
import sys
from PIL import Image, ImageDraw, ImageFilter
src = Image.open(sys.argv[1]).convert("RGB")
W, H = src.size
# flood-fill the near-white area from the four corners to find the outside of the tile
probe = src.copy()
for xy in ((0, 0), (W - 1, 0), (0, H - 1), (W - 1, H - 1)):
    ImageDraw.floodfill(probe, xy, (255, 0, 255), thresh=60)
px = probe.load()
mask = Image.new("L", (W, H), 255)
mp = mask.load()
for y in range(H):
    for x in range(W):
        if px[x, y] == (255, 0, 255):
            mp[x, y] = 0
mask = mask.filter(ImageFilter.MinFilter(5)).filter(ImageFilter.GaussianBlur(1.5))  # trim the light fringe
img = src.convert("RGBA"); img.putalpha(mask)
bbox = mask.getbbox(); img = img.crop(bbox)
side = max(img.size); sq = Image.new("RGBA", (side, side), (0, 0, 0, 0))
sq.paste(img, ((side - img.size[0]) // 2, (side - img.size[1]) // 2))
out = sys.argv[2]
sq.resize((256, 256), Image.LANCZOS).save(f"{out}/kyoteimania_256.png")
sq.resize((100, 100), Image.LANCZOS).save(f"{out}/kyoteimania.png")
print("tile bbox", bbox)
