"""アプリのアイコンを作る（仮の図案。常駐アイコンと同じ「1本が3本に分かれる線」）。

使い方: python3 packaging/icon/make.py
出力: packaging/icon/icon-1024.png, packaging/macos/SPLITFEED.icns, packaging/windows/splitfeed.ico
Pillow が要る。図案を変えたら、crates/app/src/tray.rs の絵も合わせる。
"""

from pathlib import Path

from PIL import Image, ImageDraw

GROUND = (0x20, 0x26, 0x2B, 0xFF)
LINE = (0xE8, 0xEC, 0xEE, 0xFF)
SIZE = 1024
UNIT = SIZE // 64  # 常駐アイコン（64マス）と同じ寸法で描く

root = Path(__file__).resolve().parent.parent


def box(draw: ImageDraw.ImageDraw, x0: int, y0: int, x1: int, y1: int) -> None:
    draw.rectangle((x0 * UNIT, y0 * UNIT, x1 * UNIT - 1, y1 * UNIT - 1), fill=LINE)


def master() -> Image.Image:
    image = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    # macOS の決まりに合わせて、まわりに余白を取った角丸の地にする。
    margin = 6 * UNIT
    draw.rounded_rectangle((margin, margin, SIZE - margin - 1, SIZE - margin - 1), radius=11 * UNIT, fill=GROUND)
    box(draw, 14, 30, 28, 34)  # 入ってくる1本
    box(draw, 26, 16, 30, 48)  # 分かれ目
    for y in (16, 30, 44):  # 出ていく3本
        box(draw, 26, y, 50, y + 4)
    return image


image = master()
image.save(root / "icon" / "icon-1024.png")
image.save(root / "macos" / "SPLITFEED.icns")
image.save(root / "windows" / "splitfeed.ico", sizes=[(s, s) for s in (16, 24, 32, 48, 64, 256)])
