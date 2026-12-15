from io import BytesIO
from pathlib import Path
from shutil import copyfile
from struct import pack

from PIL import Image


def inset_icon(source, size, inset):
    extent = size - 2 * inset
    canvas = Image.new("RGBA", (size, size))
    artwork = source.resize((extent, extent), Image.Resampling.LANCZOS)
    canvas.paste(artwork, (inset, inset))
    return canvas


def icns_chunk(tag, payload):
    return tag + pack(">I", len(payload) + 8) + payload


def write_icns(source, destination):
    # Equivalent standard and Retina slots share the same encoded image.
    tags_by_size = {
        16: (b"icp4",),
        32: (b"icp5", b"ic11"),
        64: (b"ic12",),
        128: (b"ic07",),
        256: (b"ic08", b"ic13"),
        512: (b"ic09", b"ic14"),
    }
    layers = []
    for size, tags in tags_by_size.items():
        png = BytesIO()
        inset_icon(source, size, round(size * 0.1)).save(png, format="PNG")
        layers.extend(icns_chunk(tag, png.getvalue()) for tag in tags)
    destination.write_bytes(icns_chunk(b"icns", b"".join(layers)))


def main():
    app = Path(__file__).resolve().parents[1] / "apps" / "mac"
    icons = app / "src-tauri" / "icons"
    with Image.open(icons / "thencee-app-icon-painted-508.png") as original:
        source = original.convert("RGBA")

    for filename, size in (
        ("32x32.png", 32),
        ("128x128.png", 128),
        ("128x128@2x.png", 256),
        ("icon.png", 512),
    ):
        source.resize((size, size), Image.Resampling.LANCZOS).save(icons / filename)
    copyfile(icons / "32x32.png", app / "public" / "favicon.png")

    windows_sizes = [(size, size) for size in (16, 24, 32, 48, 64, 128, 256)]
    source.save(icons / "icon.ico", sizes=windows_sizes)
    write_icns(source, icons / "icon.icns")

    with Image.open(icons / "thencee-mark-ink-1024.png") as mark:
        inset_icon(mark.convert("RGBA"), 44, 3).save(icons / "menu-bar.png")


if __name__ == "__main__":
    main()
