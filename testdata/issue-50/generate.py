"""Render the review's 2400x1600 / 36px screenshot locally with Pillow.

This generator is optional: tests read the committed PNG and need no fonts or
Python dependencies. Font paths can be overridden on non-macOS machines.
"""

import argparse
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont, PngImagePlugin

parser = argparse.ArgumentParser()
parser.add_argument("--font", default="/System/Library/Fonts/Supplemental/Arial.ttf")
parser.add_argument("--cjk-font", default="/System/Library/Fonts/Hiragino Sans GB.ttc")
args = parser.parse_args()

image = Image.new("RGBA", (2400, 1600), "white")
draw = ImageDraw.Draw(image)
font = ImageFont.truetype(args.font, 36)
for index, text in enumerate(("sk-TEST-1a9B-SECRET", "13800138000", "user: alice")):
    draw.text((120, 220 + index * 48), text, font=font, fill="black", anchor="ls")
draw.text((120, 364), "账号：张三", font=ImageFont.truetype(args.cjk_font, 36), fill="black", anchor="ls")

metadata = PngImagePlugin.PngInfo()
metadata.add_text("fixture", "issue50: local synthetic Retina screenshot; 2400x1600; 36px text; no private data")
metadata.add_text("font", f"{Path(args.font).name}, {Path(args.cjk_font).name}; size=36px")
image.save(Path(__file__).with_name("retina-text-36px.png"), pnginfo=metadata)
