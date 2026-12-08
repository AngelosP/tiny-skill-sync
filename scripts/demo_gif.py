"""Caption window-only demo captures. Never reads app data or captures the screen."""

import argparse
import json
import math
import os
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

SIZE = (960, 760)
MAX_BYTES = 5_000_000
# The healthy tray icon, written from src\logo.rs by `scripts\dev.ps1 logo`.
LOGO = Path(__file__).resolve().parent.parent / "assets" / "tray-ok-48.png"
# Where an arrow sits relative to what it points at. It points at that side's edge middle, or at that corner.
ARROW_SIDES = {
    "left": (-1, 0), "right": (1, 0), "above": (0, -1), "below": (0, 1),
    "above-left": (-1, -1), "above-right": (1, -1), "below-left": (-1, 1), "below-right": (1, 1),
}
# How far the arrow stands back in a scene's first frames, as it moves in.
ARROW_STEPS = (18, 10, 4, 0)
# Between the caption and the footer, so an arrow never covers their words.
ARROW_BAND = (104, 712)


def font(size, bold=False):
    name = "segoeuib.ttf" if bold else "segoeui.ttf"
    return ImageFont.truetype(str(Path(os.environ["WINDIR"]) / "Fonts" / name), size)


def text(draw, xy, words, face, color, max_width=900):
    if draw.textbbox((0, 0), words, font=face)[2] > max_width:
        raise ValueError(f"Caption is too wide: {words!r}")
    draw.text(xy, words, font=face, fill=color)


def centred(draw, middle, top, words, face, color, max_width):
    text(draw, (middle - draw.textlength(words, font=face) / 2, top), words, face, color, max_width)


def card(image, draw, content):
    """A scene without a screenshot: the enlarged healthy tray icon, a title, and up to four measured figures."""
    figures = content["figures"]
    if not 1 <= len(figures) <= 4:
        raise ValueError("A card needs one to four figures")
    top = 108 + (600 - 430) // 2
    draw.rounded_rectangle((120, top, 840, top + 430), radius=16, fill="#1b2836", outline="#344453", width=2)
    with Image.open(LOGO) as logo:
        icon = logo.convert("RGBA").resize((96, 96), Image.Resampling.LANCZOS)
    image.paste(icon, ((SIZE[0] - 96) // 2, top + 64), icon)
    centred(draw, SIZE[0] // 2, top + 182, content["title"], font(26, True), "#ffffff", 680)
    column = 720 // len(figures)
    for slot, (value, label) in enumerate(figures):
        middle = 120 + column * slot + column // 2
        centred(draw, middle, top + 260, value, font(48, True), "#83c7ff", column - 24)
        centred(draw, middle, top + 336, label, font(19), "#e0e8ef", column - 24)


def arrow(image, box, side, back, length=84, head=30, head_width=36, shaft=14, gap=4, edge=3, scale=4):
    """An orange arrow with a dark edge, `back` pixels further out than its resting place, drawn at `scale` times the
    size and reduced so its slanted edges are smooth."""
    if side not in ARROW_SIDES:
        raise ValueError(f"Unknown arrow side: {side!r}")
    dx, dy = ARROW_SIDES[side]
    left, top, right, bottom = box
    tip_x, tip_y = (left, (left + right) / 2, right)[dx + 1], (top, (top + bottom) / 2, bottom)[dy + 1]
    norm = math.hypot(dx, dy)
    out_x, out_y = dx / norm, dy / norm

    def at(along, across):
        along += gap + back
        return tip_x + out_x * along - out_y * across, tip_y + out_y * along + out_x * across

    points = [at(0, 0), at(head, head_width / 2), at(head, shaft / 2), at(length, shaft / 2),
              at(length, -shaft / 2), at(head, -shaft / 2), at(head, -head_width / 2)]
    xs, ys = [x for x, _ in points], [y for _, y in points]
    x0, y0 = math.floor(min(xs)) - 2, math.floor(min(ys)) - 2
    x1, y1 = math.ceil(max(xs)) + 2, math.ceil(max(ys)) + 2
    if x0 < 0 or x1 > SIZE[0] or y0 < ARROW_BAND[0] or y1 > ARROW_BAND[1]:
        raise ValueError("The arrow must stay on the screenshot, clear of the captions")
    layer = Image.new("RGBA", ((x1 - x0) * scale, (y1 - y0) * scale), (0, 0, 0, 0))
    big = [((x - x0) * scale, (y - y0) * scale) for x, y in points]
    ImageDraw.Draw(layer).polygon(big, fill="#ffbd59", outline="#101820", width=edge * scale)
    layer = layer.resize((x1 - x0, y1 - y0), Image.Resampling.BOX)
    image.paste(layer, (x0, y0), layer)


def compose(scene, source, index, count, back):
    image = Image.new("RGB", SIZE, "#101820")
    draw = ImageDraw.Draw(image)
    text(draw, (24, 10), f"TINY SKILL SYNC  /  {index + 1:02d}", font(14, True), "#83c7ff")
    text(draw, (24, 31), scene["heading"], font(28, True), "#ffffff")
    text(draw, (24, 70), scene["caption"], font(19), "#e0e8ef")

    if source is None:
        card(image, draw, scene["card"])
    else:
        shot = source.copy()
        shot.thumbnail((936, 600), Image.Resampling.LANCZOS)
        x, y = (SIZE[0] - shot.width) // 2, 108 + (600 - shot.height) // 2
        image.paste(shot, (x, y))
        scale = shot.width / source.width
        left, top, right, bottom = scene["focus"]
        if not (0 <= left < right <= source.width and 0 <= top < bottom <= source.height):
            raise ValueError("The arrow's target is outside the captured window")
        box = (x + left * scale, y + top * scale, x + right * scale, y + bottom * scale)
        arrow(image, box, scene["arrow"], back)

    if scene["tray"]:
        with Image.open(LOGO) as logo:
            icon = logo.convert("RGBA").resize((24, 24), Image.Resampling.LANCZOS)
        image.paste(icon, (24, 718), icon)
    text(draw, (58 if scene["tray"] else 24, 716), scene["footer"], font(16), "#e0e8ef", 875)
    pitch = (SIZE[0] - 48 + 11) // count
    for step in range(count):
        start = 24 + step * pitch
        draw.rectangle((start, 749, start + pitch - 11, 752), fill="#83c7ff" if step <= index else "#344453")
    return image


def shared_palette(firsts, general=224, reserved=32, min_pixels=64, min_chroma=64, min_gap=32):
    """One palette for every frame, so the arrow frames do not flicker.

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
    if len(scenes) != 10:
        raise ValueError("The demo needs ten scenes")
    frames, durations, firsts = [], [], []
    for index, scene in enumerate(scenes):
        firsts.append(len(frames))
        if "card" in scene:
            # Nothing moves on a card, and the GIF writer would merge identical frames anyway.
            frames.append(compose(scene, None, index, len(scenes), 0))
            durations.append(scene["duration"])
            continue
        shot_path = manifest.parent / scene["shot"]
        if shot_path.resolve().parent != manifest.parent.resolve():
            raise ValueError("A shot must be beside the manifest")
        with Image.open(shot_path) as source:
            if source.width > 2000 or source.height > 1500:
                raise ValueError("Unexpected capture dimensions")
            for back, duration in zip(ARROW_STEPS, (150, 150, 150, scene["duration"] - 450)):
                frames.append(compose(scene, source.convert("RGB"), index, len(scenes), back))
                durations.append(duration)
    if not 30_000 <= sum(durations) <= 50_000 or min(durations) <= 0:
        raise ValueError("The GIF must last 30-50 seconds")

    palette = shared_palette([frames[first] for first in firsts])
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
