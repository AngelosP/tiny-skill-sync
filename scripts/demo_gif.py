"""Caption window-only demo captures. Never reads app data or captures the screen."""

import argparse
import json
import os
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

SIZE = (960, 760)
MAX_BYTES = 5_000_000
# The healthy tray icon, written from src\logo.rs by `scripts\dev.ps1 logo`.
LOGO = Path(__file__).resolve().parent.parent / "assets" / "tray-ok-48.png"


def font(size, bold=False):
    name = "segoeuib.ttf" if bold else "segoeui.ttf"
    return ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts" / name), size)


def text(draw, xy, words, face, color, max_width=900):
    if draw.textbbox((0, 0), words, font=face)[2] > max_width:
        raise ValueError(f"Caption is too wide: {words!r}")
    draw.text(xy, words, font=face, fill=color)


def compose(scene, source, index, count, stroke):
    image = Image.new("RGB", SIZE, "#101820")
    draw = ImageDraw.Draw(image)
    text(draw, (24, 10), f"TINY SKILL SYNC  /  {index + 1:02d}", font(14, True), "#83c7ff")
    text(draw, (24, 31), scene["heading"], font(28, True), "#ffffff")
    text(draw, (24, 70), scene["caption"], font(19), "#e0e8ef")

    shot = source.copy()
    shot.thumbnail((936, 600), Image.Resampling.LANCZOS)
    x, y = (SIZE[0] - shot.width) // 2, 108 + (600 - shot.height) // 2
    image.paste(shot, (x, y))
    scale = shot.width / source.width
    left, top, right, bottom = scene["focus"]
    if not (0 <= left < right <= source.width and 0 <= top < bottom <= source.height):
        raise ValueError("The highlight is outside the captured window")
    box = (x + left * scale, y + top * scale, x + right * scale, y + bottom * scale)
    draw.rounded_rectangle(box, radius=5, outline="#ffbd59", width=stroke)

    if scene["tray"]:
        with Image.open(LOGO) as logo:
            icon = logo.convert("RGBA").resize((24, 24), Image.Resampling.LANCZOS)
        image.paste(icon, (24, 718), icon)
    text(draw, (58 if scene["tray"] else 24, 716), scene["footer"], font(16), "#e0e8ef", 875)
    for step in range(count):
        start = 24 + step * 154
        draw.rectangle((start, 749, start + 143, 752), fill="#83c7ff" if step <= index else "#344453")
    return image


def shared_palette(firsts, general=224, reserved=32, min_pixels=64, min_chroma=64, min_gap=32):
    """One palette for every frame, so the pulse frames do not flicker.

    The general colours come from a downscaled sample, where a small status mark (a green tile, the green tray icon)
    is outvoted by large shades and ends up as a grey. The remaining entries go to the most common strongly coloured
    shades that the general colours do not already come close to.
    """
    samples = Image.new("RGB", (480 * len(firsts), 380))
    for index, frame in enumerate(firsts):
        samples.paste(frame.resize((480, 380)), (index * 480, 0))
    flat = samples.quantize(colors=general, method=Image.Quantize.MEDIANCUT).getpalette()[: general * 3]
    colours = [tuple(flat[i : i + 3]) for i in range(0, len(flat), 3)]

    counts = {}
    for frame in firsts:
        for count, rgb in frame.getcolors(maxcolors=frame.width * frame.height):
            if max(rgb) - min(rgb) >= min_chroma:
                counts[rgb] = counts.get(rgb, 0) + count
    added = 0
    for rgb, count in sorted(counts.items(), key=lambda item: (-item[1], item[0])):
        if added == reserved or count < min_pixels:
            break
        if min(sum((a - b) ** 2 for a, b in zip(rgb, kept)) for kept in colours) > min_gap**2:
            colours.append(rgb)
            added += 1

    palette = Image.new("P", (1, 1))
    palette.putpalette([value for rgb in colours for value in rgb])
    return palette


def encode(manifest, output):
    scenes = json.loads(manifest.read_text(encoding="utf-8-sig"))
    if len(scenes) != 6:
        raise ValueError("The demo needs six scenes")
    frames, durations = [], []
    for index, scene in enumerate(scenes):
        shot_path = manifest.parent / scene["shot"]
        if shot_path.resolve().parent != manifest.parent.resolve():
            raise ValueError("A shot must be beside the manifest")
        with Image.open(shot_path) as source:
            if source.width > 2000 or source.height > 1500:
                raise ValueError("Unexpected capture dimensions")
            for stroke, duration in zip((6, 4, 2, 3), (150, 150, 150, scene["duration"] - 450)):
                frames.append(compose(scene, source.convert("RGB"), index, len(scenes), stroke))
                durations.append(duration)
    if not 20_000 <= sum(durations) <= 30_000 or min(durations) <= 0:
        raise ValueError("The GIF must last 20-30 seconds")

    palette = shared_palette([frames[index * 4] for index in range(len(scenes))])
    encoded = [frame.quantize(palette=palette, dither=Image.Dither.NONE) for frame in frames]
    output.parent.mkdir(parents=True, exist_ok=True)
    pending = output.with_suffix(".tmp")
    try:
        encoded[0].save(
            pending, format="GIF", save_all=True, append_images=encoded[1:],
            duration=durations, loop=0, optimize=False, disposal=1,
        )
        if pending.stat().st_size >= MAX_BYTES:
            raise ValueError("The GIF must be strictly smaller than 5,000,000 bytes")
        with Image.open(pending) as gif:
            if gif.size != SIZE or gif.n_frames != len(frames) or gif.info.get("loop") != 0:
                raise ValueError("The encoded GIF has the wrong shape or loop")
            elapsed = 0
            for index in range(gif.n_frames):
                gif.seek(index)
                elapsed += gif.info["duration"]
                gif.convert("RGB").save(manifest.parent / f"frame-{index:02d}.png")
            if elapsed != sum(durations):
                raise ValueError("The encoded GIF has the wrong duration")
        pending.replace(output)
    finally:
        pending.unlink(missing_ok=True)
    print(f"GIF: {SIZE[0]}x{SIZE[1]}, {len(frames)} frames, {sum(durations) / 1000:g} s, {output.stat().st_size} bytes.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    encode(args.manifest, args.output)
