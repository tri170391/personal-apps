"""Generate PureHTML launcher icons (legacy + adaptive foreground)."""
import os
from PIL import Image, ImageDraw

RES = "app/src/main/res"
DENSITIES = {
    "mdpi": 48,
    "hdpi": 72,
    "xhdpi": 96,
    "xxhdpi": 144,
    "xxxhdpi": 192,
}
FOREGROUND_DENSITIES = {
    "mdpi": 108,
    "hdpi": 162,
    "xhdpi": 216,
    "xxhdpi": 324,
    "xxxhdpi": 432,
}


def book_layer():
    img = Image.new("RGBA", (2048, 2048), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(((290, 440), (1758, 1540)), radius=110, fill=(249, 115, 22, 255))
    draw.rounded_rectangle(((345, 420), (1024, 1485)), radius=85, fill=(248, 250, 252, 255))
    draw.rounded_rectangle(((1024, 420), (1703, 1485)), radius=85, fill=(241, 245, 249, 255))
    draw.rectangle(((1008, 430), (1040, 1485)), fill=(203, 213, 225, 255))
    draw.line([(1024, 425), (1024, 1490)], fill=(148, 163, 184, 255), width=8)
    draw.polygon(
        [(965, 1485), (1083, 1485), (1083, 1690), (1024, 1625), (965, 1690)],
        fill=(56, 189, 248, 255),
    )
    stroke = 58
    orange = (234, 88, 12, 255)
    draw.line([(745, 760), (545, 950), (745, 1140)], fill=orange, width=stroke, joint="curve")
    draw.line([(1303, 760), (1503, 950), (1303, 1140)], fill=orange, width=stroke, joint="curve")
    draw.line([(1110, 700), (938, 1200)], fill=(15, 23, 42, 255), width=stroke)
    return img


def legacy_icon(size):
    img = Image.new("RGBA", (2048, 2048), (15, 23, 42, 255))
    draw = ImageDraw.Draw(img)
    for y in range(2048):
        r = int(15 + (28 - 15) * (y / 2048))
        g = int(23 + (37 - 23) * (y / 2048))
        b = int(42 + (78 - 42) * (y / 2048))
        draw.line([(0, y), (2048, y)], fill=(r, g, b, 255))
    img.alpha_composite(book_layer())
    return img.resize((size, size), Image.Resampling.LANCZOS)


def round_icon(size):
    base = legacy_icon(2048)
    mask = Image.new("L", (2048, 2048), 0)
    ImageDraw.Draw(mask).ellipse((0, 0, 2047, 2047), fill=255)
    out = Image.new("RGBA", (2048, 2048), (0, 0, 0, 0))
    out.paste(base, (0, 0), mask)
    return out.resize((size, size), Image.Resampling.LANCZOS)


def foreground(size):
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    layer_size = int(size * 0.74)
    layer = book_layer().resize((layer_size, layer_size), Image.Resampling.LANCZOS)
    offset = (size - layer_size) // 2
    canvas.alpha_composite(layer, (offset, offset))
    return canvas


def main():
    for density, size in DENSITIES.items():
        out_dir = os.path.join(RES, f"mipmap-{density}")
        os.makedirs(out_dir, exist_ok=True)
        legacy_icon(size).save(os.path.join(out_dir, "ic_launcher.png"))
        round_icon(size).save(os.path.join(out_dir, "ic_launcher_round.png"))
    for density, size in FOREGROUND_DENSITIES.items():
        out_dir = os.path.join(RES, f"mipmap-{density}")
        os.makedirs(out_dir, exist_ok=True)
        foreground(size).save(os.path.join(out_dir, "ic_launcher_foreground.png"))


if __name__ == "__main__":
    main()
